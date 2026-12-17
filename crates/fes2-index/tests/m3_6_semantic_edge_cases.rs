#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_index::{
    chunk_entry_passages, dot_product, dot_product_le_bytes, extract_passage_snippet,
    f32_slice_to_le_bytes, l2_normalize, DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS,
};
#[cfg(feature = "semantic")]
use fes2_index::{
    find_unembedded_kbs, is_production_embedder_initialized, is_production_reranker_initialized,
    search_cosine_chunks, sync_kb_embeddings, Embedder, HashEmbedder, KbDiskSource, QueryPlanner,
    RerankScore, Reranker, SemanticQueryContext, SqliteIndex, DEFAULT_TAU_COS,
};
#[cfg(feature = "semantic")]
use fes2_model::{
    render_init_kb_yaml, EpistemicState, FesError, InitTemplate, KbSchema, MatchVerdict,
    MetaAnchorTarget, MetaKind, QueryRequest, ReadScope, SearchMode, WhereClause, WhereOperator,
};
#[cfg(feature = "semantic")]
use fes2_patch::{compute_target_hash, create_entry_markdown, parse_entry_lenient, NewEntrySpec};
#[cfg(feature = "semantic")]
use serde_json::json;
#[cfg(feature = "semantic")]
use std::collections::BTreeMap;
#[cfg(feature = "semantic")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(feature = "semantic")]
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct PanicTrapEmbedder {
    calls: AtomicUsize,
}

#[cfg(feature = "semantic")]
impl PanicTrapEmbedder {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

#[cfg(feature = "semantic")]
impl Embedder for PanicTrapEmbedder {
    fn model_id(&self) -> &str {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::model_id must not be called");
    }

    fn dim(&self) -> usize {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::dim must not be called");
    }

    fn embed_passages(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::embed_passages must not be called");
    }

    fn embed_query(&self, _text: &str) -> Result<Vec<f32>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::embed_query must not be called");
    }
}

#[cfg(feature = "semantic")]
struct PanicTrapReranker {
    calls: AtomicUsize,
}

#[cfg(feature = "semantic")]
impl PanicTrapReranker {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

#[cfg(feature = "semantic")]
impl Reranker for PanicTrapReranker {
    fn model_id(&self) -> &str {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapReranker::model_id must not be called");
    }

    fn rerank(&self, _query: &str, _documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapReranker::rerank must not be called");
    }
}

#[cfg(feature = "semantic")]
struct NeedleVectorEmbedder {
    model_id: String,
    map: BTreeMap<String, Vec<f32>>,
    zero_needle: Option<String>,
}

#[cfg(feature = "semantic")]
impl NeedleVectorEmbedder {
    fn new(model_id: &str) -> Self {
        Self {
            model_id: model_id.to_owned(),
            map: BTreeMap::new(),
            zero_needle: None,
        }
    }

    fn insert(&mut self, needle: &str, mut vec: Vec<f32>) {
        l2_normalize(&mut vec);
        self.map.insert(needle.to_owned(), vec);
    }

    fn encode(&self, text: &str) -> Vec<f32> {
        if let Some(zn) = &self.zero_needle {
            if text.contains(zn.as_str()) {
                return vec![0.0, 0.0, 0.0, 0.0];
            }
        }
        for (needle, v) in &self.map {
            if text.contains(needle) {
                return v.clone();
            }
        }
        vec![0.0, 0.0, 0.0, 1.0]
    }
}

#[cfg(feature = "semantic")]
impl Embedder for NeedleVectorEmbedder {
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

#[test]
fn unicode_cjk_emoji_chunking_offsets_and_snippet_safety() {
    let unit_a = "金融債券監査報告 café naïve 🚀📊 ";
    let unit_b = "地方自治体インフラ起債分析 résumé 🔬✨ ";
    let para_a = unit_a.repeat(32);
    let para_b = unit_b.repeat(24);
    let deep_marker = "特別起債引受覚書 municipal_bond_cjk_deep_anchor";
    let body = format!("  {para_a}\n\n{para_b}\n\n{deep_marker} {unit_b} ");

    let chunks = chunk_entry_passages(
        "fin",
        "note",
        "多言語テスト 🚀",
        Some("Cjk & Emoji"),
        &body,
        (DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS),
    );
    assert!(
        chunks.len() >= 3,
        "expected >= 3 chunks for multi-byte body, got {}",
        chunks.len()
    );

    let body_chars: Vec<char> = body.chars().collect();
    for (idx, ch) in chunks.iter().enumerate() {
        assert_eq!(ch.chunk_index, idx);
        assert!(ch.char_start < ch.char_end);
        assert!(ch.char_end <= body_chars.len());
        let expected_slice: String = body_chars[ch.char_start..ch.char_end].iter().collect();
        assert!(ch.text.ends_with(&expected_slice));
        assert!(ch.text.chars().count() <= DEFAULT_CHUNK_MAX_CHARS);
        if idx > 0 {
            assert!(
                ch.char_start < chunks[idx - 1].char_end,
                "chunk {idx} should overlap previous chunk"
            );
        }
        let snip =
            extract_passage_snippet(&body, ch.char_start, ch.char_end).expect("valid char snippet");
        assert!(!snip.is_empty());
    }

    assert!(extract_passage_snippet(&body, 0, 0).is_none());
    assert!(extract_passage_snippet(&body, 12, 12).is_none());
    assert!(extract_passage_snippet(&body, 20, 5).is_none());
    let past_end = extract_passage_snippet(
        &body,
        body_chars.len().saturating_sub(15),
        body_chars.len() + 999,
    );
    assert!(past_end.is_some());

    #[cfg(feature = "semantic")]
    assert_cjk_deep_passage_semantic_query(&body, chunks.len());
}

#[cfg(feature = "semantic")]
fn assert_cjk_deep_passage_semantic_query(body: &str, expected_chunks: usize) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("fin");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = render_init_kb_yaml("fin", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
    std::fs::write(
        kb_dir.join("multi-byte.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "multi-byte",
            title: "多言語テスト 🚀",
            entry_type: "note",
            summary: Some("Cjk & Emoji"),
            tags: &[],
            fields: &BTreeMap::new(),
            body,
        }),
    )
    .unwrap();

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "fin",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })
    .unwrap();

    let emb = HashEmbedder::default();
    let stats = sync_kb_embeddings(&mut idx, &["fin".to_owned()], &emb).unwrap();
    assert_eq!(stats.entries_embedded, 1);
    assert_eq!(stats.chunks_embedded, expected_chunks);

    let out = QueryPlanner::default()
        .execute_query_with_semantic(
            &idx,
            "lib",
            &ReadScope::from_kbs(["fin"]),
            &QueryRequest {
                text: Some("municipal_bond_cjk_deep_anchor".into()),
                mode: SearchMode::Semantic,
                ..QueryRequest::default()
            },
            &SemanticQueryContext {
                embedder: Some(&emb),
                reranker: None,
                tau_cos: DEFAULT_TAU_COS,
            },
        )
        .unwrap();
    assert_eq!(out.total, 1);
    let snip = out.hits[0].snippet.as_deref().unwrap();
    assert!(
        snip.contains("municipal_bond_cjk_deep_anchor"),
        "expected deep multi-byte snippet, got: {snip}"
    );
}

#[test]
fn l2_normalize_zero_and_sub_epsilon_safety() {
    let mut zeros = vec![0.0_f32; 8];
    l2_normalize(&mut zeros);
    assert!(zeros.iter().all(|v| *v == 0.0 && v.is_finite()));
    assert_eq!(dot_product(&zeros, &zeros), 0.0);

    let mut sub_eps = vec![1e-20_f32; 4];
    l2_normalize(&mut sub_eps);
    assert!(sub_eps.iter().all(|v| v.is_finite()));

    let empty_blob = f32_slice_to_le_bytes(&zeros);
    assert_eq!(dot_product_le_bytes(&zeros, &empty_blob), Some(0.0));
}

#[cfg(feature = "semantic")]
#[test]
fn zero_degenerate_vectors_and_model_switch_prunes_stale_chunks() {
    let emb = HashEmbedder::default();
    let empty_vec = emb.embed_query("").unwrap();
    assert_eq!(empty_vec.len(), emb.dim());
    assert!(empty_vec.iter().all(|v| *v == 0.0 && v.is_finite()));
    let punct_vec = emb.embed_query("--- !!! ???").unwrap();
    assert!(punct_vec.iter().all(|v| *v == 0.0 && v.is_finite()));
    let empty_blob = f32_slice_to_le_bytes(&empty_vec);
    assert_eq!(dot_product_le_bytes(&empty_vec, &empty_blob), Some(0.0));

    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("alpha");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = render_init_kb_yaml("alpha", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();

    let long_body = "Municipal conduit bond disclosure. ".repeat(35);
    std::fs::write(
        kb_dir.join("doc-long.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-long",
            title: "Long Bond Disclosure",
            entry_type: "note",
            summary: None,
            tags: &[],
            fields: &BTreeMap::new(),
            body: &long_body,
        }),
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("doc-zero.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-zero",
            title: "Zero Vector Entry",
            entry_type: "note",
            summary: None,
            tags: &[],
            fields: &BTreeMap::new(),
            body: "zero_vector_marker payload",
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

    let mut model_a = NeedleVectorEmbedder::new("model-a");
    model_a.zero_needle = Some("zero_vector_marker".into());
    model_a.insert("Municipal conduit", vec![1.0, 0.0, 0.0, 0.0]);
    model_a.insert("query_bond", vec![1.0, 0.0, 0.0, 0.0]);

    let st_a = sync_kb_embeddings(&mut idx, &["alpha".to_owned()], &model_a).unwrap();
    assert_eq!(st_a.entries_embedded, 2);
    assert!(st_a.chunks_embedded >= 3);

    let q_vec = model_a.embed_query("query_bond").unwrap();
    let hits_a = search_cosine_chunks(&idx, &["alpha".to_owned()], "model-a", &q_vec).unwrap();
    assert_eq!(hits_a.len(), 2);
    assert!(hits_a.iter().all(|h| h.cos_sim.is_finite()));
    assert!(hits_a.iter().any(|h| h.cos_sim == 0.0));

    let mut model_b = NeedleVectorEmbedder::new("model-b");
    model_b.insert("Municipal conduit", vec![0.0, 1.0, 0.0, 0.0]);
    model_b.insert("query_bond", vec![0.0, 1.0, 0.0, 0.0]);
    assert_model_switch_pruned(&mut idx, &model_b, st_a.chunks_embedded);
}

#[cfg(feature = "semantic")]
fn assert_model_switch_pruned(
    idx: &mut SqliteIndex,
    model_b: &NeedleVectorEmbedder,
    prev_chunks: usize,
) {
    let st_b = sync_kb_embeddings(idx, &["alpha".to_owned()], model_b).unwrap();
    assert_eq!(st_b.entries_embedded, 2);
    assert_eq!(st_b.chunks_pruned, prev_chunks);
    assert_eq!(st_b.chunks_embedded, prev_chunks);

    let conn = idx.connection();
    let count_a: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM idx_vec_chunk WHERE kb = 'alpha' AND model_id = 'model-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let count_b: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM idx_vec_chunk WHERE kb = 'alpha' AND model_id = 'model-b'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count_a, 0, "stale model-a rows must be pruned");
    assert_eq!(count_b, i64::try_from(st_b.chunks_embedded).unwrap());
    assert!(find_unembedded_kbs(idx, &["alpha".to_owned()], "model-b")
        .unwrap()
        .is_empty());
}

#[cfg(feature = "semantic")]
#[test]
fn filtered_semantic_surfaces_lower_hit_and_blank_query_skips_embedder() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("alpha");
    std::fs::create_dir_all(kb_dir.join(".kb").join("meta")).unwrap();
    let kb_yaml = render_init_kb_yaml("alpha", InitTemplate::Research);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();

    let mut f_open = BTreeMap::new();
    f_open.insert("status".into(), json!("open"));
    let mut f_done = BTreeMap::new();
    f_done.insert("status".into(), json!("done"));

    std::fs::write(
        kb_dir.join("top-wrong-type.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "top-wrong-type",
            title: "Top Wrong Type",
            entry_type: "note",
            summary: None,
            tags: &[],
            fields: &f_open,
            body: "needle_top_note",
        }),
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("mid-wrong-where.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "mid-wrong-where",
            title: "Mid Wrong Where",
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &f_done,
            body: "needle_mid_done",
        }),
    )
    .unwrap();
    let lower_md = create_entry_markdown(&NewEntrySpec {
        id: "lower-match",
        title: "Lower Matching Verified Claim",
        entry_type: "claim",
        summary: None,
        tags: &[],
        fields: &f_open,
        body: "needle_lower_match",
    });
    std::fs::write(kb_dir.join("lower-match.md"), &lower_md).unwrap();

    let parsed_lower = parse_entry_lenient(&lower_md, "lower-match").unwrap();
    let v_hash = compute_target_hash(&parsed_lower, &MetaAnchorTarget::Entry, None).unwrap();
    let verif_line = json!({
        "id": "m-ver-1",
        "ts": "2026-12-16T00:00:00Z",
        "author": "auditor",
        "kind": MetaKind::Verification,
        "target": "entry",
        "value_hash": v_hash,
        "source_ref": "docket-2026-01",
        "verdict": "verified",
        "note": "Primary docket verified",
        "data": { "source_tier": "1A" }
    });
    std::fs::write(
        kb_dir.join(".kb").join("meta").join("lower-match.jsonl"),
        format!("{verif_line}\n"),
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
    assert_filtered_and_blank_semantic_queries(&mut idx);
}

#[cfg(feature = "semantic")]
fn assert_filtered_and_blank_semantic_queries(idx: &mut SqliteIndex) {
    let mut emb = NeedleVectorEmbedder::new("needle-4d");
    emb.insert("q_all", vec![1.0, 0.0, 0.0, 0.0]);
    emb.insert("needle_top_note", vec![0.98, 0.199, 0.0, 0.0]);
    emb.insert("needle_mid_done", vec![0.88, 0.475, 0.0, 0.0]);
    emb.insert("needle_lower_match", vec![0.72, 0.694, 0.0, 0.0]);
    sync_kb_embeddings(idx, &["alpha".to_owned()], &emb).unwrap();

    let scope = ReadScope::from_kbs(["alpha"]);
    let ctx = SemanticQueryContext {
        embedder: Some(&emb),
        reranker: None,
        tau_cos: DEFAULT_TAU_COS,
    };

    let filtered = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("q_all".into()),
                mode: SearchMode::Semantic,
                entry_types: vec!["claim".into()],
                where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "open")],
                epistemic_filter: Some(EpistemicState::Verified),
                ..QueryRequest::default()
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.hits[0].id, "lower-match");
    assert_eq!(filtered.match_verdict, MatchVerdict::Strong);

    let empty_filtered = QueryPlanner::default()
        .execute_query_with_semantic(
            idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("q_all".into()),
                mode: SearchMode::Hybrid,
                where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "nonexistent")],
                ..QueryRequest::default()
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(empty_filtered.total, 0);
    assert_eq!(empty_filtered.match_verdict, MatchVerdict::None);

    let trap_emb = PanicTrapEmbedder::new();
    let trap_rr = PanicTrapReranker::new();
    let trap_ctx = SemanticQueryContext {
        embedder: Some(&trap_emb),
        reranker: Some(&trap_rr),
        tau_cos: DEFAULT_TAU_COS,
    };
    for mode in [SearchMode::Semantic, SearchMode::Hybrid] {
        for blank in [None, Some(String::new()), Some("   \t\n ".to_owned())] {
            let out = QueryPlanner::default()
                .execute_query_with_semantic(
                    idx,
                    "lib",
                    &scope,
                    &QueryRequest {
                        text: blank,
                        mode,
                        rerank: true,
                        ..QueryRequest::default()
                    },
                    &trap_ctx,
                )
                .unwrap();
            assert_eq!(out.total, 3);
            assert_eq!(out.match_verdict, MatchVerdict::Filtered);
            assert!(!out.match_basis.iter().any(|b| b == "semantic_cosine"));
            assert!(!out.match_basis.iter().any(|b| b == "cross_encoder_rerank"));
        }
    }
    assert_eq!(trap_emb.calls.load(Ordering::SeqCst), 0);
    assert_eq!(trap_rr.calls.load(Ordering::SeqCst), 0);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}
