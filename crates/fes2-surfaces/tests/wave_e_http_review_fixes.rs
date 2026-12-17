#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    OrientRequest, Principal, Request,
};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

struct PublicReaderAuthorizer;

impl Authorizer for PublicReaderAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "public" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

fn req_http(
    daemon: &DaemonHandle,
    method_path: &str,
    extra_hdrs: &str,
    body: Option<&str>,
) -> Result<(u16, String, String), String> {
    let host = daemon.http_addr();
    let raw = match body {
        Some(b) => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Connection: close\r\n\r\n"
        ),
    };
    let mut s = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    s.write_all(raw.as_bytes()).map_err(|e| e.to_string())?;
    s.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    s.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, resp_body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let st = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status: {hdrs}"))?;
    Ok((st, hdrs.to_owned(), resp_body.to_owned()))
}

fn post_rpc(daemon: &DaemonHandle, tok: &str, req: &Request) -> Result<Value, Box<dyn Error>> {
    let body = serde_json::to_string(req)?;
    let hdrs = format!("Authorization: Bearer {tok}\r\nContent-Type: application/json\r\n");
    let (st, _, resp) = req_http(daemon, "POST /api/v2/rpc", &hdrs, Some(&body))?;
    assert_eq!(st, 200, "unexpected RPC status {st}: {resp}");
    Ok(serde_json::from_str(&resp)?)
}

fn open_sse_reader(
    daemon: &DaemonHandle,
    path: &str,
    tok: &str,
) -> Result<BufReader<UnixStream>, String> {
    let host = daemon.http_addr();
    let raw = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
    );
    let mut s = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    s.write_all(raw.as_bytes()).map_err(|e| e.to_string())?;
    s.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(s);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    Ok(reader)
}

fn read_sse_event(
    reader: &mut BufReader<UnixStream>,
    timeout: Duration,
) -> Result<Option<(Option<u64>, String, Value)>, String> {
    let deadline = Instant::now() + timeout;
    let mut id: Option<u64> = None;
    let mut event: Option<String> = None;
    let mut data: Option<String> = None;
    while Instant::now() < deadline {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(None),
            Ok(_) => {
                let t = line.trim_end_matches(['\r', '\n']);
                if t.is_empty() {
                    if let (Some(ev), Some(raw)) = (event.take(), data.take()) {
                        let parsed = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                        return Ok(Some((id.take(), ev, parsed)));
                    }
                    id = None;
                    continue;
                }
                if let Some(v) = t.strip_prefix("id:") {
                    id = v.trim().parse::<u64>().ok();
                } else if let Some(v) = t.strip_prefix("event:") {
                    event = Some(v.trim().to_owned());
                } else if let Some(v) = t.strip_prefix("data:") {
                    data = Some(v.trim().to_owned());
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(None)
}

fn seed_two_kbs_with_cross_kb_link(root: &Path) -> TestResult {
    let eng = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret"] {
        eng.execute(Request::Init(InitRequest {
            dir: root.join(name),
            name: Some(name.into()),
            template: InitTemplate::Software,
        }))?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"review-fixes\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    let mut fields = BTreeMap::new();
    fields.insert("kind".into(), serde_json::json!("feature"));
    fields.insert("status".into(), serde_json::json!("accepted"));
    eng.execute(Request::Create(CreateRequest {
        kb: Some("public".into()),
        entry_type: "backlog_item".into(),
        id: Some("pub-claim-target".into()),
        title: "Public Claim Target".into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "Public body text.".into(),
        dry_run: false,
    }))?;
    // Allow `secret` notes to emit typed `contradicts` edges pointing into `public`.
    let secret_kb_yaml_path = root.join("secret").join("kb.yaml");
    let secret_yaml = std::fs::read_to_string(&secret_kb_yaml_path)?;
    let updated_secret_yaml = secret_yaml.replacen(
        "    fields: {}",
        "    fields:\n      contradicts: { type: ref_list, inverse: contradicted_by }",
        1,
    );
    assert_ne!(updated_secret_yaml, secret_yaml);
    std::fs::write(&secret_kb_yaml_path, updated_secret_yaml)?;
    // Secret note referencing the public item via `contradicts` so admin's
    // epistemic summary on pub-claim-target includes secret-classified-99.
    let mut secret_fields = BTreeMap::new();
    secret_fields.insert(
        "contradicts".into(),
        serde_json::json!(["public:pub-claim-target"]),
    );
    eng.execute(Request::Create(CreateRequest {
        kb: Some("secret".into()),
        entry_type: "note".into(),
        id: Some("secret-classified-99".into()),
        title: "TOP_SECRET_CANARY_TITLE".into(),
        summary: None,
        tags: Vec::new(),
        fields: secret_fields,
        body: "Contradicts [[public:pub-claim-target]].".into(),
        dry_run: false,
    }))?;
    Ok(())
}

#[test]
fn sse_redacts_cross_kb_orient_claim_and_meta_epistemic_refs() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs_with_cross_kb_link(tmp.path())?;
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;
    let admin_tok = daemon.issue_token("admin")?;
    let reader_tok = daemon.issue_token("reader-agent")?;

    let mut reader_sse = open_sse_reader(&daemon, "/api/v2/events", &reader_tok)?;

    // 1. Admin runs orient --claim on public entry; admin can see `secret` KB in orient sections,
    //    but the broadcast `lease.changed` event must contain ONLY lease data (zero secret leakage).
    let orient_res = post_rpc(
        &daemon,
        &admin_tok,
        &Request::Orient(OrientRequest {
            kb: Some("public".into()),
            profile: None,
            id: Some("pub-claim-target".into()),
            budget_words: None,
            claim_worker: Some("admin-worker".into()),
            claim_ttl_secs: Some(300),
            claim_durable: false,
            cold_copy: false,
            strip_sections: Vec::new(),
            from_index: false,
        }),
    )?;
    assert_eq!(orient_res["ok"], true, "orient failed: {orient_res}");
    // Verify admin's own OrientOutcome actually saw the secret KB neighbor/context,
    // proving the SSE redaction is doing real security work.
    assert!(
        orient_res.to_string().contains("secret-classified-99"),
        "expected admin orient outcome to include cross-KB secret ref: {orient_res}"
    );
    let (_, ev1, payload1) =
        read_sse_event(&mut reader_sse, Duration::from_secs(3))?.ok_or("missing lease.changed")?;
    assert_eq!(ev1, "lease.changed");
    let raw1 = payload1.to_string();
    assert!(
        !raw1.contains("secret-classified-99"),
        "leaked secret id: {raw1}"
    );
    assert!(
        !raw1.contains("TOP_SECRET_CANARY_TITLE"),
        "leaked secret title: {raw1}"
    );
    assert!(payload1.get("sections").is_none());
    assert_eq!(payload1["kb"], "public");
    assert_eq!(payload1["id"], "pub-claim-target");
    assert_eq!(payload1["action"], "claim");

    // 2. Admin appends meta on public entry; MetaOutcome.epistemic for admin includes
    //    secret-classified-99 in supported_by/contradicted_by, but SSE broadcast must strip them.
    let meta_res = post_rpc(
        &daemon,
        &admin_tok,
        &Request::MetaAppend(MetaAppendRequest {
            kb: Some("public".into()),
            id: "pub-claim-target".into(),
            author: "admin".into(),
            kind: MetaKind::Verification,
            target: "entry".into(),
            quote: None,
            source_ref: Some("https://example.org/evidence".into()),
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Checked public note.".into(),
        }),
    )?;
    assert_eq!(meta_res["ok"], true, "meta_append failed: {meta_res}");
    assert!(
        meta_res.to_string().contains("secret-classified-99"),
        "expected admin meta_append outcome to include cross-KB epistemic ref: {meta_res}"
    );
    let (_, ev2, payload2) =
        read_sse_event(&mut reader_sse, Duration::from_secs(3))?.ok_or("missing meta.appended")?;
    assert_eq!(ev2, "meta.appended");
    let raw2 = payload2.to_string();
    assert!(
        !raw2.contains("secret-classified-99"),
        "leaked secret id in meta SSE: {raw2}"
    );
    assert!(
        !raw2.contains("secret"),
        "leaked secret kb name in meta SSE: {raw2}"
    );

    daemon.shutdown();
    Ok(())
}

#[test]
fn explicit_invalid_bearer_header_does_not_fall_back_to_session_cookie() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs_with_cross_kb_link(tmp.path())?;
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })?;
    let tok = daemon.token().to_owned();

    // Mint a valid session cookie first.
    let (st, hdrs, _) = req_http(
        &daemon,
        "POST /auth/session",
        &format!("Authorization: Bearer {tok}\r\n"),
        None,
    )?;
    assert_eq!(st, 200);
    let cookie_pair = hdrs
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .ok_or("missing Set-Cookie header")?
        .to_owned();

    // Cookie alone succeeds on /api/v2/whoami.
    let (st_ok, _, _) = req_http(
        &daemon,
        "GET /api/v2/whoami",
        &format!("Cookie: {cookie_pair}\r\n"),
        None,
    )?;
    assert_eq!(st_ok, 200);

    // Explicit invalid Bearer header + valid Cookie MUST return 401 (no cookie fallback).
    let (st_bad_bearer, _, _) = req_http(
        &daemon,
        "GET /api/v2/whoami",
        &format!("Authorization: Bearer invalid-token\r\nCookie: {cookie_pair}\r\n"),
        None,
    )?;
    assert_eq!(st_bad_bearer, 401);

    // Explicit invalid X-Fes2-Token header + valid Cookie MUST also return 401.
    let (st_bad_x, _, _) = req_http(
        &daemon,
        "GET /api/v2/whoami",
        &format!("X-Fes2-Token: invalid-token\r\nCookie: {cookie_pair}\r\n"),
        None,
    )?;
    assert_eq!(st_bad_x, 401);

    // Malformed Authorization header + valid Cookie MUST also return 401.
    let (st_malformed, _, _) = req_http(
        &daemon,
        "GET /api/v2/whoami",
        &format!("Authorization: Basic dXNlcjpwYXNz\r\nCookie: {cookie_pair}\r\n"),
        None,
    )?;
    assert_eq!(st_malformed, 401);

    daemon.shutdown();
    Ok(())
}
