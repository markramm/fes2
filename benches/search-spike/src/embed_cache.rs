use crate::chunker::{chunk_entry_passages, chunk_entry_truncated_500};
use fastembed::{
    EmbeddingModel, RerankInitOptionsUserDefined, TextEmbedding, TextInitOptions, TextRerank,
    TokenizerFiles, UserDefinedRerankingModel,
};
use fes2_index::SqliteIndex;
use hf_hub::api::sync::ApiBuilder;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::time::Instant;

pub const EMBED_DIM: usize = 384;

#[derive(Debug, Clone)]
pub struct CachedPassage {
    pub vec_id: u64,
    pub entry_rowid: i64,
    pub kb: String,
    pub entry_id: String,
    pub chunk_idx: usize,
    pub text: String,
    pub embedding: Vec<f32>,
}

pub fn init_embedder(model_cache_dir: &Path) -> Result<TextEmbedding, String> {
    fs::create_dir_all(model_cache_dir).map_err(|e| format!("mkdir model cache: {e}"))?;
    TextEmbedding::try_new(
        TextInitOptions::new(EmbeddingModel::AllMiniLML6V2Q)
            .with_cache_dir(model_cache_dir.to_path_buf())
            .with_show_download_progress(false),
    )
    .map_err(|e| format!("init AllMiniLML6V2Q: {e}"))
}

pub fn init_reranker(model_cache_dir: &Path) -> Result<TextRerank, String> {
    fs::create_dir_all(model_cache_dir).map_err(|e| format!("mkdir model cache: {e}"))?;
    let api = ApiBuilder::new()
        .with_cache_dir(model_cache_dir.to_path_buf())
        .with_progress(false)
        .build()
        .map_err(|e| format!("hf-hub api init: {e}"))?;
    let repo = api.model("Xenova/ms-marco-MiniLM-L-6-v2".to_owned());
    let onnx_path = repo
        .get("onnx/model_quantized.onnx")
        .map_err(|e| format!("fetch reranker onnx: {e}"))?;
    let tok_path = repo
        .get("tokenizer.json")
        .map_err(|e| format!("fetch reranker tokenizer: {e}"))?;
    let cfg_path = repo
        .get("config.json")
        .map_err(|e| format!("fetch reranker config: {e}"))?;
    let map_path = repo
        .get("special_tokens_map.json")
        .map_err(|e| format!("fetch reranker special_tokens_map: {e}"))?;
    let tcfg_path = repo
        .get("tokenizer_config.json")
        .map_err(|e| format!("fetch reranker tokenizer_config: {e}"))?;

    let tok = TokenizerFiles {
        tokenizer_file: fs::read(tok_path).map_err(|e| format!("read tokenizer.json: {e}"))?,
        config_file: fs::read(cfg_path).map_err(|e| format!("read config.json: {e}"))?,
        special_tokens_map_file: fs::read(map_path)
            .map_err(|e| format!("read special_tokens_map: {e}"))?,
        tokenizer_config_file: fs::read(tcfg_path)
            .map_err(|e| format!("read tokenizer_config: {e}"))?,
    };
    let model = UserDefinedRerankingModel::new(onnx_path, tok);
    TextRerank::try_new_from_user_defined(model, RerankInitOptionsUserDefined::default())
        .map_err(|e| format!("init TextRerank: {e}"))
}

pub type RawEntryRow = (i64, String, String, String, String, Option<String>, String);

pub fn load_entries_for_embedding(index: &SqliteIndex) -> Result<Vec<RawEntryRow>, String> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare(
            "SELECT e.entry_rowid, e.kb, e.id, e.entry_type, e.title, e.summary, f.body_text
             FROM idx_entry e
             JOIN idx_fts f ON f.rowid = e.entry_rowid
             ORDER BY e.entry_rowid ASC",
        )
        .map_err(|e| format!("prepare load_entries: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(|e| format!("query load_entries: {e}"))?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(|e| format!("row error: {e}"))?);
    }
    Ok(out)
}

pub fn build_or_load_passage_embeddings(
    index: &SqliteIndex,
    embedder: &mut TextEmbedding,
    cache_path: &Path,
) -> Result<(Vec<CachedPassage>, f64), String> {
    if cache_path.exists() {
        let cached = read_cache_file(cache_path)?;
        return Ok(cached);
    }
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir cache: {e}"))?;
    }

    let raw_entries = load_entries_for_embedding(index)?;
    let mut passages = Vec::with_capacity(raw_entries.len() + 5000);
    let mut next_vec_id = 1u64;
    for (rowid, kb, eid, etype, title, summary, body) in &raw_entries {
        let chunks = chunk_entry_passages(kb, etype, title, summary.as_deref(), body, (800, 160));
        for ch in chunks {
            passages.push((
                next_vec_id,
                *rowid,
                kb.clone(),
                eid.clone(),
                ch.chunk_index,
                ch.text,
            ));
            next_vec_id += 1;
        }
    }

    let t0 = Instant::now();
    let mut out = Vec::with_capacity(passages.len());
    for batch in passages.chunks(64) {
        let texts: Vec<&str> = batch.iter().map(|p| p.5.as_str()).collect();
        let embs = embedder
            .embed(texts, None)
            .map_err(|e| format!("embed batch: {e}"))?;
        for (meta, emb) in batch.iter().zip(embs) {
            out.push(CachedPassage {
                vec_id: meta.0,
                entry_rowid: meta.1,
                kb: meta.2.clone(),
                entry_id: meta.3.clone(),
                chunk_idx: meta.4,
                text: meta.5.clone(),
                embedding: emb,
            });
        }
    }
    let embed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    write_cache_file(cache_path, &out, embed_ms)?;
    Ok((out, embed_ms))
}

/// Generates truncated (500-char) embeddings strictly for the paraphrase subset to measure chunking impact.
pub fn build_truncated_ablation_vectors(
    index: &SqliteIndex,
    embedder: &mut TextEmbedding,
) -> Result<Vec<(i64, Vec<f32>)>, String> {
    let raw_entries = load_entries_for_embedding(index)?;
    let mut subset = Vec::new();
    for (rowid, kb, eid, etype, title, _summary, body) in raw_entries {
        if eid.starts_with("q3") || eid.starts_with("q4") {
            let text = chunk_entry_truncated_500(&kb, &etype, &title, &body);
            subset.push((rowid, text));
        }
    }
    let mut out = Vec::with_capacity(subset.len());
    for batch in subset.chunks(64) {
        let texts: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
        let embs = embedder
            .embed(texts, None)
            .map_err(|e| format!("embed trunc batch: {e}"))?;
        for ((rowid, _), emb) in batch.iter().zip(embs) {
            out.push((*rowid, emb));
        }
    }
    Ok(out)
}

fn write_cache_file(path: &Path, passages: &[CachedPassage], embed_ms: f64) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("create cache: {e}"))?;
    let mut w = BufWriter::new(file);
    w.write_all(&embed_ms.to_le_bytes())
        .map_err(|e| format!("write embed_ms: {e}"))?;
    let count = passages.len() as u64;
    w.write_all(&count.to_le_bytes())
        .map_err(|e| format!("write count: {e}"))?;
    for p in passages {
        w.write_all(&p.vec_id.to_le_bytes())
            .map_err(|e| format!("write vec_id: {e}"))?;
        w.write_all(&p.entry_rowid.to_le_bytes())
            .map_err(|e| format!("write rowid: {e}"))?;
        write_str(&mut w, &p.kb)?;
        write_str(&mut w, &p.entry_id)?;
        w.write_all(&(p.chunk_idx as u64).to_le_bytes())
            .map_err(|e| format!("write chunk_idx: {e}"))?;
        write_str(&mut w, &p.text)?;
        for &val in &p.embedding {
            w.write_all(&val.to_le_bytes())
                .map_err(|e| format!("write f32: {e}"))?;
        }
    }
    w.flush().map_err(|e| format!("flush cache: {e}"))?;
    Ok(())
}

fn read_cache_file(path: &Path) -> Result<(Vec<CachedPassage>, f64), String> {
    let file = File::open(path).map_err(|e| format!("open cache: {e}"))?;
    let mut r = BufReader::new(file);
    let embed_ms = read_f64(&mut r)?;
    let count = read_u64(&mut r)? as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let vec_id = read_u64(&mut r)?;
        let entry_rowid = read_i64(&mut r)?;
        let kb = read_str(&mut r)?;
        let entry_id = read_str(&mut r)?;
        let chunk_idx = read_u64(&mut r)? as usize;
        let text = read_str(&mut r)?;
        let mut embedding = Vec::with_capacity(EMBED_DIM);
        for _ in 0..EMBED_DIM {
            embedding.push(read_f32(&mut r)?);
        }
        out.push(CachedPassage {
            vec_id,
            entry_rowid,
            kb,
            entry_id,
            chunk_idx,
            text,
            embedding,
        });
    }
    Ok((out, embed_ms))
}

fn write_str(w: &mut BufWriter<File>, s: &str) -> Result<(), String> {
    let bytes = s.as_bytes();
    w.write_all(&(bytes.len() as u32).to_le_bytes())
        .map_err(|e| format!("write len: {e}"))?;
    w.write_all(bytes).map_err(|e| format!("write str: {e}"))
}

fn read_str(r: &mut BufReader<File>) -> Result<String, String> {
    let mut buf4 = [0u8; 4];
    r.read_exact(&mut buf4)
        .map_err(|e| format!("read len: {e}"))?;
    let len = u32::from_le_bytes(buf4) as usize;
    let mut bytes = vec![0u8; len];
    r.read_exact(&mut bytes)
        .map_err(|e| format!("read str: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("utf8: {e}"))
}

fn read_u64(r: &mut BufReader<File>) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)
        .map_err(|e| format!("read u64: {e}"))?;
    Ok(u64::from_le_bytes(buf))
}

fn read_i64(r: &mut BufReader<File>) -> Result<i64, String> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)
        .map_err(|e| format!("read i64: {e}"))?;
    Ok(i64::from_le_bytes(buf))
}

fn read_f64(r: &mut BufReader<File>) -> Result<f64, String> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)
        .map_err(|e| format!("read f64: {e}"))?;
    Ok(f64::from_le_bytes(buf))
}

fn read_f32(r: &mut BufReader<File>) -> Result<f32, String> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)
        .map_err(|e| format!("read f32: {e}"))?;
    Ok(f32::from_le_bytes(buf))
}

pub fn f32_slice_as_le_bytes(vals: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vals.len() * 4);
    for &v in vals {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}
