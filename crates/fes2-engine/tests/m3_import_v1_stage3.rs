#![allow(clippy::unwrap_used)]

use fes2_engine::{add_registered_kb, import_v1_registry, list_registered_kbs, Engine};
use fes2_model::{InitRequest, InitTemplate, Request};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct ScopedConfig<'a> {
    _guard: MutexGuard<'a, ()>,
    prev_cfg: Option<std::ffi::OsString>,
    prev_home: Option<std::ffi::OsString>,
}

impl<'a> ScopedConfig<'a> {
    fn set(cfg: &std::path::Path, home: &std::path::Path) -> Self {
        let guard = ENV_LOCK.lock().unwrap();
        let prev_cfg = std::env::var_os("FES2_CONFIG");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("FES2_CONFIG", cfg);
        std::env::set_var("HOME", home);
        Self {
            _guard: guard,
            prev_cfg,
            prev_home,
        }
    }
}

impl Drop for ScopedConfig<'_> {
    fn drop(&mut self) {
        if let Some(v) = &self.prev_cfg {
            std::env::set_var("FES2_CONFIG", v);
        } else {
            std::env::remove_var("FES2_CONFIG");
        }
        if let Some(v) = &self.prev_home {
            std::env::set_var("HOME", v);
        } else {
            std::env::remove_var("HOME");
        }
    }
}

fn init_v2_kb(dir: &std::path::Path, cache: &std::path::Path, name: &str) {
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
fn concurrent_add_registered_kb_16_threads_loses_zero_updates() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let cfg_path = tmp.path().join("concurrent-config.toml");
    let _env = ScopedConfig::set(&cfg_path, &fake_home);

    let mut kb_dirs = Vec::new();
    for i in 0..16 {
        let name = format!("kb-{i:02}");
        let dir = tmp.path().join(&name);
        init_v2_kb(&dir, &cache, &name);
        kb_dirs.push((name, dir));
    }

    let barrier = Arc::new(Barrier::new(16));
    let mut handles = Vec::new();
    for (name, dir) in kb_dirs {
        let cwd = tmp.path().to_path_buf();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            add_registered_kb(&cwd, &name, &dir, Some("stress")).unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let listed = list_registered_kbs(Some("stress")).unwrap();
    assert_eq!(listed.kbs.len(), 16);
}

#[test]
fn import_v1_surfaces_read_only_note_repairs_empty_default_library_and_uses_cwd_for_relative_cfg() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    let work_cwd = tmp.path().join("work-cwd");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&work_cwd).unwrap();

    let kb_dir = work_cwd.join("ro-kb");
    init_v2_kb(&kb_dir, &cache, "ro");
    let rel_cfg = work_cwd.join("rel-cfg.toml");
    std::fs::write(&rel_cfg, "default_library = \"\"\n").unwrap();

    let v1_yaml = work_cwd.join("v1.yaml");
    std::fs::write(
        &v1_yaml,
        "knowledge_bases:\n  - name: ro-custom\n    path: ./ro-kb\n    read_only: true\n    description: \"Read only note\"\n",
    )
    .unwrap();

    let _env = ScopedConfig::set(std::path::Path::new("rel-cfg.toml"), &fake_home);
    let out = import_v1_registry(&work_cwd, &v1_yaml, Some("imported"), false, false).unwrap();
    assert_eq!(std::path::Path::new(&out.config_path), rel_cfg);
    assert_eq!(out.added_count, 1);
    assert!(out.entries[0]
        .reason
        .as_deref()
        .unwrap_or("")
        .contains("read_only=true is not enforced"));

    std::env::set_var("FES2_CONFIG", &rel_cfg);
    let listed = list_registered_kbs(None).unwrap();
    assert_eq!(listed.default_library.as_deref(), Some("imported"));
    assert_eq!(listed.kbs.len(), 1);
    assert_eq!(listed.kbs[0].kb, "ro-custom");
}
