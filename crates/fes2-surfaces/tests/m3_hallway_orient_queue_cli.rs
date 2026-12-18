#![allow(clippy::unwrap_used)]

use fes2_model::Principal;
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env("FES2_CACHE_DIR", cache_dir)
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn seed_cold_copy_cli_kb(kb_dir: &Path, cache_dir: &Path) {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: coldcli
types:
  draft:
    fields:
      subtitle: { type: text }
      status: { type: text }
orient_profiles:
  editor:
    budget_words: 500
    sections:
      - name: draft
        source: entry
        id: "{id}"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let crlf_entry = concat!(
        "---\nid: crlf-piece\ntitle: Winter Harbor\ntype: draft\n",
        "subtitle: Icebreaker deck line\nstatus: revising\n---\n",
        "# Winter Harbor\r\n\r\n",
        "First paragraph <!-- hidden editor comment --> opens cleanly.\r\n\r\n",
        "Later we repeat Icebreaker deck line inside paragraph two.\r\n\r\n",
        "## Work Log\r\n\r\n- 2026-12-10: internal log entry\r\n",
    );
    std::fs::write(kb_dir.join("crlf-piece.md"), crlf_entry).unwrap();
    let dedup_entry = concat!(
        "---\nid: dedup-piece\ntitle: Already Subtitled\ntype: draft\n",
        "subtitle: Exact deck line\nstatus: revising\n---\n",
        "# Already Subtitled\r\nExact deck line\r\n\r\nBody prose follows.\r\n",
    );
    std::fs::write(kb_dir.join("dedup-piece.md"), dedup_entry).unwrap();
    assert_eq!(run_fes(kb_dir, cache_dir, &["sync"]).0, 0);
}

#[test]
fn cli_markdown_and_mcp_cold_copy_share_formatter_crlf_and_subtitle_dedupe() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_cold_copy_cli_kb(&kb_dir, &cache_dir);

    let expected_prefix = "# Winter Harbor\nIcebreaker deck line\n\nFirst paragraph opens cleanly.";
    for fmt in ["text", "markdown"] {
        let (code, out, err) = run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "orient",
                "editor",
                "crlf-piece",
                "--cold-copy",
                "--format",
                fmt,
            ],
        );
        assert_eq!(code, 0, "fmt={fmt} stderr: {err}");
        assert!(!out.contains('\r'), "CRLF leaked in {fmt}: {out:?}");
        assert!(out.starts_with(expected_prefix), "fmt={fmt} out:\n{out}");
        assert!(!out.contains("hidden editor comment"));
        assert!(!out.contains("internal log entry"));
    }

    let eng = fes2_engine::Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = eng.open_session().unwrap();
    let mcp_raw = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &Principal::local("mcp-cold"),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kb_orient","arguments":{"profile":"editor","id":"crlf-piece","cold_copy":true}}}"#,
    )
    .response
    .unwrap();
    let mcp_text = mcp_raw["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!mcp_text.contains('\r') && mcp_text.starts_with(expected_prefix));

    let (c_dd, dd_txt, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "dedup-piece", "--cold-copy", "--format", "text"],
    );
    assert_eq!(c_dd, 0);
    assert_eq!(dd_txt.matches("Exact deck line").count(), 1);

    let (c_js, js_out, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editor",
            "crlf-piece",
            "--cold-copy",
            "--budget",
            "8",
            "--json",
        ],
    );
    assert_eq!(c_js, 0);
    let jv: Value = serde_json::from_str(&js_out).unwrap();
    assert!(jv["focal_entry"].get("spans").is_none());
    assert_eq!(jv["focal_entry"]["path"], "");
    assert!(jv.get("left_out").is_none());
    assert_eq!(
        jv["focal_entry"]["fields"]["subtitle"],
        "Icebreaker deck line"
    );
}

#[test]
fn cli_orient_text_includes_content_hash_budget_in_truncation_and_claim_release_hint() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["init", "--template", "research", "--name", "res"]
        )
        .0,
        0
    );
    let long_body = (0..1800)
        .map(|i| format!("findingword{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let (cc, _, ce) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "ticket",
            "--id",
            "inv-1",
            "--title",
            "Primary Investigation",
            "-f",
            "status=open",
            "-f",
            "priority=high",
            "--body",
            &long_body,
        ],
    );
    assert_eq!(cc, 0, "stderr: {ce}");

    let (oc, out, oe) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "research-worker",
            "inv-1",
            "--claim",
            "worker-9",
            "--format",
            "text",
        ],
    );
    assert_eq!(oc, 0, "stderr: {oe}");
    assert!(
        out.contains("content_hash: truncated:blake3:"),
        "out:\n{out}"
    );
    assert!(out.contains("frontmatter_hash: blake3:"), "out:\n{out}");
    assert!(out.contains("  status=open") && out.contains("  priority=high"));
    assert!(out.contains("fes queue release res:inv-1 --worker worker-9"));
    assert!(out.contains("[body truncated at 2400 words — increase --budget for full body]"));
}

fn seed_queue_board_cli_kb(kb_dir: &Path, cache_dir: &Path) {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: boardcli
types:
  task:
    protocols:
      claimable:
        state: status
        dispatchable_states: [open]
        approved_state: done
        board:
          lanes:
            - { name: Open, states: [open] }
            - { name: Done, states: [done, cancelled] }
    state_machine:
      field: status
      initial: open
      states: [open, done, cancelled]
      settled: [done, cancelled]
    fields:
      status: { type: select, options: [open, done, cancelled] }
      priority: { type: text }
      rank: { type: number }
      parked_awaiting: { type: text }
  draft:
    protocols:
      claimable: { state: status, dispatchable_states: [open], approved_state: done }
    fields: { status: { type: text }, priority: { type: text } }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();

    for i in 1..=23 {
        let mut args = vec![
            "create".to_owned(),
            "-t".to_owned(),
            "task".to_owned(),
            "--id".to_owned(),
            format!("t-{i:02}"),
            "--title".to_owned(),
            format!("Task {i}"),
            "-f".to_owned(),
            "status=open".to_owned(),
            "-f".to_owned(),
            format!("priority={}", if i <= 3 { "high" } else { "low" }),
            "-f".to_owned(),
            format!("rank={i}"),
        ];
        if i == 1 {
            args.extend(["--tag".to_owned(), "focus".to_owned()]);
        }
        if i == 2 {
            args.extend([
                "-f".to_owned(),
                "parked_awaiting=Line one waiting on external review\nLine two with lots of extra context exceeding eighty characters easily for truncation check".to_owned(),
            ]);
        }
        let str_args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(run_fes(kb_dir, cache_dir, &str_args).0, 0);
    }
    assert_eq!(
        run_fes(
            kb_dir,
            cache_dir,
            &[
                "create",
                "-t",
                "task",
                "--id",
                "t-can",
                "--title",
                "Cancelled",
                "-f",
                "status=cancelled"
            ]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            kb_dir,
            cache_dir,
            &[
                "create",
                "-t",
                "draft",
                "--id",
                "d-1",
                "--title",
                "Draft One",
                "-f",
                "status=open",
                "-f",
                "priority=high",
                "--tag",
                "focus"
            ]
        )
        .0,
        0
    );
}

#[test]
fn cli_and_mcp_queue_board_bounds_awaiting_truncation_and_ready_filters() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_queue_board_cli_kb(&kb_dir, &cache_dir);

    let (bc, btxt, berr) = run_fes(&kb_dir, &cache_dir, &["queue", "board", "--format", "text"]);
    assert_eq!(bc, 0, "stderr: {berr}");
    assert!(!btxt.contains("[Done]") && !btxt.contains("t-can"));
    assert!(btxt.contains("[Open] (23)"));
    assert!(btxt.contains("... (+3 more; pass --limit 0 for all)"));
    let parked_line = btxt.lines().find(|l| l.contains("t-02")).unwrap();
    assert!(parked_line.contains("awaiting=Line one waiting") && parked_line.contains("...)"));

    let (sc, stxt, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "board",
            "--summary",
            "--include-settled",
            "--format",
            "text",
        ],
    );
    assert_eq!(sc, 0);
    assert!(stxt.contains("[Open] (23)") && stxt.contains("[Done] (1)") && !stxt.contains("t-01"));

    let (lc, ltxt, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue", "board", "--lane", "open", "--limit", "2", "--format", "text",
        ],
    );
    assert_eq!(lc, 0);
    assert!(
        ltxt.contains("[Open] (23)") && ltxt.contains("... (+21 more; pass --limit 0 for all)")
    );

    let (rc, rjson, rerr) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "ready",
            "-t",
            "task",
            "--tag",
            "focus",
            "-w",
            "priority=high",
            "--json",
        ],
    );
    assert_eq!(rc, 0, "stderr: {rerr}");
    let rv: Value = serde_json::from_str(&rjson).unwrap();
    assert_eq!(rv["total_ready"], 1);
    assert_eq!(rv["items"][0]["id"], "t-01");

    let eng = fes2_engine::Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = eng.open_session().unwrap();
    let mcp_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "queue_inspect",
            "arguments": { "action": "ready", "entry_type": "draft", "tag": "focus", "where": ["priority=high"] }
        }
    })
    .to_string();
    let mcp_resp = handle_mcp_message(&mut sess, &kb_dir, &Principal::local("m"), &mcp_req)
        .response
        .unwrap();
    assert_eq!(mcp_resp["result"]["structuredContent"]["total_ready"], 1);
    assert_eq!(
        mcp_resp["result"]["structuredContent"]["items"][0]["id"],
        "d-1"
    );
}
