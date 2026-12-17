#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_engine::{
    add_registered_kb, discover_and_register_kbs, remove_registered_kb, trust_library_file, Engine,
};
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, LintRequest,
    MoveRequest, Outcome, PatchOp, PatchRequest, QueryRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct ScopedFes2Config<'a> {
    _guard: MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedFes2Config<'a> {
    fn set(path: &std::path::Path) -> Self {
        let guard = ENV_LOCK.lock().unwrap();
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

fn init_kb(dir: &std::path::Path, cache: &std::path::Path, name: &str, template: InitTemplate) {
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
fn registry_preserves_defaults_array_tables_and_rejects_invalid_inputs() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    init_kb(&kb_a, &cache, "kb-a", InitTemplate::Notes);
    init_kb(&kb_b, &cache, "kb-b", InitTemplate::Notes);

    let cfg_path = tmp.path().join("nested-cfg").join("config.toml");
    let _env = ScopedFes2Config::set(&cfg_path);

    // Non-existent config on remove -> KbNotFound
    assert_eq!(
        remove_registered_kb("kb-a", None).unwrap_err().code,
        ErrorCode::KbNotFound
    );

    // Creating new config from scratch sets default_library = "default"
    let first = add_registered_kb(tmp.path(), "kb-a", &kb_a, None).unwrap();
    assert_eq!(first.action, "added");
    assert_eq!(first.library, "default");

    // Rewrite config with [defaults], [[library_profiles]], and sibling [libraries.*]
    let rich_toml = format!(
        r#"default_library = "main"

[defaults]
format = "json"
limit = 50

[[library_profiles]]
name = "fast"
budget = 1200

[libraries.main]
alpha = "{}"

[libraries.archive]
alpha = "{}"
"#,
        kb_a.display(),
        kb_b.display()
    );
    std::fs::write(&cfg_path, rich_toml).unwrap();

    // Add and remove in `main`, verify [defaults], [[library_profiles]], and [libraries.archive] survive
    add_registered_kb(tmp.path(), "beta", &kb_b, Some("main")).unwrap();
    remove_registered_kb("beta", Some("main")).unwrap();

    let after_raw = std::fs::read_to_string(&cfg_path).unwrap();
    let parsed: toml::Table = toml::from_str(&after_raw).unwrap();
    assert_eq!(parsed["defaults"]["format"].as_str(), Some("json"));
    assert_eq!(parsed["defaults"]["limit"].as_integer(), Some(50));
    assert_eq!(parsed["library_profiles"][0]["name"].as_str(), Some("fast"));
    assert!(parsed["libraries"]["archive"]["alpha"].as_str().is_some());

    // Invalid KB names and missing kb.yaml
    for bad_name in ["", "a:b", "a/b", "a b"] {
        assert_eq!(
            add_registered_kb(tmp.path(), bad_name, &kb_a, Some("main"))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }
    let empty_dir = tmp.path().join("not-a-kb");
    std::fs::create_dir_all(&empty_dir).unwrap();
    assert_eq!(
        add_registered_kb(tmp.path(), "missing", &empty_dir, Some("main"))
            .unwrap_err()
            .code,
        ErrorCode::KbNotFound
    );

    // Ambiguous remove across two libraries when default_library is absent
    std::fs::write(
        &cfg_path,
        format!(
            "[libraries.one]\nshared = \"{}\"\n[libraries.two]\nshared = \"{}\"\n",
            kb_a.display(),
            kb_b.display()
        ),
    )
    .unwrap();
    let ambig_err = remove_registered_kb("shared", None).unwrap_err();
    assert_eq!(ambig_err.code, ErrorCode::InvalidArgument);
    assert_eq!(ambig_err.did_you_mean().len(), 2);
}

#[test]
fn discover_skips_invalid_hidden_template_existing_and_conflicting_kbs() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let root = tmp.path().join("scan-root");
    let outside_conflict = tmp.path().join("outside-conflict");
    init_kb(
        &outside_conflict,
        &cache,
        "conflict-kb",
        InitTemplate::Notes,
    );

    let kb_valid = root.join("valid-kb");
    let kb_existing = root.join("existing-kb");
    let kb_conflict = root.join("sub").join("conflict-kb");
    init_kb(&kb_valid, &cache, "valid-kb", InitTemplate::Notes);
    init_kb(&kb_existing, &cache, "existing-kb", InitTemplate::Notes);
    init_kb(&kb_conflict, &cache, "conflict-kb", InitTemplate::Notes);

    // Invalid / skipped directories under scan-root
    let bad_yaml_dir = root.join("broken-kb");
    std::fs::create_dir_all(&bad_yaml_dir).unwrap();
    std::fs::write(bad_yaml_dir.join("kb.yaml"), "version: 99\nname: [broken\n").unwrap();

    for skip_dir in [
        root.join(".hidden-kb"),
        root.join("_templates").join("tpl-kb"),
        root.join("target").join("build-kb"),
        root.join("node_modules").join("dep-kb"),
    ] {
        init_kb(&skip_dir, &cache, "skip-me", InitTemplate::Notes);
    }
    std::fs::create_dir_all(root.join("plain-dir")).unwrap();

    let cfg_path = tmp.path().join("config.toml");
    let canon_existing = std::fs::canonicalize(&kb_existing).unwrap();
    let canon_outside = std::fs::canonicalize(&outside_conflict).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"main\"\n\n[libraries.main]\nexisting-kb = \"{}\"\nconflict-kb = \"{}\"\n",
            canon_existing.display(),
            canon_outside.display()
        ),
    )
    .unwrap();
    let _env = ScopedFes2Config::set(&cfg_path);

    let disc = discover_and_register_kbs(tmp.path(), &root, None).unwrap();
    assert_eq!(disc.added_count, 1);
    assert_eq!(disc.existing_count, 1);
    assert_eq!(disc.discovered.len(), 3);
    assert!(disc
        .discovered
        .iter()
        .any(|d| d.kb == "valid-kb" && d.action == "added"));
    assert!(disc
        .discovered
        .iter()
        .any(|d| d.kb == "existing-kb" && d.action == "existing"));
    assert!(disc
        .discovered
        .iter()
        .any(|d| d.kb == "conflict-kb" && d.action == "conflict"));

    // Conflict entry in config must not be overwritten
    let cfg_after: toml::Table =
        toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(
        cfg_after["libraries"]["main"]["conflict-kb"].as_str(),
        Some(canon_outside.to_str().unwrap())
    );
    assert!(cfg_after["libraries"]["main"]
        .as_table()
        .unwrap()
        .get("broken-kb")
        .is_none());
    assert!(cfg_after["libraries"]["main"]
        .as_table()
        .unwrap()
        .get("skip-me")
        .is_none());

    // Error handling on bad discovery root
    assert_eq!(
        discover_and_register_kbs(tmp.path(), &tmp.path().join("nope"), None)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let regular_file = tmp.path().join("not-a-dir.txt");
    std::fs::write(&regular_file, "hi").unwrap();
    assert_eq!(
        discover_and_register_kbs(tmp.path(), &regular_file, None)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn library_trust_handles_errors_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let _env = ScopedFes2Config::set(&cfg_path);

    let no_lib_dir = tmp.path().join("no-lib");
    std::fs::create_dir_all(&no_lib_dir).unwrap();
    assert_eq!(
        trust_library_file(&no_lib_dir, None).unwrap_err().code,
        ErrorCode::NotFound
    );

    let bad_lib_dir = tmp.path().join("bad-lib");
    std::fs::create_dir_all(&bad_lib_dir).unwrap();
    std::fs::write(bad_lib_dir.join(".fes2-library.toml"), "not valid toml [[[").unwrap();
    assert_eq!(
        trust_library_file(&bad_lib_dir, None).unwrap_err().code,
        ErrorCode::SchemaMismatch
    );

    let good_lib_dir = tmp.path().join("good-lib");
    std::fs::create_dir_all(good_lib_dir.join("nested")).unwrap();
    std::fs::write(
        good_lib_dir.join(".fes2-library.toml"),
        "library = \"good\"\n[kbs]\n",
    )
    .unwrap();

    // Non-array trusted_library_files in config -> SchemaMismatch
    std::fs::write(&cfg_path, "trusted_library_files = \"not-an-array\"\n").unwrap();
    assert_eq!(
        trust_library_file(&good_lib_dir, None).unwrap_err().code,
        ErrorCode::SchemaMismatch
    );

    // Valid trust from nested subdir (ancestor walk-up) + repeated call is idempotent
    std::fs::write(&cfg_path, "default_library = \"good\"\n").unwrap();
    let first = trust_library_file(&good_lib_dir.join("nested"), None).unwrap();
    assert!(!first.already_trusted);
    assert_eq!(first.library, "good");

    let second = trust_library_file(
        &good_lib_dir,
        Some(std::path::Path::new(".fes2-library.toml")),
    )
    .unwrap();
    assert!(second.already_trusted);
    let parsed: toml::Table = toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(parsed["trusted_library_files"].as_array().unwrap().len(), 1);
}

fn create_sw_entry(
    engine: &Engine,
    etype: &str,
    id: Option<&str>,
    title: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> String {
    let out = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: etype.to_owned(),
            id: id.map(str::to_owned),
            title: title.to_owned(),
            summary: None,
            tags: vec![],
            fields,
            body: "Body.".into(),
            dry_run: false,
        }))
        .unwrap();
    assert!(matches!(out, Outcome::Write(_)));
    if let Outcome::Write(w) = out {
        w.id
    } else {
        String::new()
    }
}

#[test]
fn software_template_dry_run_today_and_standards_crud() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sw");
    let cache = tmp.path().join("cache");
    init_kb(&kb_dir, &cache, "sw", InitTemplate::Software);
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache);

    let today_utc = Utc::now().format("%Y-%m-%d").to_string();
    let dry_adr = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "adr".into(),
            id: None,
            title: "Dry Run ADR".into(),
            summary: None,
            tags: vec![],
            fields: BTreeMap::new(),
            body: "Body.".into(),
            dry_run: true,
        }))
        .unwrap();
    assert!(matches!(dry_adr, Outcome::Write(_)));
    if let Outcome::Write(w) = dry_adr {
        assert!(w.dry_run);
        let diff = w.diff.as_deref().unwrap();
        assert!(diff.contains(&today_utc), "diff: {diff}");
        assert_eq!(today_utc.len(), 10);
        assert!(diff.contains("+date:"), "diff: {diff}");
    }

    let adr_id = create_sw_entry(&engine, "adr", None, "Core Design", BTreeMap::new());
    create_sw_entry(
        &engine,
        "component",
        Some("comp-a"),
        "Component A",
        BTreeMap::from([
            ("kind".into(), json!("crate")),
            ("repo_path".into(), json!("crates/a")),
            ("implements".into(), json!([adr_id])),
        ]),
    );
    create_sw_entry(
        &engine,
        "validation",
        Some("val-fmt"),
        "Rustfmt clean",
        BTreeMap::from([
            ("category".into(), json!("style")),
            ("check_command".into(), json!("cargo fmt --check")),
            ("pass_criteria".into(), json!("exit 0")),
            ("validates".into(), json!(["comp-a"])),
        ]),
    );
    create_sw_entry(
        &engine,
        "convention",
        Some("conv-err"),
        "Structured errors",
        BTreeMap::from([
            ("category".into(), json!("architecture")),
            ("governs".into(), json!(["adr-0001"])),
        ]),
    );

    let patched = engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "val-fmt".into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Append {
                field: "validates".into(),
                value: json!("adr-0001"),
            }],
            ..Default::default()
        }))
        .unwrap();
    assert!(matches!(patched, Outcome::Write(w) if w.changed));

    let got_val = engine
        .execute(Request::Get(GetRequest {
            id: "val-fmt".into(),
            ..Default::default()
        }))
        .unwrap();
    if let Outcome::Entry(e) = got_val {
        assert_eq!(e.path, "standards/val-fmt.md");
        assert_eq!(
            e.fields.get("validates").unwrap(),
            &json!(["comp-a", "adr-0001"])
        );
    }

    let q_std = engine
        .execute(Request::Query(QueryRequest {
            entry_types: vec!["validation".into(), "convention".into()],
            limit: 10,
            ..Default::default()
        }))
        .unwrap();
    assert!(matches!(q_std, Outcome::Query(q) if q.total == 2));
}

#[test]
fn software_template_standards_move_delete_and_lint_enforcement() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sw");
    let cache = tmp.path().join("cache");
    init_kb(&kb_dir, &cache, "sw", InitTemplate::Software);
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache);

    create_sw_entry(&engine, "adr", None, "Core Design", BTreeMap::new());
    create_sw_entry(
        &engine,
        "note",
        Some("plain-note"),
        "Plain Note",
        BTreeMap::new(),
    );
    create_sw_entry(
        &engine,
        "convention",
        Some("conv-err"),
        "Structured errors",
        BTreeMap::from([
            ("category".into(), json!("architecture")),
            ("governs".into(), json!(["adr-0001"])),
        ]),
    );

    let mv_err = engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "conv-err".into(),
            new_rel_path: "notes/conv-err.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }))
        .unwrap_err();
    assert_eq!(mv_err.code, ErrorCode::SchemaMismatch);

    std::fs::write(
        kb_dir.join("notes").join("bad-val.md"),
        "---\nid: bad-val\ntitle: Bad Val\ntype: validation\ncategory: bogus_cat\nvalidates:\n  - plain-note\n---\nMissing check_command/pass_criteria and outside standards/.\n",
    )
    .unwrap();
    let lint_out = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap();
    if let Outcome::Lint(l) = lint_out {
        assert!(l.error_count >= 2, "findings: {:?}", l.findings);
        assert!(l.findings.iter().any(|f| f.rule == "enforce_path"));
        assert!(l.findings.iter().any(|f| f.rule == "schema_validation"));
    }

    std::fs::remove_file(kb_dir.join("notes").join("bad-val.md")).unwrap();
    let del = engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "conv-err".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: false,
            force: true,
        }))
        .unwrap();
    assert!(matches!(del, Outcome::Write(w) if w.changed));
}
