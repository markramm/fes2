#![allow(clippy::unwrap_used)]

use fes2_model::{OrientRequest, Request, RpcEnvelope};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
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

fn write_surface_kb_schema(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("guides")).unwrap();
    let yaml = r#"version: 2
name: surf
relations:
  parent: { inverse: children }
  hubs: { inverse: hub_members }
  contradicts: { inverse: contradicted_by }
types:
  hub:
    fields:
      status: { type: text }
  epic:
    fields:
      status: { type: text }
  claim:
    fields:
      contradicts: { type: ref_list, target_types: [draft], inverse: contradicted_by }
  draft:
    fields:
      status: { type: text }
      parent: { type: ref, target_types: [epic], inverse: children }
      hubs: { type: ref_list, target_types: [hub], inverse: hub_members }
      author_secret: { type: text }
orient_profiles:
  editor:
    budget_words: 1500
    sections:
      - name: draft
        source: entry
        id: "{id}"
        keep: [id, title, status]
        meta_tail: { pass_log: 5, comment: 5 }
        meta_tail_cap_words: 20
        priority_kinds: [pass_log]
      - name: parent_epic
        source: entry
        id: "{parent}"
        keep: [id, status]
      - name: peers
        source: siblings
        from: parent
        max: 2
        keep: [id, status]
      - name: hubs
        source: hubs
        max: 2
        keep: [id, status]
      - name: style_guide
        source: file
        path: "guides/style.md#Tone"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("guides/style.md"),
        "# Style\n\n## Tone\n\nKeep sentences crisp and verifiable.\n\n## Other\n\nIgnored.\n",
    )
    .unwrap();
}

fn seed_surface_kb(kb_dir: &Path, cache_dir: &Path) {
    write_surface_kb_schema(kb_dir);
    let cmds: &[&[&str]] = &[
        &["create", "-t", "epic", "--id", "ep-1", "--title", "Epic One", "-f", "status=active"],
        &["create", "-t", "hub", "--id", "hub-a", "--title", "Hub Alpha", "-f", "status=live"],
        &[
            "create", "-t", "draft", "--id", "d-1", "--title", "Draft One",
            "-f", "status=revising", "-f", "parent=ep-1", "-f", "hubs=[\"hub-a\"]",
            "-f", "author_secret=hidden-name",
            "--body", "First sentence of cold prose. Second sentence continues cleanly with extra words.",
        ],
        &[
            "create", "-t", "draft", "--id", "d-2", "--title", "Draft Two",
            "-f", "status=drafting", "-f", "parent=ep-1",
        ],
        &[
            "meta", "log", "d-1", "--kind", "comment",
            "--note", "Long comment one two three four five six seven eight nine ten eleven twelve thirteen fourteen",
        ],
        &[
            "meta", "log", "d-1", "--kind", "pass-log", "--verdict", "revised",
            "--note", "Tightened lead",
        ],
        &[
            "meta", "verify", "d-1", "--target", "entry", "--source-tier", "1A",
            "--source", "https://secret.example/filing",
            "--note", "Verified claim-secret",
        ],
        &[
            "meta", "challenge", "d-1", "--target", "entry",
            "--note", "Challenge secret-discrepancy",
        ],
        &[
            "create", "-t", "claim", "--id", "c-contra", "--title", "Counter Claim",
            "-f", "contradicts=[\"d-1\"]",
            "--body", "Contradicting evidence.",
        ],
    ];
    for args in cmds {
        let (code, _, err) = run_fes(kb_dir, cache_dir, args);
        assert_eq!(code, 0, "seed failed for {args:?}: {err}");
    }
}

#[test]
fn cli_orient_rich_sources_and_cold_copy_parity() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_surface_kb(&kb_dir, &cache_dir);

    let (code, txt, err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "editor", "d-1", "--format", "text"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert!(txt.contains("parent_epic (1)"), "txt:\n{txt}");
    assert!(txt.contains("peers (1)"), "txt:\n{txt}");
    assert!(txt.contains("hubs (1)"), "txt:\n{txt}");
    assert!(txt.contains("style_guide (1)"), "txt:\n{txt}");
    assert!(txt.contains("Keep sentences crisp"), "txt:\n{txt}");
    assert!(txt.contains("omitted older: comment=1"), "txt:\n{txt}");

    let (cc_code, cc_txt, cc_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editor",
            "d-1",
            "--cold-copy",
            "--budget",
            "8",
            "--format",
            "text",
        ],
    );
    assert_eq!(cc_code, 0, "stderr: {cc_err}");
    assert!(cc_txt.contains("First sentence of cold prose."));
    assert!(cc_txt.contains("body truncated"));
    for forbidden in [
        "library:",
        "profile:",
        "Focal Entry",
        "hidden-name",
        "Tightened lead",
        "ep-1",
        "hub-a",
        "Keep sentences crisp",
    ] {
        assert!(
            !cc_txt.contains(forbidden),
            "cold-copy text leaked '{forbidden}':\n{cc_txt}"
        );
    }

    let (cj_code, cj_out, cj_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "editor", "d-1", "--cold-copy", "--json"],
    );
    assert_eq!(cj_code, 0, "stderr: {cj_err}");
    let cj: Value = serde_json::from_str(&cj_out).unwrap();
    assert_eq!(cj["cold_copy"], true);
    assert!(cj["focal_entry"]["fields"].as_object().unwrap().is_empty());
    assert!(cj["focal_entry"].get("meta_tail").is_none());
    assert!(cj.get("sections").is_none());
}

#[test]
fn mcp_15_tools_kb_orient_and_rpc_preserve_cold_copy() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_surface_kb(&kb_dir, &cache_dir);

    let eng = fes2_engine::Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = eng.open_session().unwrap();
    let principal = fes2_model::Principal::local("mcp-test");
    let list_raw = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &principal,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
    )
    .response
    .unwrap();
    let tools = list_raw["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let orient_tool = tools.iter().find(|t| t["name"] == "kb_orient").unwrap();
    assert!(orient_tool["inputSchema"]["properties"]["cold_copy"].is_object());

    let call_raw = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &principal,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_orient","arguments":{"profile":"editor","id":"d-1","cold_copy":true,"budget_words":8}}}"#,
    )
    .response
    .unwrap();
    let res = &call_raw["result"];
    assert_ne!(res["isError"], true);
    let text_body = res["content"][0]["text"].as_str().unwrap();
    assert!(text_body.contains("First sentence of"));
    assert!(text_body.contains("body truncated"));
    assert!(!text_body.contains("hidden-name"));
    assert_eq!(res["structuredContent"]["cold_copy"], true);
    assert!(res["structuredContent"]["focal_entry"]["fields"]
        .as_object()
        .unwrap()
        .is_empty());

    let rpc_raw = json!({
        "op": "orient",
        "params": {
            "profile": "editor",
            "id": "d-1",
            "cold_copy": true,
            "budget_words": 8
        }
    });
    let parsed_req: Request = serde_json::from_value(rpc_raw).unwrap();
    assert!(matches!(
        parsed_req,
        Request::Orient(OrientRequest {
            cold_copy: true,
            ..
        })
    ));
    let out = sess.execute_as(&principal, parsed_req).unwrap();
    let env = RpcEnvelope::success(out);
    let env_json = serde_json::to_value(&env).unwrap();
    assert_eq!(env_json["result"]["cold_copy"], true);
    assert!(env_json["result"]["focal_entry"]["fields"]
        .as_object()
        .unwrap()
        .is_empty());
}

#[test]
fn cli_orient_file_traversal_returns_outside_kb_root_error_json() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: trav\ntypes:\n  note:\n    fields: {}\norient_profiles:\n  bad:\n    budget_words: 500\n    sections:\n      - name: leak\n        source: file\n        path: \"../secret.md\"\n",
    )
    .unwrap();
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["create", "-t", "note", "--id", "n1", "--title", "N1"]
        )
        .0,
        0
    );
    let (code, _, err) = run_fes(&kb_dir, &cache_dir, &["orient", "bad", "n1", "--json"]);
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&err).unwrap();
    assert_eq!(v["error"]["code"], "OUTSIDE_KB_ROOT");
}

#[cfg(unix)]
const COLD_COPY_FORBIDDEN: &[&str] = &[
    "hidden-name",
    "author_secret",
    "Tightened lead",
    "Long comment",
    "Verified claim-secret",
    "https://secret.example/filing",
    "Challenge secret-discrepancy",
    "c-contra",
    "ep-1",
    "hub-a",
    "d-2",
    "Draft Two",
    "Keep sentences crisp",
    "refuted",
    "contested",
];

#[cfg(unix)]
fn assert_cold_copy_json_zero_leak(result_val: &Value, context: &str) {
    assert_eq!(result_val["cold_copy"], true, "{context}");
    assert!(result_val.get("sections").is_none(), "{context}");
    let focal = &result_val["focal_entry"];
    assert!(focal["fields"].as_object().unwrap().is_empty(), "{context}");
    assert!(focal.get("meta_tail").is_none(), "{context}");
    assert!(focal.get("meta_tail_omitted").is_none(), "{context}");
    assert_eq!(focal["epistemic"]["state"], "unverified", "{context}");
    assert_eq!(focal["epistemic"]["verified_anchors"], 0, "{context}");
    assert_eq!(focal["epistemic"]["open_challenges"], 0, "{context}");
    assert!(
        focal["epistemic"].get("contradicted_by").is_none(),
        "{context}"
    );
    assert!(
        focal["epistemic"].get("supported_by").is_none(),
        "{context}"
    );
    assert!(
        focal["epistemic"].get("compromised_premises").is_none(),
        "{context}"
    );

    let serialized = serde_json::to_string(result_val).unwrap();
    for forbidden in COLD_COPY_FORBIDDEN {
        assert!(
            !serialized.contains(forbidden),
            "{context} leaked '{forbidden}':\n{serialized}"
        );
    }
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
fn assert_http_rpc_cold_copy(tmp_path: &Path, kb_dir: &Path) {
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
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let disc_body = http_request(
        &daemon,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    );
    let disc: Value = serde_json::from_str(&disc_body).unwrap();
    assert!(disc["rpc_ops"]["orient"]["params"]
        .get("cold_copy")
        .is_some());

    let rpc_payload = json!({
        "op": "orient",
        "params": {
            "profile": "editor",
            "id": "d-1",
            "cold_copy": true,
            "budget_words": 8
        }
    })
    .to_string();
    let rpc_body = http_request(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rpc_payload.len(),
            rpc_payload
        ),
    );
    daemon.shutdown();
    let rpc_json: Value = serde_json::from_str(&rpc_body).unwrap();
    assert_eq!(rpc_json["ok"], true);
    assert_cold_copy_json_zero_leak(&rpc_json["result"], "HTTP /api/v2/rpc");
}

#[cfg(unix)]
#[test]
fn cold_copy_zero_leak_across_cli_mcp_and_http_rpc() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_surface_kb(&kb_dir, &cache_dir);

    let (base_code, base_json_str, base_err) =
        run_fes(&kb_dir, &cache_dir, &["orient", "editor", "d-1", "--json"]);
    assert_eq!(base_code, 0, "stderr: {base_err}");
    let base: Value = serde_json::from_str(&base_json_str).unwrap();
    assert_eq!(base["focal_entry"]["epistemic"]["state"], "contested");
    assert_eq!(base["focal_entry"]["epistemic"]["open_challenges"], 1);
    assert_eq!(
        base["focal_entry"]["epistemic"]["contradicted_by"][0],
        "c-contra"
    );

    let (t_code, t_out, t_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editor",
            "d-1",
            "--cold-copy",
            "--budget",
            "8",
            "--format",
            "text",
        ],
    );
    assert_eq!(t_code, 0, "stderr: {t_err}");
    assert!(t_out.contains("First sentence of cold prose."));
    for forbidden in COLD_COPY_FORBIDDEN {
        assert!(
            !t_out.contains(forbidden),
            "CLI text leaked '{forbidden}':\n{t_out}"
        );
    }

    let (j_code, j_out, j_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "orient",
            "editor",
            "d-1",
            "--cold-copy",
            "--budget",
            "8",
            "--json",
        ],
    );
    assert_eq!(j_code, 0, "stderr: {j_err}");
    let j_val: Value = serde_json::from_str(&j_out).unwrap();
    assert_cold_copy_json_zero_leak(&j_val, "CLI JSON");

    let eng = fes2_engine::Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = eng.open_session().unwrap();
    let principal = fes2_model::Principal::local("mcp-cold");
    let mcp_raw = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &principal,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"kb_orient","arguments":{"profile":"editor","id":"d-1","cold_copy":true,"budget_words":8}}}"#,
    )
    .response
    .unwrap();
    let mcp_res = &mcp_raw["result"];
    let mcp_text = mcp_res["content"][0]["text"].as_str().unwrap();
    for forbidden in COLD_COPY_FORBIDDEN {
        assert!(
            !mcp_text.contains(forbidden),
            "MCP text leaked '{forbidden}':\n{mcp_text}"
        );
    }
    assert_cold_copy_json_zero_leak(&mcp_res["structuredContent"], "MCP structuredContent");

    assert_http_rpc_cold_copy(tmp.path(), &kb_dir);
}
