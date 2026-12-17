#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cache: &TestCache, cwd: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = cache
        .fes_command(env!("CARGO_BIN_EXE_fes"), cwd)
        .env("XDG_CONFIG_HOME", cache.state_path())
        .arg("--format")
        .arg("json")
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

fn run_fes_no_c(cache: &TestCache, cwd: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .current_dir(cwd)
        .env("FES2_CACHE_DIR", cache.path())
        .env("FES2_STATE_DIR", cache.state_path())
        .env("FES2_NO_DAEMON", "1")
        .env("XDG_CONFIG_HOME", cache.state_path())
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .arg("--format")
        .arg("json")
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

fn write_user_config(cache: &TestCache, toml_body: &str) -> TestResult {
    let cfg_dir = cache.state_path().join("fes2");
    std::fs::create_dir_all(&cfg_dir)?;
    std::fs::write(cfg_dir.join("config.toml"), toml_body)?;
    Ok(())
}

#[test]
fn schemaless_subdir_resolves_registered_kb_and_docs_repo_does_not_hijack_default_library(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    let reg_schemaless = tmp.path().join("notes-kb");
    let reg_sub = reg_schemaless.join("deep/topic");
    std::fs::create_dir_all(&reg_sub)?;
    std::fs::write(
        reg_sub.join("entry-a.md"),
        "---\nid: entry-a\ntitle: Entry A\n---\nInside registered schema-less KB.\n",
    )?;
    let second_kb = tmp.path().join("other-kb");
    std::fs::create_dir_all(&second_kb)?;
    std::fs::write(
        second_kb.join("entry-b.md"),
        "---\nid: entry-b\ntitle: Entry B\n---\nSecond KB in default library.\n",
    )?;

    let cfg = format!(
        "default_library = \"main\"\n\n[libraries.main]\nnotes = \"{}\"\nother = \"{}\"\n",
        reg_schemaless.display(),
        second_kb.display(),
    );
    write_user_config(&cache, &cfg)?;

    // (a) Running inside a subdirectory of the registered schema-less KB (without -C) opens
    // the full library rather than splitting off an isolated StandaloneKb.
    let (code, orient_sub, err) = run_fes_no_c(&cache, &reg_sub, &["orient"])?;
    assert_eq!(code, 0, "orient in subdir failed: {err}");
    let kb_names: Vec<&str> = orient_sub["kbs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert!(kb_names.contains(&"notes"), "kbs={kb_names:?}");
    assert!(kb_names.contains(&"other"), "kbs={kb_names:?}");

    // (b) An ordinary repo directory containing CHANGELOG.md, docs/README.md, and docs/guide.md
    // must NOT hijack a configured default_library when invoked without -C.
    let ordinary_repo = tmp.path().join("ordinary-repo");
    std::fs::create_dir_all(ordinary_repo.join("docs"))?;
    std::fs::write(ordinary_repo.join("CHANGELOG.md"), "# Changelog\n")?;
    std::fs::write(ordinary_repo.join("docs/README.md"), "# Docs\n")?;
    std::fs::write(ordinary_repo.join("docs/guide.md"), "# Guide\n")?;

    let (code, orient_repo, err) = run_fes_no_c(&cache, &ordinary_repo, &["orient"])?;
    assert_eq!(code, 0, "orient in ordinary repo failed: {err}");
    let repo_kbs: Vec<&str> = orient_repo["kbs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert!(
        repo_kbs.contains(&"notes"),
        "expected default_library: {repo_kbs:?}"
    );
    assert!(
        repo_kbs.contains(&"other"),
        "expected default_library: {repo_kbs:?}"
    );
    assert!(!repo_kbs.contains(&"ordinary-repo"));

    // (c) Explicitly passing -C <dir> still opens an ad-hoc schema-less directory.
    let (code, orient_explicit, err) = run_fes(&cache, &ordinary_repo, &["orient"])?;
    assert_eq!(code, 0, "explicit -C orient failed: {err}");
    let explicit_kbs: Vec<&str> = orient_explicit["kbs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert_eq!(explicit_kbs, vec!["ordinary-repo"]);
    Ok(())
}

#[test]
fn schemaless_subdir_resolves_ancestor_library_toml_and_ignores_hidden_excluded_noise() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    // Part 1: subdirectory of a schema-less KB listed in an ancestor .fes2-library.toml.
    let ws = tmp.path().join("ws");
    let kb_a = ws.join("alpha");
    let kb_b = ws.join("beta");
    let sub_a = kb_a.join("nested/sub");
    std::fs::create_dir_all(&sub_a)?;
    std::fs::create_dir_all(&kb_b)?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ws-lib\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )?;
    std::fs::write(sub_a.join("a1.md"), "---\nid: a1\ntitle: A1\n---\nBody.\n")?;
    std::fs::write(kb_b.join("b1.md"), "---\nid: b1\ntitle: B1\n---\nBody.\n")?;

    let (code, orient_val, err) = run_fes(&cache, &sub_a, &["orient"])?;
    assert_eq!(
        code, 0,
        "orient from subdir of library.toml KB failed: {err}"
    );
    let names: Vec<&str> = orient_val["kbs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert!(
        names.contains(&"alpha") && names.contains(&"beta"),
        "names={names:?}"
    );

    // Part 2: >500 hidden files + excluded node_modules/target dirs do not starve schema-less scan.
    let noisy = tmp.path().join("noisy-kb");
    std::fs::create_dir_all(noisy.join("node_modules/pkg"))?;
    std::fs::create_dir_all(noisy.join("target/debug"))?;
    for i in 0..520 {
        std::fs::write(noisy.join(format!(".hidden-{i:04}.md")), "# hidden\n")?;
    }
    std::fs::write(noisy.join("node_modules/pkg/dep.md"), "# dep\n")?;
    std::fs::write(noisy.join("target/debug/out.md"), "# out\n")?;
    std::fs::write(
        noisy.join("zzzz-real-note.md"),
        "---\nid: real-note\ntitle: Real Note\n---\nVisible entry.\n",
    )?;

    let (code, get_val, err) = run_fes(&cache, &noisy, &["get", "real-note"])?;
    assert_eq!(code, 0, "get in noisy schema-less KB failed: {err}");
    assert_eq!(get_val["id"], "real-note");
    Ok(())
}

#[test]
fn target_types_allows_schemaless_kb_and_bare_format1_links_still_lints_unqualified() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    let ws = tmp.path().join("ws");
    let typed = ws.join("typed");
    let raw = ws.join("raw");
    std::fs::create_dir_all(&typed)?;
    std::fs::create_dir_all(&raw)?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"xref-lib\"\n[kbs]\ntyped = \"typed\"\nraw = \"raw\"\n",
    )?;
    std::fs::write(
        typed.join("kb.yaml"),
        concat!(
            "name: typed\n",
            "types:\n",
            "  claim:\n",
            "    fields:\n",
            "      supports:\n",
            "        type: ref\n",
            "        target_types: [note]\n",
            "        relation: supports\n",
        ),
    )?;
    std::fs::write(
        raw.join("r1.md"),
        "---\nid: r1\ntitle: Raw One\n---\nSchema-less target.\n",
    )?;
    std::fs::write(
        raw.join("r2.md"),
        "---\nid: r2\ntitle: Raw Two\n---\nSecond target.\n",
    )?;
    // Claim has BOTH a qualified top-level `supports: raw:r1` AND a bare Format-1 `links:` item
    // with the same relation `supports` pointing to `r2` (which lives in `raw`).
    std::fs::write(
        typed.join("c1.md"),
        concat!(
            "---\n",
            "id: c1\n",
            "title: Claim One\n",
            "type: claim\n",
            "supports: raw:r1\n",
            "links:\n",
            "  - target: r2\n",
            "    relation: supports\n",
            "---\n",
            "Body.\n",
        ),
    )?;

    let (code, lint_val, _err) = run_fes(&cache, &ws, &["lint"])?;
    assert_eq!(
        code, 1,
        "expected single unqualified_cross_kb error: {lint_val}"
    );
    assert_eq!(lint_val["error_count"], 1, "got: {lint_val}");
    assert_eq!(
        lint_val["broken_links"]["unqualified_cross_kb"], 1,
        "got: {lint_val}"
    );
    let findings = lint_val["findings"].as_array().unwrap();
    // Cross-KB target_types against schema-less `raw` must NOT produce a schema_validation error.
    assert!(
        !findings
            .iter()
            .any(|f| f["rule"] == "schema_validation" && f["severity"] == "error"),
        "unexpected schema error: {findings:?}"
    );
    // Bare `r2` inside `links:` must be classified as unqualified_cross_kb (not missing).
    assert!(
        findings.iter().any(|f| {
            f["rule"] == "broken_link"
                && f["classification"] == "unqualified_cross_kb"
                && f["message"].as_str().unwrap_or("").contains("r2")
        }),
        "expected unqualified_cross_kb for bare links target r2: {findings:?}"
    );
    Ok(())
}

#[test]
fn format1_links_shape_warnings_and_unknown_field_type_non_string_and_permissive_type() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    let kb = tmp.path().join("f1-lint");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(
        kb.join("kb.yaml"),
        concat!(
            "name: f1-lint\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      rating:\n",
            "        type: custom_stars_widget\n",
        ),
    )?;
    // Entry 1: non-string value on unknown Format-1 field type + malformed links array entries.
    std::fs::write(
        kb.join("e1.md"),
        concat!(
            "---\n",
            "id: e1\n",
            "title: Entry One\n",
            "type: note\n",
            "rating: 5\n",
            "links:\n",
            "  - target: \".md\"\n",
            "    relation: 123\n",
            "    kb: 456\n",
            "  - target: \"other:e2\"\n",
            "    kb: \"conflict\"\n",
            "---\n",
            "Body.\n",
        ),
    )?;
    // Entry 2: non-array undeclared `links`.
    std::fs::write(
        kb.join("e2.md"),
        "---\nid: e2\ntitle: Entry Two\ntype: note\nlinks: \"not-a-list\"\n---\nBody.\n",
    )?;
    // Entry 3: undeclared entry type.
    std::fs::write(
        kb.join("e3.md"),
        "---\nid: e3\ntitle: Entry Three\ntype: custom_kind\n---\nBody.\n",
    )?;

    let (code, lint_val, err) = run_fes(&cache, &kb, &["lint"])?;
    assert_eq!(
        code, 0,
        "Format-1 lint should have 0 errors: {lint_val} {err}"
    );
    let findings = lint_val["findings"].as_array().unwrap();
    let msgs: Vec<&str> = findings
        .iter()
        .filter_map(|f| f["message"].as_str())
        .collect();
    assert!(
        findings.iter().any(|f| f["rule"] == "unknown_field_type"),
        "expected unknown_field_type warning: {findings:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("resolves to an empty entry id")),
        "missing .md empty target warning: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("'relation' must be a string")),
        "missing non-string relation warning: {msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("'kb' must be a string")),
        "missing non-string kb warning: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("conflicts with target prefix")),
        "missing conflicting kb warning: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("links must be a list of link objects")),
        "missing non-array links warning: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("unknown entry type 'custom_kind'")),
        "missing unknown entry type warning: {msgs:?}"
    );

    // Low #13: `lint --permissive` suppresses the undeclared entry type finding.
    let (code, perm_val, err) = run_fes(&cache, &kb, &["lint", "--permissive"])?;
    assert_eq!(code, 0, "permissive lint failed: {perm_val} {err}");
    let perm_msgs: Vec<&str> = perm_val["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["message"].as_str())
        .collect();
    assert!(
        !perm_msgs
            .iter()
            .any(|m| m.contains("unknown entry type 'custom_kind'")),
        "permissive lint should suppress unknown entry type: {perm_msgs:?}"
    );
    Ok(())
}

#[test]
fn unsupported_meta_format_blocks_delete_purge_meta_and_warns_on_get_from_index() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    let kb = tmp.path().join("future-meta");
    std::fs::create_dir_all(kb.join(".kb/meta"))?;
    std::fs::write(
        kb.join("kb.yaml"),
        "name: future-meta\nmeta_format_version: 99\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        kb.join("n1.md"),
        "---\nid: n1\ntitle: Note One\ntype: note\n---\nReadable content.\n",
    )?;
    let meta_file = kb.join(".kb/meta/n1.jsonl");
    std::fs::write(&meta_file, "{\"future\":true}\n")?;

    // Sync then get --from-index must succeed and surface the unsupported_meta_format warning.
    let (code, _, err) = run_fes(&cache, &kb, &["sync"])?;
    assert_eq!(code, 0, "sync failed: {err}");
    let (code, get_val, err) = run_fes(&cache, &kb, &["get", "n1", "--from-index"])?;
    assert_eq!(code, 0, "get --from-index failed: {err}");
    assert_eq!(get_val["id"], "n1");
    let warnings = get_val["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("meta_format_version")),
        "expected meta_format_version warning on get --from-index: {get_val}"
    );

    // delete --purge-meta must fail cleanly with SCHEMA_MISMATCH and leave .kb/meta/ untouched.
    let (code, del_val, _) = run_fes(&cache, &kb, &["delete", "n1", "--purge-meta"])?;
    assert_ne!(
        code, 0,
        "delete --purge-meta should fail on unsupported meta_format_version"
    );
    assert_eq!(
        del_val["error"]["code"], "SCHEMA_MISMATCH",
        "got: {del_val}"
    );
    assert!(
        kb.join("n1.md").exists(),
        "entry file must remain untouched"
    );
    assert_eq!(
        std::fs::read_to_string(&meta_file)?,
        "{\"future\":true}\n",
        "future meta ledger must remain untouched"
    );
    Ok(())
}

#[test]
fn kb_discover_finds_format1_kb_omitting_name_field() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    let root = tmp.path().join("workspace");
    let unnamed_kb = root.join("research-notes");
    std::fs::create_dir_all(&unnamed_kb)?;
    std::fs::write(
        unnamed_kb.join("kb.yaml"),
        "schema_version: 1\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        unnamed_kb.join("n1.md"),
        "---\nid: n1\ntitle: N1\ntype: note\n---\nBody.\n",
    )?;

    let (code, disc_val, err) = run_fes(
        &cache,
        &root,
        &[
            "kb",
            "discover",
            root.to_str().unwrap(),
            "--library",
            "disc",
        ],
    )?;
    assert_eq!(code, 0, "kb discover failed: {disc_val} {err}");
    let discovered = disc_val["discovered"].as_array().unwrap();
    assert!(
        discovered
            .iter()
            .any(|entry| entry["kb"] == "research-notes"),
        "expected derived KB name 'research-notes': {disc_val}"
    );
    Ok(())
}
