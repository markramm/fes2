#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::TestCache;
use fes2_engine::{
    add_registered_kb, add_registered_kb_with_force, library_diff, library_which, save_user_config,
    UndoLog,
};
use fes2_model::{ErrorCode, FesError, InitRequest, InitTemplate, MigrateRequest, Request};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use tempfile::TempDir;

fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(vars: &[(&str, Option<&str>)]) -> Self {
        let lock = env_lock();
        let mut saved = Vec::with_capacity(vars.len());
        for (k, v) in vars {
            saved.push(((*k).to_owned(), std::env::var(k).ok()));
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, prev) in self.saved.drain(..).rev() {
            match prev {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn create_minimal_kb(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("kb.yaml"),
        format!(
            "version: 2\nname: {name}\ntypes:\n  note:\n    fields:\n      topic: {{ type: string }}\n"
        ),
    )
    .unwrap();
}

#[test]
fn undolog_reverse_unwind_blake3_guard_and_left_behind() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let pre = root.join("pre.txt");
    let untouched = root.join("untouched.txt");
    std::fs::write(&pre, b"original-host-bytes").unwrap();
    std::fs::write(&untouched, b"never-touch-me").unwrap();

    // 1. Clean reverse unwind restores modified file and removes created files + empty dirs.
    let nested_dir = root.join("created-a").join("created-b");
    let f1 = root.join("created-a").join("f1.txt");
    let f2 = nested_dir.join("f2.txt");
    {
        let mut undo = UndoLog::new();
        undo.write_file_atomic(&f1, b"first-file").unwrap();
        undo.write_file_atomic(&f2, b"second-file").unwrap();
        undo.write_file_atomic(&pre, b"modified-during-op").unwrap();
        assert_eq!(std::fs::read(&pre).unwrap(), b"modified-during-op");
        let left = undo.rollback();
        assert!(left.is_empty(), "expected clean rollback, got: {left:?}");
    }
    assert!(
        !f1.exists() && !f2.exists() && !nested_dir.exists() && !root.join("created-a").exists()
    );
    assert_eq!(std::fs::read(&pre).unwrap(), b"original-host-bytes");
    assert_eq!(std::fs::read(&untouched).unwrap(), b"never-touch-me");

    // 2. Drop auto-rollbacks uncommitted UndoLog, while commit() disarms rollback.
    let auto_file = root.join("drop-dir").join("ephemeral.txt");
    {
        let mut drop_undo = UndoLog::new();
        drop_undo.write_file_atomic(&auto_file, b"temp").unwrap();
        assert!(auto_file.is_file());
    }
    assert!(!auto_file.exists() && !root.join("drop-dir").exists());

    let kept_file = root.join("keep-dir").join("committed.txt");
    {
        let mut commit_undo = UndoLog::new();
        commit_undo.write_file_atomic(&kept_file, b"kept").unwrap();
        commit_undo.commit();
        assert!(commit_undo.is_committed());
    }
    assert_eq!(std::fs::read(&kept_file).unwrap(), b"kept");
}

#[test]
fn undolog_preserves_externally_modified_files_and_non_empty_dirs_in_left_behind() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let pre = root.join("pre.txt");
    std::fs::write(&pre, b"original-host-bytes").unwrap();

    let guarded_dir = root.join("guarded-dir");
    let f_mod = guarded_dir.join("created.txt");
    let stranger = guarded_dir.join("stranger.txt");
    let mut undo = UndoLog::new();
    undo.write_file_atomic(&f_mod, b"written-by-op").unwrap();
    undo.write_file_atomic(&pre, b"op-version").unwrap();

    std::fs::write(&f_mod, b"concurrent-user-edit").unwrap();
    std::fs::write(&pre, b"concurrent-host-edit").unwrap();
    std::fs::write(&stranger, b"untracked-stranger").unwrap();

    let err = undo.attach_rollback_to_error(FesError::new(ErrorCode::IoError, "injected failure"));
    assert_eq!(std::fs::read(&f_mod).unwrap(), b"concurrent-user-edit");
    assert_eq!(std::fs::read(&pre).unwrap(), b"concurrent-host-edit");
    assert_eq!(std::fs::read(&stranger).unwrap(), b"untracked-stranger");
    assert!(guarded_dir.is_dir());

    let lb = err.left_behind();
    assert!(
        lb.len() >= 3,
        "expected left_behind entries for pre, f_mod, and guarded_dir; got: {lb:?}"
    );
    assert!(lb
        .iter()
        .any(|s| s.contains("pre.txt") && s.contains("modified after write")));
    assert!(lb
        .iter()
        .any(|s| s.contains("created.txt") && s.contains("modified after creation")));
    assert!(lb
        .iter()
        .any(|s| s.contains("guarded-dir") && s.contains("not empty")));
}

#[test]
fn exec_init_rolls_back_partial_artifacts_and_preserves_preexisting() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();

    // Case A: Pre-existing dir with user file + blocker directory at `.gitignore`
    let dir_a = tmp.path().join("init-blocker-gitignore");
    std::fs::create_dir_all(dir_a.join(".gitignore")).unwrap();
    let keep = dir_a.join("user-file.txt");
    std::fs::write(&keep, b"do-not-delete").unwrap();

    let err = cache
        .engine(tmp.path())
        .execute(Request::Init(InitRequest {
            dir: dir_a.clone(),
            name: Some("blocked".to_owned()),
            template: InitTemplate::Notes,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::IoError);
    assert!(!dir_a.join("kb.yaml").exists(), "kb.yaml must be unwound");
    assert!(
        !dir_a.join(".kb").exists(),
        ".kb/meta & .kb must be unwound"
    );
    assert_eq!(std::fs::read(&keep).unwrap(), b"do-not-delete");
    assert!(dir_a.join(".gitignore").is_dir());

    // Case B: Pre-existing regular file at `.kb` blocks `.kb/meta` after `kb.yaml` is written
    let dir_b = tmp.path().join("init-blocker-kbfile");
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(dir_b.join(".kb"), b"host-file-named-dot-kb").unwrap();

    let err_b = cache
        .engine(tmp.path())
        .execute(Request::Init(InitRequest {
            dir: dir_b.clone(),
            name: Some("blocked-b".to_owned()),
            template: InitTemplate::Notes,
        }))
        .unwrap_err();
    assert_eq!(err_b.code, ErrorCode::IoError);
    assert!(!dir_b.join("kb.yaml").exists(), "kb.yaml must be unwound");
    assert_eq!(
        std::fs::read(dir_b.join(".kb")).unwrap(),
        b"host-file-named-dot-kb"
    );
}

#[cfg(unix)]
#[test]
fn migrate_out_rolls_back_partial_tree_on_midway_failure() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let src_ws = tmp.path().join("legacy-ws");
    let kb_alpha = src_ws.join("alpha");
    let kb_beta = src_ws.join("beta");
    let outside = tmp.path().join("outside-secret.txt");
    std::fs::write(&outside, b"outside").unwrap();

    create_minimal_kb(&kb_alpha, "alpha");
    std::fs::create_dir_all(kb_alpha.join("notes")).unwrap();
    std::fs::write(
        kb_alpha.join("notes/a-1.md"),
        "---\nid: a-1\ntype: note\ntitle: Alpha\n---\nBody\n",
    )
    .unwrap();

    create_minimal_kb(&kb_beta, "beta");
    std::fs::create_dir_all(kb_beta.join("notes")).unwrap();
    std::fs::write(
        kb_beta.join("notes/b-1.md"),
        "---\nid: b-1\ntype: note\ntitle: Beta\n---\nBody\n",
    )
    .unwrap();
    // Plant an escaping symlink inside `beta` so `alpha` writes first, then `beta` fails mid-migration.
    std::os::unix::fs::symlink(&outside, kb_beta.join("escape-link.txt")).unwrap();

    std::fs::write(
        src_ws.join(".fes2-library.toml"),
        "library = \"ws\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();

    let out_dir = tmp.path().join("migrated-out");
    assert!(!out_dir.exists());

    let req = MigrateRequest {
        source: src_ws.clone(),
        out: Some(out_dir.clone()),
        in_place: false,
        dry_run: false,
        force: false,
        pin_ids: false,
        id_strategy: fes2_model::PinIdStrategy::Stem,
        inline: false,
        legacy_v1_move: false,
        normalize_types: false,
        type_map: Default::default(),
        qualify_cross_kb_links: false,
        max_entries: None,
        kb_name: None,
    };

    let err = cache
        .engine(&src_ws)
        .execute(Request::Migrate(req))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(
        !out_dir.exists(),
        "partial migrate --out directory must be completely unwound, remaining: {:?}",
        std::fs::read_dir(&out_dir)
            .ok()
            .map(|rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>())
    );
}

#[test]
fn save_user_config_guard_refuses_silent_kb_drop_and_corrupt_rewrite() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    create_minimal_kb(&kb_a, "alpha");
    create_minimal_kb(&kb_b, "beta");

    let cfg_s = cfg_path.to_string_lossy().into_owned();
    let xdg_s = tmp.path().join("xdg").to_string_lossy().into_owned();
    let home_s = tmp.path().join("home").to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("FES2_CONFIG", Some(&cfg_s)),
        ("FES2_LIBRARY", None),
        ("XDG_CONFIG_HOME", Some(&xdg_s)),
        ("HOME", Some(&home_s)),
    ]);

    add_registered_kb(tmp.path(), "alpha", &kb_a, Some("work")).unwrap();
    add_registered_kb(tmp.path(), "beta", &kb_b, Some("work")).unwrap();
    let before = std::fs::read_to_string(&cfg_path).unwrap();

    // Build a table that accidentally drops `work:beta`
    let mut dropped_tbl: toml::Table = toml::from_str(&before).unwrap();
    dropped_tbl
        .get_mut("libraries")
        .and_then(toml::Value::as_table_mut)
        .and_then(|libs| libs.get_mut("work"))
        .and_then(toml::Value::as_table_mut)
        .unwrap()
        .remove("beta");

    let mut undo = UndoLog::new();
    let err = save_user_config(&cfg_path, &dropped_tbl, &[], &mut undo).unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(
        err.message.contains("work:beta"),
        "expected dropped KB name in error: {}",
        err.message
    );
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before);

    // Explicit removal allowlist succeeds
    let allowed = vec![("work".to_owned(), "beta".to_owned())];
    save_user_config(&cfg_path, &dropped_tbl, &allowed, &mut undo).unwrap();
    undo.commit();
    let after = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(after.contains("alpha") && !after.contains("beta"));

    // Corrupt config.toml: refused without --force, replaced with clear report under --force
    let corrupt_bytes = "this is [not valid toml ====\n";
    std::fs::write(&cfg_path, corrupt_bytes).unwrap();

    let refuse = add_registered_kb(tmp.path(), "alpha", &kb_a, Some("work")).unwrap_err();
    assert_eq!(refuse.code, ErrorCode::SchemaMismatch);
    assert!(refuse.message.contains("refusing lossy rewrite"));
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), corrupt_bytes);

    let forced =
        add_registered_kb_with_force(tmp.path(), "alpha", &kb_a, Some("work"), true).unwrap();
    assert_eq!(forced.action, "added");
    let replaced_msg = forced.replaced.expect("expected replaced summary");
    assert!(replaced_msg.contains("unparseable host config"));
    assert!(replaced_msg.contains("blake3:"));
    assert!(std::fs::read_to_string(&cfg_path)
        .unwrap()
        .contains("alpha"));
}

#[test]
fn library_which_and_diff_detect_shadowed_configs_and_drift() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let kb_a = repo.join("kb-a");
    let kb_b1 = repo.join("kb-b1");
    let kb_b2 = repo.join("kb-b2");
    let kb_c = repo.join("kb-c");
    let kb_d = repo.join("kb-d");
    for (dir, name) in [
        (&kb_a, "alpha"),
        (&kb_b1, "beta"),
        (&kb_b2, "beta"),
        (&kb_c, "gamma"),
        (&kb_d, "delta"),
    ] {
        create_minimal_kb(dir, name);
    }

    // Repo-local `.fes2-library.toml`
    let repo_toml = repo.join(".fes2-library.toml");
    std::fs::write(
        &repo_toml,
        "library = \"repo\"\n[kbs]\nalpha = \"kb-a\"\nbeta = { path = \"kb-b1\", read_only = false }\ndelta = \"kb-d\"\n",
    )
    .unwrap();

    // Active `$FES2_CONFIG`
    let active_cfg = tmp.path().join("active-config.toml");
    std::fs::write(
        &active_cfg,
        format!(
            "default_library = \"fallback\"\n\n[libraries.prod]\nalpha = \"{}\"\nbeta = {{ path = \"{}\", read_only = true }}\ngamma = \"{}\"\n\n[libraries.fallback]\nalpha = \"{}\"\n",
            kb_a.display(),
            kb_b2.display(),
            kb_c.display(),
            kb_a.display()
        ),
    )
    .unwrap();

    // Competing default XDG `config.toml` shadowed by `$FES2_CONFIG`
    let xdg_root = tmp.path().join("xdg");
    let xdg_cfg = xdg_root.join("fes2").join("config.toml");
    std::fs::create_dir_all(xdg_cfg.parent().unwrap()).unwrap();
    std::fs::write(
        &xdg_cfg,
        format!(
            "default_library = \"xdg-lib\"\n[libraries.xdg-lib]\nalpha = \"{}\"\n",
            kb_a.display()
        ),
    )
    .unwrap();

    let active_cfg_s = active_cfg.to_string_lossy().into_owned();
    let xdg_s = xdg_root.to_string_lossy().into_owned();
    let home_s = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("FES2_CONFIG", Some(&active_cfg_s)),
        ("FES2_LIBRARY", Some("prod")),
        ("XDG_CONFIG_HOME", Some(&xdg_s)),
        ("HOME", Some(&home_s)),
    ]);

    let which = library_which(&repo, false).unwrap();
    assert_eq!(which.library_name, "prod");
    assert_eq!(which.source_kind, "fes2_library_env");
    assert!(which.precedence_reason.contains("FES2_LIBRARY"));
    assert_eq!(
        PathBuf::from(&which.active_config_path),
        std::fs::canonicalize(&active_cfg).unwrap()
    );
    assert_eq!(which.kbs.len(), 3);
    assert!(which
        .shadowed_configs
        .iter()
        .any(|s| s.source_kind == "local_library_toml"));
    assert!(which
        .shadowed_configs
        .iter()
        .any(|s| s.source_kind == "default_library_config"));
    assert!(which
        .shadowed_configs
        .iter()
        .any(|s| s.source_kind == "default_user_config"));

    let diff = library_diff(&repo, false, None).unwrap();
    assert!(diff.has_competing_config && diff.has_drift);
    assert_eq!(diff.status, "drift_detected");
    assert_eq!(diff.matching_count, 1);
    assert_eq!(diff.only_in_active.len(), 1);
    assert_eq!(diff.only_in_active[0].kb, "gamma");
    assert_eq!(diff.only_in_other.len(), 1);
    assert_eq!(diff.only_in_other[0].kb, "delta");
    assert_eq!(diff.drifted.len(), 1);
    assert_eq!(diff.drifted[0].kb, "beta");
    assert!(diff.drifted[0].path_differs && diff.drifted[0].read_only_differs);
    assert!(diff.drifted[0].active_read_only && !diff.drifted[0].other_read_only);
}

#[test]
fn library_diff_reports_clean_no_drift_and_no_competing_config() {
    let tmp = TempDir::new().unwrap();
    let solo = tmp.path().join("solo-kb");
    create_minimal_kb(&solo, "solo");
    let empty_xdg_s = tmp.path().join("empty-xdg").to_string_lossy().into_owned();
    let home_s = tmp.path().join("empty-home").to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("FES2_CONFIG", None),
        ("FES2_LIBRARY", None),
        ("XDG_CONFIG_HOME", Some(&empty_xdg_s)),
        ("HOME", Some(&home_s)),
    ]);

    let clean_diff = library_diff(&solo, false, None).unwrap();
    assert!(!clean_diff.has_competing_config && !clean_diff.has_drift);
    assert_eq!(clean_diff.status, "no_competing_config");

    let mirror_toml = tmp.path().join("mirror.fes2-library.toml");
    std::fs::write(
        &mirror_toml,
        format!(
            "library = \"mirror\"\n[kbs]\nsolo = \"{}\"\n",
            solo.display()
        ),
    )
    .unwrap();
    let no_drift = library_diff(&solo, false, Some(&mirror_toml)).unwrap();
    assert!(no_drift.has_competing_config && !no_drift.has_drift);
    assert_eq!(no_drift.status, "no_drift");
    assert_eq!(no_drift.matching_count, 1);

    // Schema-level `read_only: true` in `kb.yaml` must not false-positive read_only drift
    let ro_kb = tmp.path().join("ro-kb");
    std::fs::create_dir_all(&ro_kb).unwrap();
    std::fs::write(
        ro_kb.join("kb.yaml"),
        "version: 2\nname: ro\nread_only: true\ntypes:\n  note:\n    fields:\n      topic: { type: string }\n",
    )
    .unwrap();
    let ro_toml = tmp.path().join("ro.fes2-library.toml");
    std::fs::write(
        &ro_toml,
        format!(
            "library = \"ro-lib\"\n[kbs]\nro = \"{}\"\n",
            ro_kb.display()
        ),
    )
    .unwrap();
    let ro_diff = library_diff(&ro_kb, false, Some(&ro_toml)).unwrap();
    assert!(
        !ro_diff.has_drift,
        "schema read_only should match: {ro_diff:?}"
    );
    assert_eq!(ro_diff.status, "no_drift");
}

#[cfg(unix)]
#[test]
fn undolog_and_save_user_config_refuse_symlink_targets() {
    let tmp = TempDir::new().unwrap();
    let victim = tmp.path().join("victim.txt");
    std::fs::write(&victim, b"untouched-secret").unwrap();
    let sym = tmp.path().join("link.toml");
    std::os::unix::fs::symlink(&victim, &sym).unwrap();

    let mut undo = UndoLog::new();
    let err = undo.write_file_atomic(&sym, b"overwrite").unwrap_err();
    assert_eq!(err.code, ErrorCode::IoError);
    assert_eq!(std::fs::read(&victim).unwrap(), b"untouched-secret");

    let cfg_err = save_user_config(&sym, &toml::Table::new(), &[], &mut undo).unwrap_err();
    assert_eq!(cfg_err.code, ErrorCode::IoError);
    assert_eq!(std::fs::read(&victim).unwrap(), b"untouched-secret");
}
