#![allow(clippy::unwrap_used, clippy::panic)]

#[cfg(all(feature = "semantic", unix))]
mod m3_6_engine_semantic_unreadable;

#[cfg(feature = "semantic")]
use fes2_engine::Authorizer;
use fes2_engine::Engine;
#[cfg(feature = "semantic")]
use fes2_index::{
    is_production_embedder_initialized, is_production_reranker_initialized, Embedder, HashEmbedder,
    HashReranker, RerankScore, Reranker,
};
#[cfg(feature = "semantic")]
use fes2_model::{
    render_init_kb_yaml, Capability, CreateRequest, ErrorCode, FesError, GetRequest, InitTemplate,
    MatchVerdict, MetaAppendRequest, MetaKind, NeighborsRequest, OrientRequest, Outcome, PatchOp,
    PatchRequest, Principal, QueryRequest, QueueBoardRequest, QueueClaimRequest, QueueReadyRequest,
    QueueReleaseRequest, Request, SearchMode,
};
#[cfg(not(feature = "semantic"))]
use fes2_model::{render_init_kb_yaml, ErrorCode, InitTemplate, QueryRequest, Request, SearchMode};
#[cfg(feature = "semantic")]
use serde_json::json;
#[cfg(feature = "semantic")]
use std::collections::BTreeMap;
#[cfg(feature = "semantic")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(feature = "semantic")]
use std::sync::Arc;
use tempfile::TempDir;

#[cfg(feature = "semantic")]
struct DenySecretAuthorizer;

#[cfg(feature = "semantic")]
impl Authorizer for DenySecretAuthorizer {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb != "secret"
    }
}

#[cfg(feature = "semantic")]
struct PanicTrapEmbedder {
    calls: Arc<AtomicUsize>,
}

#[cfg(feature = "semantic")]
impl Embedder for PanicTrapEmbedder {
    fn model_id(&self) -> &str {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::model_id must not be called on non-semantic ops");
    }

    fn dim(&self) -> usize {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::dim must not be called on non-semantic ops");
    }

    fn embed_passages(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::embed_passages must not be called on non-semantic ops");
    }

    fn embed_query(&self, _text: &str) -> Result<Vec<f32>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapEmbedder::embed_query must not be called on non-semantic ops");
    }
}

#[cfg(feature = "semantic")]
struct PanicTrapReranker {
    calls: Arc<AtomicUsize>,
}

#[cfg(feature = "semantic")]
impl Reranker for PanicTrapReranker {
    fn model_id(&self) -> &str {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapReranker::model_id must not be called on non-semantic ops");
    }

    fn rerank(&self, _query: &str, _documents: &[&str]) -> Result<Vec<RerankScore>, FesError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("PanicTrapReranker::rerank must not be called on non-semantic ops");
    }
}

fn setup_alpha_secret_workspace() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    let alpha = root.join("alpha");
    let secret = root.join("secret");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&secret).unwrap();

    std::fs::write(
        alpha.join("kb.yaml"),
        render_init_kb_yaml("alpha", InitTemplate::Research),
    )
    .unwrap();
    std::fs::write(
        secret.join("kb.yaml"),
        render_init_kb_yaml("secret", InitTemplate::Research),
    )
    .unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"iso-lib\"\n[kbs]\nalpha = \"alpha\"\nsecret = \"secret\"\n",
    )
    .unwrap();
    (tmp, cache)
}

#[cfg(not(feature = "semantic"))]
#[test]
fn engine_no_default_features_refuses_hybrid_rerank_and_embed() {
    let (tmp, cache) = setup_alpha_secret_workspace();
    let eng = Engine::new(tmp.path()).with_cache_dir(&cache);
    for req in [
        Request::Query(QueryRequest {
            text: Some("ledger".into()),
            mode: SearchMode::Hybrid,
            rerank: true,
            ..QueryRequest::default()
        }),
        Request::Query(QueryRequest {
            text: Some("ledger".into()),
            mode: SearchMode::Lexical,
            rerank: true,
            ..QueryRequest::default()
        }),
        Request::Sync {
            kb: None,
            embed: true,
        },
    ] {
        let err = eng.execute(req).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.suggestion().is_some());
    }
}

#[cfg(feature = "semantic")]
fn seed_alpha_and_secret(eng: &Engine) {
    let mut open_fields = BTreeMap::new();
    open_fields.insert("status".into(), json!("unverified"));

    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "claim".into(),
        id: Some("a-1".into()),
        title: "Quantum ledger settlement".into(),
        summary: Some("Public settlement note".into()),
        tags: vec!["ledger".into()],
        fields: open_fields.clone(),
        body: "Public quantum ledger settlement throughput study.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: Some("alpha".into()),
        entry_type: "claim".into(),
        id: Some("a-2".into()),
        title: "Secondary bond appendix".into(),
        summary: None,
        tags: vec![],
        fields: open_fields.clone(),
        body: "Routine municipal bond appendix.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: Some("secret".into()),
        entry_type: "claim".into(),
        id: Some("s-1".into()),
        title: "Confidential quantum ledger oracle".into(),
        summary: Some("Restricted dossier".into()),
        tags: vec!["ledger".into()],
        fields: open_fields,
        body: "CONFIDENTIAL_SECRET_PAYLOAD quantum ledger settlement secret key.".into(),
        dry_run: false,
    }))
    .unwrap();
}

#[cfg(feature = "semantic")]
#[test]
fn strict_read_scope_isolation_across_semantic_hybrid_rerank_and_sync_embed() {
    let (tmp, cache) = setup_alpha_secret_workspace();
    let admin_eng = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .with_embedder(Arc::new(HashEmbedder::default()))
        .with_reranker(Arc::new(HashReranker));
    seed_alpha_and_secret(&admin_eng);

    let Outcome::Sync(admin_sync) = admin_eng
        .execute(Request::Sync {
            kb: None,
            embed: true,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(admin_sync.entries_embedded, 3);

    let restricted_eng = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(DenySecretAuthorizer))
        .with_embedder(Arc::new(HashEmbedder::default()))
        .with_reranker(Arc::new(HashReranker));
    let actor = Principal::token("restricted-reader");

    for (mode, rerank) in [
        (SearchMode::Semantic, false),
        (SearchMode::Semantic, true),
        (SearchMode::Hybrid, false),
        (SearchMode::Hybrid, true),
    ] {
        let Outcome::Query(q) = restricted_eng
            .execute_as(
                &actor,
                Request::Query(QueryRequest {
                    text: Some("CONFIDENTIAL_SECRET_PAYLOAD quantum ledger settlement".into()),
                    mode,
                    rerank,
                    ..QueryRequest::default()
                }),
            )
            .unwrap()
        else {
            panic!("expected Query");
        };
        assert_eq!(q.searched, vec!["alpha"]);
        assert!(q.not_searched.is_empty());
        assert!(q.hits.iter().all(|h| h.kb == "alpha"));
        assert!(q.hits.iter().all(|h| !h
            .snippet
            .as_deref()
            .unwrap_or("")
            .contains("CONFIDENTIAL_SECRET_PAYLOAD")));
    }

    let perm_q = restricted_eng
        .execute_as(
            &actor,
            Request::Query(QueryRequest {
                kbs: vec!["secret".into()],
                text: Some("quantum ledger".into()),
                mode: SearchMode::Hybrid,
                rerank: true,
                ..QueryRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(perm_q.code, ErrorCode::PermissionDenied);

    assert_unembedded_secret_never_leaks_and_sync_isolated(&admin_eng, &restricted_eng, &actor);
}

#[cfg(feature = "semantic")]
fn assert_unembedded_secret_never_leaks_and_sync_isolated(
    admin_eng: &Engine,
    restricted_eng: &Engine,
    actor: &Principal,
) {
    admin_eng
        .execute(Request::Create(CreateRequest {
            kb: Some("secret".into()),
            entry_type: "claim".into(),
            id: Some("s-2".into()),
            title: "Unembedded secret item".into(),
            summary: None,
            tags: vec![],
            fields: BTreeMap::new(),
            body: "Unembedded secret payload.".into(),
            dry_run: false,
        }))
        .unwrap();

    let Outcome::Query(q_with_unemb_secret) = restricted_eng
        .execute_as(
            actor,
            Request::Query(QueryRequest {
                text: Some("quantum ledger settlement".into()),
                mode: SearchMode::Hybrid,
                rerank: true,
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert!(q_with_unemb_secret.not_searched.is_empty());
    assert_eq!(q_with_unemb_secret.match_verdict, MatchVerdict::Strong);

    let Outcome::Sync(res_sync) = restricted_eng
        .execute_as(
            actor,
            Request::Sync {
                kb: None,
                embed: true,
            },
        )
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(res_sync.kbs_synced, vec!["alpha"]);
    assert_eq!(res_sync.entries_embedded, 0);

    let perm_sync = restricted_eng
        .execute_as(
            actor,
            Request::Sync {
                kb: Some("secret".into()),
                embed: true,
            },
        )
        .unwrap_err();
    assert_eq!(perm_sync.code, ErrorCode::PermissionDenied);

    let Outcome::Query(admin_q) = admin_eng
        .execute(Request::Query(QueryRequest {
            text: Some("quantum ledger".into()),
            mode: SearchMode::Hybrid,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(admin_q.match_verdict, MatchVerdict::Weak);
    assert!(admin_q
        .not_searched
        .iter()
        .any(|s| s.contains("secret") && s.contains("1 unembedded")));
}

#[cfg(feature = "semantic")]
#[test]
fn partial_stale_embedding_honesty_caps_verdict_at_weak() {
    let (tmp, cache) = setup_alpha_secret_workspace();
    let admin = Engine::new(tmp.path()).with_cache_dir(&cache);
    seed_alpha_and_secret(&admin);
    let eng = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(DenySecretAuthorizer))
        .with_embedder(Arc::new(HashEmbedder::default()))
        .with_reranker(Arc::new(HashReranker));
    let actor = Principal::token("reader");

    eng.execute_as(
        &actor,
        Request::Sync {
            kb: Some("alpha".into()),
            embed: true,
        },
    )
    .unwrap();

    let Outcome::Query(before) = eng
        .execute_as(
            &actor,
            Request::Query(QueryRequest {
                text: Some("Public quantum ledger settlement throughput study".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(before.match_verdict, MatchVerdict::Strong);
    assert!(before.not_searched.is_empty());

    eng.execute_as(
        &actor,
        Request::Patch(PatchRequest {
            kb: Some("alpha".into()),
            id: "a-2".into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: json!("Edited without re-embedding"),
            }],
            ..Default::default()
        }),
    )
    .unwrap();

    for mode in [SearchMode::Hybrid, SearchMode::Semantic] {
        let Outcome::Query(stale_q) = eng
            .execute_as(
                &actor,
                Request::Query(QueryRequest {
                    text: Some("Public quantum ledger settlement throughput study".into()),
                    mode,
                    ..QueryRequest::default()
                }),
            )
            .unwrap()
        else {
            panic!("expected Query");
        };
        assert_eq!(stale_q.hits[0].entry_ref, "alpha:a-1");
        assert_eq!(stale_q.match_verdict, MatchVerdict::Weak);
        assert!(stale_q
            .not_searched
            .iter()
            .any(|s| s == "semantic_vectors:alpha (1 unembedded)"));
    }

    let Outcome::Sync(s2) = eng
        .execute_as(
            &actor,
            Request::Sync {
                kb: Some("alpha".into()),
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

    let Outcome::Query(after) = eng
        .execute_as(
            &actor,
            Request::Query(QueryRequest {
                text: Some("Public quantum ledger settlement throughput study".into()),
                mode: SearchMode::Hybrid,
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(after.match_verdict, MatchVerdict::Strong);
    assert!(after.not_searched.is_empty());
}

#[cfg(feature = "semantic")]
#[test]
fn non_semantic_commands_never_invoke_embedder_or_reranker_trap() {
    let (tmp, cache) = setup_alpha_secret_workspace();
    let trap_calls = Arc::new(AtomicUsize::new(0));
    let eng = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .with_embedder(Arc::new(PanicTrapEmbedder {
            calls: Arc::clone(&trap_calls),
        }))
        .with_reranker(Arc::new(PanicTrapReranker {
            calls: Arc::clone(&trap_calls),
        }));
    seed_alpha_and_secret(&eng);
    run_non_semantic_read_and_write_ops(&eng);
    run_non_semantic_queue_and_query_ops(&eng);
    assert_eq!(trap_calls.load(Ordering::SeqCst), 0);
    assert!(!is_production_embedder_initialized());
    assert!(!is_production_reranker_initialized());
}

#[cfg(feature = "semantic")]
fn run_non_semantic_read_and_write_ops(eng: &Engine) {
    eng.execute(Request::Get(GetRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::GetMany(vec![GetRequest {
        kb: Some("alpha".into()),
        id: "a-2".into(),
        ..Default::default()
    }]))
    .unwrap();
    eng.execute(Request::Orient(OrientRequest {
        kb: Some("alpha".into()),
        id: Some("a-1".into()),
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::Patch(PatchRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::Set {
            field: "summary".into(),
            value: json!("Updated without semantic trap"),
        }],
        ..Default::default()
    }))
    .unwrap();
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        author: "tester".into(),
        kind: MetaKind::Comment,
        target: "entry".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "trap check".into(),
    }))
    .unwrap();
    eng.execute(Request::Neighbors(NeighborsRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        ..Default::default()
    }))
    .unwrap();
}

#[cfg(feature = "semantic")]
fn run_non_semantic_queue_and_query_ops(eng: &Engine) {
    eng.execute(Request::QueueBoard(QueueBoardRequest { kb: None }))
        .unwrap();
    eng.execute(Request::QueueReady(QueueReadyRequest {
        kb: None,
        limit: 10,
        include_future_retest: false,
    }))
    .unwrap();
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        worker_id: "w-1".into(),
        run_id: None,
        ttl_secs: 60,
        durable: false,
    }))
    .unwrap_err();
    eng.execute(Request::QueueRelease(QueueReleaseRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        worker_id: Some("w-1".into()),
        force: false,
    }))
    .unwrap_err();
    eng.execute(Request::Health).unwrap();
    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();
    eng.execute(Request::Query(QueryRequest {
        text: Some("quantum ledger".into()),
        mode: SearchMode::Lexical,
        rerank: false,
        ..QueryRequest::default()
    }))
    .unwrap();
    eng.execute(Request::Query(QueryRequest {
        text: Some("   ".into()),
        mode: SearchMode::Hybrid,
        rerank: true,
        ..QueryRequest::default()
    }))
    .unwrap();
}
