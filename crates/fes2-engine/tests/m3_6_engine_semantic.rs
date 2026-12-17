#![allow(clippy::unwrap_used)]

#[cfg(feature = "semantic")]
use fes2_engine::Authorizer;
use fes2_engine::Engine;
use fes2_index::{is_production_embedder_initialized, is_production_reranker_initialized};
#[cfg(feature = "semantic")]
use fes2_index::{HashEmbedder, HashReranker};
#[cfg(not(feature = "semantic"))]
use fes2_model::ErrorCode;
use fes2_model::{
    render_init_kb_yaml, CreateRequest, GetRequest, InitTemplate, MatchVerdict, OrientRequest,
    Outcome, PatchOp, PatchRequest, QueryRequest, QueueReadyRequest, Request, SearchMode,
};
#[cfg(feature = "semantic")]
use fes2_model::{Capability, Principal, WhereClause, WhereOperator};
use serde_json::json;
use std::collections::BTreeMap;
#[cfg(feature = "semantic")]
use std::sync::Arc;
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct AllowOnlyAlpha;

#[cfg(feature = "semantic")]
impl Authorizer for AllowOnlyAlpha {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb == "alpha"
    }
}

fn setup_two_kb_workspace() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();

    std::fs::write(
        alpha.join("kb.yaml"),
        render_init_kb_yaml("alpha", InitTemplate::Research),
    )
    .unwrap();
    std::fs::write(
        beta.join("kb.yaml"),
        render_init_kb_yaml("beta", InitTemplate::Research),
    )
    .unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"sem-lib\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();

    let eng = Engine::new(root).with_cache_dir(&cache);
    let mut fields_open = BTreeMap::new();
    fields_open.insert("status".into(), json!("unverified"));
    let mut fields_done = BTreeMap::new();
    fields_done.insert("status".into(), json!("refuted"));

    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "claim".into(),
        id: Some("a-1".into()),
        title: "Cobalt catalyst observation".into(),
        summary: Some("Hydrogen evolution benchmark".into()),
        tags: vec!["chemistry".into()],
        fields: fields_open.clone(),
        body: "Cobalt catalyst achieves high turnover under mild conditions.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "claim".into(),
        id: Some("a-2".into()),
        title: "Archived nickel control".into(),
        summary: None,
        tags: vec!["chemistry".into()],
        fields: fields_done,
        body: "Cobalt catalyst baseline comparison.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: Some("beta".into()),
        entry_type: "claim".into(),
        id: Some("b-1".into()),
        title: "Restricted cobalt catalyst".into(),
        summary: None,
        tags: vec![],
        fields: fields_open,
        body: "Cobalt catalyst secret experiment.".into(),
        dry_run: false,
    }))
    .unwrap();

    (tmp, cache)
}

#[test]
fn non_semantic_ops_never_trigger_ml_lazy_init() {
    let (tmp, cache) = setup_two_kb_workspace();
    let eng = Engine::new(tmp.path()).with_cache_dir(&cache);

    eng.execute(Request::Get(GetRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::Orient(OrientRequest {
        kb: Some("alpha".into()),
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::QueueReady(QueueReadyRequest {
        kb: None,
        limit: 10,
        include_future_retest: false,
    }))
    .unwrap();
    eng.execute(Request::Patch(PatchRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::Set {
            field: "summary".into(),
            value: json!("Updated summary"),
        }],
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();
    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            text: Some("cobalt catalyst".into()),
            mode: SearchMode::Lexical,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.match_verdict, MatchVerdict::Strong);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}

#[cfg(not(feature = "semantic"))]
#[test]
fn engine_without_semantic_feature_refuses_embed_and_semantic_modes() {
    let (tmp, cache) = setup_two_kb_workspace();
    let eng = Engine::new(tmp.path()).with_cache_dir(&cache);

    let err_sync = eng
        .execute(Request::Sync {
            kb: None,
            embed: true,
        })
        .unwrap_err();
    assert_eq!(err_sync.code, ErrorCode::InvalidArgument);
    assert!(err_sync.suggestion().is_some());

    let err_sem = eng
        .execute(Request::Query(QueryRequest {
            text: Some("cobalt".into()),
            mode: SearchMode::Semantic,
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_sem.code, ErrorCode::InvalidArgument);
}

#[cfg(feature = "semantic")]
#[test]
fn engine_sync_embed_and_query_respect_authz_where_and_incremental_updates() {
    let (tmp, cache) = setup_two_kb_workspace();
    let eng = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(AllowOnlyAlpha))
        .with_embedder(Arc::new(HashEmbedder::default()))
        .with_reranker(Arc::new(HashReranker));

    let actor = Principal::token("reader-a");

    // 1. Before sync --embed: semantic query is capped at Weak and reports alpha unembedded (never beta)
    let Outcome::Query(before_q) = eng
        .execute_as(
            &actor,
            Request::Query(QueryRequest {
                text: Some("cobalt catalyst".into()),
                mode: SearchMode::Semantic,
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(before_q.match_verdict, MatchVerdict::Weak);
    assert!(before_q
        .not_searched
        .iter()
        .any(|s| s.contains("alpha") && s.contains("unembedded")));
    assert!(!before_q.not_searched.iter().any(|s| s.contains("beta")));

    // 2. Sync with embed=true embeds only authorized alpha (2 entries), not beta
    let Outcome::Sync(s1) = eng
        .execute_as(
            &actor,
            Request::Sync {
                kb: None,
                embed: true,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(s1.kbs_synced, vec!["alpha"]);
    assert_eq!(s1.entries_embedded, 2);
    assert_eq!(s1.chunks_embedded, 2);

    // 3. Hybrid + rerank + where filter
    let Outcome::Query(hyb) = eng
        .execute_as(
            &actor,
            Request::Query(QueryRequest {
                text: Some("cobalt catalyst".into()),
                mode: SearchMode::Hybrid,
                rerank: true,
                where_clauses: vec![WhereClause::new("status", WhereOperator::Eq, "unverified")],
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(hyb.total, 1);
    assert_eq!(hyb.hits[0].entry_ref, "alpha:a-1");
    assert_eq!(hyb.match_verdict, MatchVerdict::Strong);
    assert!(hyb.not_searched.is_empty());

    // 4. Patch a-1 -> content_hash changes -> a-1 becomes unembedded until next sync --embed
    eng.execute_as(
        &actor,
        Request::Patch(PatchRequest {
            kb: Some("alpha".into()),
            id: "a-1".into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: json!("Revised catalyst summary"),
            }],
            ..Default::default()
        }),
    )
    .unwrap();
    let Outcome::Sync(s2) = eng
        .execute_as(
            &actor,
            Request::Sync {
                kb: None,
                embed: true,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(s2.entries_embedded, 1);
    assert_eq!(s2.chunks_skipped, 1);
    assert_eq!(s2.chunks_pruned, 1);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}
