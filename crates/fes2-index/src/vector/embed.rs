//! The `Embedder` and `Reranker` traits and their implementations: ONNX models loaded on first use
//! through `fastembed`, and hash-based stand-ins that need no model files (chosen with
//! `FES2_EMBEDDER=hash`).

use crate::vector::chunker::{dot_product, l2_normalize};
use fes2_model::{ErrorCode, FesError};
#[cfg(any(feature = "semantic", test))]
use std::path::PathBuf;
#[cfg(feature = "semantic")]
use std::sync::Arc;
use std::sync::Mutex;

pub const DEFAULT_EMBED_MODEL_ID: &str = "AllMiniLML6V2Q";
pub const DEFAULT_EMBED_DIM: usize = 384;
pub const DEFAULT_RERANK_MODEL_ID: &str = "Xenova/ms-marco-MiniLM-L-6-v2";
pub const DEFAULT_TAU_COS: f64 = 0.38;
pub const STRONG_COS_THRESHOLD: f64 = 0.50;

/// Turns text into dense vectors. Implemented by the ONNX model and by the hash stand-in used in
/// tests. See ADR-0004.
pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dim(&self) -> usize;
    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError>;
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, FesError>;
}

/// Scored candidate index returned by a cross-encoder `Reranker`.
#[derive(Debug, Clone, PartialEq)]
pub struct RerankScore {
    pub index: usize,
    pub score: f32,
}

/// Re-scores candidate passages against the query with a cross-encoder. Used only when a query
/// asks for `--rerank`. See ADR-0004.
pub trait Reranker: Send + Sync {
    fn model_id(&self) -> &str;
    fn rerank(&self, query: &str, documents: &[&str]) -> Result<Vec<RerankScore>, FesError>;
}

/// Retryable thread-safe lazy model cell backed by `Mutex<Option<T>>`.
/// Unlike `OnceLock<Result<..., String>>`, a transient initialization failure leaves the cell
/// uninitialized (`None`) so subsequent requests can recover without restarting `fes2 serve`.
pub struct RetryableLazy<T> {
    slot: Mutex<Option<T>>,
}

impl<T> Default for RetryableLazy<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> RetryableLazy<T> {
    pub const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    pub fn is_initialized(&self) -> bool {
        match self.slot.lock() {
            Ok(guard) => guard.is_some(),
            Err(poisoned) => poisoned.into_inner().is_some(),
        }
    }

    pub fn with_mut<R, I, U>(
        &self,
        init: I,
        poison_msg: &'static str,
        use_fn: U,
    ) -> Result<R, FesError>
    where
        I: FnOnce() -> Result<T, FesError>,
        U: FnOnce(&mut T) -> Result<R, FesError>,
    {
        let mut guard = self
            .slot
            .lock()
            .map_err(|_| FesError::new(ErrorCode::IndexError, poison_msg))?;
        if guard.is_none() {
            *guard = Some(init()?);
        }
        match guard.as_mut() {
            Some(val) => use_fn(val),
            None => Err(FesError::new(ErrorCode::IndexError, poison_msg)),
        }
    }
}

#[cfg(feature = "semantic")]
static LAZY_EMBEDDER: RetryableLazy<fastembed::TextEmbedding> = RetryableLazy::new();
#[cfg(feature = "semantic")]
static LAZY_RERANKER: RetryableLazy<fastembed::TextRerank> = RetryableLazy::new();

/// Returns true iff the production lazy ONNX embedder has successfully initialized in this process.
pub fn is_production_embedder_initialized() -> bool {
    #[cfg(feature = "semantic")]
    {
        LAZY_EMBEDDER.is_initialized()
    }
    #[cfg(not(feature = "semantic"))]
    {
        false
    }
}

/// Returns true iff the production lazy ONNX reranker has successfully initialized in this process.
pub fn is_production_reranker_initialized() -> bool {
    #[cfg(feature = "semantic")]
    {
        LAZY_RERANKER.is_initialized()
    }
    #[cfg(not(feature = "semantic"))]
    {
        false
    }
}

/// Returns the default lazy embedder (or deterministic `HashEmbedder` when `FES2_EMBEDDER=hash`).
#[cfg(feature = "semantic")]
pub fn default_embedder() -> Arc<dyn Embedder> {
    if use_hash_backend() {
        Arc::new(HashEmbedder::default())
    } else {
        Arc::new(FastEmbedEmbedder)
    }
}

/// Returns the default lazy reranker (or deterministic `HashReranker` when `FES2_EMBEDDER=hash`).
#[cfg(feature = "semantic")]
pub fn default_reranker() -> Arc<dyn Reranker> {
    if use_hash_backend() {
        Arc::new(HashReranker)
    } else {
        Arc::new(FastEmbedReranker)
    }
}

#[cfg(feature = "semantic")]
fn use_hash_backend() -> bool {
    std::env::var("FES2_EMBEDDER")
        .ok()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("hash"))
}

/// Production lazy ONNX embedder (`AllMiniLML6V2Q`, 384-dim) backed by `RetryableLazy`.
#[cfg(feature = "semantic")]
#[derive(Debug, Default, Clone, Copy)]
pub struct FastEmbedEmbedder;

#[cfg(feature = "semantic")]
impl Embedder for FastEmbedEmbedder {
    fn model_id(&self) -> &str {
        DEFAULT_EMBED_MODEL_ID
    }

    fn dim(&self) -> usize {
        DEFAULT_EMBED_DIM
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let owned: Vec<String> = texts.iter().map(|s| (*s).to_owned()).collect();
        LAZY_EMBEDDER.with_mut(
            init_fastembed_embedder,
            "semantic embedder mutex poisoned",
            |model| {
                let mut vecs = model.embed(owned, None).map_err(|e| {
                    FesError::new(ErrorCode::IndexError, format!("embed passages: {e}"))
                })?;
                for v in &mut vecs {
                    l2_normalize(v);
                }
                Ok(vecs)
            },
        )
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, FesError> {
        let query_owned = vec![text.to_owned()];
        LAZY_EMBEDDER.with_mut(
            init_fastembed_embedder,
            "semantic embedder mutex poisoned",
            |model| {
                let mut vecs = model.embed(query_owned, None).map_err(|e| {
                    FesError::new(ErrorCode::IndexError, format!("embed query: {e}"))
                })?;
                let mut vec = vecs.pop().ok_or_else(|| {
                    FesError::new(ErrorCode::IndexError, "empty embedding output")
                })?;
                l2_normalize(&mut vec);
                Ok(vec)
            },
        )
    }
}

/// Production lazy ONNX cross-encoder reranker (`Xenova/ms-marco-MiniLM-L-6-v2`) backed by `RetryableLazy`.
#[cfg(feature = "semantic")]
#[derive(Debug, Default, Clone, Copy)]
pub struct FastEmbedReranker;

#[cfg(feature = "semantic")]
impl Reranker for FastEmbedReranker {
    fn model_id(&self) -> &str {
        DEFAULT_RERANK_MODEL_ID
    }

    fn rerank(&self, query: &str, documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        let query_owned = query.to_owned();
        let owned: Vec<String> = documents.iter().map(|s| (*s).to_owned()).collect();
        LAZY_RERANKER.with_mut(
            init_fastembed_reranker,
            "semantic reranker mutex poisoned",
            |model| {
                let results = model.rerank(query_owned, owned, false, None).map_err(|e| {
                    FesError::new(ErrorCode::IndexError, format!("rerank failed: {e}"))
                })?;
                let mut out: Vec<RerankScore> = results
                    .into_iter()
                    .map(|r| RerankScore {
                        index: r.index,
                        score: r.score,
                    })
                    .collect();
                out.sort_by(|a, b| {
                    b.score
                        .total_cmp(&a.score)
                        .then_with(|| a.index.cmp(&b.index))
                });
                Ok(out)
            },
        )
    }
}

#[cfg(any(feature = "semantic", test))]
fn is_truthy_env(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("yes")
}

#[cfg(any(feature = "semantic", test))]
fn resolve_model_cache_dir_with(
    model_cache_dir: Option<&str>,
    fes2_cache_dir: Option<&str>,
    deny_default_cache: bool,
    xdg_cache_home: Option<&str>,
    home_dir: Option<PathBuf>,
) -> Result<PathBuf, FesError> {
    if let Some(trimmed) = model_cache_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(trimmed));
    }
    if let Some(trimmed) = fes2_cache_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(trimmed).join("models"));
    }
    if deny_default_cache {
        return Err(FesError::new(
            ErrorCode::IoError,
            "refusing default semantic model cache directory (~/.cache/fes2/models) \
             while test isolation or FES2_DENY_DEFAULT_CACHE=1 is active; \
             set FES2_MODEL_CACHE_DIR or FES2_CACHE_DIR explicitly",
        ));
    }
    if let Some(trimmed) = xdg_cache_home.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(trimmed).join("fes2").join("models"));
    }
    if let Some(home) = home_dir {
        return Ok(home.join(".cache").join("fes2").join("models"));
    }
    Ok(std::env::temp_dir().join("fes2-cache").join("models"))
}

#[cfg(any(feature = "semantic", test))]
fn resolve_model_cache_dir() -> Result<PathBuf, FesError> {
    let model_cache_dir = std::env::var("FES2_MODEL_CACHE_DIR").ok();
    let fes2_cache_dir = std::env::var("FES2_CACHE_DIR").ok();
    let deny_default = cfg!(test)
        || std::env::var("FES2_DENY_DEFAULT_CACHE")
            .ok()
            .as_deref()
            .is_some_and(is_truthy_env);
    let xdg = std::env::var("XDG_CACHE_HOME").ok();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    resolve_model_cache_dir_with(
        model_cache_dir.as_deref(),
        fes2_cache_dir.as_deref(),
        deny_default,
        xdg.as_deref(),
        home,
    )
}

#[cfg(feature = "semantic")]
fn init_fastembed_embedder() -> Result<fastembed::TextEmbedding, FesError> {
    let cache_dir =
        resolve_model_cache_dir().map_err(|e| FesError::new(ErrorCode::IndexError, e.message))?;
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| FesError::new(ErrorCode::IndexError, format!("mkdir model cache: {e}")))?;
    fastembed::TextEmbedding::try_new(
        fastembed::TextInitOptions::new(fastembed::EmbeddingModel::AllMiniLML6V2Q)
            .with_cache_dir(cache_dir)
            .with_show_download_progress(false),
    )
    .map_err(|e| {
        FesError::new(
            ErrorCode::IndexError,
            format!("init {DEFAULT_EMBED_MODEL_ID}: {e}"),
        )
    })
}

#[cfg(feature = "semantic")]
fn init_fastembed_reranker() -> Result<fastembed::TextRerank, FesError> {
    let idx_err = |msg: String| FesError::new(ErrorCode::IndexError, msg);
    let cache_dir = resolve_model_cache_dir().map_err(|e| idx_err(e.message))?;
    std::fs::create_dir_all(&cache_dir).map_err(|e| idx_err(format!("mkdir model cache: {e}")))?;
    let api = hf_hub::api::sync::ApiBuilder::new()
        .with_cache_dir(cache_dir)
        .with_progress(false)
        .build()
        .map_err(|e| idx_err(format!("hf-hub api init: {e}")))?;
    let repo = api.model(DEFAULT_RERANK_MODEL_ID.to_owned());
    let onnx_path = repo
        .get("onnx/model_quantized.onnx")
        .map_err(|e| idx_err(format!("fetch reranker onnx: {e}")))?;
    let tok_path = repo
        .get("tokenizer.json")
        .map_err(|e| idx_err(format!("fetch reranker tokenizer: {e}")))?;
    let cfg_path = repo
        .get("config.json")
        .map_err(|e| idx_err(format!("fetch reranker config: {e}")))?;
    let map_path = repo
        .get("special_tokens_map.json")
        .map_err(|e| idx_err(format!("fetch reranker special_tokens_map: {e}")))?;
    let tcfg_path = repo
        .get("tokenizer_config.json")
        .map_err(|e| idx_err(format!("fetch reranker tokenizer_config: {e}")))?;

    let tok = fastembed::TokenizerFiles {
        tokenizer_file: std::fs::read(tok_path)
            .map_err(|e| idx_err(format!("read tokenizer.json: {e}")))?,
        config_file: std::fs::read(cfg_path)
            .map_err(|e| idx_err(format!("read config.json: {e}")))?,
        special_tokens_map_file: std::fs::read(map_path)
            .map_err(|e| idx_err(format!("read special_tokens_map: {e}")))?,
        tokenizer_config_file: std::fs::read(tcfg_path)
            .map_err(|e| idx_err(format!("read tokenizer_config: {e}")))?,
    };
    let model = fastembed::UserDefinedRerankingModel::new(onnx_path, tok);
    fastembed::TextRerank::try_new_from_user_defined(
        model,
        fastembed::RerankInitOptionsUserDefined::default(),
    )
    .map_err(|e| idx_err(format!("init TextRerank: {e}")))
}

/// Deterministic offline L2-normalized feature-hashing embedder for tests and airgapped CI.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    model_id: String,
    dim: usize,
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self {
            model_id: "hash-384".to_owned(),
            dim: DEFAULT_EMBED_DIM,
        }
    }
}

impl HashEmbedder {
    pub fn with_model_id(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            dim: DEFAULT_EMBED_DIM,
        }
    }

    fn embed_one(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; self.dim];
        let mut seen = std::collections::BTreeSet::new();
        for tok in text
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_ascii_lowercase)
            .filter(|t| !t.is_empty())
        {
            if seen.insert(tok.clone()) {
                add_hashed_feature(&mut vec, tok.as_bytes(), 1.0);
            }
            let chars: Vec<char> = tok.chars().collect();
            if chars.len() >= 4 {
                for win in chars.windows(3) {
                    let trigram: String = win.iter().collect();
                    if seen.insert(format!("~{trigram}")) {
                        add_hashed_feature(&mut vec, trigram.as_bytes(), 0.25);
                    }
                }
            }
        }
        l2_normalize(&mut vec);
        vec
    }
}

fn add_hashed_feature(vec: &mut [f32], bytes: &[u8], weight: f32) {
    let hash = blake3::hash(bytes);
    let raw = hash.as_bytes();
    let idx = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize % vec.len();
    let sign = if raw[4] & 1 == 0 { 1.0 } else { -1.0 };
    vec[idx] += sign * weight;
}

impl Embedder for HashEmbedder {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn dim(&self) -> usize {
        self.dim
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        Ok(texts.iter().map(|t| self.embed_one(t)).collect())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, FesError> {
        Ok(self.embed_one(text))
    }
}

/// Deterministic offline reranker using cosine + exact token overlap for tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct HashReranker;

impl Reranker for HashReranker {
    fn model_id(&self) -> &str {
        "hash-rerank"
    }

    fn rerank(&self, query: &str, documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        let emb = HashEmbedder::default();
        let q_vec = emb.embed_query(query)?;
        let q_tokens: std::collections::BTreeSet<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .map(str::to_ascii_lowercase)
            .filter(|s| !s.is_empty())
            .collect();
        let mut out = Vec::with_capacity(documents.len());
        for (index, doc) in documents.iter().enumerate() {
            let d_vec = emb.embed_query(doc)?;
            let cos = dot_product(&q_vec, &d_vec);
            let doc_lower = doc.to_ascii_lowercase();
            let exact_hits = q_tokens
                .iter()
                .filter(|t| doc_lower.contains(t.as_str()))
                .count() as f64;
            let overlap = if q_tokens.is_empty() {
                0.0
            } else {
                exact_hits / (q_tokens.len() as f64)
            };
            let combined = (cos + 0.5 * overlap) as f32;
            out.push(RerankScore {
                index,
                score: combined,
            });
        }
        out.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.index.cmp(&b.index))
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_cache_dir_respects_deny_guard_and_explicit_overrides() {
        let err = resolve_model_cache_dir_with(
            None,
            None,
            true,
            Some("/tmp/xdg-ignored"),
            Some(PathBuf::from("/tmp/home-ignored")),
        )
        .err();
        assert!(err.is_some());
        assert!(err.as_ref().is_some_and(
            |e| e.code == ErrorCode::IoError && e.message.contains("FES2_DENY_DEFAULT_CACHE")
        ));

        let via_cache_dir = resolve_model_cache_dir_with(
            None,
            Some("/tmp/isolated-fes-cache"),
            true,
            Some("/tmp/xdg-ignored"),
            Some(PathBuf::from("/tmp/home-ignored")),
        );
        assert_eq!(
            via_cache_dir.ok(),
            Some(PathBuf::from("/tmp/isolated-fes-cache/models"))
        );

        let via_model_dir = resolve_model_cache_dir_with(
            Some("/tmp/custom-models"),
            Some("/tmp/isolated-fes-cache"),
            true,
            None,
            None,
        );
        assert_eq!(
            via_model_dir.ok(),
            Some(PathBuf::from("/tmp/custom-models"))
        );

        let via_xdg = resolve_model_cache_dir_with(None, None, false, Some("/tmp/xdg"), None);
        assert_eq!(via_xdg.ok(), Some(PathBuf::from("/tmp/xdg/fes2/models")));

        let via_home = resolve_model_cache_dir_with(
            None,
            None,
            false,
            None,
            Some(PathBuf::from("/tmp/fake-home")),
        );
        assert_eq!(
            via_home.ok(),
            Some(PathBuf::from("/tmp/fake-home/.cache/fes2/models"))
        );

        assert!(is_truthy_env("1"));
        assert!(is_truthy_env("TRUE"));
        assert!(is_truthy_env(" yes "));
        assert!(!is_truthy_env("0"));
        assert!(!is_truthy_env(""));

        // Under cfg!(test), resolve_model_cache_dir() fails closed unless an explicit env override is set.
        if std::env::var_os("FES2_MODEL_CACHE_DIR").is_none()
            && std::env::var_os("FES2_CACHE_DIR").is_none()
        {
            assert!(resolve_model_cache_dir().is_err());
        }
    }
}
