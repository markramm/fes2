#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::Principal;
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    run_fes_with_env(cwd, cache_dir, &[], args)
}

fn run_fes_ok(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<Value> {
    let (code, val, err) = run_fes(cwd, cache_dir, args)?;
    assert_eq!(code, 0, "args={args:?} failed: {err}");
    Ok(val)
}

fn run_fes_with_env(
    cwd: &Path,
    cache_dir: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> TestResult<(i32, Value, String)> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env("FES2_CACHE_DIR", cache_dir)
        .args(["-C", cwd.to_str().unwrap(), "--format", "json"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

fn run_fes_text(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env("FES2_CACHE_DIR", cache_dir)
        .args(["-C", cwd.to_str().unwrap(), "--format", "text"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[test]
fn slash_ids_full_lifecycle_rejects_traversal_and_supports_all_ops() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let kb_dir = tmp.path().join("research-kb");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: research\ntypes:\n  note:\n    fields: {}\n",
    )?;

    let create_args = [
        "create",
        "-t",
        "note",
        "--id",
        "research/2026/topic-a",
        "--title",
        "Topic A",
        "--body",
        "Initial body.\n",
    ];
    let c_val = run_fes_ok(&kb_dir, &cache, &create_args)?;
    assert_eq!(c_val["id"], "research/2026/topic-a");
    assert_eq!(c_val["path"], "research/2026/topic-a.md");

    for bad_id in [
        "../escape",
        "/leading",
        "trailing/",
        "a//b",
        "a/.hidden",
        "a/../b",
    ] {
        let args = ["create", "-t", "note", "--id", bad_id, "--title", "Bad"];
        let (bc, b_val, _) = run_fes(&kb_dir, &cache, &args)?;
        assert_ne!(bc, 0, "expected create to reject '{bad_id}': {b_val}");
    }

    let linker_args = [
        "create",
        "-t",
        "note",
        "--id",
        "notes/sub/linker",
        "--title",
        "Linker",
        "--body",
        "Links to [[research/2026/topic-a]].\n",
    ];
    run_fes_ok(&kb_dir, &cache, &linker_args)?;
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "research/2026/topic-a"])?["id"],
        "research/2026/topic-a"
    );
    assert_eq!(
        run_fes_ok(
            &kb_dir,
            &cache,
            &[
                "patch",
                "research/2026/topic-a",
                "--set",
                "title=Topic A Updated",
            ],
        )?["changed"],
        true
    );
    run_fes_ok(
        &kb_dir,
        &cache,
        &["meta", "log", "research/2026/topic-a", "--note", "checked"],
    )?;
    assert!(kb_dir
        .join(".kb/meta/research%2F2026%2Ftopic-a.jsonl")
        .is_file());
    let n_val = run_fes_ok(
        &kb_dir,
        &cache,
        &["neighbors", "research/2026/topic-a", "--direction", "in"],
    )?;
    assert!(n_val["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "notes/sub/linker"));
    assert_eq!(
        run_fes_ok(
            &kb_dir,
            &cache,
            &[
                "move",
                "research/2026/topic-a",
                "archive/topic-a.md",
                "--force",
            ],
        )?["path"],
        "archive/topic-a.md"
    );
    run_fes_ok(
        &kb_dir,
        &cache,
        &["delete", "research/2026/topic-a", "--force"],
    )?;
    Ok(())
}

#[test]
fn idless_nested_files_take_path_derived_ids_and_pin_strategies_report_changes() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let idless_src = tmp.path().join("idless-src");
    std::fs::create_dir_all(idless_src.join("sub"))?;
    std::fs::create_dir_all(idless_src.join("other"))?;
    std::fs::write(
        idless_src.join("root-note.md"),
        "---\ntitle: Root Note\ntype: note\n---\nRoot.\n",
    )?;
    std::fs::write(
        idless_src.join("sub/foo.md"),
        "---\ntitle: Alpha Research Note\ntype: note\n---\nSub.\n",
    )?;
    std::fs::write(
        idless_src.join("other/foo.md"),
        "---\ntitle: Beta Analysis Memo\ntype: note\n---\nOther.\n",
    )?;

    assert_eq!(
        run_fes_ok(&idless_src, &cache, &["sync"])?["files_indexed"],
        3
    );
    let q_val = run_fes_ok(&idless_src, &cache, &["query"])?;
    let mut ids: Vec<&str> = q_val["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, vec!["other/foo", "root-note", "sub/foo"]);

    // --pin-ids --id-strategy title-slug reproduces legacy Pyrite IDs and reports id_changes
    let td_val = run_fes_ok(
        tmp.path(),
        &cache,
        &[
            "migrate",
            idless_src.to_str().unwrap(),
            "--pin-ids",
            "--id-strategy",
            "title-slug",
            "--dry-run",
        ],
    )?;
    assert_eq!(td_val["ids_pinned"], 3);
    let changes = td_val["id_changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "expected 2 id_changes: {changes:?}");
    assert!(changes
        .iter()
        .any(|c| c["derived_id"] == "sub/foo" && c["pinned_id"] == "alpha-research-note"));
    assert!(changes
        .iter()
        .any(|c| c["derived_id"] == "other/foo" && c["pinned_id"] == "beta-analysis-memo"));

    let (txt_code, txt_out, txt_err) = run_fes_text(
        tmp.path(),
        &cache,
        &[
            "migrate",
            idless_src.to_str().unwrap(),
            "--pin-ids",
            "--id-strategy",
            "title-slug",
            "--dry-run",
        ],
    )?;
    assert_eq!(txt_code, 0, "text pin dry-run failed: {txt_err}");
    assert!(txt_out.contains("sub/foo -> alpha-research-note"));

    // --pin-ids --id-strategy path produces zero id_changes vs ADR-0042 path-derived IDs
    let path_out = tmp.path().join("idless-pinned-path");
    let po_val = run_fes_ok(
        tmp.path(),
        &cache,
        &[
            "migrate",
            idless_src.to_str().unwrap(),
            "--pin-ids",
            "--id-strategy",
            "path",
            "--out",
            path_out.to_str().unwrap(),
        ],
    )?;
    assert_eq!(po_val["ids_pinned"], 3);
    assert!(po_val.get("id_changes").is_none(), "unexpected: {po_val}");
    assert!(std::fs::read_to_string(path_out.join("sub/foo.md"))?.contains("id: sub/foo"));
    Ok(())
}

#[test]
fn type_aliases_resolve_across_query_create_lint_schema_and_unknown_type_fails_loudly() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let ops_dir = tmp.path().join("ops");
    std::fs::create_dir_all(&ops_dir)?;
    std::fs::write(
        ops_dir.join("kb.yaml"),
        "version: 2\nname: ops\ntypes:\n  conductor-tick:\n    aliases: [conductor_tick]\n    fields:\n      tick_seq: { type: number }\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        ops_dir.join("tick-1.md"),
        "---\nid: tick-1\ntitle: Canonical Tick\ntype: conductor-tick\ntick_seq: 1\n---\nBody 1.\n",
    )?;
    std::fs::write(
        ops_dir.join("tick-2.md"),
        "---\nid: tick-2\ntitle: Legacy Underscore Tick\ntype: conductor_tick\ntick_seq: 2\n---\nBody 2.\n",
    )?;

    for queried_type in ["conductor_tick", "conductor-tick"] {
        let q_val = run_fes_ok(&ops_dir, &cache, &["query", "-t", queried_type])?;
        assert_eq!(q_val["total"], 2, "query -t {queried_type}: {q_val}");
    }

    let c_val = run_fes_ok(
        &ops_dir,
        &cache,
        &[
            "create",
            "-t",
            "conductor_tick",
            "--id",
            "tick-3",
            "--title",
            "Created Via Alias",
            "-f",
            "tick_seq=3",
        ],
    )?;
    assert_eq!(c_val["id"], "tick-3");
    assert!(std::fs::read_to_string(ops_dir.join("tick-3.md"))?.contains("type: conductor-tick"));

    assert_eq!(run_fes_ok(&ops_dir, &cache, &["lint"])?["error_count"], 0);

    let (sc, s_txt, se) = run_fes_text(&ops_dir, &cache, &["schema", "-t", "conductor_tick"])?;
    assert_eq!(sc, 0, "schema -t alias failed: {se}");
    assert!(s_txt.contains("aliases: [conductor_tick]"), "{s_txt}");

    let (uc, u_val, _) = run_fes(&ops_dir, &cache, &["query", "-t", "no-such-type"])?;
    assert_ne!(uc, 0, "unknown -t must exit non-zero: {u_val}");
    assert_eq!(u_val["error"]["code"], "INVALID_ARGUMENT");
    assert!(!u_val["error"]["did_you_mean"]
        .as_array()
        .unwrap()
        .is_empty());

    assert_eq!(
        run_fes_ok(&ops_dir, &cache, &["query", "-t", "note"])?["total"],
        0
    );

    // Format-1 / schema-less KB allows querying an undeclared type on disk, refuses unknown types
    let f1_dir = tmp.path().join("f1-kb");
    std::fs::create_dir_all(&f1_dir)?;
    std::fs::write(
        f1_dir.join("memo.md"),
        "---\nid: m1\ntitle: Memo\ntype: custom_memo\n---\nBody.\n",
    )?;
    assert_eq!(
        run_fes_ok(&f1_dir, &cache, &["query", "-t", "custom_memo"])?["total"],
        1
    );
    let (fbc, fb_val, _) = run_fes(&f1_dir, &cache, &["query", "-t", "totally_missing"])?;
    assert_ne!(fbc, 0);
    assert_eq!(fb_val["error"]["code"], "INVALID_ARGUMENT");
    Ok(())
}

#[test]
fn kb_import_v1_accepts_pyrite_string_and_format1_field_types() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let cfg_path = tmp.path().join("fes2-config.toml");
    let v1_kb = tmp.path().join("actors-v1");
    std::fs::create_dir_all(&v1_kb)?;
    std::fs::write(
        v1_kb.join("kb.yaml"),
        "schema_version: 2\nname: actors\ntypes:\n  actor:\n    fields:\n      role_description: { type: string }\n      tier: { type: select, values: [primary, secondary] }\n      verified_flag: { type: checkbox }\n      updated_at: { type: datetime }\n      parent_org: { type: object-ref }\n",
    )?;
    let v1_cfg = tmp.path().join("legacy-config.yaml");
    std::fs::write(
        &v1_cfg,
        format!(
            "knowledge_bases:\n  - name: actors\n    path: {}\n",
            v1_kb.display()
        ),
    )?;
    let envs = [("FES2_CONFIG", cfg_path.to_str().unwrap())];

    let (dc, d_val, de) = run_fes_with_env(
        tmp.path(),
        &cache,
        &envs,
        &["kb", "import-v1", v1_cfg.to_str().unwrap(), "--dry-run"],
    )?;
    assert_eq!(dc, 0, "import-v1 --dry-run failed: {de}");
    assert_eq!(d_val["dry_run"], true);
    assert_eq!(d_val["added_count"], 1);
    assert!(!cfg_path.exists());

    let (lc, l_val, le) = run_fes_with_env(
        tmp.path(),
        &cache,
        &envs,
        &["kb", "import-v1", v1_cfg.to_str().unwrap()],
    )?;
    assert_eq!(lc, 0, "import-v1 live failed: {le}");
    assert_eq!(l_val["added_count"], 1);
    assert!(cfg_path.is_file());
    Ok(())
}

fn assert_mcp_duplicate_ambiguous_and_disambiguated(
    reports_dir: &Path,
    cache: &Path,
    expected_paths: &Value,
) -> TestResult {
    let mut session = Engine::new(reports_dir)
        .with_cache_dir(cache)
        .open_session()?;
    let principal = Principal::local_default();
    let amb_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "kb_get", "arguments": { "id": "2026-10-14" } }
    });
    let amb_resp = handle_mcp_message(&mut session, reports_dir, &principal, &amb_req.to_string())
        .response
        .unwrap();
    assert_eq!(amb_resp["result"]["isError"], true, "mcp resp: {amb_resp}");
    let amb_err: Value =
        serde_json::from_str(amb_resp["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(amb_err["code"], "AMBIGUOUS", "mcp resp: {amb_resp}");
    assert_eq!(amb_err["candidate_paths"], *expected_paths);

    let dis_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "kb_get", "arguments": { "id": "reports:2026-10-14_pr-triage.md" } }
    });
    let dis_resp = handle_mcp_message(&mut session, reports_dir, &principal, &dis_req.to_string())
        .response
        .unwrap();
    assert_eq!(
        dis_resp["result"]["structuredContent"]["path"],
        "2026-10-14_pr-triage.md"
    );
    Ok(())
}

fn assert_disambiguated_gets(reports_dir: &Path, cache: &Path) -> TestResult {
    for (args, exp_path, exp_title) in [
        (
            vec!["get", "reports:2026-10-14_pr-triage.md"],
            "2026-10-14_pr-triage.md",
            "PR Triage 2026-10-14 Edited",
        ),
        (
            vec!["get", "2026-10-14_pr-triage.md"],
            "2026-10-14_pr-triage.md",
            "PR Triage 2026-10-14 Edited",
        ),
        (
            vec!["get", "--path", "2026-10-14.md"],
            "2026-10-14.md",
            "Daily Report 2026-10-14",
        ),
        (
            vec![
                "get",
                "-k",
                "reports",
                "--path",
                "./2026-10-14_pr-triage.md",
            ],
            "2026-10-14_pr-triage.md",
            "PR Triage 2026-10-14 Edited",
        ),
        (
            vec!["get", "./2026-10-14.md"],
            "2026-10-14.md",
            "Daily Report 2026-10-14",
        ),
    ] {
        let g = run_fes_ok(reports_dir, cache, &args)?;
        assert_eq!(g["path"], exp_path);
        assert_eq!(g["title"], exp_title);
    }

    // Combining positional entry ID with --path is rejected with INVALID_ARGUMENT
    let (bad_code, bad_val, _) = run_fes(
        reports_dir,
        cache,
        &["get", "2026-10-14", "--path", "2026-10-14_pr-triage.md"],
    )?;
    assert_ne!(bad_code, 0);
    assert_eq!(bad_val["error"]["code"], "INVALID_ARGUMENT");
    Ok(())
}

#[test]
fn duplicate_id_option_a_sync_lint_ambiguous_errors_and_path_disambiguation() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let reports_dir = tmp.path().join("reports");
    std::fs::create_dir_all(&reports_dir)?;
    std::fs::write(
        reports_dir.join("kb.yaml"),
        "version: 2\nname: reports\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        reports_dir.join("2026-10-14.md"),
        "---\nid: 2026-10-14\ntitle: Daily Report 2026-10-14\ntype: note\n---\nPrimary.\n",
    )?;
    std::fs::write(
        reports_dir.join("2026-10-14_pr-triage.md"),
        "---\nid: 2026-10-14\ntitle: PR Triage 2026-10-14\ntype: note\n---\nDuplicate.\n",
    )?;

    run_fes_ok(&reports_dir, &cache, &["sync"])?;
    let q1 = run_fes_ok(&reports_dir, &cache, &["query", "-t", "note"])?;
    assert_eq!(q1["total"], 1);
    assert_eq!(q1["hits"][0]["path"], "2026-10-14.md");

    std::fs::write(
        reports_dir.join("2026-10-14_pr-triage.md"),
        "---\nid: 2026-10-14\ntitle: PR Triage 2026-10-14 Edited\ntype: note\n---\nEdited.\n",
    )?;
    run_fes_ok(&reports_dir, &cache, &["sync"])?;
    assert_eq!(
        run_fes_ok(&reports_dir, &cache, &["query", "-t", "note"])?["hits"][0]["path"],
        "2026-10-14.md"
    );

    let (lc, l_val, _) = run_fes(&reports_dir, &cache, &["lint"])?;
    assert_eq!(lc, 1, "expected lint exit 1: {l_val}");
    assert_eq!(
        l_val["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["rule"] == "duplicate_id")
            .count(),
        2
    );

    let expected_paths = json!(["2026-10-14.md", "2026-10-14_pr-triage.md"]);
    for cmd_args in [
        vec!["get", "2026-10-14"],
        vec!["get", "reports:2026-10-14"],
        vec!["patch", "2026-10-14", "--set", "title=Boom"],
        vec!["delete", "2026-10-14", "--force"],
        vec!["move", "2026-10-14", "moved.md", "--force"],
        vec!["meta", "log", "2026-10-14", "--note", "ambiguous"],
    ] {
        let (code, val, _) = run_fes(&reports_dir, &cache, &cmd_args)?;
        assert_ne!(code, 0, "expected AMBIGUOUS for {cmd_args:?}: {val}");
        assert_eq!(val["error"]["code"], "AMBIGUOUS");
        assert_eq!(val["error"]["candidate_paths"], expected_paths);
    }

    assert_disambiguated_gets(&reports_dir, &cache)?;
    assert_mcp_duplicate_ambiguous_and_disambiguated(&reports_dir, &cache, &expected_paths)?;

    run_fes_ok(
        &reports_dir,
        &cache,
        &[
            "patch",
            "2026-10-14_pr-triage.md",
            "--set",
            "id=2026-10-14-pr-triage",
        ],
    )?;
    assert_eq!(
        run_fes_ok(&reports_dir, &cache, &["get", "2026-10-14"])?["path"],
        "2026-10-14.md"
    );
    assert_eq!(
        run_fes_ok(&reports_dir, &cache, &["lint"])?["error_count"],
        0
    );
    Ok(())
}
