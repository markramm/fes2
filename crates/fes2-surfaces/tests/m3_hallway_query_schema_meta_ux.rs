use fes2_model::Principal;
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .current_dir(cwd)
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_ACTOR", "hallway-tester")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .args(args)
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn seed_query_kb(kb_dir: &Path, cache: &Path) -> TestResult {
    std::fs::create_dir_all(kb_dir)?;
    assert_eq!(
        run_fes(kb_dir, cache, &["init", ".", "--template", "software"])?.0,
        0
    );
    let long_utf8 = format!("日本語の長い説明 — {}", "αβγδε".repeat(30));
    let field_arg = format!("repo_path={long_utf8}");
    assert_eq!(
        run_fes(
            kb_dir,
            cache,
            &[
                "create",
                "-t",
                "component",
                "--id",
                "comp-utf8",
                "--title",
                "Unicode Component",
                "-f",
                "kind=module",
                "-f",
                &field_arg,
                "-b",
                "Component body text.",
            ],
        )?
        .0,
        0
    );
    assert_eq!(
        run_fes(
            kb_dir,
            cache,
            &[
                "create",
                "-t",
                "note",
                "--id",
                "note-1",
                "--title",
                "Plain Note",
                "-b",
                "Just a note.",
            ],
        )?
        .0,
        0
    );
    Ok(())
}

#[test]
fn cli_query_fields_in_text_and_utf8_truncation() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("q-kb");
    let cache = tmp.path().join("cache");
    seed_query_kb(&kb_dir, &cache)?;

    let (c, txt, err) = run_fes(
        &kb_dir,
        &cache,
        &[
            "--format",
            "text",
            "query",
            "-t",
            "component",
            "--fields",
            "kind,repo_path",
        ],
    )?;
    assert_eq!(c, 0, "stderr: {err}");
    assert!(
        txt.contains("fields: kind=module, repo_path=日本語の長い説明"),
        "{txt}"
    );
    assert!(
        txt.contains("..."),
        "long UTF-8 value should be truncated: {txt}"
    );

    let (ci, inc_txt, inc_err) = run_fes(
        &kb_dir,
        &cache,
        &[
            "--format",
            "text",
            "query",
            "-t",
            "component",
            "--include-fields",
        ],
    )?;
    assert_eq!(ci, 0, "stderr: {inc_err}");
    assert!(
        inc_txt.contains("fields:")
            && inc_txt.contains("kind=module")
            && inc_txt.contains("repo_path="),
        "{inc_txt}"
    );
    Ok(())
}

#[test]
fn cli_and_mcp_query_facets_only_and_limit_zero() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("qf-kb");
    let cache = tmp.path().join("cache");
    seed_query_kb(&kb_dir, &cache)?;

    let (cf, f_txt, f_err) = run_fes(
        &kb_dir,
        &cache,
        &[
            "--format",
            "text",
            "query",
            "--group-by",
            "type",
            "--facets-only",
        ],
    )?;
    assert_eq!(cf, 0, "stderr: {f_err}");
    assert!(
        f_txt.contains("total=2") && f_txt.contains("facets[type]:"),
        "{f_txt}"
    );
    assert!(
        !f_txt.contains("comp-utf8"),
        "facets-only omits hits: {f_txt}"
    );

    let (cfj, f_json_raw, _) = run_fes(
        &kb_dir,
        &cache,
        &["query", "--group-by", "type", "--facets-only", "--json"],
    )?;
    assert_eq!(cfj, 0);
    let f_json: Value = serde_json::from_str(&f_json_raw)?;
    assert_eq!(f_json["total"], 2);
    assert_eq!(f_json["hits"].as_array().map(Vec::len), Some(0));

    let (cz, z_json_raw, z_err) = run_fes(
        &kb_dir,
        &cache,
        &["query", "--group-by", "type", "--limit", "0", "--json"],
    )?;
    assert_eq!(cz, 0, "stderr: {z_err}");
    let z_json: Value = serde_json::from_str(&z_json_raw)?;
    assert_eq!(z_json["total"], 2);
    assert_eq!(z_json["hits"].as_array().map(Vec::len), Some(0));

    let (cbad, _, bad_err) = run_fes(&kb_dir, &cache, &["query", "--limit", "0", "--json"])?;
    assert_eq!(cbad, 2, "bare --limit 0 must fail: {bad_err}");

    let mut sess = fes2_engine::Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .open_session()?;
    let mcp_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "kb_query",
            "arguments": { "group_by": "type", "facets_only": true }
        }
    })
    .to_string();
    let resp = handle_mcp_message(&mut sess, &kb_dir, &Principal::local_default(), &mcp_req)
        .response
        .ok_or("no mcp resp")?;
    assert_eq!(resp["result"]["isError"], json!(false));
    assert_eq!(resp["result"]["structuredContent"]["total"], 2);
    assert_eq!(
        resp["result"]["structuredContent"]["hits"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );
    Ok(())
}

#[test]
fn cli_schema_type_filter_and_priority_field_ordering() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sch-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: bigschema
types:
  note:
    description: Plain note
  record:
    description: Large migrated record
    protocols:
      temporal:
        start: event_date
    fields:
      alpha_opt: { type: text }
      beta_opt: { type: text }
      gamma_opt: { type: text }
      delta_opt: { type: text }
      epsilon_opt: { type: text }
      zeta_req: { type: text, required: true }
      event_date: { type: date }
"#,
    )?;

    let (c, out, err) = run_fes(
        &kb_dir,
        &cache,
        &["--format", "text", "schema", "-t", "record"],
    )?;
    assert_eq!(c, 0, "stderr: {err}");
    assert!(out.contains("- record:"), "{out}");
    assert!(
        !out.contains("- note:"),
        "sibling type must be filtered out: {out}"
    );
    let req_idx = out
        .find("required/protocol:")
        .ok_or("missing required/protocol section")?;
    let opt_idx = out.find("optional:").ok_or("missing optional section")?;
    assert!(
        req_idx < opt_idx,
        "required/protocol must precede optional:\n{out}"
    );
    let req_line = &out[req_idx..opt_idx];
    assert!(req_line.contains("zeta_req:Text (required)"), "{req_line}");
    assert!(
        req_line.contains("event_date:Date (protocol: temporal)"),
        "{req_line}"
    );

    let (c_bad, _, err_bad) = run_fes(
        &kb_dir,
        &cache,
        &["--format", "text", "schema", "-t", "unknown_type"],
    )?;
    assert_ne!(c_bad, 0);
    assert!(
        err_bad.contains("not found") && err_bad.contains("options:"),
        "{err_bad}"
    );
    Ok(())
}

fn seed_migrated_meta_kb(tmp: &TempDir, cache: &Path) -> TestResult<std::path::PathBuf> {
    let v1_dir = tmp.path().join("v1-meta");
    let v2_dir = tmp.path().join("v2-meta");
    std::fs::create_dir_all(v1_dir.join("claims"))?;
    std::fs::write(
        v1_dir.join("kb.yaml"),
        "version: 1\nname: mkb\ntypes:\n  claim:\n    dir: claims\n    meta_fields:\n      - claims[].read\n      - claims[].outcome\n",
    )?;
    let huge_blob = "歴史的データ詳細_".repeat(40);
    std::fs::write(
        v1_dir.join("claims/hist-1.md"),
        format!(
            r#"---
id: hist-1
title: Historical Entry
type: claim
claims:
  - id: c1
    type: fact
    value: "Claim one {huge_blob}"
    url: https://example.org/s1
    tier: 1A
    read: fetched
    outcome: verified
  - id: c2
    type: fact
    value: "Claim two {huge_blob}"
    url: https://example.org/s2
    tier: 1A
    read: fetched
    outcome: verified
---

Body text.
"#
        ),
    )?;
    fes2_engine::Engine::new(tmp.path())
        .with_cache_dir(cache)
        .execute(fes2_model::Request::Migrate(fes2_model::MigrateRequest {
            source: v1_dir,
            out: Some(v2_dir.clone()),
            ..fes2_model::MigrateRequest::default()
        }))?;
    fes2_engine::Engine::new(&v2_dir)
        .with_cache_dir(cache)
        .execute(fes2_model::Request::MetaAppend(
            fes2_model::MetaAppendRequest {
                kb: None,
                id: "hist-1".into(),
                author: "reviewer".into(),
                kind: fes2_model::MetaKind::Verification,
                target: "entry".into(),
                quote: None,
                source_ref: Some("https://example.org/s3".into()),
                scope: None,
                verdict: Some("verified".into()),
                resolved: false,
                supersedes: None,
                data: std::collections::BTreeMap::new(),
                note: format!("Claim three {huge_blob}"),
            },
        ))?;
    Ok(v2_dir)
}

#[test]
fn cli_meta_list_compact_limit_and_fresh_migrated() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let v2_dir = seed_migrated_meta_kb(&tmp, &cache)?;

    let (cl, list_txt, list_err) = run_fes(
        &v2_dir,
        &cache,
        &["--format", "text", "meta", "list", "hist-1", "--compact"],
    )?;
    assert_eq!(cl, 0, "stderr: {list_err}");
    assert!(
        !list_txt.contains("SUPERSEDED"),
        "migrated records must stay FRESH:\n{list_txt}"
    );
    assert!(
        list_txt.contains("[FRESH]") && list_txt.contains("..."),
        "{list_txt}"
    );
    for line in list_txt.lines().filter(|l| l.starts_with("  - ")) {
        assert!(
            line.chars().count() < 260,
            "compact line too long ({} chars): {line}",
            line.chars().count()
        );
    }

    let (cs, sum_txt, sum_err) = run_fes(
        &v2_dir,
        &cache,
        &[
            "--format",
            "text",
            "meta",
            "list",
            "hist-1",
            "--summary",
            "--limit",
            "2",
        ],
    )?;
    assert_eq!(cs, 0, "stderr: {sum_err}");
    assert_eq!(sum_txt.lines().filter(|l| l.starts_with("  - ")).count(), 2);
    assert!(sum_txt.contains("showing latest 2 of 3"), "{sum_txt}");
    assert_eq!(
        run_fes(&v2_dir, &cache, &["meta", "list", "hist-1", "--limit", "0"])?.0,
        2
    );
    Ok(())
}

#[test]
fn cli_meta_log_concise_text_and_full_json() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let v2_dir = seed_migrated_meta_kb(&tmp, &cache)?;

    let (clog, log_txt, log_err) = run_fes(
        &v2_dir,
        &cache,
        &[
            "--format",
            "text",
            "meta",
            "log",
            "hist-1",
            "--note",
            "Short fresh audit entry",
        ],
    )?;
    assert_eq!(clog, 0, "stderr: {log_err}");
    assert!(log_txt.contains("records=4"), "{log_txt}");
    assert!(log_txt.contains("Short fresh audit entry"), "{log_txt}");
    assert!(log_txt.contains("3 earlier record(s) omitted"), "{log_txt}");
    assert_eq!(log_txt.lines().filter(|l| l.starts_with("  - ")).count(), 1);
    assert!(
        !log_txt.contains("歴史的データ詳細_"),
        "meta log text must NOT re-dump historical migrated blobs:\n{log_txt}"
    );

    let (clogj, log_json_raw, log_jerr) = run_fes(
        &v2_dir,
        &cache,
        &["meta", "log", "hist-1", "--note", "Second audit", "--json"],
    )?;
    assert_eq!(clogj, 0, "stderr: {log_jerr}");
    let log_json: Value = serde_json::from_str(&log_json_raw)?;
    assert_eq!(log_json["records"].as_array().map(Vec::len), Some(5));
    Ok(())
}

fn assert_text_dry_run(kb_dir: &Path, cache: &Path, args: &[&str]) -> TestResult {
    let (code, out, err) = run_fes(kb_dir, cache, args)?;
    assert_eq!(code, 0, "args={args:?} stderr={err}");
    let hdr = out.lines().next().unwrap_or("");
    assert!(hdr.contains("(dry-run)"), "args={args:?} hdr={hdr}");
    Ok(())
}

#[test]
fn cli_dry_run_headers_and_mcp_move_dry_run() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("dry-kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    assert_eq!(
        run_fes(&kb_dir, &cache, &["init", ".", "--template", "notes"])?.0,
        0
    );

    assert_text_dry_run(
        &kb_dir,
        &cache,
        &[
            "--format",
            "text",
            "create",
            "--id",
            "d-1",
            "--title",
            "Dry Note",
            "-b",
            "Hello.",
            "--dry-run",
        ],
    )?;
    assert!(!kb_dir.join("notes/d-1.md").exists());

    assert_eq!(
        run_fes(
            &kb_dir,
            &cache,
            &["create", "--id", "d-1", "--title", "Dry Note", "-b", "Hello."],
        )?
        .0,
        0
    );

    for args in [
        &[
            "--format",
            "text",
            "patch",
            "d-1",
            "--set",
            "summary=Updated",
            "--dry-run",
        ][..],
        &[
            "--format",
            "text",
            "move",
            "d-1",
            "archive/d-1.md",
            "--force",
            "--dry-run",
        ][..],
        &["--format", "text", "delete", "d-1", "--force", "--dry-run"][..],
        &[
            "--format",
            "markdown",
            "move",
            "d-1",
            "archive/d-1.md",
            "--force",
            "--dry-run",
        ][..],
    ] {
        assert_text_dry_run(&kb_dir, &cache, args)?;
    }
    assert!(kb_dir.join("notes/d-1.md").is_file());
    assert!(!kb_dir.join("archive/d-1.md").exists());

    let mut sess = fes2_engine::Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .open_session()?;
    let (cg, got_raw, eg) = run_fes(&kb_dir, &cache, &["--json", "get", "d-1"])?;
    assert_eq!(cg, 0, "get d-1 stderr={eg}");
    let d1_hash = serde_json::from_str::<Value>(&got_raw)?["content_hash"]
        .as_str()
        .ok_or("d-1 content_hash")?
        .to_owned();
    let mcp_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "kb_move",
            "arguments": {
                "id": "d-1",
                "new_rel_path": "archive/d-1.md",
                "expect_hash": d1_hash,
                "dry_run": true
            }
        }
    })
    .to_string();
    let resp = handle_mcp_message(&mut sess, &kb_dir, &Principal::local_default(), &mcp_req)
        .response
        .ok_or("no mcp resp")?;
    assert_eq!(resp["result"]["isError"], json!(false));
    assert_eq!(resp["result"]["structuredContent"]["dry_run"], true);
    assert!(kb_dir.join("notes/d-1.md").is_file());
    assert!(!kb_dir.join("archive/d-1.md").exists());
    Ok(())
}

#[test]
fn cli_meta_markdown_honors_latest_only_limit_and_compact() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let v2_dir = seed_migrated_meta_kb(&tmp, &cache)?;

    let list_args = [
        "--format",
        "markdown",
        "meta",
        "list",
        "hist-1",
        "--compact",
        "--limit",
        "2",
    ];
    let (cl, list_md, list_err) = run_fes(&v2_dir, &cache, &list_args)?;
    assert_eq!(cl, 0, "stderr: {list_err}");
    assert_eq!(list_md.lines().filter(|l| l.starts_with("| `")).count(), 2);
    assert!(list_md.contains("...") && list_md.contains("showing latest 2 of 3"));

    let log_args = [
        "--format",
        "markdown",
        "meta",
        "log",
        "hist-1",
        "--note",
        "Markdown latest check",
    ];
    let (clog, log_md, log_err) = run_fes(&v2_dir, &cache, &log_args)?;
    assert_eq!(clog, 0, "stderr: {log_err}");
    assert_eq!(log_md.lines().filter(|l| l.starts_with("| `")).count(), 1);
    assert!(log_md.contains("Markdown latest check"));
    assert!(log_md.contains("3 earlier record(s) omitted"));
    assert!(!log_md.contains("歴史的データ詳細_"));
    Ok(())
}
