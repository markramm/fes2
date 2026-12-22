#![allow(clippy::unwrap_used)]

use fes2_engine::{
    add_registered_kb, add_registered_kb_with_force, discover_and_register_kbs, import_v1_registry,
    list_registered_kbs, list_registered_libraries, remove_registered_kb, trust_library_file,
    untrust_library_file, Engine,
};
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, LintRequest, Outcome, PatchOp,
    PatchRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Barrier, MutexGuard};
use tempfile::TempDir;

struct ScopedFes2Config<'a> {
    _guard: MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedFes2Config<'a> {
    fn set(path: &Path) -> Self {
        let guard = crate::env_lock();
        let prev = std::env::var_os("FES2_CONFIG");
        std::env::set_var("FES2_CONFIG", path);
        Self {
            _guard: guard,
            prev,
        }
    }
}

impl Drop for ScopedFes2Config<'_> {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("FES2_CONFIG", v),
            None => std::env::remove_var("FES2_CONFIG"),
        }
    }
}

fn init_kb(dir: &Path, cache: &Path, name: &str, template: InitTemplate) {
    Engine::new(dir)
        .with_cache_dir(cache)
        .execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.to_owned()),
            template,
        }))
        .unwrap();
}

#[test]
fn toml_edit_preserves_comments_whitespace_inline_tables_and_key_order() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-alpha");
    let kb_b = tmp.path().join("kb-beta");
    let kb_c = tmp.path().join("scan").join("kb-gamma");
    let kb_v1 = tmp.path().join("kb-v1");
    for (dir, name) in [
        (&kb_a, "alpha"),
        (&kb_b, "beta"),
        (&kb_c, "gamma"),
        (&kb_v1, "legacy"),
    ] {
        init_kb(dir, &cache, name, InitTemplate::Notes);
    }

    let cfg_path = tmp.path().join("config.toml");
    let initial = format!(
        r#"# Top operator config comment — must survive!
default_library = "prod" # inline default comment
z_custom_first = "order-1"
a_custom_second = "order-2"

# Trusted libraries comment
trusted_library_files = [
  "/existing/trusted/.fes2-library.toml", # keep existing trusted comment
]

[libraries.prod]
# Inline table comment
existing = {{ path = '{}', retention_ttl_days = 30 }} # inline kb comment

[libraries.sibling]
keep = '{}' # sibling comment
"#,
        kb_a.display(),
        kb_b.display()
    );
    std::fs::write(&cfg_path, initial).unwrap();
    let _env = ScopedFes2Config::set(&cfg_path);

    // 1. Add, discover, remove, import-v1, trust, untrust
    add_registered_kb(tmp.path(), "beta", &kb_b, Some("prod")).unwrap();
    discover_and_register_kbs(tmp.path(), &tmp.path().join("scan"), Some("prod")).unwrap();
    remove_registered_kb("beta", Some("prod")).unwrap();

    let v1_yaml = tmp.path().join("v1.yaml");
    std::fs::write(
        &v1_yaml,
        format!(
            "knowledge_bases:\n  - name: legacy\n    path: {}\n",
            kb_v1.display()
        ),
    )
    .unwrap();
    import_v1_registry(tmp.path(), &v1_yaml, Some("prod"), false, false).unwrap();

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let ws_toml = ws.join(".fes2-library.toml");
    std::fs::write(&ws_toml, "library = \"ws\"\n[kbs]\n").unwrap();
    trust_library_file(&ws, Some(&ws_toml)).unwrap();
    untrust_library_file(&ws, Some(&ws_toml)).unwrap();

    let raw_after = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(raw_after.contains("# Top operator config comment — must survive!"));
    assert!(raw_after.contains("# inline default comment"));
    assert!(raw_after.contains("# Trusted libraries comment"));
    assert!(raw_after.contains("# keep existing trusted comment"));
    assert!(raw_after.contains("# Inline table comment"));
    assert!(raw_after.contains("# inline kb comment"));
    assert!(raw_after.contains("# sibling comment"));

    // Inline table stayed an inline table (not expanded to [libraries.prod.existing])
    assert!(raw_after.contains("existing = {"));
    assert!(raw_after.contains("retention_ttl_days = 30"));
    assert!(!raw_after.contains("[libraries.prod.existing]"));

    // Key order preserved: z_custom_first still precedes a_custom_second
    let z_pos = raw_after.find("z_custom_first").unwrap();
    let a_pos = raw_after.find("a_custom_second").unwrap();
    assert!(z_pos < a_pos, "key order mutated:\n{raw_after}");
}

#[test]
fn kb_add_force_guard_refuses_overwrite_and_duplicate_path_alias_until_forced() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    init_kb(&kb_a, &cache, "alpha", InitTemplate::Notes);
    init_kb(&kb_b, &cache, "beta", InitTemplate::Notes);

    let cfg_path = tmp.path().join("config.toml");
    let _env = ScopedFes2Config::set(&cfg_path);

    let first = add_registered_kb(tmp.path(), "alpha", &kb_a, Some("work")).unwrap();
    assert_eq!(first.action, "added");

    // Same name, different path -> refused without --force
    let err_overwrite = add_registered_kb(tmp.path(), "alpha", &kb_b, Some("work")).unwrap_err();
    assert_eq!(err_overwrite.code, ErrorCode::Conflict);
    assert!(err_overwrite.message.contains("already registered"));

    // Same name, different path with --force -> updated with replaced summary
    let forced =
        add_registered_kb_with_force(tmp.path(), "alpha", &kb_b, Some("work"), true).unwrap();
    assert_eq!(forced.action, "updated");
    assert!(forced
        .replaced
        .as_deref()
        .is_some_and(|r| r.contains("previous path")));

    // Different name, same canonical path in SAME library -> refused without --force
    let err_alias = add_registered_kb(tmp.path(), "alpha-alias", &kb_b, Some("work")).unwrap_err();
    assert_eq!(err_alias.code, ErrorCode::Conflict);
    assert!(err_alias.message.contains("alpha"));

    // Different name, same canonical path in SAME library with --force -> succeeds
    let forced_alias =
        add_registered_kb_with_force(tmp.path(), "alpha-alias", &kb_b, Some("work"), true).unwrap();
    assert_eq!(forced_alias.action, "added");

    // Different library referencing the same path -> allowed without --force
    let cross_lib = add_registered_kb(tmp.path(), "shared", &kb_b, Some("archive")).unwrap();
    assert_eq!(cross_lib.action, "added");
}

#[test]
fn concurrent_toml_edit_writes_preserve_comments_and_lose_zero_entries() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let seed_kb = tmp.path().join("kb-seed");
    init_kb(&seed_kb, &cache, "seed", InitTemplate::Notes);

    let cfg_path = tmp.path().join("concurrent.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "# Concurrency header comment\ndefault_library = \"pool\"\n\n[libraries.pool]\nseed = {{ path = '{}', retention_ttl_days = 7 }}\n",
            seed_kb.display()
        ),
    )
    .unwrap();
    let _env = ScopedFes2Config::set(&cfg_path);

    let mut targets = Vec::new();
    for i in 0..8 {
        let name = format!("worker-{i}");
        let dir = tmp.path().join(&name);
        init_kb(&dir, &cache, &name, InitTemplate::Notes);
        targets.push((name, dir));
    }

    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for (name, dir) in targets {
        let cwd = tmp.path().to_path_buf();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            add_registered_kb(&cwd, &name, &dir, Some("pool")).unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let listed = list_registered_kbs(Some("pool")).unwrap();
    assert_eq!(listed.kbs.len(), 9);
    let raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(raw.contains("# Concurrency header comment"), "{raw}");
    assert!(raw.contains("seed = {"), "{raw}");
    assert!(raw.contains("retention_ttl_days = 7"), "{raw}");
}

#[test]
fn library_list_and_untrust_handle_existing_and_deleted_manifests() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    init_kb(&kb_a, &cache, "alpha", InitTemplate::Notes);

    let cfg_path = tmp.path().join("config.toml");
    let _env = ScopedFes2Config::set(&cfg_path);

    // Empty config returns clean empty list
    let empty = list_registered_libraries(tmp.path()).unwrap();
    assert!(empty.libraries.is_empty());
    assert!(empty.trusted_library_files.is_empty());

    add_registered_kb(tmp.path(), "alpha", &kb_a, Some("main")).unwrap();

    let ws1 = tmp.path().join("ws1");
    let ws2 = tmp.path().join("ws2");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::create_dir_all(&ws2).unwrap();
    let m1 = ws1.join(".fes2-library.toml");
    let m2 = ws2.join(".fes2-library.toml");
    std::fs::write(&m1, "library = \"lib-one\"\n[kbs]\n").unwrap();
    std::fs::write(&m2, "library = \"lib-two\"\n[kbs]\n").unwrap();

    trust_library_file(&ws1, None).unwrap();
    trust_library_file(&ws2, Some(&m2)).unwrap();

    let listed = list_registered_libraries(tmp.path()).unwrap();
    assert_eq!(listed.default_library.as_deref(), Some("main"));
    assert_eq!(listed.libraries.len(), 1);
    assert_eq!(listed.libraries[0].name, "main");
    assert_eq!(listed.libraries[0].kbs, vec!["alpha"]);
    assert_eq!(listed.trusted_library_files.len(), 2);
    assert!(listed
        .trusted_library_files
        .iter()
        .any(|t| t.library_name.as_deref() == Some("lib-one") && t.exists));

    // Untrust ws1 from inside ws1
    let untrusted1 = untrust_library_file(&ws1, None).unwrap();
    assert_eq!(untrusted1.removed_count, 1);
    assert_eq!(untrusted1.library.as_deref(), Some("lib-one"));

    // Untrusting again fails with NotFound
    assert_eq!(
        untrust_library_file(&ws1, None).unwrap_err().code,
        ErrorCode::NotFound
    );

    // Delete m2 from disk, verify list marks exists=false and untrust still removes it cleanly
    std::fs::remove_file(&m2).unwrap();
    let listed_missing = list_registered_libraries(tmp.path()).unwrap();
    assert_eq!(listed_missing.trusted_library_files.len(), 1);
    assert!(!listed_missing.trusted_library_files[0].exists);

    let untrusted2 = untrust_library_file(tmp.path(), Some(&m2)).unwrap();
    assert_eq!(untrusted2.removed_count, 1);
    assert!(untrusted2.library.is_none());
    assert!(list_registered_libraries(tmp.path())
        .unwrap()
        .trusted_library_files
        .is_empty());
}

#[test]
fn link_validation_enforces_target_existence_target_types_and_cross_kb() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let ws = tmp.path().join("ws");
    let kb_sw = ws.join("sw");
    let kb_ext = ws.join("ext");
    init_kb(&kb_sw, &cache, "sw", InitTemplate::Software);
    init_kb(&kb_ext, &cache, "ext", InitTemplate::Software);
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"multi\"\n\n[kbs]\nsw = \"sw\"\next = \"ext\"\n",
    )
    .unwrap();

    let eng = Engine::new(&ws).with_cache_dir(&cache);
    for (kb, etype, id, title, fields) in [
        ("sw", "adr", "adr-0001", "Decision One", BTreeMap::new()),
        ("sw", "note", "plain-note", "Plain Note", BTreeMap::new()),
        (
            "sw",
            "validation",
            "val-1",
            "Check One",
            BTreeMap::from([
                ("category".into(), json!("style")),
                ("check_command".into(), json!("cargo fmt --check")),
                ("pass_criteria".into(), json!("exit 0")),
            ]),
        ),
        ("ext", "adr", "ext-adr", "External ADR", BTreeMap::new()),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: etype.into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Body.\n".into(),
            dry_run: false,
        }))
        .unwrap();
    }

    let make_link = |dst: &str, validate: bool| {
        Request::Patch(PatchRequest {
            kb: Some("sw".into()),
            id: "val-1".into(),
            ops: vec![PatchOp::Append {
                field: "validates".into(),
                value: json!(dst),
            }],
            validate_link_targets: validate,
            ..Default::default()
        })
    };

    // 1. Missing target rejected with NotFound
    let err_missing = eng.execute(make_link("no-such-adr", true)).unwrap_err();
    assert_eq!(err_missing.code, ErrorCode::NotFound);
    assert!(err_missing
        .suggestion()
        .is_some_and(|s| s.contains("--force")));

    // 2. Bare cross-KB target rejected with NotFound + qualification hint
    let err_bare_cross = eng.execute(make_link("ext-adr", true)).unwrap_err();
    assert_eq!(err_bare_cross.code, ErrorCode::NotFound);
    assert!(err_bare_cross
        .suggestion()
        .is_some_and(|s| s.contains("ext:ext-adr")));

    // 3. Unknown target KB rejected with KbNotFound
    let err_bad_kb = eng.execute(make_link("ghost:adr-1", true)).unwrap_err();
    assert_eq!(err_bad_kb.code, ErrorCode::KbNotFound);

    // 4. Existing target with incompatible type (`note`, expected `component | adr`) -> ValidationFailed
    let err_type = eng.execute(make_link("plain-note", true)).unwrap_err();
    assert_eq!(err_type.code, ErrorCode::ValidationFailed);
    assert!(err_type.message.contains("plain-note"));
    assert!(err_type.suggestion().is_some_and(|s| s.contains("--force")));

    // 5. Valid same-KB and qualified cross-KB targets succeed
    let Outcome::Write(w1) = eng.execute(make_link("adr-0001", true)).unwrap() else {
        panic!("expected Write");
    };
    assert!(w1.changed);
    let Outcome::Write(w2) = eng.execute(make_link("ext:ext-adr", true)).unwrap() else {
        panic!("expected Write");
    };
    assert!(w2.changed);

    // 6. Forward link bypass (`validate_link_targets: false`) succeeds
    let Outcome::Write(w3) = eng.execute(make_link("future-adr", false)).unwrap() else {
        panic!("expected Write");
    };
    assert!(w3.changed);
}

#[test]
fn date_validation_strict_calendar_checks_in_create_patch_and_lint() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sw");
    let cache = tmp.path().join("cache");
    init_kb(&kb_dir, &cache, "sw", InitTemplate::Software);
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache);

    // Non-leap Feb 29, Feb 30, Apr 31, bad month, bogus RFC3339 all fail create
    for bad in [
        "2025-02-29",
        "2025-02-30",
        "2025-04-31",
        "2025-13-01",
        "2025-02-30T10:00:00Z",
        "not-a-date",
    ] {
        let err = eng
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "adr".into(),
                id: Some("adr-bad".into()),
                title: "Bad Date".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("date".into(), json!(bad))]),
                body: "Body.\n".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationFailed, "bad={bad}");
    }

    // Leap day 2024-02-29 and RFC3339 with offset succeed
    let mut leap_rel_path = String::new();
    for (id, good) in [
        ("adr-leap", "2024-02-29"),
        ("adr-tz", "2025-06-15T14:30:00+02:00"),
    ] {
        let Outcome::Write(w) = eng
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "adr".into(),
                id: Some(id.into()),
                title: "Good Date".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("date".into(), json!(good))]),
                body: "Body.\n".into(),
                dry_run: false,
            }))
            .unwrap()
        else {
            panic!("expected Write");
        };
        if id == "adr-leap" {
            leap_rel_path = w.path;
        }
    }

    // Patch rejects bogus calendar date
    let patch_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "adr-leap".into(),
            ops: vec![PatchOp::Set {
                field: "date".into(),
                value: json!("2025-02-30"),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(patch_err.code, ErrorCode::ValidationFailed);

    // Lint catches hand-edited bogus date on disk
    let file_path = kb_dir.join(&leap_rel_path);
    let raw = std::fs::read_to_string(&file_path).unwrap();
    std::fs::write(&file_path, raw.replace("2024-02-29", "2025-02-29")).unwrap();
    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            rules: vec!["schema_validation".into()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(lint
        .findings
        .iter()
        .any(|f| f.id.as_deref() == Some("adr-leap") && f.message.contains("2025-02-29")));
}
