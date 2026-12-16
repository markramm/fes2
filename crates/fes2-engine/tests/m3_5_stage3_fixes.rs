#![allow(clippy::unwrap_used)]

use fes2_engine::{
    add_registered_kb, discover_and_register_kbs, discover_library, list_registered_kbs,
    remove_registered_kb, Engine,
};
use fes2_model::{ErrorCode, InitRequest, InitTemplate, Request};
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct ScopedFes2Config<'a> {
    _guard: MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedFes2Config<'a> {
    fn set(val: &std::ffi::OsStr) -> Self {
        let guard = ENV_LOCK.lock().unwrap();
        let prev = std::env::var_os("FES2_CONFIG");
        std::env::set_var("FES2_CONFIG", val);
        Self {
            _guard: guard,
            prev,
        }
    }
}

impl Drop for ScopedFes2Config<'_> {
    fn drop(&mut self) {
        if let Some(prev) = &self.prev {
            std::env::set_var("FES2_CONFIG", prev);
        } else {
            std::env::remove_var("FES2_CONFIG");
        }
    }
}

fn init_kb(dir: &std::path::Path, cache: &std::path::Path, name: &str) {
    Engine::new(dir)
        .with_cache_dir(cache)
        .execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.to_owned()),
            template: InitTemplate::Notes,
        }))
        .unwrap();
}

#[test]
fn kb_discover_skips_invalid_kb_names_and_remove_scans_non_default_library() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let _cfg = ScopedFes2Config::set(cfg_path.as_os_str());

    let root = tmp.path().join("workspace");
    let valid_dir = root.join("valid-kb");
    let bad_colon = root.join("bad-colon");
    let bad_space = root.join("bad-space");
    let extra_dir = root.join("extra-kb");
    std::fs::create_dir_all(&bad_colon).unwrap();
    std::fs::create_dir_all(&bad_space).unwrap();

    for (name, dir) in [("valid", &valid_dir), ("extra", &extra_dir)] {
        let cache = tmp.path().join(format!("cache-{name}"));
        init_kb(dir, &cache, name);
    }

    std::fs::write(
        bad_colon.join("kb.yaml"),
        "version: 2\nname: \"bad:name\"\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    std::fs::write(
        bad_space.join("kb.yaml"),
        "version: 2\nname: \"bad name\"\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();

    let disc = discover_and_register_kbs(tmp.path(), &root, Some("work")).unwrap();
    assert_eq!(disc.added_count, 2);
    assert!(disc.discovered.iter().any(|d| d.kb == "valid"));
    assert!(disc.discovered.iter().any(|d| d.kb == "extra"));
    assert!(!disc.discovered.iter().any(|d| d.kb.contains("bad")));

    // Register another KB under a second library while keeping `default_library = "work"`.
    let archive_dir = root.join("archive-kb");
    let cache_arch = tmp.path().join("cache-arch");
    init_kb(&archive_dir, &cache_arch, "arch");
    add_registered_kb(tmp.path(), "arch", &archive_dir, Some("archive")).unwrap();

    // Unqualified remove must locate `arch` in non-default library `archive`.
    let rm = remove_registered_kb("arch", None).unwrap();
    assert_eq!(rm.library, "archive");
    assert_eq!(rm.kb, "arch");

    // Missing KB error includes did_you_mean suggestions from explicit target library.
    let err_any = remove_registered_kb("no-such-kb", None).unwrap_err();
    assert_eq!(err_any.code, ErrorCode::KbNotFound);
    let err = remove_registered_kb("no-such-kb", Some("work")).unwrap_err();
    assert_eq!(err.code, ErrorCode::KbNotFound);
    assert!(
        err.did_you_mean().iter().any(|k| k == "valid"),
        "unexpected did_you_mean for {err:?}"
    );
    let listed = list_registered_kbs(Some("work")).unwrap();
    assert_eq!(listed.kbs.len(), 2);
}

#[test]
fn library_trust_violation_suggests_fes_library_trust_and_active_config_path() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("custom-fes2-cfg.toml");
    std::fs::write(&cfg_path, "").unwrap();
    let _cfg = ScopedFes2Config::set(cfg_path.as_os_str());

    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside-kb");
    std::fs::create_dir_all(&ws).unwrap();
    let cache = tmp.path().join("cache");
    init_kb(&outside, &cache, "outside");
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"demo\"\n\n[kbs]\noutside = \"../outside-kb\"\n",
    )
    .unwrap();

    let err = discover_library(&ws, Some(&cache)).unwrap_err();
    assert_eq!(err.code, ErrorCode::LibraryTrustViolation);
    let suggestion = err.suggestion().unwrap_or("");
    assert!(
        suggestion.contains("fes library trust"),
        "suggestion missing command hint: {suggestion}"
    );
    assert!(
        suggestion.contains("custom-fes2-cfg.toml"),
        "suggestion did not use FES2_CONFIG path: {suggestion}"
    );
}
