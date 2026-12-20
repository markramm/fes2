#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_model::Principal;
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
#[cfg(unix)]
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_ACTOR", "hallway-r2-tester")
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

#[cfg(unix)]
fn http_request(daemon: &fes2_surfaces::daemon::DaemonHandle, raw_req: &str) -> String {
    let mut stream = daemon.open_http_pair_stream().unwrap();
    stream.write_all(raw_req.as_bytes()).unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    let (_, body) = resp.split_once("\r\n\r\n").unwrap();
    body.to_owned()
}

#[cfg(unix)]
fn post_rpc(daemon: &fes2_surfaces::daemon::DaemonHandle, payload: &Value) -> Value {
    let addr = daemon.http_addr();
    let tok = daemon.token();
    let body = payload.to_string();
    let raw = http_request(
        daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn compact_schema_collapses_large_enums_and_objects_vs_verbose_and_single_type() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("wide-kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();

    let mut role_opts = Vec::new();
    for i in 1..=20 {
        role_opts.push(format!(
            "\"role_descriptor_{i:02}_extended_sentence_description_for_migrated_entry\""
        ));
    }
    let mut canon_props = String::new();
    for i in 1..=8 {
        canon_props.push_str(&format!(
            "          question_key_{i:02}_long_prose_prompt: {{ type: text }}\n"
        ));
    }
    let kb_yaml = format!(
        "version: 2\nname: widekb\ntypes:\n  actor:\n    fields:\n      role:\n        type: select\n        options: [{}]\n      canon:\n        type: object\n        properties:\n{canon_props}      records:\n        type: list\n        items:\n          type: object\n          properties:\n            a: {{ type: text }}\n            b: {{ type: text }}\n            c: {{ type: text }}\n            d: {{ type: text }}\n            e: {{ type: text }}\n  task:\n    fields:\n      status: {{ type: select, options: [open, done] }}\n      schedule:\n        type: object\n        properties:\n          due_date: {{ type: date, required: true }}\n          window: {{ type: select, options: [am, pm] }}\n",
        role_opts.join(", ")
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();

    let (c_def, def_txt, def_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["schema", "-k", "widekb", "--format", "text"],
    );
    assert_eq!(c_def, 0, "stderr: {def_err}");
    assert!(
        def_txt.len() < 2000,
        "compact schema should stay concise, got {} bytes:\n{def_txt}",
        def_txt.len()
    );
    assert!(
        def_txt.contains("role:select[20 values:"),
        "txt:\n{def_txt}"
    );
    assert!(
        def_txt.contains("canon:object[8 fields:"),
        "txt:\n{def_txt}"
    );
    assert!(
        def_txt.contains("records:List[object[5 fields: a, b, c, ...]]"),
        "txt:\n{def_txt}"
    );
    assert!(
        !def_txt.contains("role_descriptor_20"),
        "collapsed enum should omit tail options:\n{def_txt}"
    );
    assert!(
        def_txt.contains("status:select[open|done]"),
        "small select should remain inline:\n{def_txt}"
    );
    assert!(
        def_txt.contains("schedule:Object{due_date:Date (required), window:select[am|pm]}"),
        "small object should remain inline:\n{def_txt}"
    );
    assert!(
        def_txt.contains("pass --verbose or -t <type>"),
        "compact hint footer missing:\n{def_txt}"
    );

    let (c_verb, verb_txt, verb_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["schema", "-k", "widekb", "--verbose", "--format", "text"],
    );
    assert_eq!(c_verb, 0, "stderr: {verb_err}");
    assert!(verb_txt.contains("role_descriptor_20"), "txt:\n{verb_txt}");
    assert!(verb_txt.contains("question_key_08"), "txt:\n{verb_txt}");
    assert!(!verb_txt.contains("pass --verbose"), "txt:\n{verb_txt}");

    let (c_type, type_txt, type_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["schema", "-k", "widekb", "-t", "actor", "--format", "text"],
    );
    assert_eq!(c_type, 0, "stderr: {type_err}");
    assert!(type_txt.contains("role_descriptor_20"), "txt:\n{type_txt}");
    assert!(type_txt.contains("question_key_08"), "txt:\n{type_txt}");
    assert!(!type_txt.contains("- task:"), "txt:\n{type_txt}");
    assert!(!type_txt.contains("pass --verbose"), "txt:\n{type_txt}");

    let (c_json, json_raw, _) = run_fes(&kb_dir, &cache_dir, &["schema", "-k", "widekb", "--json"]);
    assert_eq!(c_json, 0);
    let parsed: Value = serde_json::from_str(&json_raw).unwrap();
    let role_str = parsed["kbs"][0]["types"]["actor"]["fields"]["role"]
        .as_str()
        .unwrap();
    assert!(role_str.contains("role_descriptor_20"));
}

#[cfg(unix)]
fn seed_meta_query_kb(kb_dir: &Path, cache_dir: &Path) {
    std::fs::create_dir_all(kb_dir).unwrap();
    assert_eq!(
        run_fes(kb_dir, cache_dir, &["init", ".", "--template", "notes"]).0,
        0
    );
    for (id, title) in [
        ("e-none", "Entry Without Meta"),
        ("e-pass", "Entry With Pass Log"),
        ("e-verif", "Entry With Verification"),
        ("e-both", "Entry With Pass And Work Log"),
    ] {
        assert_eq!(
            run_fes(
                kb_dir,
                cache_dir,
                &["create", "--id", id, "--title", title, "-b", "Body prose."],
            )
            .0,
            0
        );
    }
    for args in [
        &[
            "meta", "log", "e-pass", "--kind", "pass-log", "--note", "Pass 1",
        ][..],
        &[
            "meta",
            "verify",
            "e-verif",
            "--target",
            "entry",
            "--source",
            "primary-doc",
            "--note",
            "Confirmed",
        ][..],
        &[
            "meta", "log", "e-both", "--kind", "pass-log", "--note", "Pass 2",
        ][..],
        &[
            "meta", "log", "e-both", "--kind", "work-log", "--note", "Work 1",
        ][..],
    ] {
        assert_eq!(run_fes(kb_dir, cache_dir, args).0, 0);
    }
}

#[cfg(unix)]
fn assert_meta_query_mcp_and_rpc(tmp_path: &Path, kb_dir: &Path, cache_dir: &Path) {
    let eng = fes2_engine::Engine::new(kb_dir).with_cache_dir(cache_dir);
    let mut sess = eng.open_session().unwrap();
    let principal = Principal::local("mcp-meta");
    let tools_resp = handle_mcp_message(
        &mut sess,
        kb_dir,
        &principal,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
    )
    .response
    .unwrap();
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let q_tool = tools.iter().find(|t| t["name"] == "kb_query").unwrap();
    assert!(q_tool["inputSchema"]["properties"]["has_meta"].is_object());
    assert!(q_tool["inputSchema"]["properties"]["meta_kinds"].is_object());

    let mcp_call = handle_mcp_message(
        &mut sess,
        kb_dir,
        &principal,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_query","arguments":{"meta_kind":"pass-log"}}}"#,
    )
    .response
    .unwrap();
    assert_eq!(mcp_call["result"]["isError"], false);
    assert_eq!(mcp_call["result"]["structuredContent"]["total"], 2);

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.to_path_buf(),
        cache_dir: Some(tmp_path.join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp_path.join("state/serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let rpc_any = post_rpc(
        &daemon,
        &json!({"op": "query", "params": {"has_meta": true}}),
    );
    assert_eq!(rpc_any["ok"], true);
    assert_eq!(rpc_any["result"]["total"], 3);

    let rpc_pass = post_rpc(
        &daemon,
        &json!({"op": "query", "params": {"meta_kinds": ["pass-log"]}}),
    );
    assert_eq!(rpc_pass["ok"], true);
    assert_eq!(rpc_pass["result"]["total"], 2);

    let rpc_bad = post_rpc(
        &daemon,
        &json!({"op": "query", "params": {"meta_kinds": ["bogus_kind"]}}),
    );
    assert_eq!(rpc_bad["ok"], false);
    assert_eq!(rpc_bad["error"]["code"], "INVALID_ARGUMENT");
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn query_has_meta_and_meta_kind_across_cli_mcp_and_http_rpc() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("meta-kb");
    let cache_dir = tmp.path().join("cache");
    seed_meta_query_kb(&kb_dir, &cache_dir);

    let hit_ids = |args: &[&str]| -> Vec<String> {
        let (code, out, err) = run_fes(&kb_dir, &cache_dir, args);
        assert_eq!(code, 0, "args={args:?} stderr={err}");
        let v: Value = serde_json::from_str(&out).unwrap();
        let mut ids: Vec<String> = v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };

    assert_eq!(
        hit_ids(&["query", "--has-meta", "--json"]),
        vec!["e-both", "e-pass", "e-verif"]
    );
    assert_eq!(
        hit_ids(&["query", "--has-meta", "Pass", "--json"]),
        vec!["e-both", "e-pass"]
    );
    assert_eq!(
        hit_ids(&["query", "--has-meta=pass-log", "--json"]),
        vec!["e-both", "e-pass"]
    );
    assert_eq!(
        hit_ids(&["query", "--meta-kind", "verification", "--json"]),
        vec!["e-verif"]
    );
    assert_eq!(
        hit_ids(&[
            "query",
            "--meta-kind",
            "pass_log",
            "--meta-kind",
            "verification",
            "--json"
        ]),
        vec!["e-both", "e-pass", "e-verif"]
    );

    for bad_args in [
        &["query", "--has-meta=not-a-kind", "--json"][..],
        &["query", "--meta-kind", "not-a-kind", "--json"][..],
    ] {
        let (code, _, err) = run_fes(&kb_dir, &cache_dir, bad_args);
        assert_eq!(code, 2, "args={bad_args:?} stderr={err}");
        let ev: Value = serde_json::from_str(&err).unwrap();
        assert_eq!(ev["error"]["code"], "INVALID_ARGUMENT");
    }

    assert_meta_query_mcp_and_rpc(tmp.path(), &kb_dir, &cache_dir);
}

#[test]
fn patch_append_section_places_content_above_trailing_hr_via_cli() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("patch-kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    assert_eq!(
        run_fes(&kb_dir, &cache_dir, &["init", ".", "--template", "notes"]).0,
        0
    );
    let body = concat!(
        "## Open items\n\n",
        "- First check\n\n",
        "---\n\n",
        "## Work Log\n\n",
        "- Logged pass\n\n",
        "## Code Example\n\n",
        "```yaml\n",
        "---\n",
        "k: v\n",
        "---\n",
        "```\n",
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["create", "--id", "hr-1", "--title", "HR Test", "-b", body]
        )
        .0,
        0
    );

    let (c1, _, e1) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "hr-1",
            "--append-section",
            "Open items",
            "--content",
            "- Second check",
        ],
    );
    assert_eq!(c1, 0, "stderr: {e1}");

    let (c2, _, e2) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "hr-1",
            "--append-section",
            "Code Example",
            "--content",
            "Note after fence.",
        ],
    );
    assert_eq!(c2, 0, "stderr: {e2}");

    let disk = std::fs::read_to_string(kb_dir.join("notes/hr-1.md")).unwrap();
    assert!(
        disk.contains("- First check\n- Second check\n\n---\n\n## Work Log"),
        "appended bullet must land above trailing HR:\n{disk}"
    );
    assert!(
        disk.contains("```\nNote after fence."),
        "appended note must land after closing code fence:\n{disk}"
    );
}

fn seed_cold_copy_kb(kb_dir: &Path, cache_dir: &Path) {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: desk
types:
  draft:
    fields:
      subtitle: { type: text }
      status: { type: text }
orient_profiles:
  editorial-reviser:
    budget_words: 200
    sections:
      - name: draft
        source: entry
        id: "{id}"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let prose = (0..2500)
        .map(|i| format!("proseword{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let full_body = format!(
        "{prose}\n\n<!-- hidden reviewer comment -->\n\n## Sources\n\n- Companion dossier tier-1A\n\n## Open Items\n\n- Internal todo\n\n## Work Log\n\n- Agent pass\n"
    );
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("subtitle".to_owned(), json!("Deep reporting deck"));
    fields.insert("status".to_owned(), json!("revising"));
    fes2_engine::Engine::new(kb_dir)
        .with_cache_dir(cache_dir)
        .execute(fes2_model::Request::Create(fes2_model::CreateRequest {
            kb: None,
            entry_type: "draft".to_owned(),
            id: Some("long-piece".to_owned()),
            title: "Long Feature".to_owned(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: full_body,
            dry_run: false,
        }))
        .unwrap();
}

fn assert_cold_copy_redacted_json(jv: &Value) {
    assert_eq!(jv["cold_copy"], true);
    assert!(jv.get("left_out").is_none());
    let focal = &jv["focal_entry"];
    assert_eq!(focal["body_truncated"], false);
    assert!(focal["body"].as_str().unwrap().contains("proseword2499"));
    assert!(!focal["body"]
        .as_str()
        .unwrap()
        .contains("Companion dossier"));
    assert!(!focal["body"].as_str().unwrap().contains("## Sources"));
    assert_eq!(focal["entry_ref"], "");
    assert_eq!(focal["kb"], "");
    assert_eq!(focal["id"], "");
    assert_eq!(focal["path"], "");
    assert_eq!(focal["content_hash"], "");
    assert_eq!(focal["frontmatter_hash"], "");
    assert_eq!(focal["body_hash"], "");
    assert_eq!(focal["frontmatter_lines"], json!([0, 0]));
    assert_eq!(focal["body_lines"], json!([0, 0]));
    assert!(focal.get("spans").is_none());
    assert_eq!(focal["epistemic"]["state"], "unverified");
    assert_eq!(focal["epistemic"]["verified_anchors"], 0);
    assert_eq!(focal["epistemic"]["open_challenges"], 0);
}

#[test]
fn orient_cold_copy_uncapped_default_strip_section_json_redaction_and_help() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("cold-kb");
    let cache_dir = tmp.path().join("cache");
    seed_cold_copy_kb(&kb_dir, &cache_dir);

    let (hc, help_out, herr) = run_fes(&kb_dir, &cache_dir, &["orient", "--help"]);
    assert_eq!(hc, 0, "stderr: {herr}");
    for expected in [
        "--cold-copy",
        "--strip-section",
        "Work Log",
        "Revision Log",
        "Fact-Check Log",
        "Open Items",
        "Sources",
        "HTML comments",
    ] {
        assert!(
            help_out.contains(expected),
            "orient --help missing '{expected}':\n{help_out}"
        );
    }

    let (cc, cc_txt, cc_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editorial-reviser",
            "long-piece",
            "--cold-copy",
            "--format",
            "text",
        ],
    );
    assert_eq!(cc, 0, "stderr: {cc_err}");
    assert!(cc_txt.contains("proseword0") && cc_txt.contains("proseword2499"));
    assert!(!cc_txt.contains("body truncated") && !cc_txt.contains("hidden reviewer comment"));
    assert!(!cc_txt.contains("Internal todo") && !cc_txt.contains("Agent pass"));
    assert!(cc_txt.contains("Companion dossier"));

    let (sc, sc_json_raw, sc_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editorial-reviser",
            "long-piece",
            "--cold-copy",
            "--strip-section",
            "Sources",
            "--json",
        ],
    );
    assert_eq!(sc, 0, "stderr: {sc_err}");
    assert_cold_copy_redacted_json(&serde_json::from_str::<Value>(&sc_json_raw).unwrap());

    let (bc, bc_json_raw, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editorial-reviser",
            "long-piece",
            "--cold-copy",
            "--budget",
            "50",
            "--json",
        ],
    );
    assert_eq!(bc, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&bc_json_raw).unwrap()["focal_entry"]["body_truncated"],
        true
    );

    let (bad_c, _, bad_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editorial-reviser",
            "long-piece",
            "--strip-section",
            "Sources",
            "--json",
        ],
    );
    assert_eq!(bad_c, 2, "stderr: {bad_err}");
    assert_eq!(
        serde_json::from_str::<Value>(&bad_err).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );
}
