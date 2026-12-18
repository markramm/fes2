#[cfg(unix)]
use fes2_engine::discover_library_roots;
use fes2_engine::{discover_and_register_kbs, discover_library, trust_library_file, Engine};
use fes2_model::{ErrorCode, InitRequest, InitTemplate, Request};
use std::error::Error;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    prev_cfg: Option<OsString>,
    prev_lib: Option<OsString>,
}

impl EnvGuard {
    fn set(cfg: Option<&Path>, lib: Option<&str>) -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_cfg = std::env::var_os("FES2_CONFIG");
        let prev_lib = std::env::var_os("FES2_LIBRARY");
        match cfg {
            Some(p) => std::env::set_var("FES2_CONFIG", p),
            None => std::env::remove_var("FES2_CONFIG"),
        }
        match lib {
            Some(v) => std::env::set_var("FES2_LIBRARY", v),
            None => std::env::remove_var("FES2_LIBRARY"),
        }
        Self {
            _lock: lock,
            prev_cfg,
            prev_lib,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev_cfg {
            Some(v) => std::env::set_var("FES2_CONFIG", v),
            None => std::env::remove_var("FES2_CONFIG"),
        }
        match &self.prev_lib {
            Some(v) => std::env::set_var("FES2_LIBRARY", v),
            None => std::env::remove_var("FES2_LIBRARY"),
        }
    }
}

fn init_kb(dir: &Path, cache: &Path, name: &str) -> TestResult {
    Engine::new(dir)
        .with_cache_dir(cache)
        .execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.to_owned()),
            template: InitTemplate::Notes,
        }))?;
    Ok(())
}

#[test]
fn config_relative_paths_work_in_discover_trust_and_missing_default_library_reports_hint(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let cfg_dir = tmp.path().join("cfg");
    let kb_a = cfg_dir.join("kbs").join("alpha");
    let ws = cfg_dir.join("ws");
    let ext_kb = cfg_dir.join("ext_kb");
    std::fs::create_dir_all(&ws)?;
    init_kb(&kb_a, &cache, "alpha")?;
    init_kb(&ext_kb, &cache, "ext_kb")?;

    let ws_toml = ws.join(".fes2-library.toml");
    std::fs::write(
        &ws_toml,
        "library = \"ws-rel-trust\"\n\n[kbs]\next = \"../ext_kb\"\n",
    )?;

    let cfg_path = cfg_dir.join("config.toml");
    std::fs::write(
        &cfg_path,
        "default_library = \"main\"\ntrusted_library_files = [\"ws/.fes2-library.toml\"]\n\n[libraries.main]\nalpha = \"kbs/alpha\"\n",
    )?;

    let _env = EnvGuard::set(Some(&cfg_path), None);

    // 1. discover_and_register_kbs resolves relative config path against config_dir -> existing!
    let disc = discover_and_register_kbs(tmp.path(), &cfg_dir.join("kbs"), Some("main"))?;
    assert_eq!(disc.existing_count, 1);
    assert_eq!(disc.added_count, 0);

    // 2. Relative trusted_library_files entry unlocks ws/.fes2-library.toml from any cwd
    let ctx = discover_library(&ws, Some(&cache))?;
    assert_eq!(ctx.library_name, "ws-rel-trust");
    assert_eq!(ctx.kb_names(), vec!["ext"]);

    // 3. trust_library_file recognizes the relative entry as already_trusted
    let tr = trust_library_file(tmp.path(), Some(&ws_toml))?;
    assert!(tr.already_trusted);

    // 4. Broken default_library surfaces explicit hint naming the missing library
    std::fs::write(
        &cfg_path,
        "default_library = \"typo-lib\"\n\n[libraries.main]\nalpha = \"kbs/alpha\"\n",
    )?;
    let empty_cwd = tmp.path().join("empty_cwd");
    std::fs::create_dir_all(&empty_cwd)?;
    let err = match discover_library(&empty_cwd, Some(&cache)) {
        Ok(c) => return Err(format!("expected KbNotFound, got {}", c.library_name).into()),
        Err(e) => e,
    };
    assert_eq!(err.code, ErrorCode::KbNotFound);
    assert!(
        err.message.contains("typo-lib"),
        "expected missing default_library name in error: {}",
        err.message
    );
    assert!(err.did_you_mean().contains(&"main".to_owned()));
    Ok(())
}

#[test]
fn nested_library_toml_selects_exact_ancestor_listing_kb() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let outer = tmp.path().join("outer");
    let inner = outer.join("inner");
    let kb_a = inner.join("kb_a");
    let kb_other = inner.join("kb_other");
    init_kb(&kb_a, &cache, "kb_a")?;
    init_kb(&kb_other, &cache, "kb_other")?;

    // Outer lists kb_a; inner does NOT list kb_a (lists only kb_other)
    std::fs::write(
        outer.join(".fes2-library.toml"),
        "library = \"outer-lib\"\n\n[kbs]\nkb_a = \"inner/kb_a\"\nkb_other = \"inner/kb_other\"\n",
    )?;
    std::fs::write(
        inner.join(".fes2-library.toml"),
        "library = \"inner-lib\"\n\n[kbs]\nkb_other = \"kb_other\"\n",
    )?;

    let _env = EnvGuard::set(None, None);
    let ctx = discover_library(&kb_a, Some(&cache))?;
    assert_eq!(ctx.library_name, "outer-lib");
    assert_eq!(ctx.kb_names(), vec!["kb_a", "kb_other"]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn discover_library_roots_excludes_unreadable_kb_yaml() -> TestResult {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let ws = tmp.path().join("ws_perm");
    let kb_ok = ws.join("ok");
    let kb_locked = ws.join("locked");
    init_kb(&kb_ok, &cache, "ok")?;
    init_kb(&kb_locked, &cache, "locked")?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"perm-lib\"\n\n[kbs]\nok = \"ok\"\nlocked = \"locked\"\n",
    )?;

    let locked_yaml = kb_locked.join("kb.yaml");
    std::fs::set_permissions(&locked_yaml, std::fs::Permissions::from_mode(0o000))?;
    let is_actually_unreadable = std::fs::File::open(&locked_yaml).is_err();

    let _env = EnvGuard::set(None, None);
    let roots = discover_library_roots(&ws)?;
    let _ = std::fs::set_permissions(&locked_yaml, std::fs::Permissions::from_mode(0o644));

    if is_actually_unreadable {
        assert_eq!(roots, vec![std::fs::canonicalize(&kb_ok)?]);
    }
    Ok(())
}
