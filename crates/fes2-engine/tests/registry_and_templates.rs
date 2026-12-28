#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_engine::{
    add_registered_kb, discover_and_register_kbs, discover_library, list_registered_kbs,
    remove_registered_kb, trust_library_file, Engine,
};
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, LintRequest, Outcome, QueryRequest,
    Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::MutexGuard;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

struct ScopedFes2Config<'a> {
    _guard: MutexGuard<'a, ()>,
    prev: Option<std::ffi::OsString>,
}

impl<'a> ScopedFes2Config<'a> {
    fn set(path: &std::path::Path) -> Self {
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
fn atomic_registry_edits_preserve_sibling_libraries_tables_and_keys() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-alpha");
    let kb_b = tmp.path().join("kb-beta");
    let kb_c = tmp.path().join("nested").join("kb-gamma");
    init_kb(&kb_a, &cache, "alpha", InitTemplate::Notes);
    init_kb(&kb_b, &cache, "beta", InitTemplate::Notes);
    init_kb(&kb_c, &cache, "gamma", InitTemplate::Notes);

    let cfg_path = tmp.path().join("config.toml");
    let initial_toml = format!(
        r#"default_library = "prod"
custom_note = "preserve-me"
trusted_library_files = ["/existing/one/.fes2-library.toml"]

[custom_section]
flag = true

[libraries.prod]
existing = {{ path = '{}', retention_ttl_days = 30 }}

[libraries.sibling]
other = '{}'
"#,
        kb_a.display(),
        kb_b.display()
    );
    std::fs::write(&cfg_path, initial_toml).unwrap();
    let _env = ScopedFes2Config::set(&cfg_path);

    // Add to prod library
    let added = add_registered_kb(tmp.path(), "beta", &kb_b, Some("prod")).unwrap();
    assert_eq!(added.action, "added");
    assert_eq!(added.library, "prod");

    // Update table-form KB preserves retention_ttl_days
    let updated = add_registered_kb(tmp.path(), "existing", &kb_a, Some("prod")).unwrap();
    assert_eq!(updated.action, "updated");

    // Discover nested KB into prod
    let disc = discover_and_register_kbs(tmp.path(), &tmp.path().join("nested"), None).unwrap();
    assert_eq!(disc.library, "prod");
    assert_eq!(disc.added_count, 1);

    // Second discover is idempotent
    let disc2 = discover_and_register_kbs(tmp.path(), &tmp.path().join("nested"), None).unwrap();
    assert_eq!(disc2.added_count, 0);
    assert_eq!(disc2.existing_count, 1);

    // Remove beta from prod
    let rem = remove_registered_kb("beta", Some("prod")).unwrap();
    assert_eq!(rem.action, "removed");

    // Trust a local .fes2-library.toml referencing escaping path
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let lib_toml = ws.join(".fes2-library.toml");
    std::fs::write(
        &lib_toml,
        "library = \"ws-lib\"\n\n[kbs]\nalpha = \"../kb-alpha\"\n",
    )
    .unwrap();
    assert_eq!(
        discover_library(&ws, Some(&cache)).unwrap_err().code,
        ErrorCode::LibraryTrustViolation
    );
    let tr1 = trust_library_file(&ws, None).unwrap();
    assert!(!tr1.already_trusted);
    assert_eq!(tr1.library, "ws-lib");
    let tr2 = trust_library_file(&ws, Some(&lib_toml)).unwrap();
    assert!(tr2.already_trusted);
    assert!(discover_library(&ws, Some(&cache)).is_ok());

    // Verify sibling tables/keys/libraries and retention_ttl_days survived intact
    let raw_after = std::fs::read_to_string(&cfg_path).unwrap();
    let parsed: toml::Table = toml::from_str(&raw_after).unwrap();
    assert_eq!(parsed["custom_note"].as_str(), Some("preserve-me"));
    assert_eq!(parsed["custom_section"]["flag"].as_bool(), Some(true));
    assert_eq!(
        parsed["libraries"]["prod"]["existing"]["retention_ttl_days"].as_integer(),
        Some(30)
    );
    assert!(parsed["libraries"]["sibling"]["other"].as_str().is_some());
    assert!(parsed["libraries"]["prod"]
        .as_table()
        .unwrap()
        .get("beta")
        .is_none());
    assert_eq!(parsed["trusted_library_files"].as_array().unwrap().len(), 2);

    let listed = list_registered_kbs(Some("prod")).unwrap();
    assert_eq!(listed.kbs.len(), 2);
}

fn create_simple(
    engine: &Engine,
    entry_type: &str,
    id: Option<&str>,
    title: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> String {
    let out = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: entry_type.to_owned(),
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
fn software_template_includes_standards_and_adr_today_default() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sw-kb");
    let cache = tmp.path().join("cache");
    init_kb(&kb_dir, &cache, "sw", InitTemplate::Software);
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache);

    let today_utc = Utc::now().format("%Y-%m-%d").to_string();
    let adr_id = create_simple(&engine, "adr", None, "Use boring Rust", BTreeMap::new());
    assert_eq!(adr_id, "adr-0001");

    let get_out = engine
        .execute(Request::Get(fes2_model::GetRequest {
            id: "adr-0001".into(),
            ..Default::default()
        }))
        .unwrap();
    assert!(matches!(get_out, Outcome::Entry(_)));
    if let Outcome::Entry(adr_entry) = get_out {
        assert_eq!(
            adr_entry.fields.get("date").and_then(|v| v.as_str()),
            Some(today_utc.as_str())
        );
    }

    create_simple(
        &engine,
        "adr",
        None,
        "Explicit Date ADR",
        BTreeMap::from([("date".into(), json!("2025-05-01"))]),
    );
    create_simple(
        &engine,
        "component",
        Some("core-engine"),
        "Core Engine",
        BTreeMap::from([
            ("kind".into(), json!("crate")),
            ("repo_path".into(), json!("crates/core")),
            ("implements".into(), json!(["adr-0001"])),
        ]),
    );
    create_simple(
        &engine,
        "validation",
        Some("val-no-unwrap"),
        "No unwrap in libs",
        BTreeMap::from([
            ("category".into(), json!("style")),
            ("check_command".into(), json!("cargo clippy -- -D warnings")),
            ("pass_criteria".into(), json!("exit 0")),
            ("validates".into(), json!(["core-engine", "adr-0001"])),
        ]),
    );
    create_simple(
        &engine,
        "convention",
        Some("conv-small-fns"),
        "Keep functions concise",
        BTreeMap::from([
            ("category".into(), json!("rust_style")),
            ("governs".into(), json!(["core-engine", "adr-0001"])),
        ]),
    );

    let lint_out = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap();
    assert!(matches!(lint_out, Outcome::Lint(_)));
    if let Outcome::Lint(lint) = lint_out {
        assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);
        assert_eq!(lint.warning_count, 0, "findings: {:?}", lint.findings);
    }
}

#[test]
fn query_sorts_by_mtime_and_updated_deterministically() {
    let _env = crate::env_lock();
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("mtime-kb");
    let cache = tmp.path().join("cache");
    init_kb(&kb_dir, &cache, "mt", InitTemplate::Notes);
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache);

    for (id, secs_offset) in [("oldest", 1_000u64), ("middle", 2_000), ("newest", 3_000)] {
        engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "note".into(),
                id: Some(id.into()),
                title: format!("Note {id}"),
                summary: None,
                tags: vec![],
                fields: BTreeMap::new(),
                body: format!("Body {id}."),
                dry_run: false,
            }))
            .unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(kb_dir.join("notes").join(format!("{id}.md")))
            .unwrap();
        file.set_modified(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs_offset),
        )
        .unwrap();
    }

    for sort_expr in ["-mtime", "mtime", "-updated", "updated"] {
        let q_out = engine
            .execute(Request::Query(QueryRequest {
                sort: Some(sort_expr.into()),
                ..QueryRequest::default()
            }))
            .unwrap();
        assert!(matches!(q_out, Outcome::Query(_)));
        if let Outcome::Query(q) = q_out {
            let ids: Vec<&str> = q.hits.iter().map(|h| h.id.as_str()).collect();
            assert_eq!(ids, vec!["newest", "middle", "oldest"], "sort={sort_expr}");
        }
    }

    for sort_expr in ["mtime:asc", "updated:asc"] {
        let q_out = engine
            .execute(Request::Query(QueryRequest {
                sort: Some(sort_expr.into()),
                ..QueryRequest::default()
            }))
            .unwrap();
        assert!(matches!(q_out, Outcome::Query(_)));
        if let Outcome::Query(q) = q_out {
            let ids: Vec<&str> = q.hits.iter().map(|h| h.id.as_str()).collect();
            assert_eq!(ids, vec!["oldest", "middle", "newest"], "sort={sort_expr}");
        }
    }
}
