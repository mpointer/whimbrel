//! BERT with its word-embedding matrix left on disk.
//!
//! candle copies every tensor it loads from a safetensors file into the heap. For the
//! multilingual MiniLM that is a 250,037 x 384 f32 word-embedding matrix, 366 MB of the
//! 449 MB file, of which a text touches a few hundred rows. Here the matrix stays in the
//! file (a read-only memory map; positional reads on Windows) and only the rows for the
//! text's token ids are copied out. The remaining embedding tables, the layer norm and the
//! twelve encoder layers load into candle the usual way and run through candle's own
//! `BertEncoder`, so the output is bit-for-bit what `BertModel::forward` returns: the gather
//! copies the very same f32 values `Embedding::forward` would, and every later operation is
//! the same candle call in the same order.

use candle_core::{DType, Device, Result, Tensor};
use candle_nn::{embedding, layer_norm, Embedding, LayerNorm, Module, VarBuilder};
use candle_transformers::models::bert::{BertEncoder, Config};
use std::collections::HashMap;
use std::path::Path;

const WORD_EMBEDDINGS: &str = "embeddings.word_embeddings.weight";

/// Where the word-embedding rows are read from.
enum RowSource {
    /// The whole file, mapped read-only. Pages are file-backed and clean, so the system can drop them at any time.
    Mapped(memmap2::Mmap),
    /// Positional reads on the open file. Windows keeps a mapped file from being deleted or replaced,
    /// so there the matrix is read, not mapped.
    File(std::fs::File),
}

/// The word-embedding matrix of a safetensors file, read row by row.
pub(crate) struct WordEmbeddings {
    source: RowSource,
    /// Offset of the matrix in the file.
    start: u64,
    rows: usize,
    dim: usize,
}

#[derive(serde::Deserialize)]
struct TensorInfo {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: (u64, u64),
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &std::fs::File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_read(file, buf, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

impl WordEmbeddings {
    /// Opens the matrix named `name` in the safetensors file `path`, expecting `rows` x `dim` f32.
    /// `use_map` picks a memory map over positional reads. `Ok(None)` means the file has no such
    /// matrix in that shape and type (the caller falls back to loading everything).
    pub(crate) fn open(path: &Path, name: &str, rows: usize, dim: usize, use_map: bool) -> std::io::Result<Option<Self>> {
        let file = std::fs::File::open(path)?;
        let mut len = [0u8; 8];
        read_at(&file, &mut len, 0)?;
        let header_len = u64::from_le_bytes(len);
        if header_len > 100 << 20 {
            return Ok(None);
        }
        let mut header = vec![0u8; header_len as usize];
        read_at(&file, &mut header, 8)?;
        let Ok(mut tensors) = serde_json::from_slice::<HashMap<String, serde_json::Value>>(&header) else { return Ok(None) };
        let Some(info) = tensors.remove(name).and_then(|v| serde_json::from_value::<TensorInfo>(v).ok()) else {
            return Ok(None);
        };
        let start = 8 + header_len + info.data_offsets.0;
        let bytes = info.data_offsets.1.saturating_sub(info.data_offsets.0);
        let file_len = file.metadata()?.len();
        if info.dtype != "F32"
            || info.shape != [rows, dim]
            || bytes != (rows * dim * 4) as u64
            || start + bytes > file_len
        {
            return Ok(None);
        }
        // SAFETY: the map is read-only and `Self` only reads bytes `start..start + bytes` through it. The model files are
        // written once under a `.partial` name and renamed into place, never modified in place while the app runs.
        let source = if use_map { RowSource::Mapped(unsafe { memmap2::Mmap::map(&file)? }) } else { RowSource::File(file) };
        Ok(Some(Self { source, start, rows, dim }))
    }

    /// The rows for `ids`, as `ids.len() * dim` f32 values.
    pub(crate) fn gather(&self, ids: &[u32]) -> Result<Vec<f32>> {
        let row_bytes = self.dim * 4;
        let mut out = vec![0f32; ids.len() * self.dim];
        let mut raw = vec![0u8; row_bytes];
        for (dst, &id) in out.chunks_exact_mut(self.dim).zip(ids) {
            let id = id as usize;
            if id >= self.rows {
                candle_core::bail!("token id {id} is outside the {} word embeddings", self.rows);
            }
            let at = self.start + (id * row_bytes) as u64;
            let src: &[u8] = match &self.source {
                RowSource::Mapped(map) => &map[at as usize..at as usize + row_bytes],
                RowSource::File(file) => {
                    read_at(file, &mut raw, at).map_err(candle_core::Error::wrap)?;
                    &raw
                }
            };
            for (value, chunk) in dst.iter_mut().zip(src.chunks_exact(4)) {
                *value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            }
        }
        Ok(out)
    }
}

/// `BertModel` minus its word-embedding table.
pub(crate) struct MappedBert {
    words: WordEmbeddings,
    token_type_embeddings: Embedding,
    position_embeddings: Embedding,
    layer_norm: LayerNorm,
    encoder: BertEncoder,
    device: Device,
}

impl MappedBert {
    /// Loads everything but the word embeddings from `weights`, which must hold plain f32 BERT
    /// tensors. `Ok(None)` when the file does not look like that (the caller loads the stock model).
    pub(crate) fn load(weights: &Path, config: &Config, device: &Device, use_map: bool) -> Result<Option<Self>> {
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights], DType::F32, device)? };
        let prefix = if vb.contains_tensor("bert") { "bert." } else { "" };
        let name = format!("{prefix}{WORD_EMBEDDINGS}");
        if !vb.contains_tensor(&name) {
            return Ok(None);
        }
        let opened = WordEmbeddings::open(weights, &name, config.vocab_size, config.hidden_size, use_map)
            .map_err(candle_core::Error::wrap)?;
        let Some(words) = opened else { return Ok(None) };
        let emb = vb.pp(format!("{prefix}embeddings"));
        let token_type_embeddings = embedding(config.type_vocab_size, config.hidden_size, emb.pp("token_type_embeddings"))?;
        let position_embeddings =
            embedding(config.max_position_embeddings, config.hidden_size, emb.pp("position_embeddings"))?;
        let layer_norm = layer_norm(config.hidden_size, config.layer_norm_eps, emb.pp("LayerNorm"))?;
        let encoder = BertEncoder::load(vb.pp(format!("{prefix}encoder")), config)?;
        Ok(Some(Self { words, token_type_embeddings, position_embeddings, layer_norm, encoder, device: device.clone() }))
    }

    /// `BertModel::forward` for one sequence of `ids` (token types all zero, as the embedder uses).
    pub(crate) fn forward(&self, input_ids: &Tensor, token_type_ids: &Tensor, attention_mask: &Tensor) -> Result<Tensor> {
        let (batch, seq_len) = input_ids.dims2()?;
        if batch != 1 {
            candle_core::bail!("MappedBert embeds one sequence at a time");
        }
        let ids = input_ids.flatten_all()?.to_vec1::<u32>()?;
        let rows = self.words.gather(&ids)?;
        let input_embeddings = Tensor::from_vec(rows, (1, seq_len, self.words.dim), &self.device)?;
        let token_type_embeddings = self.token_type_embeddings.forward(token_type_ids)?;
        let mut embeddings = (&input_embeddings + token_type_embeddings)?;
        let position_ids = (0..seq_len as u32).collect::<Vec<_>>();
        let position_ids = Tensor::new(&position_ids[..], &self.device)?;
        embeddings = embeddings.broadcast_add(&self.position_embeddings.forward(&position_ids)?)?;
        let embeddings = self.layer_norm.forward(&embeddings)?;
        let mask = extended_attention_mask(attention_mask, embeddings.dtype())?;
        self.encoder.forward(&embeddings, &mask)
    }
}

/// candle's `get_extended_attention_mask` (private there).
fn extended_attention_mask(attention_mask: &Tensor, dtype: DType) -> Result<Tensor> {
    let attention_mask = match attention_mask.rank() {
        3 => attention_mask.unsqueeze(1)?,
        2 => attention_mask.unsqueeze(1)?.unsqueeze(1)?,
        _ => candle_core::bail!("Wrong shape for input_ids or attention_mask"),
    };
    let attention_mask = attention_mask.to_dtype(dtype)?;
    (attention_mask.ones_like()? - &attention_mask)?
        .broadcast_mul(&Tensor::try_from(f32::MIN)?.to_device(attention_mask.device())?.to_dtype(dtype)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-tensor safetensors file: `rows` x `dim` f32, value `row * 1000 + col`.
    fn write_file(dir: &Path, dtype: &str, rows: usize, dim: usize) -> std::path::PathBuf {
        let bytes = rows * dim * 4;
        let header = format!(
            r#"{{"__metadata__":{{"format":"pt"}},"{WORD_EMBEDDINGS}":{{"dtype":"{dtype}","shape":[{rows},{dim}],"data_offsets":[0,{bytes}]}}}}"#
        );
        let mut file = (header.len() as u64).to_le_bytes().to_vec();
        file.extend_from_slice(header.as_bytes());
        for r in 0..rows {
            for c in 0..dim {
                file.extend_from_slice(&((r * 1000 + c) as f32).to_le_bytes());
            }
        }
        let path = dir.join(format!("{dtype}-{rows}.safetensors"));
        std::fs::write(&path, file).unwrap();
        path
    }

    #[test]
    fn gather_returns_the_requested_rows_from_a_map_and_from_positional_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(dir.path(), "F32", 50, 6);
        for use_map in [true, false] {
            let words = WordEmbeddings::open(&path, WORD_EMBEDDINGS, 50, 6, use_map).unwrap().expect("matrix found");
            let got = words.gather(&[0, 49, 7, 7]).unwrap();
            let want: Vec<f32> = [0usize, 49, 7, 7].iter().flat_map(|&r| (0..6).map(move |c| (r * 1000 + c) as f32)).collect();
            assert_eq!(got, want, "use_map={use_map}");
            assert!(words.gather(&[50]).is_err(), "an id past the matrix is an error, not a wild read");
            assert!(words.gather(&[]).unwrap().is_empty());
        }
    }

    #[test]
    fn open_declines_a_matrix_it_cannot_read_as_f32_of_the_expected_shape() {
        let dir = tempfile::tempdir().unwrap();
        let f16 = write_file(dir.path(), "F16", 10, 4);
        assert!(WordEmbeddings::open(&f16, WORD_EMBEDDINGS, 10, 4, true).unwrap().is_none(), "not f32");
        let f32_file = write_file(dir.path(), "F32", 10, 4);
        assert!(WordEmbeddings::open(&f32_file, WORD_EMBEDDINGS, 11, 4, true).unwrap().is_none(), "wrong rows");
        assert!(WordEmbeddings::open(&f32_file, "other.weight", 10, 4, true).unwrap().is_none(), "no such tensor");
        let truncated = dir.path().join("cut.safetensors");
        let bytes = std::fs::read(&f32_file).unwrap();
        std::fs::write(&truncated, &bytes[..bytes.len() - 8]).unwrap();
        assert!(WordEmbeddings::open(&truncated, WORD_EMBEDDINGS, 10, 4, true).unwrap().is_none(), "file shorter than its header says");
    }

    /// On Windows a mapped file cannot be deleted or replaced, so the matrix is read there instead. Everywhere, the open
    /// positional-read source must leave the file free to be replaced (on Unix a replaced file never disturbs a reader).
    #[test]
    fn positional_reads_leave_the_model_file_replaceable() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(dir.path(), "F32", 8, 4);
        let words = WordEmbeddings::open(&path, WORD_EMBEDDINGS, 8, 4, false).unwrap().unwrap();
        let replacement = dir.path().join("new.partial");
        std::fs::write(&replacement, b"new").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        assert_eq!(words.gather(&[1]).unwrap().len(), 4);
    }
}
