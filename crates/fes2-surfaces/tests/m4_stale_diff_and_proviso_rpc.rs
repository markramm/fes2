#[cfg(unix)]
use chrono::{Duration as ChronoDuration, Utc};
#[cfg(unix)]
use fes2_engine::Authorizer;
#[cfg(unix)]
use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::{Capability, Principal};
#[cfg(unix)]
use fes2_model::{CreateRequest, InitRequest, InitTemplate, Request};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, fmt: &str, args: &[&str]) -> TestResult<(i32, String, String)> {
    let cwd_str = cwd.to_str().ok_or("non-utf8 cwd")?;
    let out = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .args(["-C", cwd_str, "--format", fmt])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

fn run_fes_json(cwd: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let (code, stdout, stderr) = run_fes(cwd, "json", args)?;
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[cfg(unix)]
fn http_req(
    daemon: &DaemonHandle,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&Value>,
) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let payload = body.map(Value::to_string).unwrap_or_default();
    let raw = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        )
    };
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, body_str) = resp.split_once("\r\n\r\n").ok_or("malformed HTTP resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing HTTP status")?;
    Ok((
        status,
        serde_json::from_str(body_str).unwrap_or(Value::Null),
    ))
}

#[cfg(unix)]
fn post_rpc(daemon: &DaemonHandle, token: &str, req: &Value) -> TestResult<(u16, Value)> {
    http_req(daemon, "POST", "/api/v2/rpc", token, Some(req))
}

#[cfg(unix)]
fn start_test_daemon(
    cwd: &Path,
    token_file: &Path,
    authorizer: Option<Arc<dyn Authorizer>>,
) -> TestResult<DaemonHandle> {
    Ok(start_daemon(DaemonConfig {
        cwd: cwd.to_path_buf(),
        cache_dir: Some(token_file.parent().unwrap_or(cwd).join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(token_file.to_path_buf()),
        sync_interval_ms: 200,
        authorizer,
    })?)
}

fn init_research_claim(
    parent: &Path,
    kb_name: &str,
    id: &str,
    summary: &str,
    body: &str,
) -> TestResult {
    let kb = parent.join(kb_name);
    let kb_str = kb.to_str().ok_or("non-utf8 kb path")?;
    let (c1, _, e1) = run_fes_json(parent, &["init", kb_str, "--template", "research"])?;
    assert_eq!(c1, 0, "init failed: {e1}");
    let (c2, _, e2) = run_fes_json(
        &kb,
        &[
            "create",
            "-t",
            "claim",
            "--id",
            id,
            "--title",
            "Test Claim",
            "--summary",
            summary,
            "--body",
            body,
        ],
    )?;
    assert_eq!(c2, 0, "create failed: {e2}");
    Ok(())
}

fn seed_stale_claim(kb: &Path) -> TestResult {
    let parent = kb.parent().ok_or("missing parent")?;
    let kb_name = kb.file_name().and_then(|s| s.to_str()).ok_or("bad name")?;
    let body0 =
        "## Evidence\n\nRevenue was $4.2M in FY2025. ^b1\n\nTemporary footnote assertion. ^b2\n";
    init_research_claim(parent, kb_name, "c-diff", "Initial summary value", body0)?;
    for target in ["^b1", "field:summary", "#evidence", "entry", "^b2"] {
        let (cv, _, ev) = run_fes_json(
            kb,
            &[
                "meta",
                "verify",
                "c-diff",
                "--target",
                target,
                "--source",
                "https://example.gov/filing-2025.pdf",
                "--source-tier",
                "1A",
                "--note",
                &format!("Verified {target}"),
            ],
        )?;
        assert_eq!(cv, 0, "verify {target} failed: {ev}");
    }
    let (cl0, ml0, _) = run_fes_json(kb, &["meta", "list", "c-diff"])?;
    assert_eq!(cl0, 0);
    for item in ml0["records"].as_array().ok_or("records array")? {
        assert_eq!(item["verification_status"]["state"], "fresh");
        assert!(item.get("stale_diff").is_none());
        assert!(item["record"]["anchored_excerpt"].is_string());
    }
    let (csd0, sd0, _) = run_fes_json(kb, &["meta", "stale-diff", "c-diff"])?;
    assert_eq!(csd0, 0);
    assert_eq!(sd0["stale_count"], 0);

    let body1 = "## Evidence\n\nRevenue was $4.5M in FY2025. ^b1\n";
    let body_file = parent.join("updated-body.md");
    std::fs::write(&body_file, body1)?;
    let (cp, _, ep) = run_fes_json(
        kb,
        &[
            "patch",
            "c-diff",
            "--set",
            "summary=Revised summary value",
            "--replace-body",
            body_file.to_str().ok_or("body path")?,
            "--force",
        ],
    )?;
    assert_eq!(cp, 0, "patch failed: {ep}");
    Ok(())
}

#[test]
fn stale_diff_cli_covers_block_field_heading_entry_and_removed_anchor() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("diff-kb");
    seed_stale_claim(&kb)?;

    let (cl1, ml1, _) = run_fes_json(&kb, &["meta", "list", "c-diff"])?;
    assert_eq!(cl1, 0);
    let mut by_target = BTreeMap::new();
    let mut block_rec_id = String::new();
    for item in ml1["records"].as_array().ok_or("records")? {
        let tgt = item["record"]["target"]
            .as_str()
            .ok_or("target")?
            .to_owned();
        assert_eq!(item["verification_status"]["state"], "stale", "tgt={tgt}");
        let sd = item["stale_diff"].clone();
        assert!(sd.is_object(), "missing stale_diff for {tgt}");
        if tgt == "block:^b1" {
            block_rec_id = item["record"]["id"].as_str().ok_or("id")?.to_owned();
        }
        by_target.insert(tgt, sd);
    }

    for modified in ["block:^b1", "field:summary", "heading:evidence", "entry"] {
        let sd = &by_target[modified];
        assert_eq!(sd["reason"], "content_modified", "target={modified}");
        assert!(sd["prior_excerpt"].as_str().is_some());
        assert!(sd["current_excerpt"].as_str().is_some());
        let udiff = sd["unified_diff"].as_str().ok_or("unified_diff")?;
        assert!(udiff.contains('-') && udiff.contains('+'), "{udiff}");
    }
    let b1_diff = by_target["block:^b1"]["unified_diff"]
        .as_str()
        .ok_or("b1 diff")?;
    assert!(b1_diff.contains("-Revenue was $4.2M in FY2025."));
    assert!(b1_diff.contains("+Revenue was $4.5M in FY2025."));
    assert_eq!(by_target["block:^b2"]["reason"], "anchor_removed");
    assert!(by_target["block:^b2"]["current_excerpt"].is_null());
    assert!(by_target["block:^b2"]["current_hash"].is_null());
    assert_eq!(
        by_target["block:^b2"]["prior_excerpt"],
        "Temporary footnote assertion."
    );

    let (csd1, sd1, _) = run_fes_json(&kb, &["meta", "stale-diff", "c-diff"])?;
    assert_eq!(csd1, 0);
    assert_eq!(sd1["stale_count"], 5);
    let (csd_one, sd_one, _) = run_fes_json(
        &kb,
        &["meta", "stale-diff", "c-diff", "--record", &block_rec_id],
    )?;
    assert_eq!(csd_one, 0);
    assert_eq!(sd_one["stale_count"], 1);
    assert_eq!(sd_one["diffs"][0]["record_id"], block_rec_id);

    let (ct_list, txt_list, _) = run_fes(&kb, "text", &["meta", "list", "c-diff"])?;
    assert_eq!(ct_list, 0);
    assert!(
        txt_list.contains("stale_diff [reason=content_modified]"),
        "{txt_list}"
    );
    assert!(
        txt_list.contains("stale_diff [reason=anchor_removed]"),
        "{txt_list}"
    );
    let (ct_sd, txt_sd, _) = run_fes(&kb, "text", &["meta", "stale-diff", "c-diff"])?;
    assert_eq!(ct_sd, 0);
    assert!(txt_sd.contains("stale_diffs=5") && txt_sd.contains("+Revenue was $4.5M in FY2025."));
    assert!(txt_sd.contains("<removed>"), "{txt_sd}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn stale_diff_http_rpc_discovery_schema_and_mcp_15_tools() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("diff-http-kb");
    seed_stale_claim(&kb)?;
    let daemon = start_test_daemon(&kb, &tmp.path().join("serve.token"), None)?;
    let tok = daemon.token().to_owned();

    let (st_disc, disc) = http_req(&daemon, "GET", "/api/v2", &tok, None)?;
    assert_eq!(st_disc, 200);
    assert!(disc["rpc_ops"]["meta_stale_diff"].is_object());
    assert!(disc["rpc_ops"]["meta_ingest_proviso"].is_object());

    let (st_ml, env_ml) = post_rpc(
        &daemon,
        &tok,
        &json!({"op": "meta_list", "params": {"id": "c-diff"}}),
    )?;
    assert_eq!(st_ml, 200);
    let http_b1 = env_ml["result"]["records"]
        .as_array()
        .ok_or("records")?
        .iter()
        .find(|r| r["record"]["target"] == "block:^b1")
        .ok_or("missing b1")?;
    assert_eq!(http_b1["stale_diff"]["reason"], "content_modified");
    assert!(http_b1["stale_diff"]["unified_diff"]
        .as_str()
        .ok_or("udiff")?
        .contains("+Revenue was $4.5M in FY2025."));

    let (st_sd, env_sd) = post_rpc(
        &daemon,
        &tok,
        &json!({"op": "meta_stale_diff", "params": {"id": "c-diff"}}),
    )?;
    assert_eq!(st_sd, 200);
    assert_eq!(env_sd["kind"], "meta_stale_diff");
    assert_eq!(env_sd["result"]["stale_count"], 5);

    let (st_mcp, mcp_tools) = http_req(
        &daemon,
        "POST",
        "/mcp",
        &tok,
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    )?;
    assert_eq!(st_mcp, 200);
    assert_eq!(
        mcp_tools["result"]["tools"]
            .as_array()
            .ok_or("tools")?
            .len(),
        15
    );
    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_rpc_meta_ingest_proviso_verify_parity_and_sse() -> TestResult {
    let tmp = TempDir::new()?;
    init_research_claim(
        tmp.path(),
        "proviso-v-kb",
        "c-rpc",
        "Summary",
        "Anchored statement. ^b1",
    )?;
    let kb = tmp.path().join("proviso-v-kb");
    let daemon = start_test_daemon(&kb, &tmp.path().join("serve.token"), None)?;
    let tok = daemon.token().to_owned();

    let mut sse_stream = daemon.open_http_pair_stream()?;
    sse_stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let sub_req = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n",
        daemon.http_addr()
    );
    sse_stream.write_all(sub_req.as_bytes())?;
    let mut sse_reader = BufReader::new(sse_stream);
    let mut hdr = String::new();
    while !hdr.ends_with(": connected\n\n") {
        let mut line = String::new();
        sse_reader.read_line(&mut line)?;
        hdr.push_str(&line);
    }

    let search_hit = json!({
        "outcome": "Hit",
        "asked": [{"source": "sec_edgar", "query": "Acme 10-K"}],
        "coverage": {"is_clean": true, "queried": ["sec_edgar"], "cache_age_s": 86400},
        "results": [{
            "url": "https://www.sec.gov/Archives/edgar/data/1/0001.htm",
            "snippet": "Revenue $4.2M",
            "meta": {"record_id": "edgar-0001"}
        }]
    });
    for params in [
        json!({"id": "c-rpc", "mode": "verify", "payload": search_hit}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "3", "payload": search_hit}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "VerifiedAbsence", "coverage": {"is_clean": true}}}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "AccessBlocker"}}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "RateLimited"}}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "AwaitingHuman"}}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "Held"}}),
        json!({"id": "c-rpc", "mode": "verify", "source_tier": "1A", "payload": {"outcome": "Hit", "grep_matched": false, "target": "https://example.gov/scan.pdf"}}),
    ] {
        let (_, env) = post_rpc(
            &daemon,
            &tok,
            &json!({"op": "meta_ingest_proviso", "params": params}),
        )?;
        assert_eq!(env["ok"], false, "expected verify refusal for {params}");
        assert_eq!(env["error"]["code"], "VALIDATION_FAILED");
    }

    let (st_v, env_v) = post_rpc(
        &daemon,
        &tok,
        &json!({
            "op": "meta_ingest_proviso",
            "params": {
                "id": "c-rpc", "mode": "verify", "target": "^b1",
                "source_tier": "1B", "retest_after": "2027-01-01", "payload": search_hit
            }
        }),
    )?;
    assert_eq!(st_v, 200, "env={env_v}");
    assert_eq!(env_v["result"]["epistemic"]["state"], "verified");
    let vrec = &env_v["result"]["records"][0]["record"];
    assert_eq!(vrec["target"], "block:^b1");
    assert_eq!(vrec["anchored_excerpt"], "Anchored statement.");
    assert_eq!(vrec["data"]["source_tier"], "1B");
    assert_eq!(vrec["data"]["proviso_record"], "proviso:record:edgar-0001");
    assert_eq!(vrec["data"]["retest_after"], "2027-01-01");
    let expected_as_of = (Utc::now() - ChronoDuration::seconds(86400))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(vrec["data"]["as_of"], expected_as_of);

    let mut saw_event = String::new();
    for _ in 0..10 {
        let mut line = String::new();
        sse_reader.read_line(&mut line)?;
        if let Some(ev) = line.strip_prefix("event: ") {
            saw_event = ev.trim().to_owned();
            break;
        }
    }
    assert_eq!(saw_event, "meta.appended");
    drop(sse_reader);
    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_rpc_meta_ingest_proviso_sweep_parity() -> TestResult {
    let tmp = TempDir::new()?;
    init_research_claim(
        tmp.path(),
        "proviso-sw-kb",
        "c-sw",
        "Summary",
        "Sweep target. ^b1",
    )?;
    let kb = tmp.path().join("proviso-sw-kb");
    let daemon = start_test_daemon(&kb, &tmp.path().join("serve.token"), None)?;
    let tok = daemon.token().to_owned();

    for bad_sweep in [
        json!({"outcome": "VerifiedAbsence", "coverage": {"is_clean": false, "queried": ["pacer"]}}),
        json!({"outcome": "VerifiedAbsence", "target": "https://example.gov/scan.pdf", "provenance": {"verbatim_text_layer": false}}),
        json!({"outcome": "Hit", "grep_matched": false, "target": "https://example.gov/scan.pdf"}),
        json!({"outcome": "VerifiedAbsence", "investigated_sources": ["pacer"], "summary": {"is_complete": false}, "outcomes": {"pacer": {"outcome": "RateLimited"}}}),
        json!({"outcome": "RateLimited"}),
    ] {
        let (_, env_bad) = post_rpc(
            &daemon,
            &tok,
            &json!({"op": "meta_ingest_proviso", "params": {"id": "c-sw", "mode": "sweep", "payload": bad_sweep}}),
        )?;
        assert_eq!(
            env_bad["ok"], false,
            "expected sweep refusal for {bad_sweep}"
        );
    }

    let clean_absence = json!({
        "outcome": "VerifiedAbsence",
        "searched": "PACER dockets 2020-2026",
        "asked": [{"source": "pacer", "query": "Acme"}],
        "coverage": {"is_clean": true, "queried": ["pacer"], "responsive": ["pacer"], "rate_limited": [], "errored": []}
    });
    let (st_sw, env_sw) = post_rpc(
        &daemon,
        &tok,
        &json!({"op": "meta_ingest_proviso", "params": {"id": "c-sw", "mode": "sweep", "payload": clean_absence}}),
    )?;
    assert_eq!(st_sw, 200, "env={env_sw}");
    let sw_rec = &env_sw["result"]["records"][0]["record"];
    assert_eq!(sw_rec["kind"], "sweep");
    assert_eq!(sw_rec["verdict"], "supports_absence");
    assert_eq!(sw_rec["scope"], "pacer");
    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
struct MultiRoleAuthorizer;

#[cfg(unix)]
impl Authorizer for MultiRoleAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "meta-agent" => {
                matches!(kb, "public" | "ro-mount" | "ro-schema")
                    && matches!(cap, Capability::Read | Capability::MetaAppend)
            }
            "readonly-agent" => kb == "public" && cap == Capability::Read,
            _ => false,
        }
    }
}

#[cfg(unix)]
fn seed_authz_library(root: &Path) -> TestResult {
    let bootstrap = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret", "ro-mount", "ro-schema"] {
        bootstrap.execute(Request::Init(InitRequest {
            dir: root.join(name),
            name: Some(name.to_owned()),
            template: InitTemplate::Research,
        }))?;
    }
    let lib_w = "library = \"authz-m4\"\n[kbs.public]\npath = \"public\"\n[kbs.secret]\npath = \"secret\"\n[kbs.ro-mount]\npath = \"ro-mount\"\n[kbs.ro-schema]\npath = \"ro-schema\"\n";
    std::fs::write(root.join(".fes2-library.toml"), lib_w)?;
    let seed = Engine::new(root).with_cache_dir(root.join("cache"));
    for (kb, id) in [
        ("public", "p-1"),
        ("secret", "s-1"),
        ("ro-mount", "rm-1"),
        ("ro-schema", "rs-1"),
    ] {
        seed.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "claim".into(),
            id: Some(id.into()),
            title: format!("Claim {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Claim body. ^b1".into(),
            dry_run: false,
        }))?;
    }
    let lib_ro = "library = \"authz-m4\"\n[kbs.public]\npath = \"public\"\n[kbs.secret]\npath = \"secret\"\n[kbs.ro-mount]\npath = \"ro-mount\"\nread_only = true\n[kbs.ro-schema]\npath = \"ro-schema\"\n";
    std::fs::write(root.join(".fes2-library.toml"), lib_ro)?;
    let ro_schema = root.join("ro-schema/kb.yaml");
    let orig = std::fs::read_to_string(&ro_schema)?;
    std::fs::write(&ro_schema, format!("read_only: true\n{orig}"))?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_rpc_enforces_authorizer_read_scope_and_read_only_mounts_and_schemas() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    seed_authz_library(root)?;
    let daemon = start_test_daemon(
        root,
        &root.join("serve.token"),
        Some(Arc::new(MultiRoleAuthorizer)),
    )?;
    let meta_tok = daemon.issue_token("meta-agent")?;
    let ro_tok = daemon.issue_token("readonly-agent")?;
    let sweep = json!({
        "outcome": "VerifiedAbsence",
        "asked": [{"source": "pacer"}],
        "coverage": {"is_clean": true, "queried": ["pacer"], "rate_limited": [], "errored": []}
    });

    let assert_denied = |st: u16, env: &Value| {
        assert_eq!(st, 200, "env={env}");
        assert_eq!(env["ok"], false, "env={env}");
        assert_eq!(env["error"]["code"], "PERMISSION_DENIED", "env={env}");
    };
    let (st1, e1) = post_rpc(
        &daemon,
        &meta_tok,
        &json!({"op": "meta_stale_diff", "params": {"kb": "secret", "id": "s-1"}}),
    )?;
    assert_denied(st1, &e1);
    let (st2, e2) = post_rpc(
        &daemon,
        &meta_tok,
        &json!({"op": "meta_ingest_proviso", "params": {"kb": "secret", "id": "s-1", "mode": "sweep", "payload": sweep}}),
    )?;
    assert_denied(st2, &e2);

    for (kb, id) in [("ro-mount", "rm-1"), ("ro-schema", "rs-1")] {
        let (st_i, e_i) = post_rpc(
            &daemon,
            &meta_tok,
            &json!({"op": "meta_ingest_proviso", "params": {"kb": kb, "id": id, "mode": "sweep", "payload": sweep}}),
        )?;
        assert_denied(st_i, &e_i);
        let (st_s, e_s) = post_rpc(
            &daemon,
            &meta_tok,
            &json!({"op": "meta_stale_diff", "params": {"kb": kb, "id": id}}),
        )?;
        assert_eq!(st_s, 200, "kb={kb} env={e_s}");
        assert_eq!(e_s["ok"], true);
    }

    let (st_ro_i, e_ro_i) = post_rpc(
        &daemon,
        &ro_tok,
        &json!({"op": "meta_ingest_proviso", "params": {"kb": "public", "id": "p-1", "mode": "sweep", "payload": sweep}}),
    )?;
    assert_denied(st_ro_i, &e_ro_i);
    let (st_ro_s, e_ro_s) = post_rpc(
        &daemon,
        &ro_tok,
        &json!({"op": "meta_stale_diff", "params": {"kb": "public", "id": "p-1"}}),
    )?;
    assert_eq!(st_ro_s, 200);
    assert_eq!(e_ro_s["ok"], true);

    let (st_ok, e_ok) = post_rpc(
        &daemon,
        &meta_tok,
        &json!({"op": "meta_ingest_proviso", "params": {"kb": "public", "id": "p-1", "mode": "sweep", "payload": sweep}}),
    )?;
    assert_eq!(st_ok, 200, "env={e_ok}");
    assert_eq!(
        e_ok["result"]["records"][0]["record"]["author"],
        "meta-agent"
    );
    daemon.shutdown();
    Ok(())
}
