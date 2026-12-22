#![allow(clippy::unwrap_used)]

#[cfg(feature = "semantic")]
use fes2_index::{
    l2_normalize, sync_kb_embeddings, Embedder, FtsSearchBackend, KbDiskSource, QueryExecCtx,
    QueryPlanner, SemanticQueryContext, SqliteIndex, DEFAULT_TAU_COS,
};
#[cfg(feature = "semantic")]
use fes2_model::{ErrorCode, FesError, KbSchema, QueryRequest, ReadScope, SearchMode};
#[cfg(feature = "semantic")]
use std::collections::BTreeMap;
#[cfg(feature = "semantic")]
use std::fs;
#[cfg(feature = "semantic")]
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct FixedEmbedder {
    map: BTreeMap<String, Vec<f32>>,
}

#[cfg(feature = "semantic")]
impl FixedEmbedder {
    fn new() -> Self {
        Self {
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
        "fixed-min-score-v1"
    }

    fn dim(&self) -> usize {
        4
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        Ok(texts.iter().map(|t| self.encode(t)).collect())
    }

    fn embed_query(&self, query: &str) -> Result<Vec<f32>, FesError> {
        Ok(self.encode(query))
    }
}

#[cfg(feature = "semantic")]
fn setup_index_and_embedder(
    kb_dir: &std::path::Path,
    default_yaml: &str,
) -> (SqliteIndex, KbSchema, FixedEmbedder) {
    fs::create_dir_all(kb_dir).unwrap();
    fs::write(kb_dir.join("kb.yaml"), default_yaml).unwrap();
    fs::write(
        kb_dir.join("dor.md"),
        "---\nid: dor\ntitle: Definition of Ready\ntype: note\n---\nChecklist before work starts.\n",
    )
    .unwrap();
    let default_schema = KbSchema::parse_yaml(default_yaml).unwrap();
    let mut index = SqliteIndex::open_in_memory().unwrap();
    index
        .sync_kb(&KbDiskSource {
            kb_name: "notes",
            root_dir: kb_dir,
            schema: &default_schema,
            schema_raw: default_yaml,
        })
        .unwrap();
    // Cosine similarity between (1, 0, 0, 0) and (0.30, sqrt(1-0.09), 0, 0) is exactly 0.30 (< 0.38).
    let mut emb = FixedEmbedder::new();
    emb.insert("ready checklist", vec![1.0, 0.0, 0.0, 0.0]);
    emb.insert("Definition of Ready", vec![0.30, 0.953_939_2, 0.0, 0.0]);
    sync_kb_embeddings(&mut index, &["notes".to_owned()], &emb).unwrap();
    (index, default_schema, emb)
}

#[cfg(feature = "semantic")]
#[test]
fn semantic_cutoff_configurable_per_kb_and_per_query_with_default_038() {
    let tmp = TempDir::new().unwrap();
    let default_yaml = "version: 2\nname: notes\ntypes:\n  note:\n    fields: {}\n";
    let custom_yaml = "version: 2\nname: notes\nsearch:\n  semantic:\n    min_score: 0.25\ntypes:\n  note:\n    fields: {}\n";
    let (index, default_schema, emb) =
        setup_index_and_embedder(&tmp.path().join("notes"), default_yaml);
    let custom_schema = KbSchema::parse_yaml(custom_yaml).unwrap();

    let planner = QueryPlanner::new(FtsSearchBackend);
    let scope = ReadScope::from_kbs(["notes".to_owned()]);
    let sem_ctx = SemanticQueryContext {
        embedder: Some(&emb),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };

    let default_schemas = BTreeMap::from([("notes", &default_schema)]);
    let custom_schemas = BTreeMap::from([("notes", &custom_schema)]);
    let default_ctx = QueryExecCtx {
        index: &index,
        library_name: "lib",
        scope: &scope,
        semantic_ctx: &sem_ctx,
        schemas: Some(&default_schemas),
    };
    let custom_ctx = QueryExecCtx {
        schemas: Some(&custom_schemas),
        ..default_ctx
    };
    let base_req = QueryRequest {
        text: Some("ready checklist".to_owned()),
        mode: SearchMode::Semantic,
        ..QueryRequest::default()
    };

    // 1. Default (nothing set): 0.30 < 0.38 -> hidden, filters_applied reports min_score=0.38.
    let out_default = planner.execute(&default_ctx, &base_req).unwrap();
    assert_eq!(out_default.total, 0);
    assert!(out_default
        .filters_applied
        .iter()
        .any(|f| f == "min_score=0.38"));

    // 2. Per-KB kb.yaml search.semantic.min_score: 0.25 -> 0.30 >= 0.25 -> surfaced.
    let out_kb = planner.execute(&custom_ctx, &base_req).unwrap();
    assert_eq!(out_kb.total, 1);
    assert_eq!(out_kb.hits[0].id, "dor");
    assert!(out_kb.filters_applied.iter().any(|f| f == "min_score=0.25"));

    // 3. Per-query min_score overrides kb.yaml and default.
    let higher_req = QueryRequest {
        min_score: Some(0.35),
        ..base_req.clone()
    };
    let out_hi = planner.execute(&custom_ctx, &higher_req).unwrap();
    assert_eq!(out_hi.total, 0);
    assert!(out_hi.filters_applied.iter().any(|f| f == "min_score=0.35"));

    let lower_req = QueryRequest {
        min_score: Some(0.20),
        ..base_req.clone()
    };
    let out_lo = planner.execute(&default_ctx, &lower_req).unwrap();
    assert_eq!(out_lo.total, 1);
    assert_eq!(out_lo.hits[0].id, "dor");
    assert!(out_lo.filters_applied.iter().any(|f| f == "min_score=0.2"));

    // 4. Out-of-range cutoffs fail with INVALID_ARGUMENT.
    for bad in [1.5, -1.1, f64::NAN] {
        let bad_req = QueryRequest {
            min_score: Some(bad),
            ..base_req.clone()
        };
        let err = planner.execute(&default_ctx, &bad_req).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad={bad}: {err:?}");
    }
}

#[cfg(feature = "semantic")]
#[test]
fn unembedded_semantic_or_hybrid_reports_min_score_as_dropped_not_applied() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("unemb");
    fs::create_dir_all(&kb_dir).unwrap();
    let yaml = "version: 2\nname: unemb\nsearch:\n  semantic:\n    min_score: 0.25\ntypes:\n  note:\n    fields: {}\n";
    fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    fs::write(
        kb_dir.join("doc.md"),
        "---\nid: doc\ntitle: Checklist\ntype: note\n---\nChecklist body.\n",
    )
    .unwrap();
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    let mut index = SqliteIndex::open_in_memory().unwrap();
    index
        .sync_kb(&KbDiskSource {
            kb_name: "unemb",
            root_dir: &kb_dir,
            schema: &schema,
            schema_raw: yaml,
        })
        .unwrap();

    let emb = FixedEmbedder::new();
    let planner = QueryPlanner::new(FtsSearchBackend);
    let scope = ReadScope::from_kbs(["unemb".to_owned()]);
    let sem_ctx = SemanticQueryContext {
        embedder: Some(&emb),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };
    let schemas = BTreeMap::from([("unemb", &schema)]);
    let ctx = QueryExecCtx {
        index: &index,
        library_name: "lib",
        scope: &scope,
        semantic_ctx: &sem_ctx,
        schemas: Some(&schemas),
    };

    for mode in [SearchMode::Semantic, SearchMode::Hybrid] {
        let req = QueryRequest {
            text: Some("Checklist".to_owned()),
            mode,
            min_score: Some(0.20),
            ..QueryRequest::default()
        };
        let out = planner.execute(&ctx, &req).unwrap();
        assert!(
            !out.filters_applied
                .iter()
                .any(|f| f.starts_with("min_score=")),
            "mode={mode:?} should not report min_score in filters_applied: {:?}",
            out.filters_applied
        );
        assert!(
            out.filters_dropped
                .iter()
                .any(|f| f == "min_score (ignored: degraded to lexical)"),
            "mode={mode:?} should report min_score dropped: {:?}",
            out.filters_dropped
        );
    }
}
