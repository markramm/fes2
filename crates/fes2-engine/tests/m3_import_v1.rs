#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, import_v1_registry, list_registered_kbs, Engine};
use fes2_model::{ErrorCode, InitRequest, InitTemplate, Request};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct ScopedEnv<'a> {
    _guard: MutexGuard<'a, ()>,
    prev_cfg: Option<std::ffi::OsString>,
    prev_home: Option<std::ffi::OsString>,
    prev_lib: Option<std::ffi::OsString>,
}

impl<'a> ScopedEnv<'a> {
    fn set(config_path: &Path, home_path: &Path) -> Self {
        let guard = ENV_LOCK.lock().unwrap();
        let prev_cfg = std::env::var_os("FES2_CONFIG");
        let prev_home = std::env::var_os("HOME");
        let prev_lib = std::env::var_os("FES2_LIBRARY");
        std::env::set_var("FES2_CONFIG", config_path);
        std::env::set_var("HOME", home_path);
        std::env::remove_var("FES2_LIBRARY");
        Self {
            _guard: guard,
            prev_cfg,
            prev_home,
            prev_lib,
        }
    }
}

impl Drop for ScopedEnv<'_> {
    fn drop(&mut self) {
        restore_var("FES2_CONFIG", &self.prev_cfg);
        restore_var("HOME", &self.prev_home);
        restore_var("FES2_LIBRARY", &self.prev_lib);
    }
}

fn restore_var(key: &str, prev: &Option<std::ffi::OsString>) {
    match prev {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
}

fn init_v2_kb(dir: &Path, cache: &Path, name: &str) {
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
fn import_v1_multi_root_custom_names_tilde_relative_and_dry_run() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    let other_cwd = tmp.path().join("unrelated-cwd");
    let cfg_dir = tmp.path().join("legacy-v1");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&other_cwd).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();

    // Multi-root KBs: one under HOME (~/), one relative to config.yaml parent, one absolute with differing folder name.
    let tilde_kb = fake_home.join("work").join("alpha-folder");
    let rel_kb = cfg_dir.join("nested").join("beta-folder");
    let abs_kb = tmp.path().join("external-root").join("actual_dir_name");
    init_v2_kb(&tilde_kb, &cache, "internal-alpha");
    init_v2_kb(&rel_kb, &cache, "beta");
    init_v2_kb(&abs_kb, &cache, "internal-gamma");

    let v1_yaml = cfg_dir.join("config.yaml");
    std::fs::write(
        &v1_yaml,
        format!(
            r#"default_kb: custom-alpha
knowledge_bases:
  - name: custom-alpha
    path: ~/work/alpha-folder
    description: Alpha workspace notes
    read_only: false
  - name: beta-rel
    path: ./nested/beta-folder
  - name: custom-gamma
    path: {}
    read_only: true
    description: Reference archive
"#,
            abs_kb.display()
        ),
    )
    .unwrap();

    let fes_cfg = tmp.path().join("fes-cfg").join("config.toml");
    let _env = ScopedEnv::set(&fes_cfg, &fake_home);

    // Dry-run from an unrelated cwd must resolve relative paths against config.yaml's parent and write nothing.
    let dry = import_v1_registry(&other_cwd, &v1_yaml, Some("imported"), true, false).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.library, "imported");
    assert_eq!(dry.added_count, 3);
    assert_eq!(dry.existing_count, 0);
    assert_eq!(dry.conflict_count, 0);
    assert_eq!(dry.skipped_count, 0);
    assert!(!fes_cfg.exists(), "dry-run must not create config.toml");

    // Apply import
    let applied = import_v1_registry(&other_cwd, &v1_yaml, Some("imported"), false, false).unwrap();
    assert!(!applied.dry_run);
    assert_eq!(applied.added_count, 3);
    assert!(fes_cfg.is_file());

    // Custom registry names preserved even when folder basename differs
    let listed = list_registered_kbs(Some("imported")).unwrap();
    let names: Vec<&str> = listed.kbs.iter().map(|k| k.kb.as_str()).collect();
    assert_eq!(names, vec!["beta-rel", "custom-alpha", "custom-gamma"]);

    // Confirm LibraryContext resolves by custom registry names
    std::env::set_var("FES2_LIBRARY", "imported");
    let ctx = discover_library(&other_cwd, Some(&cache)).unwrap();
    assert!(ctx.resolve_kb(Some("custom-alpha")).is_ok());
    assert!(ctx.resolve_kb(Some("custom-gamma")).is_ok());
    assert!(ctx.resolve_kb(Some("beta-rel")).is_ok());
}

#[test]
fn import_v1_skip_missing_conflicts_existing_and_preserves_siblings() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&fake_home).unwrap();

    let kb_existing = tmp.path().join("kb-existing");
    let kb_conflict_old = tmp.path().join("kb-conflict-old");
    let kb_conflict_new = tmp.path().join("kb-conflict-new");
    let kb_fresh = tmp.path().join("kb-fresh");
    let kb_sibling = tmp.path().join("kb-sibling");
    for (dir, name) in [
        (&kb_existing, "existing"),
        (&kb_conflict_old, "conflict"),
        (&kb_conflict_new, "conflict"),
        (&kb_fresh, "fresh"),
        (&kb_sibling, "sibling"),
    ] {
        init_v2_kb(dir, &cache, name);
    }

    let fes_cfg = tmp.path().join("config.toml");
    let canon_existing = std::fs::canonicalize(&kb_existing).unwrap();
    let canon_conflict_old = std::fs::canonicalize(&kb_conflict_old).unwrap();
    let canon_sibling = std::fs::canonicalize(&kb_sibling).unwrap();
    std::fs::write(
        &fes_cfg,
        format!(
            r#"default_library = "prod"
custom_banner = "keep-me"

[custom_table]
enabled = true

[libraries.prod]
existing = {{ path = "{}", retention_ttl_days = 45 }}
conflict = "{}"

[libraries.archive]
other = "{}"
"#,
            canon_existing.display(),
            canon_conflict_old.display(),
            canon_sibling.display(),
        ),
    )
    .unwrap();
    let _env = ScopedEnv::set(&fes_cfg, &fake_home);

    let v1_yaml = tmp.path().join("v1.yaml");
    std::fs::write(
        &v1_yaml,
        format!(
            r#"knowledge_bases:
  - name: existing
    path: {}
  - name: conflict
    path: {}
  - name: fresh
    path: {}
  - name: vanished
    path: ./does-not-exist
"#,
            kb_existing.display(),
            kb_conflict_new.display(),
            kb_fresh.display(),
        ),
    )
    .unwrap();

    // Without --skip-missing, missing path errors cleanly and leaves config untouched
    let err = import_v1_registry(tmp.path(), &v1_yaml, None, false, false).unwrap_err();
    assert_eq!(err.code, ErrorCode::KbNotFound);
    let before_raw = std::fs::read_to_string(&fes_cfg).unwrap();
    assert!(!before_raw.contains("fresh"));

    // With --skip-missing, missing entry is skipped, existing & conflict preserved, fresh added
    let out = import_v1_registry(tmp.path(), &v1_yaml, None, false, true).unwrap();
    assert_eq!(out.library, "prod");
    assert_eq!(out.added_count, 1);
    assert_eq!(out.existing_count, 1);
    assert_eq!(out.conflict_count, 1);
    assert_eq!(out.skipped_count, 1);
    assert!(out
        .entries
        .iter()
        .any(|e| e.kb == "vanished" && e.action == "skipped"));
    assert!(out
        .entries
        .iter()
        .any(|e| e.kb == "conflict" && e.action == "conflict"));

    assert_preserved_siblings(&fes_cfg, &canon_conflict_old, &canon_sibling);
}

fn assert_preserved_siblings(fes_cfg: &Path, canon_conflict_old: &Path, canon_sibling: &Path) {
    let after_raw = std::fs::read_to_string(fes_cfg).unwrap();
    let parsed: toml::Table = toml::from_str(&after_raw).unwrap();
    assert_eq!(parsed["custom_banner"].as_str(), Some("keep-me"));
    assert_eq!(parsed["custom_table"]["enabled"].as_bool(), Some(true));
    assert_eq!(
        parsed["libraries"]["prod"]["existing"]["retention_ttl_days"].as_integer(),
        Some(45)
    );
    assert_eq!(
        parsed["libraries"]["prod"]["conflict"].as_str(),
        Some(canon_conflict_old.to_string_lossy().as_ref())
    );
    assert_eq!(
        parsed["libraries"]["archive"]["other"].as_str(),
        Some(canon_sibling.to_string_lossy().as_ref())
    );
}

#[test]
fn import_v1_rejects_malformed_yaml_invalid_names_and_missing_source() {
    let tmp = TempDir::new().unwrap();
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let fes_cfg = tmp.path().join("config.toml");
    let _env = ScopedEnv::set(&fes_cfg, &fake_home);

    // Missing source file
    let missing_err = import_v1_registry(
        tmp.path(),
        &tmp.path().join("missing.yaml"),
        None,
        false,
        false,
    )
    .unwrap_err();
    assert_eq!(missing_err.code, ErrorCode::NotFound);

    // Directory passed instead of file
    let dir_err = import_v1_registry(tmp.path(), tmp.path(), None, false, false).unwrap_err();
    assert_eq!(dir_err.code, ErrorCode::InvalidArgument);

    // Malformed YAML syntax
    let bad_yaml = tmp.path().join("bad.yaml");
    std::fs::write(&bad_yaml, "knowledge_bases:\n  - name: [broken\n").unwrap();
    let yaml_err = import_v1_registry(tmp.path(), &bad_yaml, None, false, false).unwrap_err();
    assert_eq!(yaml_err.code, ErrorCode::SchemaMismatch);

    // Missing knowledge_bases key
    let no_key = tmp.path().join("nokey.yaml");
    std::fs::write(&no_key, "other: 123\n").unwrap();
    assert_eq!(
        import_v1_registry(tmp.path(), &no_key, None, false, false)
            .unwrap_err()
            .code,
        ErrorCode::SchemaMismatch
    );

    // Invalid KB name rejected before writes
    let bad_name_yaml = tmp.path().join("badname.yaml");
    std::fs::write(
        &bad_name_yaml,
        "knowledge_bases:\n  - name: \"bad:kb\"\n    path: ./x\n",
    )
    .unwrap();
    assert_eq!(
        import_v1_registry(tmp.path(), &bad_name_yaml, None, false, true)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    assert!(!fes_cfg.exists());
}

#[test]
fn import_v1_empty_list_and_duplicate_names_in_same_yaml() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let fes_cfg = tmp.path().join("config.toml");
    let _env = ScopedEnv::set(&fes_cfg, &fake_home);

    // Empty knowledge_bases: [] succeeds as a no-op and does not create config.toml
    let empty_yaml = tmp.path().join("empty.yaml");
    std::fs::write(&empty_yaml, "knowledge_bases: []\n").unwrap();
    let empty_out = import_v1_registry(tmp.path(), &empty_yaml, None, false, false).unwrap();
    assert_eq!(empty_out.added_count, 0);
    assert_eq!(empty_out.existing_count, 0);
    assert_eq!(empty_out.conflict_count, 0);
    assert_eq!(empty_out.skipped_count, 0);
    assert!(empty_out.entries.is_empty());
    assert!(!fes_cfg.exists(), "empty import must not write config.toml");

    // Duplicate KB names in the same config.yaml:
    // - same name + same resolved dir -> added then existing
    // - same name + different dir -> added then conflict (first entry kept)
    let dir_a = tmp.path().join("dir-a");
    let dir_b = tmp.path().join("dir-b");
    init_v2_kb(&dir_a, &cache, "alpha");
    init_v2_kb(&dir_b, &cache, "beta");

    let dup_yaml = tmp.path().join("dups.yaml");
    std::fs::write(
        &dup_yaml,
        r#"knowledge_bases:
  - name: dup-same
    path: ./dir-a
  - name: dup-same
    path: ././dir-a
  - name: dup-diff
    path: ./dir-a
  - name: dup-diff
    path: ./dir-b
"#,
    )
    .unwrap();

    let out = import_v1_registry(tmp.path(), &dup_yaml, Some("work"), false, false).unwrap();
    assert_eq!(out.added_count, 2);
    assert_eq!(out.existing_count, 1);
    assert_eq!(out.conflict_count, 1);
    assert_eq!(out.skipped_count, 0);
    assert_eq!(out.entries.len(), 4);
    assert_eq!(out.entries[0].action, "added");
    assert_eq!(out.entries[1].action, "existing");
    assert_eq!(out.entries[2].action, "added");
    assert_eq!(out.entries[3].action, "conflict");
    assert!(out.entries[3]
        .reason
        .as_deref()
        .unwrap_or("")
        .contains("already registered"));

    let listed = list_registered_kbs(Some("work")).unwrap();
    let dup_diff = listed.kbs.iter().find(|k| k.kb == "dup-diff").unwrap();
    assert_eq!(
        Path::new(&dup_diff.resolved_path),
        std::fs::canonicalize(&dir_a).unwrap()
    );
}

#[test]
fn import_v1_existing_dir_without_kb_yaml_and_combined_dry_run_skip_missing() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let fes_cfg = tmp.path().join("config.toml");
    let _env = ScopedEnv::set(&fes_cfg, &fake_home);

    let v2_dir = tmp.path().join("v2-kb");
    init_v2_kb(&v2_dir, &cache, "v2");

    // Existing directory lacking kb.yaml (e.g., pre-migration legacy v1 folder)
    let raw_v1_dir = tmp.path().join("legacy-no-kb-yaml");
    std::fs::create_dir_all(&raw_v1_dir).unwrap();
    std::fs::write(raw_v1_dir.join("note.md"), "# Legacy note\n").unwrap();

    // Normal mode (skip_missing=false) accepts an existing directory without kb.yaml
    let only_raw_yaml = tmp.path().join("only-raw.yaml");
    std::fs::write(
        &only_raw_yaml,
        "knowledge_bases:\n  - name: legacy-raw\n    path: ./legacy-no-kb-yaml\n",
    )
    .unwrap();
    let normal_dry =
        import_v1_registry(tmp.path(), &only_raw_yaml, Some("legacy"), true, false).unwrap();
    assert_eq!(normal_dry.added_count, 1);
    assert_eq!(normal_dry.skipped_count, 0);
    assert_eq!(normal_dry.entries[0].action, "added");
    assert!(!fes_cfg.exists());

    // Combined --dry-run + --skip-missing accepts existing dir without kb.yaml, skips missing path, writes nothing
    let mixed_yaml = tmp.path().join("mixed.yaml");
    std::fs::write(
        &mixed_yaml,
        r#"knowledge_bases:
  - name: v2-ready
    path: ./v2-kb
  - name: legacy-raw
    path: ./legacy-no-kb-yaml
  - name: missing-dir
    path: ./does-not-exist
"#,
    )
    .unwrap();
    let dry_skip = import_v1_registry(tmp.path(), &mixed_yaml, Some("legacy"), true, true).unwrap();
    assert!(dry_skip.dry_run);
    assert!(dry_skip.skip_missing);
    assert_eq!(dry_skip.added_count, 2);
    assert_eq!(dry_skip.skipped_count, 1);
    assert_eq!(dry_skip.entries[1].kb, "legacy-raw");
    assert_eq!(dry_skip.entries[1].action, "added");
    assert_eq!(dry_skip.entries[2].kb, "missing-dir");
    assert_eq!(dry_skip.entries[2].action, "skipped");
    assert!(!fes_cfg.exists());

    // Applying with skip_missing=true registers legacy-raw; list_registered_kbs marks exists=false without kb.yaml
    let applied = import_v1_registry(tmp.path(), &mixed_yaml, Some("legacy"), false, true).unwrap();
    assert_eq!(applied.added_count, 2);
    assert_eq!(applied.skipped_count, 1);
    let listed = list_registered_kbs(Some("legacy")).unwrap();
    let raw_entry = listed.kbs.iter().find(|k| k.kb == "legacy-raw").unwrap();
    assert!(!raw_entry.exists);

    // A regular file path is rejected with InvalidArgument even when skip_missing=true
    let file_path = tmp.path().join("not-a-dir.txt");
    std::fs::write(&file_path, "plain file\n").unwrap();
    let file_yaml = tmp.path().join("file-entry.yaml");
    std::fs::write(
        &file_yaml,
        "knowledge_bases:\n  - name: bad-file\n    path: ./not-a-dir.txt\n",
    )
    .unwrap();
    let file_err = import_v1_registry(tmp.path(), &file_yaml, None, false, true).unwrap_err();
    assert_eq!(file_err.code, ErrorCode::InvalidArgument);
}

#[test]
fn import_v1_expands_tilde_in_fes2_config_and_source_path() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    let legacy_dir = fake_home.join("legacy-cfg");
    let kb_dir = fake_home.join("notes-kb");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    init_v2_kb(&kb_dir, &cache, "notes");

    let v1_yaml = legacy_dir.join("config.yaml");
    std::fs::write(
        &v1_yaml,
        "knowledge_bases:\n  - name: home-notes\n    path: ~/notes-kb\n",
    )
    .unwrap();

    let tilde_cfg = Path::new("~/fes2-alt/config.toml");
    let _env = ScopedEnv::set(tilde_cfg, &fake_home);

    let out = import_v1_registry(
        tmp.path(),
        Path::new("~/legacy-cfg/config.yaml"),
        Some("home-lib"),
        false,
        false,
    )
    .unwrap();
    let expected_cfg = fake_home.join("fes2-alt").join("config.toml");
    assert_eq!(Path::new(&out.config_path), expected_cfg);
    assert!(expected_cfg.is_file());
    assert_eq!(
        Path::new(&out.source_config),
        std::fs::canonicalize(&v1_yaml).unwrap()
    );
    assert_eq!(out.added_count, 1);

    let listed = list_registered_kbs(Some("home-lib")).unwrap();
    assert_eq!(listed.kbs.len(), 1);
    assert_eq!(listed.kbs[0].kb, "home-notes");
}
