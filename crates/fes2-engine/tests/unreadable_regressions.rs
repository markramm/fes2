// Every test here exercises Unix file permissions.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, Authorizer, Engine, ScopedLibrary};
use fes2_model::{
    Capability, CreateRequest, EntryId, ErrorCode, GetRequest, InitRequest, InitTemplate,
    LintRequest, MetaAppendRequest, MetaKind, OrientRequest, Outcome, Principal, QueryRequest,
    Request,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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

    fn lock_file(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), 0o644));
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

struct ReadOnlyAuthorizer;

impl Authorizer for ReadOnlyAuthorizer {
    fn permits(&self, _principal: &Principal, _kb: &str, capability: Capability) -> bool {
        capability == Capability::Read
    }
}

fn seed_multi_kb(root: &Path, cache_dir: &Path) -> Engine {
    for kb in ["alpha", "beta", "gamma"] {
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
        "library = \"tri\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\ngamma = \"gamma\"\n",
    )
    .unwrap();
    let eng = Engine::new(root).with_cache_dir(cache_dir);
    for (kb, id, title) in [
        ("alpha", "a-1", "Alpha One"),
        ("alpha", "shared-id", "Shared In Alpha"),
        ("beta", "b-1", "Beta One"),
        ("beta", "shared-id", "Shared In Beta"),
        ("gamma", "g-1", "Gamma One"),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: Some(format!("{title} summary")),
            tags: vec!["stage3".into()],
            fields: BTreeMap::new(),
            body: format!("Body for {kb}:{id}.\n"),
            dry_run: false,
        }))
        .unwrap();
    }
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: Some("alpha".into()),
        id: "a-1".into(),
        author: "tester".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        source_ref: Some("audit.log".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "verified".into(),
    }))
    .unwrap();
    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();
    eng
}

#[cfg(unix)]
#[test]
fn orient_qualified_unreadable_and_ambiguous_ids_surface_exact_errors() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = seed_multi_kb(&root, &cache_dir);

    // Ambiguous unqualified `orient shared-id` returns InvalidArgument with candidates.
    let amb = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("shared-id".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(amb.code, ErrorCode::InvalidArgument);
    assert_eq!(
        amb.candidate_kbs(),
        &["alpha".to_owned(), "beta".to_owned()]
    );

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    // Qualified `orient beta:b-1` without --from-index returns PermissionDenied (not NotFound).
    let perm = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("beta:b-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(perm.code, ErrorCode::PermissionDenied);

    // `orient --from-index <profile> shared-id` also surfaces InvalidArgument instead of masking.
    guard.lock_dir(&root.join("alpha"));
    let prof_amb = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("nonexistent-profile".into()),
            id: Some("shared-id".into()),
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(prof_amb.code, ErrorCode::InvalidArgument);
}

#[cfg(unix)]
#[test]
fn kb_scoped_query_and_orient_exclude_unrelated_unreadable_kbs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = seed_multi_kb(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    guard.lock_dir(&root.join("gamma"));

    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            kbs: vec!["alpha".into()],
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert!(q.unreadable_kbs.is_empty());
    assert!(q.not_searched.is_empty());

    let Outcome::Orient(o_alpha) = eng
        .execute(Request::Orient(OrientRequest {
            kb: Some("alpha".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(o_alpha.unreadable_kbs.is_empty());

    let Outcome::Orient(o_beta) = eng
        .execute(Request::Orient(OrientRequest {
            kb: Some("beta".into()),
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(o_beta.from_index);
    assert_eq!(o_beta.unreadable_kbs.len(), 1);
    assert_eq!(o_beta.unreadable_kbs[0].kb, "beta");

    // `get --from-index unknownkb:foo` includes indexed unreadable KBs in candidate_kbs.
    let unk = eng
        .execute(Request::Get(GetRequest {
            id: "unknownkb:foo".into(),
            from_index: true,
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(unk.code, ErrorCode::KbNotFound);
    assert_eq!(
        unk.candidate_kbs(),
        &["alpha".to_owned(), "beta".to_owned(), "gamma".to_owned()]
    );
}

#[cfg(unix)]
#[test]
fn entry_raw_io_and_lint_degrade_on_chmod_000_files() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    let eng = seed_multi_kb(&root, &cache_dir);

    let alpha_dir = root.join("alpha");
    let entry_path = alpha_dir.join("notes").join("a-1.md");
    let meta_path = alpha_dir.join(".kb").join("meta").join(
        EntryId::parse_lenient("a-1")
            .unwrap()
            .encoded_meta_filename(),
    );
    let mut guard = ChmodRestoreGuard::new();
    guard.lock_file(&meta_path);

    let ctx = discover_library(&root, Some(&cache_dir)).unwrap();
    let alpha_handle = ctx.resolve_kb(Some("alpha")).unwrap();
    let meta_err = alpha_handle
        .read_meta_raw(&EntryId::parse_lenient("a-1").unwrap())
        .unwrap_err();
    assert_eq!(meta_err.code, ErrorCode::PermissionDenied);

    guard.lock_file(&entry_path);
    let entry_err = alpha_handle.read_entry_raw("notes/a-1.md").unwrap_err();
    assert_eq!(entry_err.code, ErrorCode::PermissionDenied);

    let Outcome::Lint(lint_res) = eng.execute(Request::Lint(LintRequest::default())).unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint_res.unreadable_kbs.len(), 1);
    assert_eq!(lint_res.unreadable_kbs[0].kb, "alpha");
    assert_eq!(
        lint_res.unreadable_kbs[0].error_code,
        ErrorCode::PermissionDenied
    );
}

#[cfg(unix)]
#[test]
fn standalone_chmod_000_root_dir_recovers_via_from_index() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("solo");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("solo".into()),
        template: InitTemplate::Notes,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("solo-note".into()),
        title: "Solo Note".into(),
        summary: Some("Solo summary".into()),
        tags: vec!["solo".into()],
        fields: BTreeMap::new(),
        body: "Cached standalone body.\n".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&kb_dir);

    let locked_eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Health(h) = locked_eng.execute(Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(h.unreadable_kbs.len(), 1);
    assert_eq!(h.unreadable_kbs[0].error_code, ErrorCode::PermissionDenied);

    let Outcome::Entry(e) = locked_eng
        .execute(Request::Get(GetRequest {
            id: "solo-note".into(),
            from_index: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(e.from_index);
    assert!(e.body.contains("Cached standalone body."));
}

#[cfg(unix)]
#[test]
fn scoped_library_write_resolution_enforces_write_cap_over_unreadable_kbs() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("solo");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("solo".into()),
        template: InitTemplate::Notes,
    }))
    .unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&kb_dir);

    let ctx = discover_library(&kb_dir, Some(&cache_dir)).unwrap();
    let principal = Principal::local("reader");
    let scoped = ScopedLibrary::new(&ctx, &principal, &ReadOnlyAuthorizer);
    let err = scoped.resolve_kb_for(None, Capability::Write).unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert!(
        err.message.contains("permission 'write' denied"),
        "unexpected message: {}",
        err.message
    );
}

/// An unreadable KB that the actor may not write to is neither a candidate nor named.
#[test]
fn an_unreadable_kb_outside_the_write_scope_does_not_make_a_write_ambiguous() {
    struct WritesAlphaOnly;
    impl Authorizer for WritesAlphaOnly {
        fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
            kb == "alpha"
        }
    }

    let tmp = TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("alpha")).unwrap();
    std::fs::write(
        tmp.path().join(".fes2-library.toml"),
        "library = \"lib\"\n[kbs]\nalpha = \"alpha\"\ngone = \"gone\"\n",
    )
    .unwrap();
    let ctx = discover_library(tmp.path(), Some(&tmp.path().join("cache"))).unwrap();
    let principal = Principal::local("writer");

    let scoped = ScopedLibrary::new(&ctx, &principal, &WritesAlphaOnly);
    let handle = scoped.resolve_kb_for(None, Capability::Write).unwrap();
    assert_eq!(handle.name(), "alpha");

    let unscoped = ScopedLibrary::new(&ctx, &principal, &fes2_engine::AllowAllAuthorizer);
    let err = unscoped
        .resolve_kb_for(None, Capability::Write)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let handle = unscoped.resolve_kb_for(None, Capability::Read).unwrap();
    assert_eq!(handle.name(), "alpha");
}
