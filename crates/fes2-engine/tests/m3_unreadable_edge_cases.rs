// Every test here exercises Unix file permissions.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, EpistemicState, ErrorCode, GetRequest, InitRequest, InitTemplate,
    LintRequest, MetaAppendRequest, MetaKind, OrientRequest, Outcome, Principal, QueryRequest,
    Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
struct ChmodRestoreGuard {
    paths: Vec<(PathBuf, u32)>,
}

#[cfg(unix)]
impl ChmodRestoreGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn lock_dir(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), 0o755));
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for ChmodRestoreGuard {
    fn drop(&mut self) {
        for (path, mode) in self.paths.iter().rev() {
            if path.exists() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode));
            }
        }
    }
}

fn seed_two_kb_workspace(root: &Path, cache_dir: &Path) -> Engine {
    for kb in ["alpha", "beta"] {
        let dir = root.join(kb);
        Engine::new(&dir)
            .with_cache_dir(cache_dir)
            .execute(Request::Init(InitRequest {
                dir,
                name: Some(kb.into()),
                template: InitTemplate::Notes,
            }))
            .unwrap();
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();

    let lib_eng = Engine::new(root).with_cache_dir(cache_dir);
    lib_eng
        .execute(Request::Create(CreateRequest {
            kb: Some("beta".into()),
            entry_type: "claim".into(),
            id: Some("b-1".into()),
            title: "Beta Cached Note".into(),
            summary: Some("Cached summary".into()),
            tags: vec!["cached".into()],
            fields: BTreeMap::from([("status".into(), json!("hypothesis"))]),
            body: "# Overview\n\nLine one.\nLine two. ^blk1\n".into(),
            dry_run: false,
        }))
        .unwrap();
    lib_eng
        .execute(Request::Create(CreateRequest {
            kb: Some("alpha".into()),
            entry_type: "note".into(),
            id: Some("a-1".into()),
            title: "Alpha Linking Note".into(),
            summary: None,
            tags: vec!["readable".into()],
            fields: BTreeMap::from([("depends_on".into(), json!(["beta:b-1"]))]),
            body: "Alpha references [[beta:b-1]].\n".into(),
            dry_run: false,
        }))
        .unwrap();
    lib_eng
}

struct AlphaOnlyAuthorizer;

impl Authorizer for AlphaOnlyAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "alpha" && cap == Capability::Read,
            _ => false,
        }
    }
}

#[cfg(unix)]
#[test]
fn authz_read_scope_isolates_unreadable_kbs_and_from_index_access() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let root = tmp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let _ = seed_two_kb_workspace(&root, &cache_dir);

    let auth: Arc<dyn Authorizer> = Arc::new(AlphaOnlyAuthorizer);
    let eng = Engine::new(&root)
        .with_cache_dir(&cache_dir)
        .with_authorizer(auth);
    let admin = Principal::local("admin");
    let reader = Principal::token("reader-agent");

    eng.execute_as(&admin, Request::Health).unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    // Restricted unreadable KB `beta` must NOT leak into `unreadable_kbs` or `not_searched`
    let Outcome::Health(h) = eng.execute_as(&reader, Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(h.kbs, vec!["alpha"]);
    assert!(h.unreadable_kbs.is_empty());

    let Outcome::Query(q) = eng
        .execute_as(
            &reader,
            Request::Query(QueryRequest {
                text: Some("Cached".into()),
                ..QueryRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert!(q.unreadable_kbs.is_empty());
    assert!(q.not_searched.is_empty());
    assert_eq!(q.total, 0);

    let Outcome::Lint(l) = eng
        .execute_as(&reader, Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(l.unreadable_kbs.is_empty());

    let Outcome::Orient(lib_o) = eng
        .execute_as(
            &reader,
            Request::Orient(OrientRequest {
                from_index: true,
                ..OrientRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(!lib_o.from_index);
    assert!(lib_o.unreadable_kbs.is_empty());
    assert_eq!(lib_o.kbs.len(), 1);
    assert_eq!(lib_o.kbs[0].kb, "alpha");

    // --from-index get/orient on restricted unreadable KB must deny/hide without path leaks
    assert_restricted_kb_hidden_from_index(&eng, &reader);

    // Locking alpha as well: reader sees ONLY alpha in unreadable_kbs and --from-index orient
    guard.lock_dir(&root.join("alpha"));
    let Outcome::Health(h_all) = eng.execute_as(&reader, Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(h_all.unreadable_kbs.len(), 1);
    assert_eq!(h_all.unreadable_kbs[0].kb, "alpha");

    let Outcome::Orient(o_all) = eng
        .execute_as(
            &reader,
            Request::Orient(OrientRequest {
                from_index: true,
                ..OrientRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(o_all.from_index);
    assert_eq!(o_all.kbs.len(), 1);
    assert_eq!(o_all.kbs[0].kb, "alpha");
    assert_eq!(o_all.unreadable_kbs.len(), 1);
    assert_eq!(o_all.unreadable_kbs[0].kb, "alpha");
}

#[cfg(unix)]
fn assert_restricted_kb_hidden_from_index(eng: &Engine, reader: &Principal) {
    let err_qualified = eng
        .execute_as(
            reader,
            Request::Get(GetRequest {
                id: "beta:b-1".into(),
                from_index: true,
                ..GetRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_qualified.code, ErrorCode::PermissionDenied);
    assert!(!err_qualified.message.contains("ws/beta"));

    let err_unqualified = eng
        .execute_as(
            reader,
            Request::Get(GetRequest {
                id: "b-1".into(),
                from_index: true,
                ..GetRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_unqualified.code, ErrorCode::NotFound);
    assert!(!err_unqualified.message.contains("beta"));

    let err_orient = eng
        .execute_as(
            reader,
            Request::Orient(OrientRequest {
                id: Some("beta:b-1".into()),
                from_index: true,
                ..OrientRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_orient.code, ErrorCode::PermissionDenied);
    assert!(!err_orient.message.contains("ws/beta"));
    assert!(err_orient.suggestion().is_none());

    let err_orient_unqual = eng
        .execute_as(
            reader,
            Request::Orient(OrientRequest {
                id: Some("b-1".into()),
                from_index: true,
                ..OrientRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_orient_unqual.code, ErrorCode::NotFound);
    assert!(!err_orient_unqual.message.contains("beta"));

    let alpha_out = eng
        .execute_as(
            reader,
            Request::Orient(OrientRequest {
                id: Some("alpha:a-1".into()),
                from_index: true,
                ..OrientRequest::default()
            }),
        )
        .unwrap();
    assert!(matches!(alpha_out, Outcome::Orient(_)));
    if let Outcome::Orient(alpha_o) = alpha_out {
        assert!(alpha_o.unreadable_kbs.is_empty());
        assert!(!alpha_o.sections.contains_key("outgoing_links"));
    }
}

#[cfg(unix)]
#[test]
fn trust_violation_and_invalid_kb_yaml_remain_strictly_fail_closed() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let outside = tmp.path().join("outside-kb");
    Engine::new(&outside)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: outside.clone(),
            name: Some("outside".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();

    // Outside KB, chmod 000 outside KB, and escaping symlink all fail with LibraryTrustViolation
    let clone_ws = tmp.path().join("clone");
    std::fs::create_dir_all(&clone_ws).unwrap();
    std::fs::write(
        clone_ws.join(".fes2-library.toml"),
        "library = \"evil\"\n[kbs]\nescape = \"../outside-kb\"\n",
    )
    .unwrap();
    let evil_eng = Engine::new(&clone_ws).with_cache_dir(&cache_dir);
    assert_eq!(
        evil_eng.execute(Request::Health).unwrap_err().code,
        ErrorCode::LibraryTrustViolation
    );

    {
        let mut guard = ChmodRestoreGuard::new();
        guard.lock_dir(&outside);
        assert_eq!(
            evil_eng.execute(Request::Health).unwrap_err().code,
            ErrorCode::LibraryTrustViolation
        );
    }

    std::os::unix::fs::symlink(&outside, clone_ws.join("sym-escape")).unwrap();
    std::fs::write(
        clone_ws.join(".fes2-library.toml"),
        "library = \"evil\"\n[kbs]\nescape = \"sym-escape\"\n",
    )
    .unwrap();
    assert_eq!(
        evil_eng.execute(Request::Health).unwrap_err().code,
        ErrorCode::LibraryTrustViolation
    );

    // Invalid kb.yaml in one KB of a multi-KB library fails closed with SchemaMismatch
    let ws = tmp.path().join("schema-ws");
    std::fs::create_dir_all(&ws).unwrap();
    let _ = seed_two_kb_workspace(&ws, &cache_dir);
    std::fs::write(
        ws.join("beta/kb.yaml"),
        "version: 99\nname: beta\ntypes: {}\n",
    )
    .unwrap();
    let schema_eng = Engine::new(&ws).with_cache_dir(&cache_dir);
    for req in [
        Request::Health,
        Request::Orient(OrientRequest::default()),
        Request::Query(QueryRequest::default()),
        Request::Lint(LintRequest::default()),
    ] {
        assert_eq!(
            schema_eng.execute(req).unwrap_err().code,
            ErrorCode::SchemaMismatch
        );
    }
}

#[cfg(unix)]
#[test]
fn all_kbs_unreadable_cold_copy_zero_leak_and_get_many_from_index() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let cold_cache_dir = tmp.path().join("cold-cache");
    let root = tmp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let lib_eng = seed_two_kb_workspace(&root, &cache_dir);

    lib_eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: Some("beta".into()),
            id: "b-1".into(),
            author: "tester".into(),
            kind: MetaKind::WorkLog,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "SENSITIVE-WORKLOG-NOTE".into(),
        }))
        .unwrap();
    lib_eng.execute(Request::Health).unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("alpha"));
    guard.lock_dir(&root.join("beta"));

    // All-KBs-unreadable behavior across health, query, orient, lint
    let Outcome::Health(h) = lib_eng.execute(Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert!(h.kbs.is_empty());
    assert_eq!(h.total_entries, 0);
    assert_eq!(h.unreadable_kbs.len(), 2);

    let Outcome::Query(q) = lib_eng
        .execute(Request::Query(QueryRequest::default()))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert!(q.searched.is_empty());
    assert_eq!(q.not_searched, vec!["alpha", "beta"]);
    assert_eq!(q.total, 0);
    assert!(q.hits.is_empty());
    assert_eq!(q.unreadable_kbs.len(), 2);

    let Outcome::Orient(o_plain) = lib_eng
        .execute(Request::Orient(OrientRequest::default()))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(!o_plain.from_index);
    assert!(o_plain.kbs.is_empty());
    assert_eq!(o_plain.unreadable_kbs.len(), 2);

    let Outcome::Orient(o_idx) = lib_eng
        .execute(Request::Orient(OrientRequest {
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(o_idx.from_index);
    assert_eq!(o_idx.kbs.len(), 2);
    assert_eq!(o_idx.unreadable_kbs.len(), 2);

    let Outcome::Lint(l) = lib_eng
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(l.checked_entries, 0);
    assert_eq!(l.error_count, 0);
    assert_eq!(l.unreadable_kbs.len(), 2);

    assert_get_many_and_cold_copy_from_index(&lib_eng, &root, &cold_cache_dir);
}

#[cfg(unix)]
fn assert_get_many_and_cold_copy_from_index(lib_eng: &Engine, root: &Path, cold_cache_dir: &Path) {
    let err_unqual = lib_eng
        .execute(Request::Get(GetRequest {
            id: "a-1".into(),
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_unqual.code, ErrorCode::NotFound);
    assert!(err_unqual
        .suggestion()
        .is_some_and(|s| s.contains("--from-index")));

    // Batch GetMany with from_index=true and missing-from-index errors (warm & cold cache)
    let batch_out = lib_eng
        .execute(Request::GetMany(vec![
            GetRequest {
                id: "alpha:a-1".into(),
                from_index: true,
                ..GetRequest::default()
            },
            GetRequest {
                id: "beta:b-1".into(),
                from_index: true,
                ..GetRequest::default()
            },
        ]))
        .unwrap();
    assert!(matches!(batch_out, Outcome::Entries(_)));
    if let Outcome::Entries(batch) = batch_out {
        assert_eq!(batch.len(), 2);
        assert!(batch.iter().all(|e| e.from_index));
    }

    let err_missing_idx = lib_eng
        .execute(Request::Get(GetRequest {
            id: "beta:missing-id".into(),
            from_index: true,
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_missing_idx.code, ErrorCode::NotFound);

    let cold_eng = Engine::new(root).with_cache_dir(cold_cache_dir);
    assert_eq!(
        cold_eng
            .execute(Request::Get(GetRequest {
                id: "beta:b-1".into(),
                from_index: true,
                ..GetRequest::default()
            }))
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );

    // orient --from-index --cold-copy strips fields, meta_tail, epistemic state, and sections
    let cold_out = lib_eng
        .execute(Request::Orient(OrientRequest {
            id: Some("beta:b-1".into()),
            from_index: true,
            cold_copy: true,
            ..OrientRequest::default()
        }))
        .unwrap();
    assert!(matches!(cold_out, Outcome::Orient(_)));
    if let Outcome::Orient(cold) = cold_out {
        assert!(cold.from_index);
        assert!(cold.cold_copy);
        assert!(cold.sections.is_empty());
        let focal = cold.focal_entry.unwrap();
        assert!(focal.from_index);
        assert!(focal.fields.is_empty());
        assert!(focal.meta_tail.is_empty());
        assert!(focal.meta_tail_omitted.is_empty());
        assert_eq!(focal.epistemic.state, EpistemicState::Unverified);
        assert_eq!(focal.epistemic.verified_anchors, 0);
        assert!(focal.epistemic.supported_by.is_empty());
    }
}
