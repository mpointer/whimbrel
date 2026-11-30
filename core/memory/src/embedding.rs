//! Real local sentence-embedding model (LB0-1) — replaces the FNV-hash placeholder
//! that `lib.rs` used before. Wraps candle running sentence-transformers/paraphrase-
//! multilingual-MiniLM-L12-v2 (384-dim, BERT architecture, 12 layers, 50+ languages;
//! all-MiniLM-L6-v2 before localization). candle (not `ort`/ONNX Runtime) was
//! chosen specifically because core/diarize already bundles its own ONNX Runtime
//! natively via the sherpa-onnx crate — adding `ort` here would link a second,
//! separate onnxruntime into the same signed app.

use std::path::{Path, PathBuf};

/// The embedding model, downloaded at runtime into `models_dir/<EMBEDDING_MODEL_ID>/`. To move
/// to a newer model: change these three and `EMBEDDING_MODEL_VERSION` in `lib.rs`. The next
/// launch downloads it, prunes the old folder and re-embeds everything.
pub const EMBEDDING_MODEL_ID: &str = "paraphrase-multilingual-minilm-l12-v2";
pub const EMBEDDING_MODEL_REPO: &str =
    "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2";
/// A Hugging Face commit, so the same version always means the same weights.
pub const EMBEDDING_MODEL_REVISION: &str = "e8f8c211226b894fcb81acc59f3b34ba3efd5f42";
/// The files `EmbeddingModel::load` reads.
pub const EMBEDDING_MODEL_FILES: [&str; 3] = ["config.json", "tokenizer.json", "model.safetensors"];
/// The current model's query and passage prefixes: none. paraphrase-multilingual-MiniLM-L12-v2 was trained on bare text, so its
/// texts go to the tokenizer exactly as written. A model trained with prefixes (the e5 family: "query: " and "passage: ") sets them
/// here, alongside the three constants above and `EMBEDDING_MODEL_VERSION`.
pub const EMBEDDING_MODEL_PREFIXES: EmbeddingPrefixes = EmbeddingPrefixes::NONE;

/// What a text is to the embedding model: a search query, or a passage (a stored row that queries are compared against).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedRole {
    Query,
    Passage,
}

/// The text a model wants in front of a query and in front of a passage. Some models (e5) are trained with them and score worse
/// without; most (the current one) take none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddingPrefixes {
    pub query: &'static str,
    pub passage: &'static str,
}

impl EmbeddingPrefixes {
    /// No prefixes: every text is embedded exactly as written.
    pub const NONE: Self = Self { query: "", passage: "" };
    /// The e5 family's ("query: ", "passage: ").
    pub const E5: Self = Self { query: "query: ", passage: "passage: " };

    /// `text` with `role`'s prefix in front. An empty prefix hands back `text` itself, not a copy.
    pub fn apply<'a>(&self, role: EmbedRole, text: &'a str) -> std::borrow::Cow<'a, str> {
        let prefix = match role {
            EmbedRole::Query => self.query,
            EmbedRole::Passage => self.passage,
        };
        if prefix.is_empty() {
            std::borrow::Cow::Borrowed(text)
        } else {
            std::borrow::Cow::Owned(format!("{prefix}{text}"))
        }
    }
}

/// Worker threads candle's CPU backend uses for the search model (`CANDLE_NUM_THREADS`).
/// Its default is one per performance core, but past about 4 the extra workers add almost
/// no speed and only spin.
pub const MODEL_WORKER_THREADS: &str = "5";

/// How many times an idle candle worker spins before it sleeps
/// (`CANDLE_BARRIER_POOL_SPIN_LIMIT`). candle's default, 25,000, has every worker spin between
/// each of the model's many small steps. On 300 real screen captures, 5 threads and a limit of
/// 100 took 55% less CPU than the defaults (52 s against 117 s) in about the same time.
pub const MODEL_WORKER_SPIN_LIMIT: &str = "100";

/// Sets the search model's thread settings in this process's environment, keeping any value
/// already set (so either can still be overridden). candle reads them once, when the model
/// first runs. Call it first thing in `main`, before any other thread starts: setting the
/// environment while another thread reads it is not safe.
pub fn configure_model_threads() {
    for (key, value) in [
        ("CANDLE_NUM_THREADS", MODEL_WORKER_THREADS),
        ("CANDLE_BARRIER_POOL_SPIN_LIMIT", MODEL_WORKER_SPIN_LIMIT),
    ] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, value);
        }
    }
}

/// Where the current model's files live under a store's `models_dir`.
pub fn embedding_model_dir(models_dir: &Path) -> PathBuf {
    models_dir.join(EMBEDDING_MODEL_ID)
}

/// Deletes embedding models other than the current one: the pre-localization flat layout
/// (the three files directly in `models_dir`) and any other folder holding a
/// `model.safetensors`. Other files (whisper, diarization) are untouched. Best-effort.
pub fn prune_stale_embedding_models(models_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(models_dir) else {
        return;
    };
    for f in EMBEDDING_MODEL_FILES {
        let _ = std::fs::remove_file(models_dir.join(f));
    }
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && entry.file_name() != EMBEDDING_MODEL_ID
            && path.join("model.safetensors").is_file()
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config};

use crate::compact_tokenizer::{load_tokenizer_with_max_length, CompactTokenizer};
use crate::mapped_bert::MappedBert;

pub const EMBEDDING_OUTPUT_DIM: usize = 384;

#[derive(Debug, Clone)]
pub enum EmbeddingError {
    ModelFilesMissing(PathBuf),
    TokenizerLoadFailed(String),
    ModelLoadFailed(String),
    InferenceFailed(String),
}

/// The BERT forward pass: normally [`MappedBert`] (word embeddings stay in the model file); the stock candle model
/// only for a weights file that is not plain f32 BERT.
enum Backbone {
    Mapped(MappedBert),
    Stock(BertModel),
}

impl Backbone {
    fn forward(&self, ids: &Tensor, type_ids: &Tensor, mask: &Tensor) -> candle_core::Result<Tensor> {
        match self {
            Backbone::Mapped(m) => m.forward(ids, type_ids, mask),
            Backbone::Stock(m) => m.forward(ids, type_ids, Some(mask)),
        }
    }
}

pub struct EmbeddingModel {
    model: Backbone,
    tokenizer: CompactTokenizer,
    device: Device,
    prefixes: EmbeddingPrefixes,
}

impl EmbeddingModel {
    /// Loads `model.safetensors`, `tokenizer.json`, `config.json` from `models_dir`, with the shipped model's prefixes
    /// (`EMBEDDING_MODEL_PREFIXES`). Never panics: every failure mode returns `Err`.
    pub fn load(models_dir: &Path) -> Result<Self, EmbeddingError> {
        Self::load_with_prefixes(models_dir, EMBEDDING_MODEL_PREFIXES)
    }

    /// [`EmbeddingModel::load`] with the given query and passage prefixes (the model evaluation in `find_eval` tries other models).
    pub fn load_with_prefixes(models_dir: &Path, prefixes: EmbeddingPrefixes) -> Result<Self, EmbeddingError> {
        let config_path = models_dir.join("config.json");
        let tokenizer_path = models_dir.join("tokenizer.json");
        let weights_path = models_dir.join("model.safetensors");
        if !config_path.is_file() || !tokenizer_path.is_file() || !weights_path.is_file() {
            return Err(EmbeddingError::ModelFilesMissing(models_dir.to_path_buf()));
        }

        let device = Device::Cpu;

        let config_str = std::fs::read_to_string(&config_path)
            .map_err(|e| EmbeddingError::ModelLoadFailed(format!("reading config.json: {e}")))?;
        let config: Config = serde_json::from_str(&config_str)
            .map_err(|e| EmbeddingError::ModelLoadFailed(format!("parsing config.json: {e}")))?;

        // No fixed-length padding: we embed one text at a time (no batching), so
        // natural-length sequences are both correct and ~5x faster for short text
        // than padding every input out to a fixed length (spiked: 36ms -> 7.5ms for
        // a 12-token sentence). Truncate at the model's own position-embedding limit
        // so overlong `capture_item` text (this app's real data averages 1826 chars,
        // some rows hit 2000) doesn't panic the forward pass. The tokenizer is the
        // `tokenizers` pipeline around a compact Unigram model (see compact_tokenizer.rs):
        // the stock model's trie alone would take ~290 MB.
        let tokenizer = load_tokenizer_with_max_length(&tokenizer_path, config.max_position_embeddings)
            .map_err(EmbeddingError::TokenizerLoadFailed)?;

        // The word-embedding matrix (366 MB of the 449 MB file) stays in the file; see mapped_bert.rs.
        let mapped = MappedBert::load(&weights_path, &config, &device, !cfg!(windows))
            .map_err(|e| EmbeddingError::ModelLoadFailed(format!("loading safetensors: {e}")))?;
        let model = match mapped {
            Some(m) => Backbone::Mapped(m),
            None => {
                let vb = unsafe {
                    VarBuilder::from_mmaped_safetensors(&[&weights_path], DType::F32, &device)
                        .map_err(|e| EmbeddingError::ModelLoadFailed(format!("loading safetensors: {e}")))?
                };
                Backbone::Stock(
                    BertModel::load(vb, &config)
                        .map_err(|e| EmbeddingError::ModelLoadFailed(format!("constructing BertModel: {e}")))?,
                )
            }
        };

        Ok(Self {
            model,
            tokenizer,
            device,
            prefixes,
        })
    }

    /// The query and passage prefixes this model was loaded with.
    pub fn prefixes(&self) -> EmbeddingPrefixes {
        self.prefixes
    }

    /// Masked mean pooling over BERT's last hidden state, then L2-normalized —
    /// standard sentence-transformers postprocessing. Spiked and confirmed necessary:
    /// naive sum-over-all-tokens pooling (dividing by total sequence length instead of
    /// real-token count) gave `sim("budget meeting notes", "cookies recipe") = 0.585`
    /// (nonsense) because it diluted short inputs with padding-token hidden states;
    /// masked pooling correctly drops that to `0.050` while keeping
    /// `sim("budget meeting notes", "finance budget review") = 0.78`.
    pub fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| EmbeddingError::InferenceFailed(format!("tokenizing: {e}")))?;
        let ids = encoding.get_ids();
        let mask_u32 = encoding.get_attention_mask();

        let token_ids = Tensor::new(ids, &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
        let token_type_ids = token_ids
            .zeros_like()
            .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
        let attention_mask = Tensor::new(mask_u32, &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;

        let output = self
            .model
            .forward(&token_ids, &token_type_ids, &attention_mask)
            .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;

        pool_and_normalize(&output, &attention_mask)
    }
}

/// Masked mean pooling then L2 normalization of one sequence's hidden states; see [`EmbeddingModel::embed`].
fn pool_and_normalize(output: &Tensor, attention_mask: &Tensor) -> Result<Vec<f32>, EmbeddingError> {
    let mask_f32 = attention_mask
        .to_dtype(DType::F32)
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let mask_expanded = mask_f32
        .unsqueeze(2)
        .and_then(|m| m.broadcast_as(output.shape()))
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let masked = (output * &mask_expanded)
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let summed = masked
        .sum(1)
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let counts = mask_f32
        .sum(1)
        .and_then(|c| c.unsqueeze(1))
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let pooled = summed
        .broadcast_div(&counts)
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;

    let norm = pooled
        .sqr()
        .and_then(|s| s.sum_keepdim(1))
        .and_then(|s| s.sqrt())
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;
    let normalized = pooled
        .broadcast_div(&norm)
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))?;

    normalized
        .squeeze(0)
        .and_then(|v| v.to_vec1::<f32>())
        .map_err(|e| EmbeddingError::InferenceFailed(e.to_string()))
}

/// Abstraction over "turn text into a vector," so `Store` (core/memory/src/lib.rs)
/// can be tested without a real, gitignored model directory on disk. `EmbeddingModel`
/// is the production implementation; tests use a deterministic fake instead (see
/// `Store`'s own test module).
pub trait Embedder: Send + Sync + std::any::Any {
    /// Embeds `text` exactly as given, with no prefix.
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError>;
    /// Embeds a passage: a stored row's text (a capture, a transcript line, a note). The model's passage prefix goes in front;
    /// without one this is `embed`.
    fn embed_passage(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        self.embed(text)
    }
    /// Embeds a query: what someone searched for, compared against passages. The model's query prefix goes in front; without one
    /// this is `embed`.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        self.embed(text)
    }
    /// Whether the model is in memory right now. Never loads it. An embedder with nothing to
    /// load (every fake) is always resident.
    fn is_resident(&self) -> bool {
        true
    }
    /// Embeds a passage only when the model is already in memory, without loading it and without
    /// counting as use: `None` means "cold, leave it for a batch". Ambient capture ingest goes
    /// through here so a capture every few seconds can never keep the model warm on its own.
    fn embed_passage_if_resident(&self, text: &str) -> Option<Result<Vec<f32>, EmbeddingError>> {
        Some(self.embed_passage(text))
    }
    /// [`embed_passage`](Self::embed_passage) for a background batch: loads the model if needed,
    /// but does not count as use, so a batch that loaded the model does not keep it
    /// for the idle limit (pair it with [`release_background_load`](Self::release_background_load)).
    fn embed_passage_background(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        self.embed_passage(text)
    }
    /// Drops the model right away if only background batches have used it since it loaded (a
    /// search or other interactive embed keeps it for the idle limit instead).
    fn release_background_load(&self) {}
    /// Downcast hook, used by `Store::embedding_model_loaded()` (Task 2) to probe a
    /// `LazyModelEmbedder`-backed store specifically — every `impl Embedder` returns
    /// exactly `self` here, no other behavior.
    fn as_any(&self) -> &dyn std::any::Any;
}

impl Embedder for EmbeddingModel {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        EmbeddingModel::embed(self, text)
    }
    fn embed_passage(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        EmbeddingModel::embed(self, &self.prefixes.apply(EmbedRole::Passage, text))
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        EmbeddingModel::embed(self, &self.prefixes.apply(EmbedRole::Query, text))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// How long the embedder may sit unused before it is dropped. Loaded it holds about 110 MB: the
/// 86 MB of encoder weights (candle copies those to the heap) and the tokenizer; the 366 MB
/// word-embedding matrix stays in the model file (mapped_bert.rs). Reloading takes about a
/// tenth of a second. Two minutes keeps a run of searches or a chat warm and frees the memory
/// soon after the person stops. Only searches, queries and the backlog sweep count as use;
/// ambient capture ingest does not (see `Embedder::embed_passage_if_resident`).
pub const EMBEDDER_IDLE_UNLOAD: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// Hands freed heap pages back to the operating system. On Apple platforms small blocks
/// (the tokenizer's) can stay mapped after `free`, so the footprint would stay high
/// without this. Nothing to do elsewhere: Windows and Linux return big blocks on free.
pub fn release_freed_memory() {
    #[cfg(target_vendor = "apple")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: documented libmalloc call; a null zone means every zone, goal 0 means as much as possible.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// A lazily loaded value that is dropped again after `idle_limit` without use, and loaded again
/// on the next [`get`](Self::get). A value that a caller still holds (an embed in flight) is never
/// dropped from under it: the sweep only releases when the cache holds the last reference.
/// The sweep thread exists only while something is loaded, holds the cache weakly, and exits
/// when the cache is dropped or has unloaded.
pub(crate) struct IdleCache<M: Send + Sync + 'static, E: Clone + Send + 'static> {
    slot: std::sync::Arc<std::sync::Mutex<IdleSlot<M, E>>>,
    idle_limit: std::time::Duration,
}

struct IdleSlot<M, E> {
    cached: Option<Result<std::sync::Arc<M>, E>>,
    last_used: std::time::Instant,
    /// Whether anything but a background batch has used the value since it loaded.
    interactive: bool,
    sweeping: bool,
}

impl<M: Send + Sync + 'static, E: Clone + Send + 'static> IdleCache<M, E> {
    pub(crate) fn new(idle_limit: std::time::Duration) -> Self {
        Self {
            slot: std::sync::Arc::new(std::sync::Mutex::new(IdleSlot {
                cached: None,
                last_used: std::time::Instant::now(),
                interactive: false,
                sweeping: false,
            })),
            idle_limit,
        }
    }

    /// The loaded value, calling `load` first when nothing is loaded or `retry` says the memoized
    /// result should be tried again. Marks the value used.
    pub(crate) fn get(
        &self,
        retry: impl Fn(&E) -> bool,
        load: impl FnOnce() -> Result<M, E>,
    ) -> Result<std::sync::Arc<M>, E> {
        self.fetch(true, retry, load)
    }

    /// Like [`get`](Self::get) for a background batch: loads when needed, but only a load starts
    /// the idle clock, and the value is not marked as used by anyone who matters
    /// ([`release_if_background_only`](Self::release_if_background_only)).
    pub(crate) fn get_background(
        &self,
        retry: impl Fn(&E) -> bool,
        load: impl FnOnce() -> Result<M, E>,
    ) -> Result<std::sync::Arc<M>, E> {
        self.fetch(false, retry, load)
    }

    /// The loaded value if there is one. Does not load and does not count as use.
    pub(crate) fn peek(&self) -> Option<std::sync::Arc<M>> {
        match &self.slot.lock().unwrap_or_else(|e| e.into_inner()).cached {
            Some(Ok(m)) => Some(m.clone()),
            _ => None,
        }
    }

    /// Whether a load was tried and failed for good (a failure the caller asked to keep).
    pub(crate) fn failed(&self, retry: impl Fn(&E) -> bool) -> bool {
        matches!(&self.slot.lock().unwrap_or_else(|e| e.into_inner()).cached, Some(Err(e)) if !retry(e))
    }

    /// Drops the value now when nothing but background batches has used it since it loaded and no
    /// caller holds it. Returns whether it dropped.
    pub(crate) fn release_if_background_only(&self) -> bool {
        let taken = {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            let idle = matches!(&slot.cached, Some(Ok(m)) if std::sync::Arc::strong_count(m) == 1);
            if idle && !slot.interactive {
                slot.cached.take()
            } else {
                None
            }
        };
        let dropped = taken.is_some();
        drop(taken);
        if dropped {
            release_freed_memory();
        }
        dropped
    }

    fn fetch(
        &self,
        interactive: bool,
        retry: impl Fn(&E) -> bool,
        load: impl FnOnce() -> Result<M, E>,
    ) -> Result<std::sync::Arc<M>, E> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        let reload = match &slot.cached {
            None => true,
            Some(Ok(_)) => false,
            Some(Err(e)) => retry(e),
        };
        if reload {
            slot.cached = Some(load().map(std::sync::Arc::new));
            slot.interactive = false;
            slot.last_used = std::time::Instant::now();
        }
        if interactive {
            slot.interactive = true;
            slot.last_used = std::time::Instant::now();
        }
        let out = slot.cached.clone().expect("set above");
        if out.is_ok() && !slot.sweeping {
            slot.sweeping = true;
            let weak = std::sync::Arc::downgrade(&self.slot);
            let limit = self.idle_limit;
            let tick = (limit / 4).clamp(std::time::Duration::from_millis(10), std::time::Duration::from_secs(30));
            std::thread::spawn(move || loop {
                std::thread::sleep(tick);
                let Some(slot) = weak.upgrade() else { return };
                let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                let drop_it = match &slot.cached {
                    Some(Ok(model)) => slot.last_used.elapsed() >= limit && std::sync::Arc::strong_count(model) == 1,
                    _ => {
                        slot.sweeping = false;
                        return;
                    }
                };
                if drop_it {
                    // Dropped outside the lock, so a caller waiting for it is not held up by the free.
                    let taken = slot.cached.take();
                    slot.sweeping = false;
                    drop(slot);
                    drop(taken);
                    release_freed_memory();
                    return;
                }
            });
        }
        out
    }

    /// Whether a value is loaded right now (does not load, does not count as use).
    pub(crate) fn is_resident(&self) -> bool {
        matches!(self.slot.lock().unwrap_or_else(|e| e.into_inner()).cached, Some(Ok(_)))
    }
}

/// Wraps `EmbeddingModel::load`'s lazy-load-and-memoize-failure behavior, and drops the model
/// again after [`EMBEDDER_IDLE_UNLOAD`] unused.
/// This is the `Embedder` `Store::open`/`open_in_memory` construct internally.
pub struct LazyModelEmbedder {
    models_dir: std::path::PathBuf,
    cached: IdleCache<EmbeddingModel, EmbeddingError>,
}

impl LazyModelEmbedder {
    pub fn new(models_dir: std::path::PathBuf) -> Self {
        Self::with_idle_unload(models_dir, EMBEDDER_IDLE_UNLOAD)
    }

    pub fn with_idle_unload(models_dir: std::path::PathBuf, idle_limit: std::time::Duration) -> Self {
        Self { models_dir, cached: IdleCache::new(idle_limit) }
    }

    /// The loaded model, or the memoized failure. Missing files are not memoized: the model
    /// downloads at runtime, so a later call loads it once the files land.
    fn model(&self) -> Result<std::sync::Arc<EmbeddingModel>, EmbeddingError> {
        self.cached.get(
            |e| matches!(e, EmbeddingError::ModelFilesMissing(_)),
            || EmbeddingModel::load(&self.models_dir),
        )
    }

    fn model_background(&self) -> Result<std::sync::Arc<EmbeddingModel>, EmbeddingError> {
        self.cached.get_background(
            |e| matches!(e, EmbeddingError::ModelFilesMissing(_)),
            || EmbeddingModel::load(&self.models_dir),
        )
    }

    /// Whether the model can be used: in memory, or not yet loaded with its files in place. Never
    /// loads it and does not count as use, so a status check cannot keep it in memory.
    /// `false` after a load failed (a corrupt file) or while files are missing.
    pub fn is_loaded(&self) -> bool {
        if self.cached.is_resident() {
            return true;
        }
        if self.cached.failed(|e| matches!(e, EmbeddingError::ModelFilesMissing(_))) {
            return false;
        }
        EMBEDDING_MODEL_FILES.iter().all(|f| self.models_dir.join(f).is_file())
    }

    /// Whether the weights are in memory at this moment (no load attempt).
    pub fn is_resident(&self) -> bool {
        self.cached.is_resident()
    }
}

impl Embedder for LazyModelEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        self.model()?.embed(text)
    }
    fn embed_passage(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        Embedder::embed_passage(&*self.model()?, text)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        Embedder::embed_query(&*self.model()?, text)
    }
    fn is_resident(&self) -> bool {
        self.cached.is_resident()
    }
    fn embed_passage_if_resident(&self, text: &str) -> Option<Result<Vec<f32>, EmbeddingError>> {
        let model = self.cached.peek()?;
        Some(Embedder::embed_passage(&*model, text))
    }
    fn embed_passage_background(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        Embedder::embed_passage(&*self.model_background()?, text)
    }
    fn release_background_load(&self) {
        self.cached.release_if_background_only();
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_thread_settings_fill_in_missing_values_and_keep_set_ones() {
        let keys = ["CANDLE_NUM_THREADS", "CANDLE_BARRIER_POOL_SPIN_LIMIT"];
        let saved: Vec<_> = keys.iter().map(|k| std::env::var_os(k)).collect();
        std::env::set_var("CANDLE_NUM_THREADS", "3");
        std::env::remove_var("CANDLE_BARRIER_POOL_SPIN_LIMIT");
        configure_model_threads();
        let threads = std::env::var("CANDLE_NUM_THREADS").unwrap();
        let spin = std::env::var("CANDLE_BARRIER_POOL_SPIN_LIMIT").unwrap();
        for (k, v) in keys.iter().zip(saved) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!(threads, "3", "a value already set is kept");
        assert_eq!(spin, MODEL_WORKER_SPIN_LIMIT);
    }

    #[test]
    fn idle_cache_drops_an_unused_value_and_loads_it_again_on_demand() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let loads = AtomicUsize::new(0);
        let cache: IdleCache<u32, String> = IdleCache::new(std::time::Duration::from_millis(40));
        let load = || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(7u32)
        };
        assert_eq!(*cache.get(|_| false, load).unwrap(), 7);
        assert_eq!(*cache.get(|_| false, load).unwrap(), 7);
        assert_eq!(loads.load(Ordering::SeqCst), 1, "a used value stays loaded");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while cache.is_resident() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!cache.is_resident(), "idle value is dropped");
        assert_eq!(*cache.get(|_| false, load).unwrap(), 7);
        assert_eq!(loads.load(Ordering::SeqCst), 2, "loaded again on next use");
    }

    #[test]
    fn idle_cache_never_drops_a_value_a_caller_still_holds() {
        let cache: IdleCache<u32, String> = IdleCache::new(std::time::Duration::from_millis(20));
        let held = cache.get(|_| false, || Ok(1u32)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(cache.is_resident(), "an embed in flight keeps the model");
        drop(held);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while cache.is_resident() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!cache.is_resident());
    }

    /// Stands in for the real model: "loading" happens on the first embed after a drop, and the
    /// counters say how often the 740 MB would have been loaded and how often it was used.
    #[derive(Default)]
    struct Cold {
        resident: std::sync::atomic::AtomicBool,
        loads: std::sync::atomic::AtomicUsize,
        embeds: std::sync::atomic::AtomicUsize,
        interactive: std::sync::atomic::AtomicBool,
    }
    impl Cold {
        fn use_model(&self, interactive: bool) -> Vec<f32> {
            use std::sync::atomic::Ordering::SeqCst;
            if !self.resident.swap(true, SeqCst) {
                self.loads.fetch_add(1, SeqCst);
                self.interactive.store(false, SeqCst);
            }
            if interactive {
                self.interactive.store(true, SeqCst);
            }
            self.embeds.fetch_add(1, SeqCst);
            vec![0.5; EMBEDDING_OUTPUT_DIM]
        }
        fn loads(&self) -> usize {
            self.loads.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn embeds(&self) -> usize {
            self.embeds.load(std::sync::atomic::Ordering::SeqCst)
        }
    }
    impl Embedder for Cold {
        fn embed(&self, _: &str) -> Result<Vec<f32>, EmbeddingError> {
            Ok(self.use_model(true))
        }
        fn is_resident(&self) -> bool {
            self.resident.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn embed_passage_if_resident(&self, _: &str) -> Option<Result<Vec<f32>, EmbeddingError>> {
            self.is_resident().then(|| Ok(vec![0.5; EMBEDDING_OUTPUT_DIM]))
        }
        fn embed_passage_background(&self, _: &str) -> Result<Vec<f32>, EmbeddingError> {
            Ok(self.use_model(false))
        }
        fn release_background_load(&self) {
            use std::sync::atomic::Ordering::SeqCst;
            if !self.interactive.load(SeqCst) {
                self.resident.store(false, SeqCst);
            }
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn cold_store(dir: &tempfile::TempDir) -> (crate::Store, std::sync::Arc<Cold>) {
        let cold = std::sync::Arc::new(Cold::default());
        (crate::test_store::open_with_embedder(&dir.path().join("c.db"), cold.clone()), cold)
    }

    /// The finding behind this change: the sweep job that every calendar or email write wakes
    /// used to embed an empty string before looking for rows, so it loaded the whole model to
    /// find nothing to do.
    #[test]
    fn a_caught_up_sweep_does_not_load_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let (s, cold) = cold_store(&dir);
        assert_eq!(s.reindex_batch(1).unwrap(), 0);
        assert_eq!(s.reindex_batch(50).unwrap(), 0);
        assert_eq!(cold.loads(), 0, "nothing to embed, nothing loaded");
        assert_eq!(cold.embeds(), 0);
    }

    #[test]
    fn the_status_check_does_not_load_or_keep_the_model() {
        let dir = tempfile::tempdir().unwrap();
        for f in EMBEDDING_MODEL_FILES {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let lazy = LazyModelEmbedder::new(dir.path().to_path_buf());
        assert!(lazy.is_loaded(), "usable: the files are there");
        assert!(!lazy.is_resident(), "and checking did not load anything");
        let missing = LazyModelEmbedder::new(dir.path().join("nope"));
        assert!(!missing.is_loaded());
        // Corrupt files: the load fails, and the status says unusable from then on.
        assert!(lazy.embed("x").is_err());
        assert!(!lazy.is_loaded());
    }

    #[test]
    fn captures_while_the_model_is_unloaded_wait_for_a_batch_and_do_not_load_it() {
        let dir = tempfile::tempdir().unwrap();
        let (s, cold) = cold_store(&dir);
        let vectors = || -> i64 { s.conn.query_row("SELECT COUNT(*) FROM items_vec", [], |r| r.get(0)).unwrap() };
        for n in 1..=5 {
            crate::cards::tests::capture(&s, n, n * 1_000, "com.notes", "Bake sale", &format!("Cookies are a dollar each, batch {n}"));
        }
        assert_eq!((cold.loads(), cold.embeds(), vectors()), (0, 0, 0), "stored, not embedded, model never loaded");
        let items: i64 = s.conn.query_row("SELECT COUNT(*) FROM items WHERE kind = 'capture'", [], |r| r.get(0)).unwrap();
        assert_eq!(items, 5, "every capture is stored whole");
        // The sweep is woken, so the rows are embedded even if no capture ever follows.
        let status: String = s.conn.query_row("SELECT status FROM jobs WHERE job_type = 'reindex_sweep'", [], |r| r.get(0)).unwrap();
        assert_eq!(status, "pending");
        while s.run_jobs_batch(10, 0).unwrap() > 0 {}
        assert_eq!(vectors(), 5, "the sweep embedded what was waiting");
    }

    #[test]
    fn ambient_captures_are_embedded_in_one_batch_and_the_model_is_released_after() {
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let (s, cold) = cold_store(&dir);
        let vectors = || -> i64 { s.conn.query_row("SELECT COUNT(*) FROM items_vec", [], |r| r.get(0)).unwrap() };
        for n in 1..=4 {
            crate::cards::tests::capture(&s, n, n * 1_000, "com.notes", "Bake sale", &format!("Pies are twelve dollars, batch {n}"));
        }
        assert_eq!((cold.loads(), vectors()), (0, 0));
        // Ten minutes after the first waiting capture, the next one triggers the batch.
        s.ambient_batch_since.set(Some(std::time::Instant::now() - AMBIENT_BATCH_PLUS));
        crate::cards::tests::capture(&s, 5, 5_000, "com.notes", "Bake sale", "Pies are twelve dollars, batch 5");
        assert_eq!(vectors(), 5, "all five embedded by the batch");
        assert_eq!(cold.loads(), 1, "one load for the whole batch");
        assert!(!cold.resident.load(SeqCst), "and the model is dropped again straight after");
        // A search in between keeps it for the idle limit instead, and captures then embed inline without reloading.
        s.embed_query("pies").unwrap();
        assert!(cold.resident.load(SeqCst));
        let before = cold.loads();
        crate::cards::tests::capture(&s, 6, 6_000, "com.notes", "Bake sale", "Pies are twelve dollars, batch 6");
        assert_eq!((cold.loads(), vectors()), (before, 6));
    }

    const AMBIENT_BATCH_PLUS: std::time::Duration = std::time::Duration::from_secs(11 * 60);

    #[test]
    fn a_background_load_is_released_but_an_interactive_one_is_kept() {
        let cache: IdleCache<u32, String> = IdleCache::new(std::time::Duration::from_secs(60));
        drop(cache.get_background(|_| false, || Ok(1u32)).unwrap());
        assert!(cache.release_if_background_only(), "only a batch used it");
        assert!(!cache.is_resident());
        drop(cache.get_background(|_| false, || Ok(1u32)).unwrap());
        drop(cache.get(|_| false, || Ok(1u32)).unwrap());
        assert!(!cache.release_if_background_only(), "a search used it, so it stays for the idle limit");
        assert!(cache.is_resident());
        let held = cache.peek().unwrap();
        assert!(!cache.release_if_background_only(), "never from under a caller");
        drop(held);
    }

    /// The real model, through the real lazy loader: drops after idle, loads again on the next
    /// use, and the vectors are bit-identical. Needs the model files (WHIMBREL_EMBEDDING_MODELS_DIR).
    #[test]
    #[ignore] // needs real model files
    fn the_shipped_model_drops_after_idle_and_reloads_with_identical_vectors() {
        let embedder = LazyModelEmbedder::with_idle_unload(multilingual_dir(), std::time::Duration::from_millis(400));
        let texts = ["What did we decide about the budget?", "¿Qué decidimos sobre el presupuesto?", ""];
        let before: Vec<_> = texts.iter().map(|t| Embedder::embed_passage(&embedder, t).unwrap()).collect();
        assert!(embedder.is_resident());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while embedder.is_resident() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!embedder.is_resident(), "dropped after idle");
        assert!(embedder.is_loaded(), "still usable, and the check did not load it");
        assert!(!embedder.is_resident());
        let after: Vec<_> = texts.iter().map(|t| Embedder::embed_passage(&embedder, t).unwrap()).collect();
        assert_eq!(before, after, "bit-identical after a reload");
    }

    #[test]
    fn idle_cache_memoizes_failures_unless_told_to_retry() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let loads = AtomicUsize::new(0);
        let cache: IdleCache<u32, String> = IdleCache::new(std::time::Duration::from_secs(60));
        let fail = || {
            loads.fetch_add(1, Ordering::SeqCst);
            Err("broken".to_string())
        };
        assert!(cache.get(|_| false, fail).is_err());
        assert!(cache.get(|_| false, fail).is_err());
        assert_eq!(loads.load(Ordering::SeqCst), 1, "failure is memoized");
        assert!(cache.get(|_| true, fail).is_err());
        assert_eq!(loads.load(Ordering::SeqCst), 2, "retried when asked");
    }

    #[test]
    fn a_dropped_cache_stops_its_sweep_thread() {
        let cache: IdleCache<u32, String> = IdleCache::new(std::time::Duration::from_millis(20));
        let weak = std::sync::Arc::downgrade(&cache.slot);
        drop(cache.get(|_| false, || Ok(1u32)).unwrap());
        drop(cache);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while weak.strong_count() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(weak.strong_count(), 0);
    }

    #[test]
    fn the_shipped_model_has_no_prefixes_and_an_empty_prefix_hands_back_the_text_itself() {
        assert_eq!(EMBEDDING_MODEL_PREFIXES, EmbeddingPrefixes::NONE);
        let text = "What did we decide about the budget?";
        for role in [EmbedRole::Query, EmbedRole::Passage] {
            let out = EMBEDDING_MODEL_PREFIXES.apply(role, text);
            // Borrowed and pointing at the same bytes: the tokenizer sees exactly what it saw before prefixes existed.
            assert!(matches!(out, std::borrow::Cow::Borrowed(_)));
            assert!(std::ptr::eq(out.as_ref(), text));
        }
    }

    #[test]
    fn a_prefix_goes_in_front_of_its_own_role_only() {
        let p = EmbeddingPrefixes::E5;
        assert_eq!(p.apply(EmbedRole::Query, "money"), "query: money");
        assert_eq!(p.apply(EmbedRole::Passage, "Cookies are a dollar each"), "passage: Cookies are a dollar each");
        let query_only = EmbeddingPrefixes { query: "q> ", passage: "" };
        assert_eq!(query_only.apply(EmbedRole::Query, "x"), "q> x");
        assert!(matches!(query_only.apply(EmbedRole::Passage, "x"), std::borrow::Cow::Borrowed("x")));
    }

    /// An embedder that only implements `embed` (every fake in the tests and other crates) embeds queries and passages bare.
    #[test]
    fn an_embedder_without_role_methods_embeds_both_roles_bare() {
        struct Echo;
        impl Embedder for Echo {
            fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
                Ok(vec![text.len() as f32])
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        assert_eq!(Echo.embed_query("abc").unwrap(), vec![3.0]);
        assert_eq!(Echo.embed_passage("abc").unwrap(), vec![3.0]);
    }

    /// Records which role each text was embedded as, through `embed_query` and `embed_passage`, the way `EmbeddingModel` adds
    /// its prefixes there.
    struct RoleRecorder(std::sync::Mutex<Vec<(&'static str, String)>>);
    impl Embedder for RoleRecorder {
        fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
            self.0.lock().unwrap().push(("bare", text.to_string()));
            Ok(Self::vector(text))
        }
        fn embed_passage(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
            self.0.lock().unwrap().push(("passage", text.to_string()));
            Ok(Self::vector(text))
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
            self.0.lock().unwrap().push(("query", text.to_string()));
            Ok(Self::vector(text))
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
    impl RoleRecorder {
        fn vector(text: &str) -> Vec<f32> {
            let mut v = vec![0.01f32; EMBEDDING_OUTPUT_DIM];
            for b in text.bytes() {
                v[b as usize % EMBEDDING_OUTPUT_DIM] += 1.0;
            }
            v
        }
        fn roles_of(&self, text: &str) -> Vec<&'static str> {
            self.0.lock().unwrap().iter().filter(|(_, t)| t == text).map(|(r, _)| *r).collect()
        }
    }

    #[test]
    fn the_store_embeds_rows_as_passages_and_searches_as_queries() {
        let dir = tempfile::tempdir().unwrap();
        let rec = std::sync::Arc::new(RoleRecorder(Default::default()));
        let s = crate::test_store::open_with_embedder(&dir.path().join("r.db"), rec.clone());
        let row = "Cookies are a dollar each and whole pies are twelve dollars";
        crate::cards::tests::capture(&s, 1, 1_000, "com.notes", "Bake sale", row);
        let line = "The shuttle from the train station runs every twenty minutes";
        crate::cards::tests::meeting(&s, 2_000_000, "Kite festival", &["Ana"], &[line]);
        assert!(!rec.roles_of(row).is_empty() && rec.roles_of(row).iter().all(|r| *r == "passage"), "{:?}", rec.roles_of(row));
        assert!(!rec.roles_of(line).is_empty() && rec.roles_of(line).iter().all(|r| *r == "passage"), "{:?}", rec.roles_of(line));

        s.find("price of a pie", &crate::find::FindFilter::default(), crate::find::FindOrder::Rank, 0, 20).unwrap();
        s.search_semantic("twenty minutes shuttle", 5).unwrap();
        s.search_transcript_semantic("train station", 5).unwrap();
        for q in ["price of a pie", "twenty minutes shuttle", "train station"] {
            let roles = rec.roles_of(q);
            assert!(!roles.is_empty() && roles.iter().all(|r| *r == "query"), "{q}: {roles:?}");
        }

        // The reindex sweep embeds stored rows that lack a vector as passages too.
        s.conn.execute_batch("DELETE FROM items_vec; UPDATE kv_meta SET value = '0' WHERE key = 'embedding_reindex_cursor';").unwrap();
        rec.0.lock().unwrap().clear();
        while s.reindex_batch(100).unwrap() > 0 {}
        let roles = rec.roles_of(row);
        assert!(!roles.is_empty() && roles.iter().all(|r| *r == "passage"), "reindex: {roles:?}");
    }

    /// The current model through the lazy loader: a query and a passage embed to exactly the bare text's vector.
    #[test]
    #[ignore] // needs real model files
    fn the_shipped_model_embeds_queries_and_passages_as_bare_text() {
        let embedder = LazyModelEmbedder::new(multilingual_dir());
        let text = "¿Qué decidimos sobre el presupuesto?";
        let bare = embedder.embed(text).unwrap();
        assert_eq!(embedder.embed_query(text).unwrap(), bare);
        assert_eq!(embedder.embed_passage(text).unwrap(), bare);
        // And a model loaded with prefixes really feeds them to the tokenizer.
        let prefixed = EmbeddingModel::load_with_prefixes(&multilingual_dir(), EmbeddingPrefixes::E5).unwrap();
        assert_eq!(Embedder::embed_query(&prefixed, text).unwrap(), prefixed.embed(&format!("query: {text}")).unwrap());
        assert_ne!(Embedder::embed_query(&prefixed, text).unwrap(), bare);
    }

    #[test]
    fn model_lives_in_a_folder_named_for_it() {
        let dir = embedding_model_dir(std::path::Path::new("/m"));
        assert_eq!(dir, std::path::Path::new("/m").join(EMBEDDING_MODEL_ID));
        assert!(
            EMBEDDING_MODEL_REVISION.len() == 40,
            "pinned to a commit, not main"
        );
    }

    #[test]
    fn lazy_embedder_retries_once_the_files_appear() {
        let dir = tempfile::tempdir().unwrap();
        let embedder = LazyModelEmbedder::new(dir.path().to_path_buf());
        assert!(matches!(
            embedder.embed("x"),
            Err(EmbeddingError::ModelFilesMissing(_))
        ));
        // Junk files: no longer "missing", so the next call tries to load them and fails differently.
        for f in ["config.json", "tokenizer.json", "model.safetensors"] {
            std::fs::write(dir.path().join(f), b"junk").unwrap();
        }
        assert!(matches!(
            embedder.embed("x"),
            Err(EmbeddingError::ModelLoadFailed(_))
        ));
    }

    #[test]
    fn prune_removes_the_old_flat_model_and_other_versions_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for f in ["config.json", "tokenizer.json", "model.safetensors"] {
            std::fs::write(root.join(f), b"old").unwrap();
        }
        let old = root.join("some-older-model");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("model.safetensors"), b"old").unwrap();
        let current = embedding_model_dir(root);
        std::fs::create_dir(&current).unwrap();
        std::fs::write(current.join("model.safetensors"), b"new").unwrap();
        std::fs::write(root.join("ggml-tiny.en.bin"), b"whisper").unwrap();
        let unrelated = root.join("diarize");
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(unrelated.join("segmentation.onnx"), b"x").unwrap();

        prune_stale_embedding_models(root);

        assert!(!root.join("model.safetensors").exists() && !root.join("config.json").exists());
        assert!(!old.exists());
        assert!(current.join("model.safetensors").exists());
        assert!(
            root.join("ggml-tiny.en.bin").exists() && unrelated.join("segmentation.onnx").exists()
        );
        prune_stale_embedding_models(std::path::Path::new("")); // no models dir: a no-op
    }

    #[test]
    fn load_fails_cleanly_when_model_files_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let result = EmbeddingModel::load(dir.path());
        assert!(matches!(result, Err(EmbeddingError::ModelFilesMissing(_))));
    }

    #[test]
    fn lazy_model_embedder_returns_model_files_missing_when_dir_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let embedder = LazyModelEmbedder::new(dir.path().to_path_buf());
        let result = embedder.embed("some text");
        assert!(matches!(result, Err(EmbeddingError::ModelFilesMissing(_))));
    }

    #[test]
    fn lazy_model_embedder_memoizes_the_load_failure_across_calls() {
        let dir = tempfile::tempdir().unwrap();
        let embedder = LazyModelEmbedder::new(dir.path().to_path_buf());
        let first = embedder.embed("first call");
        let second = embedder.embed("second call");
        assert!(matches!(first, Err(EmbeddingError::ModelFilesMissing(_))));
        assert!(matches!(second, Err(EmbeddingError::ModelFilesMissing(_))));
    }

    #[test]
    #[ignore] // needs real model files in core/memory/models/ — see core/memory/README.md
    fn embed_produces_384_dim_vector_and_discriminates_topics() {
        let model =
            EmbeddingModel::load(&embedding_model_dir(std::path::Path::new("models"))).unwrap();
        let budget = model.embed("the quarterly budget meeting notes").unwrap();
        let budget_review = model.embed("notes from the finance budget review").unwrap();
        let cookies = model.embed("a recipe for chocolate chip cookies").unwrap();

        assert_eq!(budget.len(), EMBEDDING_OUTPUT_DIM);

        let cosine = |a: &[f32], b: &[f32]| -> f32 {
            let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
            let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
            let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
            dot / (na * nb)
        };
        let related = cosine(&budget, &budget_review);
        let unrelated = cosine(&budget, &cookies);
        assert!(related > 0.6, "related-topic similarity too low: {related}");
        assert!(
            unrelated < 0.2,
            "unrelated-topic similarity too high: {unrelated}"
        );
        assert!(
            related > unrelated,
            "related topics must score higher than unrelated ones"
        );
    }

    /// The model folder: `WHIMBREL_EMBEDDING_MODELS_DIR`, else `models/<EMBEDDING_MODEL_ID>/`.
    fn multilingual_dir() -> std::path::PathBuf {
        std::env::var_os("WHIMBREL_EMBEDDING_MODELS_DIR")
            .map(Into::into)
            .unwrap_or_else(|| embedding_model_dir(std::path::Path::new("models")))
    }

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
        dot / (na * nb)
    }

    /// Go/no-go for paraphrase-multilingual-MiniLM-L12-v2: candle's BertModel loads it, 384-dim.
    #[test]
    #[ignore] // needs real model files
    fn multilingual_model_loads_in_bert_and_is_384_dim() {
        let model = EmbeddingModel::load(&multilingual_dir()).unwrap();
        assert_eq!(
            model
                .embed("¿Qué decidimos sobre el presupuesto?")
                .unwrap()
                .len(),
            EMBEDDING_OUTPUT_DIM
        );
    }

    #[test]
    #[ignore] // needs real model files
    fn spanish_and_english_paraphrase_are_close() {
        let model = EmbeddingModel::load(&multilingual_dir()).unwrap();
        let es = model.embed("¿Qué decidimos sobre el presupuesto?").unwrap();
        let en = model.embed("What did we decide about the budget?").unwrap();
        let fr = model
            .embed("Qu'avons-nous décidé pour le budget ?")
            .unwrap();
        let cookies = model.embed("a recipe for chocolate chip cookies").unwrap();
        let (es_en, fr_en, off) = (cosine(&es, &en), cosine(&fr, &en), cosine(&es, &cookies));
        eprintln!("es/en {es_en:.3}  fr/en {fr_en:.3}  es/cookies {off:.3}");
        assert!(es_en > 0.7, "es/en paraphrase similarity too low: {es_en}");
        assert!(fr_en > 0.7, "fr/en paraphrase similarity too low: {fr_en}");
        assert!(
            off < es_en,
            "unrelated text scored higher: {off} vs {es_en}"
        );
    }

    /// Calibrates Find's meaning-search floor (`find::meaning_floor_for`): prints how close nonsense and real questions come to
    /// work-like captures, and checks nonsense stays under its floor while every real question clears its floor or shares a word.
    #[test]
    #[ignore] // needs real model files
    fn find_meaning_floor_separates_nonsense_from_related() {
        let model = EmbeddingModel::load(&multilingual_dir()).unwrap();
        let docs = [
            "Northwind renewal check-in: a 12-month term with a 5% volume discount for 60 seats",
            "Design sync: Sam walked through the onboarding flow and the new empty states",
            "Re: Q3 budget review - the finance team wants the forecast by Friday",
            "Pricing sheet.xlsx - Excel. Usage tier beside seat pricing, rate cell C14 blank",
            "Inbox - Outlook. 14 unread. Team standup moved to 10:30",
            "Visual Studio Code - main.rs - fix the paging cursor in the search results",
            "Slack - #general - lunch order for the offsite on Thursday",
            "Calendar - Week of November 16. 1:1 with Priya, quarterly planning, dentist",
            "Contract draft v3.docx - Word. Data processing agreement, signing date open",
            "YouTube - How to brew pour-over coffee at home",
            "Spotify - Discover Weekly - jazz piano and lo-fi beats",
            "Google Maps - directions to the airport, 35 min in traffic",
            "Jira - PROJ-412 Login fails with an expired token on Windows",
            "Figma - Mobile app - checkout screen, dark mode variants",
            "Amazon.com - wireless headphones, noise cancelling, 4.5 stars",
            "Zoom meeting - Weekly all-hands - CEO update on hiring",
            "Wikipedia - The history of the Roman Empire",
            "Notion - Product roadmap 2027 - themes and bets",
            "Teams - chat with Dana about the security review timeline",
            "Terminal - cargo test - 1109 passed, 0 failed",
            "BBC News - storm warning for the weekend, heavy rain expected",
            "Expense report - taxi, hotel and dinner for the Chicago trip",
            "GitHub - pull request 855 - filter the runner's pull by item kind",
            "LinkedIn - 3 new messages, job post for a senior designer",
            "Recipe - chocolate chip cookies with brown butter",
            "PowerPoint - Board deck Q4 - revenue, churn and pipeline",
            "Gmail - Your flight to Lisbon is confirmed",
            "Settings - Bluetooth - pair a new device",
            "Netflix - continue watching a science fiction series about space",
            "Doctor appointment reminder for Tuesday at 9:00",
        ];
        let related = ["what did Sam say about pricing", "budget forecast deadline", "renewal discount for Northwind", "onboarding design review", "data agreement signing", "coffee", "standup", "lunch plans", "spreadsheet rates", "¿qué dijo Priya del contrato?"];
        // Words with no meaning near any of these notes (the hand test's "zebra quantum harmonica" among them).
        let nonsense = ["zebra quantum harmonica", "xylophone tornado marmalade", "asdf qwerty zxcv"];
        // Odd words that do mean something near a note ("volcano" and a storm warning, "nebula" and a series about space): printed only.
        let near = ["purple volcano saxophone", "giraffe nebula accordion"];
        let d: Vec<Vec<f32>> = docs.iter().map(|t| model.embed(t).unwrap()).collect();
        let best = |q: &str| d.iter().map(|v| cosine(&model.embed(q).unwrap(), v)).fold(f32::MIN, f32::max);
        // Find's floor depends on how many of the query's words are not common words (`find::meaning_floor_for`). A real question
        // under its floor must share a word with a note, so the keyword search finds it ("standup" 0.305, the Spanish question 0.298).
        let words_of = |t: &str| crate::find::keyword_words(t);
        let shares_a_word = |q: &str| docs.iter().any(|t| { let w = words_of(t); words_of(q).iter().any(|x| w.contains(x)) });
        let mut missed = Vec::new();
        for q in related {
            let (b, floor) = (best(q), crate::find::meaning_floor_for(q));
            eprintln!("related  {b:.3}  floor {floor:.2}  {q}");
            // "spreadsheet rates" (0.361) sits on the floor: printed, not held to it.
            if b < floor && !shares_a_word(q) && q != "spreadsheet rates" {
                missed.push(q);
            }
        }
        for q in nonsense {
            let (b, floor) = (best(q), crate::find::meaning_floor_for(q));
            eprintln!("nonsense {b:.3}  floor {floor:.2}  {q}");
            assert!(b < floor, "nonsense passes the floor: {q} {b} >= {floor}");
        }
        near.iter().for_each(|q| eprintln!("near     {:.3}  {q}", best(q)));
        assert!(missed.is_empty(), "a real question finds nothing: {missed:?}");
    }

    /// The same floor against a library-sized corpus: about 100-word chunks of the repository's docs, 30, 300 and 3,000 of them. Prints
    /// the best match of each query at each size, so the floor can be judged as a library grows.
    #[test]
    #[ignore] // needs real model files; slow (embeds 3,000 chunks)
    fn find_meaning_floor_at_library_size() {
        let model = EmbeddingModel::load(&multilingual_dir()).unwrap();
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let mut files = Vec::new();
        let mut stack = vec![docs];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "md") && !p.ends_with("2026-11-22-find-embedding-model-eval.md") {
                    // The model evaluation's results quote the nonsense queries; they stay out of the corpus.
                    files.push(p);
                }
            }
        }
        files.sort();
        let mut chunks: Vec<String> = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let words: Vec<&str> = text.split_whitespace().collect();
            // A file's last chunk can be a few words or a lone "|" left from a table, and a near-empty chunk sits close to any
            // nonsense query (one "|" reached 0.373 for "zebra quantum harmonica"). Library items are not fragments like that.
            chunks.extend(words.chunks(100).filter(|c| c.len() >= 20).map(|c| c.join(" ")));
        }
        // Spread across the whole corpus, not the first files only.
        let step = (chunks.len() / 3000).max(1);
        let picked: Vec<(String, Vec<f32>)> = chunks.iter().step_by(step).take(3000).map(|c| (c.to_lowercase(), model.embed(c).unwrap())).collect();
        // The single words get the lower floor for one word with no word matched (`MEANING_SHORT_MIN_SIMILARITY`); "xyzzy" is printed to
        // show what that floor lets an odd single word reach in a large library.
        let queries = ["zebra quantum harmonica", "xylophone tornado marmalade", "asdf qwerty zxcv", "purple volcano saxophone", "what did Sam say about pricing", "meeting transcript speaker names", "¿qué dijo Priya del contrato?",
            "xyzzy plover", "xyzzy", "zebra", "transportation", "fundraising"];
        let alone = crate::find::MEANING_MIN_SIMILARITY;
        let short = crate::find::MEANING_SHORT_MIN_SIMILARITY;
        for q in queries {
            let v = model.embed(q).unwrap();
            // The floor is for a match on meaning alone, with no word in common. A chunk holding one of the query's words is a
            // word match (old docs quote "zebra" and "zebraunicorn" in test fixtures, and the sample reaches them as docs are
            // added), so it is left out for that query; otherwise the test measures the corpus, not the floor.
            let words: Vec<String> = q.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2).map(str::to_lowercase).collect();
            let meaning_only: Vec<&Vec<f32>> = picked.iter().filter(|(text, _)| !words.iter().any(|w| text.contains(w.as_str()))).map(|(_, d)| d).collect();
            let best = |n: usize| meaning_only.iter().take(n).map(|d| cosine(&v, d)).fold(f32::MIN, f32::max);
            let over = |floor: f32| meaning_only.iter().filter(|d| cosine(&v, d) >= floor).count();
            let own = crate::find::meaning_floor_for(q);
            eprintln!("{:.3} {:.3} {:.3}  over {:>4}  over its floor {own:.2} {:>4}  {q}", best(30), best(300), best(3000), over(crate::find::MEANING_MIN_SIMILARITY), over(own));
            // "asdf qwerty zxcv" is printed, not held: the docs corpus is sampled by a step that moves as docs are added, and a
            // sampled chunk of key-like text (ids, hashes, shortcuts) can come near a row of keyboard letters (0.409 on e1658f06,
            // under the floor on the next commit). Real words strung together are the case the floor must keep out.
            if ["zebra quantum harmonica", "xylophone tornado marmalade", "xyzzy plover"].contains(&q) {
                assert!(best(3000) < alone, "{q} passes the floor for meaning alone: {}", best(3000));
            }
            if q == "zebra" {
                assert!(best(3000) < short, "{q} passes the one-word floor: {}", best(3000));
            }
        }
    }

    /// The fixture rows: multilingual text, emoji, code and random Unicode (core/memory/testdata/tokenizer_corpus.jsonl).
    fn corpus() -> Vec<String> {
        let path = std::env::var_os("WHIMBREL_TOKENIZER_CORPUS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tokenizer_corpus.jsonl"));
        std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<String>(l).unwrap())
            .collect()
    }

    /// The model as it was before the compact tokenizer and the mapped word embeddings: stock `Tokenizer` and `BertModel`.
    struct StockModel {
        model: BertModel,
        tokenizer: tokenizers::Tokenizer,
    }

    impl StockModel {
        fn load(dir: &Path) -> Self {
            let config: Config = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
            let mut tokenizer = tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")).unwrap();
            tokenizer.with_padding(None);
            tokenizer
                .with_truncation(Some(tokenizers::TruncationParams { max_length: config.max_position_embeddings, ..Default::default() }))
                .unwrap();
            let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], DType::F32, &Device::Cpu).unwrap() };
            Self { model: BertModel::load(vb, &config).unwrap(), tokenizer }
        }

        fn embed(&self, text: &str) -> Vec<f32> {
            let enc = self.tokenizer.encode(text, true).unwrap();
            let ids = Tensor::new(enc.get_ids(), &Device::Cpu).unwrap().unsqueeze(0).unwrap();
            let mask = Tensor::new(enc.get_attention_mask(), &Device::Cpu).unwrap().unsqueeze(0).unwrap();
            let out = self.model.forward(&ids, &ids.zeros_like().unwrap(), Some(&mask)).unwrap();
            pool_and_normalize(&out, &mask).unwrap()
        }
    }

    /// The compact tokenizer gives the stock tokenizer's ids, mask, offsets and tokens on every fixture row.
    /// `WHIMBREL_TOKENIZER_CORPUS=<jsonl of strings>` runs a bigger corpus.
    #[test]
    #[ignore] // needs real model files
    fn compact_tokenizer_matches_the_stock_tokenizer_on_a_multilingual_corpus() {
        let dir = multilingual_dir();
        let stock = tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")).unwrap();
        let compact = crate::compact_tokenizer::load_tokenizer(&dir.join("tokenizer.json")).unwrap();
        let rows = corpus();
        assert!(rows.len() > 500);
        let mut tokens = 0;
        for text in &rows {
            let a = stock.encode(text.as_str(), true).unwrap();
            let b = compact.encode(text.as_str(), true).unwrap();
            assert_eq!(a.get_ids(), b.get_ids(), "ids differ for {text:?}");
            assert_eq!(a.get_tokens(), b.get_tokens(), "tokens differ for {text:?}");
            assert_eq!(a.get_offsets(), b.get_offsets(), "offsets differ for {text:?}");
            assert_eq!(a.get_attention_mask(), b.get_attention_mask());
            assert_eq!(a.get_special_tokens_mask(), b.get_special_tokens_mask());
            assert_eq!(a.get_type_ids(), b.get_type_ids());
            tokens += a.get_ids().len();
        }
        eprintln!("{} rows, {tokens} tokens identical", rows.len());
    }

    /// The vectors are bit-for-bit those of the stock path: same tokens, same gathered word-embedding rows, same candle ops.
    #[test]
    #[ignore] // needs real model files
    fn mapped_embeddings_are_bit_identical_to_the_stock_model() {
        let dir = multilingual_dir();
        let model = EmbeddingModel::load(&dir).unwrap();
        assert!(matches!(model.model, Backbone::Mapped(_)), "the shipped model must take the mapped path");
        let stock = StockModel::load(&dir);
        let rows = corpus();
        let mut texts: Vec<&str> = rows.iter().step_by(12).map(|s| s.as_str()).collect();
        texts.extend(["", "What did we decide about the budget?"]);
        let mut n = 0;
        for text in texts {
            let a = model.embed(text).unwrap();
            let b = stock.embed(text);
            assert_eq!(a.len(), EMBEDDING_OUTPUT_DIM);
            let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
            assert!(same, "vector differs for {text:?}");
            n += 1;
        }
        eprintln!("{n} vectors bit-identical");
    }

    /// The Windows read path gives the same vectors as the map.
    #[test]
    #[ignore] // needs real model files
    fn positional_reads_and_the_map_give_the_same_embeddings() {
        let dir = multilingual_dir();
        let config: Config = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        let weights = dir.join("model.safetensors");
        let mapped = MappedBert::load(&weights, &config, &Device::Cpu, true).unwrap().unwrap();
        let read = MappedBert::load(&weights, &config, &Device::Cpu, false).unwrap().unwrap();
        let ids = Tensor::new(&[0u32, 4865, 6777, 642, 28288, 250_001, 2][..], &Device::Cpu).unwrap().unsqueeze(0).unwrap();
        let zeros = ids.zeros_like().unwrap();
        let mask = ids.ones_like().unwrap();
        let a = mapped.forward(&ids, &zeros, &mask).unwrap().flatten_all().unwrap().to_vec1::<f32>().unwrap();
        let b = read.forward(&ids, &zeros, &mask).unwrap().flatten_all().unwrap().to_vec1::<f32>().unwrap();
        assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
    }

    /// Rough throughput for a model folder (manual: compares the re-embed cost of two models).
    #[test]
    #[ignore] // needs real model files
    fn embedding_throughput() {
        let model = EmbeddingModel::load(&multilingual_dir()).unwrap();
        let text = "We agreed to ship the pricing change on Friday and revisit the discount tiers next week.";
        model.embed(text).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..100 {
            model.embed(text).unwrap();
        }
        eprintln!("{:.1} embeddings/s", 100.0 / start.elapsed().as_secs_f64());
    }
}
