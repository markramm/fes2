#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::{CreateRequest, InitRequest, InitTemplate};
use fes2_model::{ErrorCode, Request};
#[cfg(unix)]
use fes2_model::{GetRequest, LintRequest, OrientRequest, Outcome, QueryRequest};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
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

#[cfg(unix)]
fn seed_two_kb_workspace(root: &Path, cache_dir: &Path) -> Engine {
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    let eng_a = Engine::new(&alpha).with_cache_dir(cache_dir);
    eng_a
        .execute(Request::Init(InitRequest {
            dir: alpha.clone(),
            name: Some("alpha".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();
    let eng_b = Engine::new(&beta).with_cache_dir(cache_dir);
    eng_b
        .execute(Request::Init(InitRequest {
            dir: beta.clone(),
            name: Some("beta".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();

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

#[cfg(unix)]
#[test]
fn unreadable_and_missing_kbs_degrade_gracefully_across_health_orient_query_and_lint() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let root = tmp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let lib_eng = seed_two_kb_workspace(&root, &cache_dir);

    // Add a missing third KB gamma to .fes2-library.toml
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\ngamma = \"gamma-missing\"\n",
    )
    .unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    let Outcome::Health(h) = lib_eng.execute(Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(h.kbs, vec!["alpha"]);
    assert_eq!(h.total_entries, 1);
    assert_eq!(h.unreadable_kbs.len(), 2);
    assert_eq!(h.unreadable_kbs[0].kb, "beta");
    assert_eq!(h.unreadable_kbs[0].error_code, ErrorCode::PermissionDenied);
    assert_eq!(h.unreadable_kbs[1].kb, "gamma");
    assert_eq!(h.unreadable_kbs[1].error_code, ErrorCode::KbNotFound);

    let Outcome::Orient(o) = lib_eng
        .execute(Request::Orient(OrientRequest::default()))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(!o.from_index);
    assert_eq!(o.kbs.len(), 1);
    assert_eq!(o.kbs[0].kb, "alpha");
    assert_eq!(o.unreadable_kbs.len(), 2);

    let Outcome::Query(q) = lib_eng
        .execute(Request::Query(QueryRequest::default()))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.searched, vec!["alpha"]);
    assert!(q.not_searched.contains(&"beta".to_owned()));
    assert!(q.not_searched.contains(&"gamma".to_owned()));
    assert_eq!(q.total, 1);
    assert_eq!(q.hits[0].id, "a-1");
    assert_eq!(q.unreadable_kbs.len(), 2);

    let Outcome::Lint(l) = lib_eng
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(l.checked_entries, 1);
    assert_eq!(l.error_count, 0);
    assert_eq!(l.unreadable_kbs.len(), 2);

    // Explicitly targeting unreadable KB without --from-index fails clearly
    let err_get = lib_eng
        .execute(Request::Get(GetRequest {
            kb: Some("beta".into()),
            id: "b-1".into(),
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_get.code, ErrorCode::PermissionDenied);
    assert!(err_get
        .suggestion()
        .is_some_and(|s| s.contains("--from-index")));

    let err_lint = lib_eng
        .execute(Request::Lint(LintRequest {
            kb: Some("beta".into()),
            ..LintRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_lint.code, ErrorCode::PermissionDenied);
}

#[cfg(unix)]
#[test]
fn from_index_reads_cached_entries_and_orient_when_source_kb_is_unreadable() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let root = tmp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let lib_eng = seed_two_kb_workspace(&root, &cache_dir);

    // Warm the index while both KBs are readable
    lib_eng.execute(Request::Health).unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    // 1. Get with from_index=true reads beta:b-1 cleanly from SQLite cache
    let Outcome::Entry(entry) = lib_eng
        .execute(Request::Get(GetRequest {
            kb: None,
            id: "beta:b-1".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: true,
            with_meta_fields: false,
            outline: false,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(entry.from_index);
    assert_eq!(entry.kb, "beta");
    assert_eq!(entry.id, "b-1");
    assert_eq!(entry.title, "Beta Cached Note");
    assert!(entry.body.contains("Line two. ^blk1"));
    assert_eq!(entry.fields.get("status"), Some(&json!("hypothesis")));
    assert!(!entry.spans.is_empty());

    // Line truncation still works with from_index
    let Outcome::Entry(trunc_entry) = lib_eng
        .execute(Request::Get(GetRequest {
            kb: Some("beta".into()),
            id: "b-1".into(),
            max_body_lines: Some(2),
            include_fields: true,
            from_index: true,
            with_meta_fields: false,
            outline: false,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(trunc_entry.from_index);
    assert!(trunc_entry.body_truncated);

    // 2. Single-arg orient <id> --from-index resolves unreadable entry + incoming links
    let Outcome::Orient(item_orient) = lib_eng
        .execute(Request::Orient(OrientRequest {
            id: Some("beta:b-1".into()),
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(item_orient.from_index);
    assert_eq!(item_orient.unreadable_kbs.len(), 1);
    let focal = item_orient.focal_entry.unwrap();
    assert!(focal.from_index);
    assert_eq!(focal.id, "b-1");
    let incoming = item_orient.sections.get("incoming_links").unwrap();
    assert_eq!(incoming[0].entry_ref, "alpha:a-1");

    // 3. Library-wide orient --from-index includes indexed summary for unreadable KB
    let Outcome::Orient(lib_orient) = lib_eng
        .execute(Request::Orient(OrientRequest {
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(lib_orient.from_index);
    assert_eq!(lib_orient.kbs.len(), 2);
    assert!(lib_orient
        .kbs
        .iter()
        .any(|k| k.kb == "beta" && k.total_entries == 1));

    // 4. Profile orient against unreadable KB refuses honestly with hint to omit profile
    let prof_err = lib_eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("default".into()),
            id: Some("beta:b-1".into()),
            from_index: true,
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(prof_err.code, ErrorCode::PermissionDenied);
    assert!(prof_err
        .suggestion()
        .is_some_and(|s| s.contains("--from-index")));
}

#[cfg(unix)]
#[test]
fn unreadable_subdir_inside_kb_demotes_kb_during_sync_without_crashing() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let root = tmp.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let lib_eng = seed_two_kb_workspace(&root, &cache_dir);
    lib_eng.execute(Request::Health).unwrap();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta/claims"));

    let Outcome::Health(h) = lib_eng.execute(Request::Health).unwrap() else {
        panic!("expected Health");
    };
    assert_eq!(h.kbs, vec!["alpha"]);
    assert_eq!(h.unreadable_kbs.len(), 1);
    assert_eq!(h.unreadable_kbs[0].kb, "beta");
    assert_eq!(h.unreadable_kbs[0].error_code, ErrorCode::PermissionDenied);
}

#[test]
fn missing_escaping_path_in_untrusted_library_still_fails_with_trust_violation() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("clone");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"evil\"\n[kbs]\nescape = \"../missing-outside\"\n",
    )
    .unwrap();
    let eng = Engine::new(&ws).with_cache_dir(tmp.path().join("cache"));
    let err = eng.execute(Request::Health).unwrap_err();
    assert_eq!(err.code, ErrorCode::LibraryTrustViolation);
}
