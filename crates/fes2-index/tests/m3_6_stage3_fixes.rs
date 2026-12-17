#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_index::extract_passage_snippet;
#[cfg(feature = "semantic")]
use fes2_index::{
    is_production_embedder_initialized, is_production_reranker_initialized, sync_kb_embeddings,
    Embedder, HashEmbedder, KbDiskSource, QueryPlanner, RerankScore, Reranker,
    SemanticQueryContext, SqliteIndex, DEFAULT_TAU_COS,
};
#[cfg(feature = "semantic")]
use fes2_model::{
    render_init_kb_yaml, FesError, InitTemplate, KbSchema, MatchVerdict, QueryRequest, ReadScope,
    SearchMode,
};
#[cfg(feature = "semantic")]
use fes2_patch::{create_entry_markdown, NewEntrySpec};
#[cfg(feature = "semantic")]
use std::collections::BTreeMap;
#[cfg(feature = "semantic")]
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct NoEmbedQueryTrapEmbedder;

#[cfg(feature = "semantic")]
impl Embedder for NoEmbedQueryTrapEmbedder {
    fn model_id(&self) -> &str {
        "trap-model"
    }

    fn dim(&self) -> usize {
        384
    }

    fn embed_passages(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        panic!("embed_passages must not be called when skipped");
    }

    fn embed_query(&self, _text: &str) -> Result<Vec<f32>, FesError> {
        panic!("embed_query must not be called when 0 embeddings exist for searched_kbs");
    }
}

#[cfg(feature = "semantic")]
struct NoRerankTrapReranker;

#[cfg(feature = "semantic")]
impl Reranker for NoRerankTrapReranker {
    fn model_id(&self) -> &str {
        "trap-reranker"
    }

    fn rerank(&self, _query: &str, _documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        panic!("rerank must not be called when offset >= 64");
    }
}

#[test]
fn extract_passage_snippet_leading_whitespace_does_not_prepend_ellipsis() {
    let body = "\n\n  Leading whitespace body text.";
    let snip = extract_passage_snippet(body, 4, body.chars().count()).unwrap();
    assert_eq!(snip, "Leading whitespace body text.");
    assert!(!snip.starts_with("..."));

    let mid = "Alpha section.\n\nLeading beta section.";
    let start_mid = mid.find("Leading").unwrap();
    let mid_snip = extract_passage_snippet(mid, start_mid, mid.chars().count()).unwrap();
    assert!(mid_snip.starts_with("... Leading beta"));
}

#[cfg(feature = "semantic")]
#[test]
fn unembedded_semantic_and_hybrid_skip_embed_query_and_leave_lazy_init_untouched() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("alpha");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = render_init_kb_yaml("alpha", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
    std::fs::write(
        kb_dir.join("a-1.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "a-1",
            title: "Resilient Retry Storms",
            entry_type: "note",
            summary: Some("Circuit breaker backoff"),
            tags: &[],
            fields: &BTreeMap::new(),
            body:
                "Cascading retry storms are mitigated using circuit breaker exponential backoff.\n",
        }),
    )
    .unwrap();

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })
    .unwrap();

    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["alpha"]);
    let trap = NoEmbedQueryTrapEmbedder;
    let trap_ctx = SemanticQueryContext {
        embedder: Some(&trap),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };

    // Unembedded semantic query skips embed_query, returns 0 hits + Weak + not_searched.
    let sem_out = planner
        .execute_query_with_semantic(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("circuit breaker".into()),
                mode: SearchMode::Semantic,
                ..QueryRequest::default()
            },
            &trap_ctx,
        )
        .unwrap();
    assert_eq!(sem_out.total, 0);
    assert_eq!(sem_out.match_verdict, MatchVerdict::Weak);
    assert!(sem_out
        .not_searched
        .iter()
        .any(|s| s == "semantic_vectors:alpha (1 unembedded)"));

    // Unembedded hybrid query skips embed_query, still returns lexical hits + Weak + not_searched.
    let hyb_out = planner
        .execute_query_with_semantic(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("circuit breaker".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            },
            &trap_ctx,
        )
        .unwrap();
    assert_eq!(hyb_out.total, 1);
    assert_eq!(hyb_out.hits[0].id, "a-1");
    assert_eq!(hyb_out.match_verdict, MatchVerdict::Weak);
    assert!(hyb_out
        .not_searched
        .iter()
        .any(|s| s == "semantic_vectors:alpha (1 unembedded)"));

    // Even with production context (embedder: None), lazy ONNX embedder/reranker stay uninitialized.
    let prod_out = planner
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("circuit breaker".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    assert_eq!(prod_out.total, 1);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}

#[cfg(feature = "semantic")]
#[test]
fn rerank_offset_ge_64_skips_reranker_and_omits_rerank_basis() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("bulk");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = render_init_kb_yaml("bulk", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();

    for i in 0..66usize {
        let id = format!("note-{i:02}");
        std::fs::write(
            kb_dir.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id: &id,
                title: &format!("Municipal Conduit Bond {i}"),
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &BTreeMap::new(),
                body: "Municipal conduit bond disclosure memorandum.\n",
            }),
        )
        .unwrap();
    }

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "bulk",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })
    .unwrap();

    let emb = HashEmbedder::default();
    sync_kb_embeddings(&mut idx, &["bulk".to_owned()], &emb).unwrap();

    let trap_rr = NoRerankTrapReranker;
    let out = QueryPlanner::default()
        .execute_query_with_semantic(
            &idx,
            "lib",
            &ReadScope::from_kbs(["bulk"]),
            &QueryRequest {
                text: Some("municipal conduit bond".into()),
                mode: SearchMode::Semantic,
                rerank: true,
                offset: 64,
                limit: 10,
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(&emb),
                reranker: Some(&trap_rr),
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();

    assert_eq!(out.total, 66);
    assert_eq!(out.hits.len(), 2);
    assert!(!out.match_basis.iter().any(|b| b == "cross_encoder_rerank"));
}
