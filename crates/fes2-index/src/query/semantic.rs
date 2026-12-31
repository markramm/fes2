//! The semantic and hybrid legs of a text query: embeds the query, searches the vector store,
//! fuses those hits with full-text hits by reciprocal rank, and reranks with a cross-encoder on
//! request.
//!
//! Also classifies the result as a strong, weak, filtered or absent match.

use crate::query::sort::{CandidateRow, SortSpec};
use crate::query::sql::SqlFilterPlan;
use crate::query::{LexicalCandidate, SearchBackend};
use crate::schema::sql::SqliteIndex;
use crate::sql_read::find_row;
#[cfg(feature = "semantic")]
use crate::sync::entry::sql_err;
use crate::vector::chunker::extract_passage_snippet;
#[cfg(feature = "semantic")]
use crate::vector::chunker::{
    chunk_entry_passages, l2_normalize, DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS,
};
#[cfg(feature = "semantic")]
use crate::vector::embed::{default_embedder, default_reranker};
use crate::vector::embed::{Embedder, Reranker, DEFAULT_TAU_COS, STRONG_COS_THRESHOLD};
use crate::vector::store::SemanticEntryHit;
#[cfg(feature = "semantic")]
use crate::vector::store::{
    find_unembedded_kbs, has_any_embedded_chunks, search_cosine_chunks_with_plan,
    verify_stored_vector_dimensions,
};
#[cfg(not(feature = "semantic"))]
use fes2_model::ErrorCode;
use fes2_model::{EpistemicState, FesError, KbSchema, MatchVerdict, QueryRequest, SearchMode};
use rusqlite::params;
#[cfg(feature = "semantic")]
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct SemanticQueryContext<'a> {
    pub embedder: Option<&'a dyn Embedder>,
    pub reranker: Option<&'a dyn Reranker>,
    pub tau_cos: f64,
}

impl Default for SemanticQueryContext<'_> {
    fn default() -> Self {
        Self {
            embedder: None,
            reranker: None,
            tau_cos: DEFAULT_TAU_COS,
        }
    }
}

pub(crate) struct SemanticFetchOutput {
    pub candidates: Vec<LexicalCandidate>,
    pub used_relaxed_or: bool,
    pub sem_hits: HashMap<i64, SemanticEntryHit>,
    pub has_unembedded: bool,
    pub has_any_embedded: bool,
    pub unembedded_notes: Vec<String>,
    pub exact_lex_rowids: BTreeSet<i64>,
}

pub(crate) fn ensure_semantic_feature_available(req: &QueryRequest) -> Result<(), FesError> {
    #[cfg(not(feature = "semantic"))]
    if req.mode != SearchMode::Lexical || req.rerank {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "semantic/hybrid search and reranking require the `semantic` Cargo feature",
        )
        .with_suggestion(
            "Rebuild with default Cargo features (`semantic`) enabled, or pass `--mode lexical` without `--rerank`.",
        ));
    }
    #[cfg(feature = "semantic")]
    let _ = req;
    Ok(())
}

pub(crate) fn effective_min_score_for_kb(
    kb: &str,
    req_min_score: Option<f64>,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    default_tau: f64,
) -> f64 {
    req_min_score
        .or_else(|| {
            schemas
                .and_then(|m| m.get(kb))
                .and_then(|s| s.semantic_min_score())
        })
        .unwrap_or(default_tau)
}

pub(crate) fn format_effective_min_score_filter(
    searched_kbs: &[String],
    req: &QueryRequest,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    default_tau: f64,
) -> Option<String> {
    if req.mode == SearchMode::Lexical {
        return None;
    }
    if let Some(v) = req.min_score {
        return Some(format!("min_score={v}"));
    }
    if searched_kbs.is_empty() {
        return Some(format!("min_score={default_tau}"));
    }
    let pairs: Vec<(&str, f64)> = searched_kbs
        .iter()
        .map(|kb| {
            (
                kb.as_str(),
                effective_min_score_for_kb(kb, None, schemas, default_tau),
            )
        })
        .collect();
    let first = pairs[0].1;
    if pairs
        .iter()
        .all(|(_, v)| (*v - first).abs() <= f64::EPSILON)
    {
        Some(format!("min_score={first}"))
    } else {
        let parts: Vec<String> = pairs.iter().map(|(kb, v)| format!("{kb}:{v}")).collect();
        Some(format!("min_score={}", parts.join(",")))
    }
}

pub(crate) fn fetch_candidates_for_text<B: SearchBackend>(
    backend: &B,
    index: &SqliteIndex,
    (searched_kbs, qraw, schemas): (&[String], &str, Option<&BTreeMap<&str, &KbSchema>>),
    req: &QueryRequest,
    sql_plan: &SqlFilterPlan,
    ctx: &SemanticQueryContext<'_>,
) -> Result<SemanticFetchOutput, FesError> {
    ensure_semantic_feature_available(req)?;
    #[cfg(not(feature = "semantic"))]
    let _ = (sql_plan, ctx, schemas);
    match req.mode {
        SearchMode::Lexical => {
            let lex = backend.search_lexical(index, searched_kbs, qraw)?;
            let exact_lex_rowids = if lex.relaxed_or {
                BTreeSet::new()
            } else {
                lex.candidates.iter().map(|c| c.entry_rowid).collect()
            };
            Ok(SemanticFetchOutput {
                candidates: lex.candidates,
                used_relaxed_or: lex.relaxed_or,
                sem_hits: HashMap::new(),
                has_unembedded: false,
                has_any_embedded: false,
                unembedded_notes: Vec::new(),
                exact_lex_rowids,
            })
        }
        #[cfg(feature = "semantic")]
        SearchMode::Semantic => fetch_semantic_only(
            index,
            (searched_kbs, qraw, schemas),
            req.min_score,
            sql_plan,
            ctx,
        ),
        #[cfg(feature = "semantic")]
        SearchMode::Hybrid => fetch_hybrid(
            backend,
            index,
            (searched_kbs, qraw, schemas),
            req.min_score,
            sql_plan,
            ctx,
        ),
        #[cfg(not(feature = "semantic"))]
        SearchMode::Semantic | SearchMode::Hybrid => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "semantic/hybrid search requires the `semantic` Cargo feature",
        )),
    }
}

#[cfg(feature = "semantic")]
fn fetch_semantic_only(
    index: &SqliteIndex,
    (searched_kbs, qraw, schemas): (&[String], &str, Option<&BTreeMap<&str, &KbSchema>>),
    req_min_score: Option<f64>,
    sql_plan: &SqlFilterPlan,
    ctx: &SemanticQueryContext<'_>,
) -> Result<SemanticFetchOutput, FesError> {
    let owned_emb;
    let embedder: &dyn Embedder = match ctx.embedder {
        Some(e) => e,
        None => {
            owned_emb = default_embedder();
            owned_emb.as_ref()
        }
    };
    verify_stored_vector_dimensions(index, searched_kbs, embedder.model_id(), embedder.dim())?;
    let unembedded = find_unembedded_kbs(index, searched_kbs, embedder.model_id())?;
    let has_unembedded = !unembedded.is_empty();
    let unembedded_notes = format_unembedded_notes(&unembedded);

    let has_any_embedded = has_any_embedded_chunks(index, searched_kbs, embedder.model_id())?;
    let sem_ranked = if has_any_embedded {
        let mut q_vec = embedder.embed_query(qraw)?;
        l2_normalize(&mut q_vec);
        search_cosine_chunks_with_plan(
            index,
            searched_kbs,
            Some(sql_plan),
            embedder.model_id(),
            &q_vec,
        )?
        .0
    } else {
        Vec::new()
    };

    let mut candidates = Vec::new();
    let mut sem_hits = HashMap::new();
    for hit in sem_ranked {
        let cutoff = effective_min_score_for_kb(&hit.kb, req_min_score, schemas, ctx.tau_cos);
        if hit.cos_sim < cutoff {
            continue;
        }
        candidates.push(LexicalCandidate {
            entry_rowid: hit.entry_rowid,
            score: hit.cos_sim,
            fts_expr: String::new(),
        });
        sem_hits.insert(hit.entry_rowid, hit);
    }

    Ok(SemanticFetchOutput {
        candidates,
        used_relaxed_or: false,
        sem_hits,
        has_unembedded,
        has_any_embedded,
        unembedded_notes,
        exact_lex_rowids: BTreeSet::new(),
    })
}

#[cfg(feature = "semantic")]
fn fetch_hybrid<B: SearchBackend>(
    backend: &B,
    index: &SqliteIndex,
    (searched_kbs, qraw, schemas): (&[String], &str, Option<&BTreeMap<&str, &KbSchema>>),
    req_min_score: Option<f64>,
    sql_plan: &SqlFilterPlan,
    ctx: &SemanticQueryContext<'_>,
) -> Result<SemanticFetchOutput, FesError> {
    let lex = backend.search_lexical(index, searched_kbs, qraw)?;
    let owned_emb;
    let embedder: &dyn Embedder = match ctx.embedder {
        Some(e) => e,
        None => {
            owned_emb = default_embedder();
            owned_emb.as_ref()
        }
    };
    verify_stored_vector_dimensions(index, searched_kbs, embedder.model_id(), embedder.dim())?;
    let unembedded = find_unembedded_kbs(index, searched_kbs, embedder.model_id())?;
    let has_unembedded = !unembedded.is_empty();
    let unembedded_notes = format_unembedded_notes(&unembedded);

    let has_any_embedded = has_any_embedded_chunks(index, searched_kbs, embedder.model_id())?;
    let sem_ranked = if has_any_embedded {
        let mut q_vec = embedder.embed_query(qraw)?;
        l2_normalize(&mut q_vec);
        search_cosine_chunks_with_plan(
            index,
            searched_kbs,
            Some(sql_plan),
            embedder.model_id(),
            &q_vec,
        )?
        .0
    } else {
        Vec::new()
    };

    let mut sem_kept = Vec::new();
    let mut sem_hits = HashMap::new();
    for hit in sem_ranked {
        let cutoff = effective_min_score_for_kb(&hit.kb, req_min_score, schemas, ctx.tau_cos);
        if hit.cos_sim < cutoff {
            continue;
        }
        sem_hits.insert(hit.entry_rowid, hit.clone());
        sem_kept.push(hit);
    }

    let exact_lex_rowids: BTreeSet<i64> = if lex.relaxed_or {
        BTreeSet::new()
    } else {
        lex.candidates.iter().map(|c| c.entry_rowid).collect()
    };

    let (candidates, used_relaxed_or) =
        rrf_fuse_candidates(&lex.candidates, &sem_kept, lex.relaxed_or, has_unembedded);

    Ok(SemanticFetchOutput {
        candidates,
        used_relaxed_or,
        sem_hits,
        has_unembedded,
        has_any_embedded,
        unembedded_notes,
        exact_lex_rowids,
    })
}

#[cfg(feature = "semantic")]
fn format_unembedded_notes(unembedded: &[(String, usize)]) -> Vec<String> {
    unembedded
        .iter()
        .map(|(kb, cnt)| format!("semantic_vectors:{kb} ({cnt} unembedded)"))
        .collect()
}

#[cfg(feature = "semantic")]
fn rrf_fuse_candidates(
    lex: &[LexicalCandidate],
    sem: &[SemanticEntryHit],
    relaxed_or: bool,
    has_unembedded: bool,
) -> (Vec<LexicalCandidate>, bool) {
    let mut rrf_scores: HashMap<i64, f64> = HashMap::new();
    let mut expr_map: HashMap<i64, String> = HashMap::new();
    let use_lex = !relaxed_or || (sem.is_empty() && has_unembedded);
    if use_lex {
        for (rank, cand) in lex.iter().enumerate() {
            *rrf_scores.entry(cand.entry_rowid).or_insert(0.0) += 1.0 / (60.0 + (rank + 1) as f64);
            expr_map
                .entry(cand.entry_rowid)
                .or_insert_with(|| cand.fts_expr.clone());
        }
    }
    for (rank, hit) in sem.iter().enumerate() {
        *rrf_scores.entry(hit.entry_rowid).or_insert(0.0) += 1.0 / (60.0 + (rank + 1) as f64);
    }
    let mut merged: Vec<LexicalCandidate> = rrf_scores
        .into_iter()
        .map(|(entry_rowid, score)| LexicalCandidate {
            entry_rowid,
            score,
            fts_expr: expr_map.remove(&entry_rowid).unwrap_or_default(),
        })
        .collect();
    merged.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.entry_rowid.cmp(&b.entry_rowid))
    });
    let effective_relaxed = relaxed_or && use_lex && sem.is_empty();
    (merged, effective_relaxed)
}

pub(crate) fn apply_optional_rerank(
    index: &SqliteIndex,
    req: &QueryRequest,
    sort_spec: &SortSpec,
    sem_hits: &HashMap<i64, SemanticEntryHit>,
    filtered: &mut [(CandidateRow, Option<EpistemicState>)],
    ctx: &SemanticQueryContext<'_>,
) -> Result<bool, FesError> {
    let Some(qraw) = req.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    if !req.rerank || filtered.is_empty() || !matches!(sort_spec, SortSpec::ScoreDesc) {
        return Ok(false);
    }
    ensure_semantic_feature_available(req)?;
    if req.offset >= 64 {
        return Ok(false);
    }
    #[cfg(feature = "semantic")]
    {
        let owned_rr;
        let reranker: &dyn Reranker = match ctx.reranker {
            Some(r) => r,
            None => {
                owned_rr = default_reranker();
                owned_rr.as_ref()
            }
        };
        let rerank_k = (req.offset + req.limit.max(1))
            .clamp(20, 64)
            .min(filtered.len());
        let passages = load_rerank_passages(index, &filtered[..rerank_k], sem_hits)?;
        let doc_refs: Vec<&str> = passages.iter().map(String::as_str).collect();
        let scored = reranker.rerank(qraw, &doc_refs)?;

        let mut prefix: Vec<(CandidateRow, Option<EpistemicState>)> = Vec::with_capacity(rerank_k);
        let mut taken = vec![false; rerank_k];
        let mut slots: Vec<Option<(CandidateRow, Option<EpistemicState>)>> = filtered[..rerank_k]
            .iter()
            .map(|(c, ep)| Some((c.clone(), *ep)))
            .collect();
        for rr in scored {
            if let Some(slot) = slots.get_mut(rr.index) {
                if let Some((mut cand, ep)) = slot.take() {
                    cand.score = Some(f64::from(rr.score));
                    prefix.push((cand, ep));
                    taken[rr.index] = true;
                }
            }
        }
        for (was_taken, slot) in taken.into_iter().zip(slots) {
            if !was_taken {
                if let Some(item) = slot {
                    prefix.push(item);
                }
            }
        }
        for (dst, src) in filtered[..rerank_k].iter_mut().zip(prefix) {
            *dst = src;
        }
        Ok(true)
    }
    #[cfg(not(feature = "semantic"))]
    {
        let _ = (index, sem_hits, ctx, qraw);
        Ok(false)
    }
}

#[cfg(feature = "semantic")]
fn load_rerank_passages(
    index: &SqliteIndex,
    slice: &[(CandidateRow, Option<EpistemicState>)],
    sem_hits: &HashMap<i64, SemanticEntryHit>,
) -> Result<Vec<String>, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached("SELECT body_text FROM idx_fts WHERE rowid = ?1")
        .map_err(sql_err)?;
    let mut docs = Vec::with_capacity(slice.len());
    for (cand, _) in slice {
        let body_text: String = stmt
            .query_row(params![cand.entry_rowid], |r| r.get(0))
            .optional()
            .map_err(sql_err)?
            .unwrap_or_default();
        let header = match cand.summary.as_deref() {
            Some(s) if !s.trim().is_empty() => {
                format!("[{}/{}] {} — {}\n", cand.kb, cand.entry_type, cand.title, s)
            }
            _ => format!("[{}/{}] {}\n", cand.kb, cand.entry_type, cand.title),
        };
        let passage = if let Some(hit) = sem_hits.get(&cand.entry_rowid) {
            if hit.char_end > hit.char_start {
                let body_slice: String = body_text
                    .chars()
                    .skip(hit.char_start)
                    .take(hit.char_end - hit.char_start)
                    .collect();
                format!("{header}{body_slice}")
            } else {
                header
            }
        } else {
            chunk_entry_passages(
                &cand.kb,
                &cand.entry_type,
                &cand.title,
                cand.summary.as_deref(),
                &body_text,
                (DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS),
            )
            .into_iter()
            .next()
            .map_or(header, |c| c.text)
        };
        docs.push(passage);
    }
    Ok(docs)
}

pub(crate) fn load_semantic_snippet(
    index: &SqliteIndex,
    entry_rowid: i64,
    hit: &SemanticEntryHit,
) -> Result<Option<String>, FesError> {
    if hit.char_end <= hit.char_start {
        return Ok(None);
    }
    let body_text: Option<String> = find_row(
        index.connection(),
        "SELECT body_text FROM idx_fts WHERE rowid = ?1",
        params![entry_rowid],
        |r| r.get(0),
    )?;
    Ok(body_text.and_then(|body| extract_passage_snippet(&body, hit.char_start, hit.char_end)))
}

pub(crate) struct VerdictSignals {
    pub mode: SearchMode,
    pub has_text: bool,
    pub total: usize,
    pub used_relaxed_or: bool,
    pub has_unembedded: bool,
    pub top_cos: Option<f64>,
    pub has_exact_lex_hit: bool,
}

pub(crate) fn classify_query_verdict(sig: &VerdictSignals) -> MatchVerdict {
    if !sig.has_text {
        return if sig.total == 0 {
            MatchVerdict::None
        } else {
            MatchVerdict::Filtered
        };
    }
    match sig.mode {
        SearchMode::Lexical => {
            if sig.total == 0 {
                MatchVerdict::None
            } else if sig.used_relaxed_or {
                MatchVerdict::Weak
            } else {
                MatchVerdict::Strong
            }
        }
        SearchMode::Semantic => {
            if sig.total == 0 {
                if sig.has_unembedded {
                    MatchVerdict::Weak
                } else {
                    MatchVerdict::None
                }
            } else if sig.has_unembedded {
                MatchVerdict::Weak
            } else if sig.top_cos.is_some_and(|c| c >= STRONG_COS_THRESHOLD) {
                MatchVerdict::Strong
            } else {
                MatchVerdict::Weak
            }
        }
        SearchMode::Hybrid => {
            if sig.total == 0 {
                if sig.has_unembedded {
                    MatchVerdict::Weak
                } else {
                    MatchVerdict::None
                }
            } else if sig.has_unembedded {
                MatchVerdict::Weak
            } else if sig.has_exact_lex_hit
                || sig.top_cos.is_some_and(|c| c >= STRONG_COS_THRESHOLD)
            {
                MatchVerdict::Strong
            } else {
                MatchVerdict::Weak
            }
        }
    }
}
