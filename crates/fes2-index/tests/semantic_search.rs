#![allow(clippy::unwrap_used)]

use fes2_index::{
    is_production_embedder_initialized, is_production_reranker_initialized, KbDiskSource,
    QueryPlanner, SqliteIndex,
};
#[cfg(feature = "semantic")]
use fes2_index::{
    l2_normalize, sync_kb_embeddings, Embedder, HashEmbedder, HashReranker, RerankScore, Reranker,
    SemanticQueryContext, DEFAULT_TAU_COS,
};
#[cfg(not(feature = "semantic"))]
use fes2_model::ErrorCode;
use fes2_model::{
    render_init_kb_yaml, InitTemplate, KbSchema, QueryRequest, ReadScope, SearchMode,
};
#[cfg(feature = "semantic")]
use fes2_model::{EpistemicState, FesError, MatchVerdict, WhereClause, WhereOperator};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct FixedEmbedder {
    model_id: String,
    map: BTreeMap<String, Vec<f32>>,
}

#[cfg(feature = "semantic")]
impl FixedEmbedder {
    fn new(model_id: &str) -> Self {
        Self {
            model_id: model_id.to_owned(),
            map: BTreeMap::new(),
        }
    }

    fn insert(&mut self, needle: &str, mut vec: Vec<f32>) {
        l2_normalize(&mut vec);
        self.map.insert(needle.to_owned(), vec);
    }

    fn encode(&self, text: &str) -> Vec<f32> {
        for (needle, v) in &self.map {
            if text.contains(needle) {
                return v.clone();
            }
        }
        vec![0.0, 0.0, 0.0, 1.0]
    }
}

#[cfg(feature = "semantic")]
impl Embedder for FixedEmbedder {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn dim(&self) -> usize {
        4
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        Ok(texts.iter().map(|t| self.encode(t)).collect())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, FesError> {
        Ok(self.encode(text))
    }
}

#[cfg(feature = "semantic")]
struct ReverseReranker;

#[cfg(feature = "semantic")]
impl Reranker for ReverseReranker {
    fn model_id(&self) -> &str {
        "reverse-mock"
    }

    fn rerank(&self, _query: &str, documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        let mut scores: Vec<RerankScore> = documents
            .iter()
            .enumerate()
            .map(|(index, doc)| {
                let boost = if doc.contains("Boosted Target") {
                    10.0
                } else {
                    0.5
                };
                RerankScore {
                    index,
                    score: boost,
                }
            })
            .collect();
        scores.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.index.cmp(&b.index))
        });
        Ok(scores)
    }
}

fn setup_two_kb_corpus() -> (TempDir, KbSchema, String, KbSchema, String, SqliteIndex) {
    let tmp = TempDir::new().unwrap();
    let alpha_dir = tmp.path().join("alpha");
    let beta_dir = tmp.path().join("beta");
    std::fs::create_dir_all(&alpha_dir).unwrap();
    std::fs::create_dir_all(&beta_dir).unwrap();

    let alpha_yaml = render_init_kb_yaml("alpha", InitTemplate::Research);
    let beta_yaml = render_init_kb_yaml("beta", InitTemplate::Research);
    std::fs::write(alpha_dir.join("kb.yaml"), &alpha_yaml).unwrap();
    std::fs::write(beta_dir.join("kb.yaml"), &beta_yaml).unwrap();
    let alpha_schema = KbSchema::parse_yaml(&alpha_yaml).unwrap();
    let beta_schema = KbSchema::parse_yaml(&beta_yaml).unwrap();

    let mut f_open = BTreeMap::new();
    f_open.insert("status".into(), json!("open"));
    let mut f_closed = BTreeMap::new();
    f_closed.insert("status".into(), json!("done"));

    let deep_prefix = "Routine background archive log. ".repeat(26);
    let deep_body = format!("{deep_prefix}\n\nMunicipal conduit bond underwriting memorandum.");

    std::fs::write(
        alpha_dir.join("a-deep.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "a-deep",
            title: "Deep Passage Note",
            entry_type: "claim",
            summary: Some("Bond summary"),
            tags: &["finance".into()],
            fields: &f_open,
            body: &deep_body,
        }),
    )
    .unwrap();
    std::fs::write(
        alpha_dir.join("a-closed.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "a-closed",
            title: "Boosted Target Entry",
            entry_type: "claim",
            summary: Some("Closed item"),
            tags: &["finance".into()],
            fields: &f_closed,
            body: "Municipal conduit bond issuance analysis.",
        }),
    )
    .unwrap();
    std::fs::write(
        beta_dir.join("b-secret.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "b-secret",
            title: "Restricted Beta Bond",
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &f_open,
            body: "Municipal conduit bond secret docket.",
        }),
    )
    .unwrap();

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &alpha_dir,
        schema: &alpha_schema,
        schema_raw: &alpha_yaml,
    })
    .unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "beta",
        root_dir: &beta_dir,
        schema: &beta_schema,
        schema_raw: &beta_yaml,
    })
    .unwrap();

    (tmp, alpha_schema, alpha_yaml, beta_schema, beta_yaml, idx)
}

#[test]
fn lexical_query_never_initializes_production_ml_oncelocks() {
    let (_tmp, _, _, _, _, idx) = setup_two_kb_corpus();
    let scope = ReadScope::from_kbs(["alpha"]);
    let out = QueryPlanner::default()
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("conduit".into()),
                mode: SearchMode::Lexical,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    assert_eq!(out.total, 2);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}

#[cfg(not(feature = "semantic"))]
#[test]
fn no_default_features_rejects_semantic_hybrid_and_rerank_honestly() {
    let (_tmp, _, _, _, _, idx) = setup_two_kb_corpus();
    let scope = ReadScope::from_kbs(["alpha"]);
    for (mode, rerank) in [
        (SearchMode::Semantic, false),
        (SearchMode::Hybrid, false),
        (SearchMode::Lexical, true),
    ] {
        let err = QueryPlanner::default()
            .execute_query(
                &idx,
                "lib",
                &scope,
                &QueryRequest {
                    text: Some("conduit".into()),
                    mode,
                    rerank,
                    ..QueryRequest::default()
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.suggestion().is_some());
    }
}

#[cfg(feature = "semantic")]
#[test]
fn unembedded_cap_read_scope_filters_rerank_and_incremental_sync() {
    let (tmp, alpha_schema, alpha_yaml, _, _, mut idx) = setup_two_kb_corpus();
    let alpha_scope = ReadScope::from_kbs(["alpha"]);
    let both_scope = ReadScope::from_kbs(["alpha", "beta"]);
    let emb = HashEmbedder::default();

    assert_unembedded_cap_and_read_scope(&idx, &alpha_scope, &emb);
    let stats1 = sync_kb_embeddings(&mut idx, &["alpha".to_owned()], &emb).unwrap();
    assert_eq!(stats1.entries_embedded, 2);
    assert!(stats1.chunks_embedded >= 3);
    assert_eq!(stats1.chunks_skipped, 0);

    let stats2 = sync_kb_embeddings(&mut idx, &["alpha".to_owned()], &emb).unwrap();
    assert_eq!(stats2.entries_embedded, 0);
    assert_eq!(stats2.chunks_skipped, stats1.chunks_embedded);

    assert_scoped_and_partial_hybrid(&idx, &alpha_scope, &both_scope, &emb);
    assert_filters_deep_snippet_and_rerank(&idx, &alpha_scope, &emb);
    assert_incremental_prune_and_model_invalidation(
        tmp.path(),
        &alpha_schema,
        &alpha_yaml,
        &mut idx,
        &emb,
        stats1.chunks_embedded,
    );
}

#[cfg(feature = "semantic")]
fn assert_unembedded_cap_and_read_scope(
    idx: &SqliteIndex,
    alpha_scope: &ReadScope,
    emb: &HashEmbedder,
) {
    let unemb_sem = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            alpha_scope,
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Semantic,
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(emb),
                reranker: None,
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();
    assert_eq!(unemb_sem.match_verdict, MatchVerdict::Weak);
    assert!(unemb_sem
        .not_searched
        .iter()
        .any(|s| s.contains("alpha") && s.contains("unembedded")));
    assert!(!unemb_sem.not_searched.iter().any(|s| s.contains("beta")));
}

#[cfg(feature = "semantic")]
fn assert_scoped_and_partial_hybrid(
    idx: &SqliteIndex,
    alpha_scope: &ReadScope,
    both_scope: &ReadScope,
    emb: &HashEmbedder,
) {
    let ctx = SemanticQueryContext {
        embedder: Some(emb),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };
    let scoped_hyb = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            alpha_scope,
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            },
            &ctx,
        )
        .unwrap();
    assert!(scoped_hyb.hits.iter().all(|h| h.kb == "alpha"));
    assert!(scoped_hyb.not_searched.is_empty());

    let partial_hyb = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            both_scope,
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(partial_hyb.match_verdict, MatchVerdict::Weak);
    assert!(partial_hyb
        .not_searched
        .iter()
        .any(|s| s.contains("beta") && s.contains("unembedded")));
}

#[cfg(feature = "semantic")]
fn assert_filters_deep_snippet_and_rerank(
    idx: &SqliteIndex,
    alpha_scope: &ReadScope,
    emb: &HashEmbedder,
) {
    let filtered_sem = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            alpha_scope,
            &QueryRequest {
                text: Some("municipal conduit bond underwriting".into()),
                mode: SearchMode::Semantic,
                where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "open")],
                epistemic_filter: Some(EpistemicState::Unverified),
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(emb),
                reranker: None,
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();
    assert_eq!(filtered_sem.total, 1);
    assert_eq!(filtered_sem.hits[0].id, "a-deep");
    let snip = filtered_sem.hits[0].snippet.as_deref().unwrap();
    assert!(
        snip.contains("Municipal conduit bond underwriting"),
        "expected deep passage snippet, got: {snip}"
    );

    let reranked = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            alpha_scope,
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Hybrid,
                rerank: true,
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(emb),
                reranker: Some(&ReverseReranker),
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();
    assert_eq!(reranked.hits[0].id, "a-closed");
    assert!(reranked
        .match_basis
        .contains(&"cross_encoder_rerank".to_owned()));

    let hash_rr = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            alpha_scope,
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Hybrid,
                rerank: true,
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(emb),
                reranker: Some(&HashReranker),
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();
    assert_eq!(hash_rr.total, 2);
}

#[cfg(feature = "semantic")]
fn assert_incremental_prune_and_model_invalidation(
    root: &std::path::Path,
    alpha_schema: &KbSchema,
    alpha_yaml: &str,
    idx: &mut SqliteIndex,
    emb: &HashEmbedder,
    prev_chunks: usize,
) {
    let alpha_dir = root.join("alpha");
    std::fs::remove_file(alpha_dir.join("a-closed.md")).unwrap();
    std::fs::write(
        alpha_dir.join("a-deep.md"),
        "---\nid: a-deep\ntitle: Updated Deep\ntype: claim\nstatus: open\n---\n\nFreshly revised text.\n",
    )
    .unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &alpha_dir,
        schema: alpha_schema,
        schema_raw: alpha_yaml,
    })
    .unwrap();
    let stats3 = sync_kb_embeddings(idx, &["alpha".to_owned()], emb).unwrap();
    assert_eq!(stats3.entries_embedded, 1);
    assert_eq!(stats3.chunks_embedded, 1);
    assert_eq!(stats3.chunks_pruned, prev_chunks);

    let emb_v2 = HashEmbedder::with_model_id("hash-v2");
    let stats4 = sync_kb_embeddings(idx, &["alpha".to_owned()], &emb_v2).unwrap();
    assert_eq!(stats4.entries_embedded, 1);
    assert_eq!(stats4.chunks_pruned, 1);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}

#[cfg(feature = "semantic")]
#[test]
fn calibrated_tau_cos_038_classifies_strong_weak_and_none() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("cal");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = render_init_kb_yaml("cal", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
    let empty = BTreeMap::new();

    for (id, body) in [
        ("strong-doc", "anchor_strong"),
        ("weak-doc", "anchor_weak"),
        ("none-doc", "anchor_none"),
    ] {
        std::fs::write(
            kb_dir.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title: id,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body,
            }),
        )
        .unwrap();
    }

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "cal",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })
    .unwrap();

    let mut exact = FixedEmbedder::new("fixed-4d");
    exact.insert(
        "q_strong",
        vec![0.85, (1.0_f32 - 0.85 * 0.85).sqrt(), 0.0, 0.0],
    );
    exact.insert(
        "q_weak",
        vec![0.42, (1.0_f32 - 0.42 * 0.42).sqrt(), 0.0, 0.0],
    );
    exact.insert(
        "q_none",
        vec![0.30, (1.0_f32 - 0.30 * 0.30).sqrt(), 0.0, 0.0],
    );
    exact.insert("anchor_strong", vec![1.0, 0.0, 0.0, 0.0]);
    exact.insert("anchor_weak", vec![0.0, 0.0, 1.0, 0.0]);
    exact.insert("anchor_none", vec![0.0, 0.0, 0.0, 1.0]);

    sync_kb_embeddings(&mut idx, &["cal".to_owned()], &exact).unwrap();
    let scope = ReadScope::from_kbs(["cal"]);
    let ctx = SemanticQueryContext {
        embedder: Some(&exact),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };

    for (qtext, expected_verdict, expected_total) in [
        ("q_strong", MatchVerdict::Strong, 1usize),
        ("q_weak", MatchVerdict::Weak, 1usize),
        ("q_none", MatchVerdict::None, 0usize),
    ] {
        let out = QueryPlanner::default()
            .execute_query_with_semantic(
                &idx,
                "lib",
                &scope,
                &QueryRequest {
                    text: Some(qtext.into()),
                    mode: SearchMode::Semantic,
                    ..QueryRequest::default()
                },
                &ctx,
            )
            .unwrap();
        assert_eq!(out.match_verdict, expected_verdict, "query {qtext}");
        assert_eq!(out.total, expected_total, "query {qtext}");
    }
}
