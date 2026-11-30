//! A Unigram tokenizer model that keeps its 250,000-piece vocabulary in about 6 MB.
//!
//! `tokenizers` 0.20 and 0.23 build the Unigram vocabulary into a trie with one hash map per
//! byte node: for this model's `tokenizer.json` that is about 287 MB of heap for a 9 MB file.
//! This module replaces only that model. The rest of the pipeline (the SentencePiece
//! normalizer, the whitespace and metaspace splitters, the `<s> ... </s>` template, the added
//! special tokens, truncation) is still the `tokenizers` crate's own, read from the same
//! `tokenizer.json`.
//!
//! The pieces live in a finite-state transducer (`fst`, piece bytes to id) plus one byte
//! blob, so a lookup or a common-prefix search walks a few KB of compressed nodes. The best
//! segmentation is the same dynamic program `tokenizers`'s `Unigram::encode_optimized` runs,
//! with the same tie-breaking and the same `f64` arithmetic, so the ids are identical (the
//! tests compare both on a multilingual corpus).

use fst::raw::{Fst, Output};
use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::{
    DecoderWrapper, Model, NormalizerWrapper, PostProcessorWrapper, PreTokenizerWrapper, Token, TokenizerImpl, TruncationParams,
};

/// Same penalty `tokenizers` uses for a character that is in no piece.
const UNK_PENALTY: f64 = 10.0;

/// The tokenizer the embedder runs: the stock pipeline around [`CompactUnigram`].
pub type CompactTokenizer =
    TokenizerImpl<CompactUnigram, NormalizerWrapper, PreTokenizerWrapper, PostProcessorWrapper, DecoderWrapper>;

/// Loads `tokenizer.json` into a [`CompactTokenizer`] without ever building the big trie, with no
/// padding and truncation at `max_length` (the model's position limit).
pub fn load_tokenizer_with_max_length(path: &Path, max_length: usize) -> Result<CompactTokenizer, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
    let mut tokenizer: CompactTokenizer = serde_json::from_reader(std::io::BufReader::with_capacity(1 << 16, file))
        .map_err(|e| format!("parsing {}: {e}", path.display()))?;
    tokenizer.with_padding(None);
    tokenizer
        .with_truncation(Some(TruncationParams { max_length, ..Default::default() }))
        .map_err(|e| e.to_string())?;
    Ok(tokenizer)
}

/// [`load_tokenizer_with_max_length`] with the tokenizer file's own truncation limit, as `Tokenizer::from_file` would apply it
/// (128 for this model; the embedder passes the model's 512 instead).
pub fn load_tokenizer(path: &Path) -> Result<CompactTokenizer, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
    serde_json::from_reader(std::io::BufReader::with_capacity(1 << 16, file)).map_err(|e| format!("parsing {}: {e}", path.display()))
}

/// Unigram language model over a compact vocabulary. Behaves like `tokenizers::models::unigram::Unigram`
/// (fuse_unk on, optimized path) minus its encode cache.
pub struct CompactUnigram {
    /// Piece bytes to the piece's id (the last one for a repeated piece, as `Unigram`'s map keeps).
    pieces: Fst<Vec<u8>>,
    /// All pieces back to back; piece `i` is `blob[offsets[i]..offsets[i + 1]]`.
    blob: Vec<u8>,
    offsets: Vec<u32>,
    scores: Vec<f64>,
    min_score: f64,
    unk_id: Option<usize>,
    byte_fallback: bool,
}

impl std::fmt::Debug for CompactUnigram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompactUnigram")
            .field("vocab", &self.scores.len())
            .field("unk_id", &self.unk_id)
            .field("byte_fallback", &self.byte_fallback)
            .finish()
    }
}

impl CompactUnigram {
    /// Builds the model from `(piece, score)` pairs, ids being positions.
    pub fn from_pieces<'a>(
        vocab: impl IntoIterator<Item = (&'a str, f64)>,
        unk_id: Option<usize>,
        byte_fallback: bool,
    ) -> Result<Self, String> {
        let mut builder = VocabBuilder::default();
        for (piece, score) in vocab {
            builder.push(piece, score);
        }
        builder.finish(unk_id, byte_fallback)
    }

    fn piece(&self, id: usize) -> &[u8] {
        &self.blob[self.offsets[id] as usize..self.offsets[id + 1] as usize]
    }

    fn id_of(&self, piece: &[u8]) -> Option<u32> {
        self.pieces.get(piece).map(|v| v.value() as u32)
    }

    /// Calls `f(length, id)` for every piece that is a prefix of `text`, shortest first.
    fn common_prefixes(&self, text: &[u8], mut f: impl FnMut(usize, u32)) {
        let mut node = self.pieces.root();
        let mut out = Output::zero();
        for (i, b) in text.iter().enumerate() {
            let Some(t) = node.find_input(*b) else { return };
            let t = node.transition(t);
            out = out.cat(t.out);
            node = self.pieces.node(t.addr);
            if node.is_final() {
                f(i + 1, out.cat(node.final_output()).value() as u32);
            }
        }
    }

    /// The best segmentation of one pre-tokenized word as byte ranges: `Unigram::encode_optimized`, fused unknowns included.
    fn segment(&self, sentence: &str) -> Result<Vec<(usize, usize)>, String> {
        #[derive(Clone, Copy)]
        struct Best {
            id: usize,
            score: f64,
            starts_at: Option<usize>,
        }
        let size = sentence.len();
        let bytes = sentence.as_bytes();
        let unk_score = self.min_score - UNK_PENALTY;
        let mut best = vec![Best { id: 0, score: 0.0, starts_at: None }; size + 1];
        let mut starts_at = 0;
        while starts_at < size {
            let score_here = best[starts_at].score;
            let mut has_single_node = false;
            let mblen = sentence[starts_at..].chars().next().unwrap().len_utf8();
            self.common_prefixes(&bytes[starts_at..], |length, id| {
                let target = &mut best[starts_at + length];
                let candidate = self.scores[id as usize] + score_here;
                if target.starts_at.is_none() || candidate > target.score {
                    target.score = candidate;
                    target.starts_at = Some(starts_at);
                    target.id = id as usize;
                }
                if !has_single_node && length == mblen {
                    has_single_node = true;
                }
            });
            if !has_single_node {
                let target = &mut best[starts_at + mblen];
                let candidate = unk_score + score_here;
                if target.starts_at.is_none() || candidate > target.score {
                    target.score = candidate;
                    target.starts_at = Some(starts_at);
                    target.id = self.unk_id.ok_or("Encountered an unknown token but `unk_id` is missing")?;
                }
            }
            starts_at += mblen;
        }
        // Walk back from the end, fusing a run of unknown characters into one piece.
        let mut ends_at = size;
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut unk_run: Option<(usize, usize)> = None;
        while ends_at > 0 {
            let node = best[ends_at];
            let start = node.starts_at.unwrap();
            if self.unk_id == Some(node.id) {
                unk_run = Some((start, unk_run.map_or(ends_at, |(_, end)| end)));
            } else {
                out.extend(unk_run.take());
                out.push((start, ends_at));
            }
            ends_at = start;
        }
        out.extend(unk_run.take());
        out.reverse();
        Ok(out)
    }
}

impl Model for CompactUnigram {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, sentence: &str) -> tokenizers::Result<Vec<Token>> {
        if sentence.is_empty() {
            return Ok(Vec::new());
        }
        let ranges = self.segment(sentence)?;
        let mut offset = 0;
        let mut tokens = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            let string = &sentence[start..end];
            let len = string.len();
            let id = match self.id_of(string.as_bytes()) {
                Some(id) => id,
                None => {
                    if self.byte_fallback {
                        let byte_tokens: Option<Vec<Token>> = string
                            .bytes()
                            .map(|byte| {
                                let byte_string = format!("<0x{byte:02X}>");
                                self.id_of(byte_string.as_bytes()).map(|id| Token::new(id, byte_string, (offset, offset + len)))
                            })
                            .collect();
                        if let Some(byte_tokens) = byte_tokens {
                            tokens.extend(byte_tokens);
                            offset += len;
                            continue;
                        }
                    }
                    self.unk_id.ok_or("Encountered an unknown token but `unk_id` is missing")? as u32
                }
            };
            tokens.push(Token::new(id, string.to_owned(), (offset, offset + len)));
            offset += len;
        }
        Ok(tokens)
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        self.id_of(token.as_bytes())
    }

    fn id_to_token(&self, id: u32) -> Option<String> {
        let id = id as usize;
        (id < self.scores.len()).then(|| String::from_utf8_lossy(self.piece(id)).into_owned())
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        // A repeated piece keeps its last id, like the stock model's map.
        (0..self.scores.len()).map(|id| (String::from_utf8_lossy(self.piece(id)).into_owned(), id as u32)).collect()
    }

    fn get_vocab_size(&self) -> usize {
        self.scores.len()
    }

    fn save(&self, _folder: &Path, _prefix: Option<&str>) -> tokenizers::Result<Vec<PathBuf>> {
        Err("CompactUnigram is read-only".into())
    }

    fn get_trainer(&self) -> Self::Trainer {
        UnigramTrainer::default()
    }
}

#[derive(Default)]
struct VocabBuilder {
    blob: Vec<u8>,
    offsets: Vec<u32>,
    scores: Vec<f64>,
}

impl VocabBuilder {
    fn push(&mut self, piece: &str, score: f64) {
        if self.offsets.is_empty() {
            self.offsets.push(0);
        }
        self.blob.extend_from_slice(piece.as_bytes());
        self.offsets.push(self.blob.len() as u32);
        self.scores.push(score);
    }

    fn finish(mut self, unk_id: Option<usize>, byte_fallback: bool) -> Result<CompactUnigram, String> {
        let n = self.scores.len();
        if self.offsets.is_empty() {
            self.offsets.push(0);
        }
        if let Some(unk) = unk_id {
            if n == 0 {
                return Err("The vocabulary is empty but at least <unk> is needed".into());
            }
            if unk >= n {
                return Err("The `unk_id` is larger than vocabulary size".into());
            }
        }
        let piece = |i: u32| &self.blob[self.offsets[i as usize] as usize..self.offsets[i as usize + 1] as usize];
        // The transducer wants its keys sorted; ties (a repeated piece) sort by id so the last id wins below.
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_unstable_by(|&a, &b| piece(a).cmp(piece(b)).then(a.cmp(&b)));
        let mut builder = fst::raw::Builder::memory();
        for (k, &id) in order.iter().enumerate() {
            if order.get(k + 1).is_some_and(|&next| piece(next) == piece(id)) {
                continue;
            }
            builder.insert(piece(id), id as u64).map_err(|e| e.to_string())?;
        }
        let bytes = builder.into_inner().map_err(|e| e.to_string())?;
        let pieces = Fst::new(bytes).map_err(|e| e.to_string())?;
        let min_score = self.scores.iter().copied().fold(f64::INFINITY, |m, s| if s < m { s } else { m });
        Ok(CompactUnigram {
            pieces,
            blob: self.blob,
            offsets: self.offsets,
            scores: self.scores,
            min_score,
            unk_id,
            byte_fallback,
        })
    }
}

/// Reads the `vocab` array one `[piece, score]` pair at a time straight into the builder, so no
/// `Vec<(String, f64)>` of 250,000 heap strings ever exists.
struct VocabSeed<'a>(&'a mut VocabBuilder);

impl<'de> DeserializeSeed<'de> for VocabSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        struct V<'a>(&'a mut VocabBuilder);
        impl<'de> Visitor<'de> for V<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "a list of [piece, score] pairs")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while let Some((piece, score)) = seq.next_element::<(std::borrow::Cow<str>, f64)>()? {
                    self.0.push(&piece, score);
                }
                Ok(())
            }
        }
        d.deserialize_seq(V(self.0))
    }
}

impl<'de> Deserialize<'de> for CompactUnigram {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = CompactUnigram;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "struct Unigram")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CompactUnigram, A::Error> {
                let mut vocab: Option<VocabBuilder> = None;
                let mut unk_id: Option<usize> = None;
                let mut byte_fallback = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "unk_id" => unk_id = map.next_value()?,
                        "byte_fallback" => byte_fallback = map.next_value()?,
                        "vocab" => {
                            let mut b = VocabBuilder::default();
                            map.next_value_seed(VocabSeed(&mut b))?;
                            vocab = Some(b);
                        }
                        "type" => {
                            let t: String = map.next_value()?;
                            if t != "Unigram" {
                                return Err(A::Error::custom(format!("expected a Unigram model, found {t}")));
                            }
                        }
                        _ => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                let vocab = vocab.ok_or_else(|| A::Error::custom("Missing vocab"))?;
                vocab.finish(unk_id, byte_fallback).map_err(|e| A::Error::custom(format!("Unable to load vocab {e}")))
            }
        }
        d.deserialize_struct("Unigram", &["type", "vocab", "unk_id", "byte_fallback"], V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenizers::models::unigram::Unigram;

    /// The stock model and the compact one must agree on every token: id, text and offsets.
    fn assert_same(stock: &Unigram, compact: &CompactUnigram, text: &str) {
        let a: Vec<_> = stock.tokenize(text).unwrap().into_iter().map(|t| (t.id, t.value, t.offsets)).collect();
        let b: Vec<_> = compact.tokenize(text).unwrap().into_iter().map(|t| (t.id, t.value, t.offsets)).collect();
        assert_eq!(a, b, "tokens differ for {text:?}");
    }

    fn vocab() -> Vec<(String, f64)> {
        let pieces: &[(&str, f64)] = &[
            ("<unk>", 0.0), ("\u{2581}", -2.0), ("a", -3.1), ("b", -3.3), ("c", -3.2), ("d", -3.5), ("ab", -2.9), ("abc", -4.0),
            ("bc", -2.5), ("cd", -2.9), ("abcd", -7.0), ("\u{2581}a", -2.2), ("\u{2581}ab", -3.0), ("é", -4.5), ("e", -3.0),
            ("\u{4eca}\u{65e5}", -5.0), ("\u{4eca}", -6.0), ("\u{65e5}", -6.1), ("\u{1f600}", -9.0), ("x", -1.0), ("xx", -2.5),
        ];
        pieces.iter().map(|(p, s)| (p.to_string(), *s)).collect()
    }

    #[test]
    fn compact_unigram_tokenizes_like_the_stock_model() {
        let stock = Unigram::from(vocab(), Some(0), false).unwrap();
        let v = vocab();
        let compact = CompactUnigram::from_pieces(v.iter().map(|(p, s)| (p.as_str(), *s)), Some(0), false).unwrap();
        // Fixed cases (unknown characters at the start, middle and end; ties; multi-byte pieces), then a seeded random walk
        // over an alphabet that mixes known pieces and characters in no piece.
        for text in ["", "a", "abcd", "abcdacdxx", "\u{2581}ab", "zzabzz", "z", "zz", "\u{4eca}\u{65e5}\u{4eca}z", "\u{1f600}\u{1f601}\u{1f600}", "\u{2581}\u{e9}e\u{301}", "xxxxx", "q\u{2581}a\u{2581}b"] {
            assert_same(&stock, &compact, text);
        }
        let alphabet: Vec<char> = "abcdexz\u{2581}\u{e9}\u{4eca}\u{65e5}\u{1f600}\u{1f601}q\u{301}".chars().collect();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..3000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let len = (state >> 58) as usize;
            let mut text = String::new();
            for _ in 0..len {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                text.push(alphabet[(state >> 33) as usize % alphabet.len()]);
            }
            assert_same(&stock, &compact, &text);
        }
    }

    #[test]
    fn compact_unigram_keeps_the_last_id_of_a_repeated_piece_and_checks_unk() {
        let v = [("<unk>", 0.0), ("a", -1.0), ("a", -2.0)];
        let stock = Unigram::from(v.iter().map(|(p, s)| (p.to_string(), *s)).collect(), Some(0), false).unwrap();
        let compact = CompactUnigram::from_pieces(v.iter().copied(), Some(0), false).unwrap();
        assert_eq!(compact.token_to_id("a"), Some(2));
        assert_eq!(compact.token_to_id("a"), stock.token_to_id("a"));
        assert_same(&stock, &compact, "aab");
        assert!(CompactUnigram::from_pieces(v.iter().copied(), Some(3), false).is_err());
        assert!(CompactUnigram::from_pieces(std::iter::empty(), Some(0), false).is_err());
    }

    #[test]
    fn compact_unigram_reads_the_tokenizers_json_model_section() {
        let json = r#"{"type":"Unigram","unk_id":0,"byte_fallback":false,"vocab":[["<unk>",0.0],["a",-1.5],["b",-2.0],["ab",-2.5]]}"#;
        let m: CompactUnigram = serde_json::from_str(json).unwrap();
        assert_eq!(m.get_vocab_size(), 4);
        assert_eq!(m.id_to_token(3).as_deref(), Some("ab"));
        let ids: Vec<u32> = m.tokenize("abb").unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![3, 2]);
        assert!(serde_json::from_str::<CompactUnigram>(r#"{"type":"BPE","vocab":[]}"#).is_err());
    }
}
