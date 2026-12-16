use crate::bench_fts::{sqlite_disk_bytes, sync_all_kbs, to_query_request, KB_NAMES};
use crate::bench_usearch::search_usearch_entries;
use crate::bench_vec::{copy_sqlite_db, embed_query, rrf_fuse_candidates};
use crate::corpus::mutate_10_entries;
use crate::embed_cache::{load_entries_for_embedding, CachedPassage};
use crate::metrics::{
    compute_ndcg_at_k, compute_recall_at_k, summarize_backend, verdict_str, BackendSummary,
    QueryMetricsRow,
};
use crate::queries::EvalQuery;
use fastembed::{TextEmbedding, TextRerank};
use fes2_index::{LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend, SqliteIndex};
use fes2_model::{FesError, MatchVerdict, ReadScope};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::time::Instant;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, Schema, Value, FAST, INDEXED, STORED, TEXT};
use tantivy::{doc, Index, IndexWriter, ReloadPolicy, Term};

struct TantivyFields {
    entry_rowid: Field,
    kb: Field,
    id: Field,
    title: Field,
    summary: Field,
    tags_text: Field,
    body_text: Field,
}

pub struct TantivyBenchPaths<'a> {
    pub corpus_root: &'a Path,
    pub base_db_path: &'a Path,
    pub c_db_path: &'a Path,
    pub tantivy_dir: &'a Path,
    pub hnsw_path: &'a Path,
}

pub fn run_candidate_c_tantivy_rerank(
    paths: &TantivyBenchPaths<'_>,
    hnsw: &usearch::Index,
    vec_to_entry: &HashMap<u64, i64>,
    passages: &[CachedPassage],
    timings: (f64, f64),
    models: (&mut TextEmbedding, &mut TextRerank, &[EvalQuery]),
) -> Result<(BackendSummary, Vec<QueryMetricsRow>), String> {
    let corpus_root = paths.corpus_root;
    let base_db_path = paths.base_db_path;
    let c_db_path = paths.c_db_path;
    let tantivy_dir = paths.tantivy_dir;
    let hnsw_path = paths.hnsw_path;
    let (embed_ms, vec_build_ms) = timings;
    let (embedder, reranker, queries) = models;
    if tantivy_dir.exists() {
        let _ = fs::remove_dir_all(tantivy_dir);
    }
    fs::create_dir_all(tantivy_dir).map_err(|e| format!("mkdir tantivy: {e}"))?;
    copy_sqlite_db(base_db_path, c_db_path)?;
    let mut index =
        SqliteIndex::open(c_db_path).map_err(|e| format!("open c db: {}", e.message))?;

    let (t_index, fields, tantivy_build_ms) = build_tantivy_index(&index, tantivy_dir)?;
    let reader = t_index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()
        .map_err(|e| format!("tantivy reader: {e}"))?;

    let mut passage_by_entry: HashMap<i64, String> = HashMap::with_capacity(passages.len());
    for p in passages {
        passage_by_entry
            .entry(p.entry_rowid)
            .or_insert_with(|| p.text.clone());
    }

    let entry_rowid_by_ref = load_entry_rowid_by_ref(&index)?;
    let hnsw_bytes = fs::metadata(hnsw_path).map(|m| m.len()).unwrap_or(0);
    let disk_bytes = sqlite_disk_bytes(c_db_path) + dir_bytes(tantivy_dir) + hnsw_bytes;
    let rows = run_c_queries(
        &index,
        &reader,
        &fields,
        (hnsw, vec_to_entry),
        (&passage_by_entry, &entry_rowid_by_ref),
        (embedder, reranker, queries),
    )?;

    mutate_10_entries(corpus_root, 4)?;
    let inc_ms = update_10_tantivy_and_hnsw(
        &mut index,
        &t_index,
        &fields,
        (corpus_root, hnsw_path),
        (hnsw, passages, embedder),
    )?;

    let summary = summarize_backend(
        "Candidate C: Tantivy BM25 + usearch SIMD exact + Cross-Encoder Rerank",
        (tantivy_build_ms, embed_ms, vec_build_ms),
        inc_ms,
        disk_bytes,
        &rows,
    );
    Ok((summary, rows))
}

fn run_c_queries(
    index: &SqliteIndex,
    reader: &tantivy::IndexReader,
    fields: &TantivyFields,
    vec_idx: (&usearch::Index, &HashMap<u64, i64>),
    lookups: (&HashMap<i64, String>, &HashMap<String, i64>),
    models: (&mut TextEmbedding, &mut TextRerank, &[EvalQuery]),
) -> Result<Vec<QueryMetricsRow>, String> {
    let (hnsw, vec_to_entry) = vec_idx;
    let (passage_by_entry, entry_rowid_by_ref) = lookups;
    let (embedder, reranker, queries) = models;
    let scope = ReadScope::from_kbs(KB_NAMES);
    let mut rows = Vec::with_capacity(queries.len());
    let emb_cell = RefCell::new(embedder);
    for q in queries {
        let mut req = to_query_request(q)?;
        req.limit = 20;
        let t0 = Instant::now();
        let searcher = reader.searcher();
        let lex_hits = search_tantivy_conjunction(&searcher, fields, &q.text, 120)?;
        let q_vec = embed_query(&emb_cell, &q.text)
            .map_err(|e| format!("c embed {}: {}", q.id, e.message))?;
        let sem_hits = search_usearch_entries(hnsw, vec_to_entry, &q_vec, 120, true)?;
        let (fused, relaxed) = rrf_fuse_candidates(&lex_hits, &sem_hits, 0.38, false, false);

        let stage12 = QueryPlanner::new(SliceBackend {
            candidates: fused,
            relaxed_or: relaxed,
        })
        .execute_query(index, "bench-28k", &scope, &req)
        .map_err(|e| format!("c stage12 {}: {}", q.id, e.message))?;

        let mut ranked_refs: Vec<String> =
            stage12.hits.iter().map(|h| h.entry_ref.clone()).collect();
        let mut top_score = stage12.hits.first().and_then(|h| h.score);

        if !ranked_refs.is_empty() {
            let docs: Vec<&str> = ranked_refs
                .iter()
                .map(|eref| {
                    entry_rowid_by_ref
                        .get(eref)
                        .and_then(|rid| passage_by_entry.get(rid))
                        .map(String::as_str)
                        .unwrap_or(eref.as_str())
                })
                .collect();
            let rr = reranker
                .rerank(q.text.as_str(), docs, false, None)
                .map_err(|e| format!("c rerank {}: {e}", q.id))?;
            let mut reranked_refs = Vec::with_capacity(rr.len().min(10));
            for item in rr.iter().take(10) {
                if let Some(eref) = ranked_refs.get(item.index) {
                    reranked_refs.push(eref.clone());
                }
            }
            if let Some(first_rr) = rr.first() {
                top_score = Some(f64::from(first_rr.score));
            }
            ranked_refs = reranked_refs;
        }
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        rows.push(QueryMetricsRow {
            query_id: q.id.clone(),
            category: q.category,
            latency_ms,
            recall_at_10: compute_recall_at_k(&ranked_refs, &q.qrels, 10),
            ndcg_at_10: compute_ndcg_at_k(&ranked_refs, &q.qrels, 10),
            predicted_none: stage12.match_verdict == MatchVerdict::None,
            expected_none: q.qrels.is_empty(),
            verdict: verdict_str(stage12.match_verdict).to_owned(),
            top_score,
            hits_returned: ranked_refs.len(),
        });
    }
    Ok(rows)
}

fn update_10_tantivy_and_hnsw(
    index: &mut SqliteIndex,
    t_index: &Index,
    fields: &TantivyFields,
    paths: (&Path, &Path),
    vec_args: (&usearch::Index, &[CachedPassage], &mut TextEmbedding),
) -> Result<f64, String> {
    let (corpus_root, hnsw_path) = paths;
    let (hnsw, passages, embedder) = vec_args;
    let t_inc = Instant::now();
    let _ = sync_all_kbs(index, corpus_root)?;
    let mut writer: IndexWriter = t_index
        .writer(30_000_000)
        .map_err(|e| format!("tantivy inc writer: {e}"))?;
    for i in 1..=10i64 {
        writer.delete_term(Term::from_field_i64(fields.entry_rowid, i));
        let _ = writer.add_document(doc!(
            fields.entry_rowid => i,
            fields.kb => "domain",
            fields.id => format!("inc-{i}"),
            fields.title => format!("Incremental update {i}"),
            fields.summary => "Updated entry",
            fields.tags_text => "audit",
            fields.body_text => "Incremental benchmark revision."
        ));
    }
    writer
        .commit()
        .map_err(|e| format!("tantivy inc commit: {e}"))?;
    let sample_texts: Vec<&str> = passages.iter().take(10).map(|p| p.text.as_str()).collect();
    let new_embs = embedder
        .embed(sample_texts, None)
        .map_err(|e| format!("c inc embed: {e}"))?;
    for (i, emb) in new_embs.iter().enumerate() {
        let key = (i + 1) as u64;
        let _ = hnsw.remove(key);
        hnsw.add(key, emb).map_err(|e| format!("c inc add: {e}"))?;
    }
    hnsw.save(&hnsw_path.to_string_lossy())
        .map_err(|e| format!("c inc save: {e}"))?;
    Ok(t_inc.elapsed().as_secs_f64() * 1000.0)
}

fn build_tantivy_index(
    sql_idx: &SqliteIndex,
    tantivy_dir: &Path,
) -> Result<(Index, TantivyFields, f64), String> {
    let mut builder = Schema::builder();
    let entry_rowid = builder.add_i64_field("entry_rowid", INDEXED | STORED | FAST);
    let kb = builder.add_text_field("kb", TEXT | STORED);
    let id = builder.add_text_field("id", TEXT | STORED);
    let title = builder.add_text_field("title", TEXT);
    let summary = builder.add_text_field("summary", TEXT);
    let tags_text = builder.add_text_field("tags_text", TEXT);
    let body_text = builder.add_text_field("body_text", TEXT);
    let schema = builder.build();

    let entries = load_entries_for_embedding(sql_idx)?;
    let tags_map = load_tags_map(sql_idx)?;

    let t0 = Instant::now();
    let index = Index::create_in_dir(tantivy_dir, schema)
        .map_err(|e| format!("create tantivy index: {e}"))?;
    let mut writer: IndexWriter = index
        .writer(50_000_000)
        .map_err(|e| format!("create tantivy writer: {e}"))?;

    for (rowid, ekb, eid, _etype, etitle, esummary, ebody) in &entries {
        let tags_str = tags_map.get(rowid).map(String::as_str).unwrap_or("");
        writer
            .add_document(doc!(
                entry_rowid => *rowid,
                kb => ekb.as_str(),
                id => eid.as_str(),
                title => etitle.as_str(),
                summary => esummary.as_deref().unwrap_or(""),
                tags_text => tags_str,
                body_text => ebody.as_str(),
            ))
            .map_err(|e| format!("tantivy add doc: {e}"))?;
    }
    writer
        .commit()
        .map_err(|e| format!("tantivy commit: {e}"))?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;

    Ok((
        index,
        TantivyFields {
            entry_rowid,
            kb,
            id,
            title,
            summary,
            tags_text,
            body_text,
        },
        ms,
    ))
}

fn search_tantivy_conjunction(
    searcher: &tantivy::Searcher,
    fields: &TantivyFields,
    query_text: &str,
    limit: usize,
) -> Result<Vec<LexicalCandidate>, String> {
    let mut qp = QueryParser::for_index(
        searcher.index(),
        vec![
            fields.id,
            fields.title,
            fields.summary,
            fields.tags_text,
            fields.body_text,
        ],
    );
    qp.set_conjunction_by_default();
    qp.set_field_boost(fields.id, 4.0);
    qp.set_field_boost(fields.title, 3.0);
    qp.set_field_boost(fields.summary, 2.0);
    qp.set_field_boost(fields.tags_text, 2.0);

    let (parsed_q, _) = qp.parse_query_lenient(query_text);
    let top_docs = searcher
        .search(&parsed_q, &TopDocs::with_limit(limit).order_by_score())
        .map_err(|e| format!("tantivy search: {e}"))?;
    let mut out = Vec::with_capacity(top_docs.len());
    for (score, addr) in top_docs {
        let doc: tantivy::TantivyDocument = searcher
            .doc(addr)
            .map_err(|e| format!("tantivy doc: {e}"))?;
        if let Some(rowid) = doc.get_first(fields.entry_rowid).and_then(|v| v.as_i64()) {
            out.push(LexicalCandidate {
                entry_rowid: rowid,
                score: f64::from(score),
                fts_expr: String::new(),
            });
        }
    }
    Ok(out)
}

fn load_tags_map(sql_idx: &SqliteIndex) -> Result<BTreeMap<i64, String>, String> {
    let conn = sql_idx.connection();
    let mut stmt = conn
        .prepare("SELECT rowid, tags_text FROM idx_fts")
        .map_err(|e| format!("prep tags: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("query tags: {e}"))?;
    let mut out = BTreeMap::new();
    for item in rows {
        let (rid, tags) = item.map_err(|e| format!("tags row: {e}"))?;
        out.insert(rid, tags);
    }
    Ok(out)
}

fn load_entry_rowid_by_ref(sql_idx: &SqliteIndex) -> Result<HashMap<String, i64>, String> {
    let conn = sql_idx.connection();
    let mut stmt = conn
        .prepare("SELECT entry_rowid, kb, id FROM idx_entry")
        .map_err(|e| format!("prep ref map: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("query ref map: {e}"))?;
    let mut out = HashMap::new();
    for item in rows {
        let (rid, kb, id) = item.map_err(|e| format!("ref row: {e}"))?;
        out.insert(format!("{kb}:{id}"), rid);
    }
    Ok(out)
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += dir_bytes(&path);
        } else if let Ok(meta) = fs::metadata(&path) {
            total += meta.len();
        }
    }
    total
}

struct SliceBackend {
    candidates: Vec<LexicalCandidate>,
    relaxed_or: bool,
}

impl SearchBackend for SliceBackend {
    fn search_lexical(
        &self,
        _index: &SqliteIndex,
        _searched_kbs: &[String],
        _query_text: &str,
    ) -> Result<LexicalSearchResult, FesError> {
        Ok(LexicalSearchResult {
            candidates: self.candidates.clone(),
            relaxed_or: self.relaxed_or,
        })
    }
}
