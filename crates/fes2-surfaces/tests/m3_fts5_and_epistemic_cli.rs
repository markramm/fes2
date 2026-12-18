#[cfg(unix)]
use fes2_engine::Authorizer;
#[cfg(unix)]
use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::{Capability, Principal};
#[cfg(unix)]
use fes2_model::{CreateRequest, Request};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[cfg(unix)]
const REDACTED: &str = "<restricted>";

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, Value, String), Box<dyn std::error::Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_FORMAT", "json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let raw = if stdout.trim().is_empty() {
        &stderr
    } else {
        &stdout
    };
    let val = serde_json::from_str(raw).unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[cfg(unix)]
fn http_rpc_as(
    daemon: &DaemonHandle,
    token: &str,
    body_json: &Value,
) -> Result<(u16, Value), Box<dyn std::error::Error>> {
    let addr = daemon.http_addr();
    let body = serde_json::to_string(body_json)?;
    let req = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = daemon.open_http_pair_stream()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(req.as_bytes())?;
    stream.flush()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (hdrs, body_str) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("bad HTTP status")?;
    let json: Value = serde_json::from_str(body_str)?;
    Ok((status, json))
}

fn seed_fts_cli_kb(root: &Path) -> TestResult {
    let kb_yaml = concat!(
        "version: 2\n",
        "name: searchkb\n",
        "types:\n",
        "  note:\n",
        "    fields: {}\n",
        "  entity:\n",
        "    protocols:\n",
        "      identifiable:\n",
        "        schemes:\n",
        "          ticker: ticker\n",
        "          cve: cve_id\n",
        "          ein: tax_ein\n",
        "    fields:\n",
        "      ticker: { type: text }\n",
        "      cve_id: { type: text }\n",
        "      tax_ein: { type: text }\n",
    );
    std::fs::write(root.join("kb.yaml"), kb_yaml)?;
    std::fs::write(
        root.join("doc-contig.md"),
        concat!(
            "---\nid: doc-contig\ntitle: Bond Underwriting\ntype: note\n---\n\n",
            "Automated municipal conduit bond underwriting report for county.\n",
            "Café résumé for Überwachung audit and 東京 会議 minutes.\n",
        ),
    )?;
    std::fs::write(
        root.join("doc-scattered.md"),
        concat!(
            "---\nid: doc-scattered\ntitle: Scattered Words\ntype: note\n---\n\n",
            "Automated review of underwriting and municipal report for bond conduit.\n",
            "Separate résumé notes far from café.\n",
        ),
    )?;
    std::fs::write(
        root.join("doc-entity.md"),
        concat!(
            "---\nid: doc-entity\ntitle: Northstar Logistics\ntype: entity\n",
            "aliases:\n  - Acme Holdings\n  - NSL-Alias\n",
            "ticker: NSTL\ncve_id: CVE-2024-9876\ntax_ein: 12-3456789\n---\n\n",
            "Surveillance camera audit at rail depot.\n",
        ),
    )?;
    Ok(())
}

#[test]
fn cli_query_supports_exact_phrase_prefix_aliases_identifiers_and_hostile_queries() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("searchkb");
    std::fs::create_dir_all(&kb_dir)?;
    seed_fts_cli_kb(&kb_dir)?;

    // Exact phrase matches contiguous doc only; non-contiguous returns none/0.
    let (code, exact, err) = run_fes(&kb_dir, &["query", "\"municipal conduit bond\""])?;
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(exact["match_verdict"], "strong");
    assert_eq!(exact["total"], 1);
    assert_eq!(exact["hits"][0]["id"], "doc-contig");

    let (code, non_contig, err) = run_fes(&kb_dir, &["query", "\"automated report\""])?;
    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(non_contig["match_verdict"], "none");
    assert_eq!(non_contig["total"], 0);

    // Prefix matching & Unicode exact phrases / prefixes.
    for (q, expected_id) in [
        ("surveill*", "doc-entity"),
        ("\"café résumé\"", "doc-contig"),
        ("überw*", "doc-contig"),
        ("\"東京 会議\"", "doc-contig"),
        ("東京*", "doc-contig"),
    ] {
        let (c, out, e) = run_fes(&kb_dir, &["query", q])?;
        assert_eq!(c, 0, "query={q:?} stderr={e}");
        assert_eq!(out["total"], 1, "query={q:?} out={out}");
        assert_eq!(out["hits"][0]["id"], expected_id, "query={q:?}");
    }

    // Aliases and identifiable protocol fields searchable via `fes query`.
    for needle in [
        "\"Acme Holdings\"",
        "NSL-Alias",
        "NSTL",
        "CVE-2024-9876",
        "12-3456789",
    ] {
        let (c, out, e) = run_fes(&kb_dir, &["query", needle])?;
        assert_eq!(c, 0, "needle={needle:?} stderr={e}");
        assert_eq!(out["match_verdict"], "strong", "needle={needle:?}");
        assert_eq!(out["total"], 1, "needle={needle:?}");
        assert_eq!(out["hits"][0]["id"], "doc-entity", "needle={needle:?}");
    }

    // Hostile FTS5 queries never crash with SQLite FTS5 syntax errors.
    for hostile in [
        "\"unbalanced",
        "foo\"",
        "foo\"bar\"baz",
        "\"a\"\"b\"",
        "*",
        "**",
        "AND OR NOT",
        "title:secret",
        "nonexistent_col:bond",
        "\"\"",
    ] {
        let (c, out, e) = run_fes(&kb_dir, &["query", "--", hostile])?;
        assert_eq!(c, 0, "hostile={hostile:?} stderr={e} out={out}");
        assert!(out["hits"].is_array(), "hostile={hostile:?} out={out}");
    }
    Ok(())
}

fn seed_policy_cli_library(root: &Path) -> TestResult {
    let strict_dir = root.join("strict");
    let relaxed_dir = root.join("relaxed");
    std::fs::create_dir_all(&strict_dir)?;
    std::fs::create_dir_all(&relaxed_dir)?;
    let base_types = concat!(
        "relations:\n",
        "  supports: { inverse: supported_by, epistemic_role: supports }\n",
        "  contradicts: { inverse: contradicted_by, epistemic_role: contradicts }\n",
        "  depends_on: { inverse: depended_on_by, epistemic_role: depends_on }\n",
        "types:\n  claim:\n    fields:\n",
        "      status: { type: text }\n",
        "      supports: { type: ref_list }\n",
        "      contradicts: { type: ref_list }\n",
    );
    std::fs::write(
        strict_dir.join("kb.yaml"),
        format!("version: 2\nname: strict\nepistemic:\n  require_primary_tier: true\n{base_types}"),
    )?;
    std::fs::write(
        relaxed_dir.join("kb.yaml"),
        format!("version: 2\nname: relaxed\n{base_types}"),
    )?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"cli-policy\"\n\n[kbs.strict]\npath = \"strict\"\n\n[kbs.relaxed]\npath = \"relaxed\"\n",
    )?;
    Ok(())
}

fn assert_cli_refuted_edge_deactivation(root: &Path) -> TestResult {
    let (c, created, e) = run_fes(
        root,
        &[
            "create",
            "--kb",
            "relaxed",
            "--type",
            "claim",
            "--id",
            "c-self",
            "--title",
            "Self Supported",
            "-f",
            "status=supported",
            "--body",
            "Unbacked claim.",
        ],
    )?;
    assert_eq!(c, 0, "stderr={e}");
    assert_eq!(created["epistemic_state"], "unverified");

    // Empty-provenance positive verification is rejected at write time with VALIDATION_FAILED.
    let (c, m_empty, _) = run_fes(
        root,
        &[
            "meta",
            "verify",
            "relaxed:c-self",
            "--note",
            "empty provenance",
        ],
    )?;
    assert_eq!(c, 1);
    assert_eq!(m_empty["error"]["code"], "VALIDATION_FAILED");

    // Supporting and contradicting sources deactivate when patched to refuted / retracted.
    for args in [
        vec![
            "create", "--kb", "relaxed", "--type", "claim", "--id", "t-sup", "--title", "Target S",
        ],
        vec![
            "create", "--kb", "relaxed", "--type", "claim", "--id", "t-con", "--title", "Target C",
        ],
        vec![
            "create",
            "--kb",
            "relaxed",
            "--type",
            "claim",
            "--id",
            "s-sup",
            "--title",
            "Supporter",
            "-f",
            "supports=[\"t-sup\"]",
        ],
        vec![
            "create",
            "--kb",
            "relaxed",
            "--type",
            "claim",
            "--id",
            "s-con",
            "--title",
            "Contradictor",
            "-f",
            "contradicts=[\"t-con\"]",
        ],
    ] {
        let (code, _, err) = run_fes(root, &args)?;
        assert_eq!(code, 0, "args={args:?} stderr={err}");
    }

    let (c, g_sup, e) = run_fes(root, &["get", "relaxed:t-sup"])?;
    assert_eq!(c, 0, "stderr={e}");
    assert_eq!(g_sup["epistemic"]["state"], "supported");

    let (c, _, e) = run_fes(root, &["patch", "relaxed:s-sup", "--set", "status=refuted"])?;
    assert_eq!(c, 0, "stderr={e}");
    let (c, _, e) = run_fes(
        root,
        &["patch", "relaxed:s-con", "--set", "status=retracted"],
    )?;
    assert_eq!(c, 0, "stderr={e}");

    let (c, g_sup_after, e) = run_fes(root, &["get", "relaxed:t-sup"])?;
    assert_eq!(c, 0, "stderr={e}");
    assert_eq!(g_sup_after["epistemic"]["state"], "unverified");
    assert!(g_sup_after["epistemic"]["supported_by"].is_null());

    let (c, g_con_after, e) = run_fes(root, &["get", "relaxed:t-con"])?;
    assert_eq!(c, 0, "stderr={e}");
    assert_eq!(g_con_after["epistemic"]["state"], "unverified");
    assert!(g_con_after["epistemic"]["contradicted_by"].is_null());
    Ok(())
}

#[test]
fn cli_epistemic_policy_enforces_status_refuted_edges_empty_prov_and_primary_tier() -> TestResult {
    let tmp = TempDir::new()?;
    seed_policy_cli_library(tmp.path())?;
    assert_cli_refuted_edge_deactivation(tmp.path())?;

    let (c, _, e) = run_fes(
        tmp.path(),
        &[
            "create",
            "--kb",
            "strict",
            "--type",
            "claim",
            "--id",
            "c-strict",
            "--title",
            "Strict Claim",
        ],
    )?;
    assert_eq!(c, 0, "stderr={e}");

    // require_primary_tier rejects missing --source-tier and KB self-citations.
    let (c_no_tier, out_no_tier, _) = run_fes(
        tmp.path(),
        &[
            "meta",
            "verify",
            "strict:c-strict",
            "--source",
            "https://sec.gov/filing/1",
            "--note",
            "missing tier",
        ],
    )?;
    assert_eq!(c_no_tier, 1);
    assert_eq!(out_no_tier["error"]["code"], "VALIDATION_FAILED");

    let (c_self, out_self, _) = run_fes(
        tmp.path(),
        &[
            "meta",
            "verify",
            "strict:c-strict",
            "--source",
            "relaxed:c-self",
            "--source-tier",
            "1A",
            "--note",
            "cross-kb self-cite",
        ],
    )?;
    assert_eq!(c_self, 1);
    assert_eq!(out_self["error"]["code"], "VALIDATION_FAILED");

    let (c_ok, out_ok, e) = run_fes(
        tmp.path(),
        &[
            "meta",
            "verify",
            "strict:c-strict",
            "--source",
            "https://sec.gov/filing/1",
            "--source-tier",
            "1A",
            "--note",
            "archived filing",
        ],
    )?;
    assert_eq!(c_ok, 0, "stderr={e}");
    assert_eq!(out_ok["epistemic"]["state"], "verified");
    assert_eq!(out_ok["epistemic"]["verified_anchors"], 1);
    Ok(())
}

#[cfg(unix)]
struct ScopedDaemonAuthorizer;

#[cfg(unix)]
impl Authorizer for ScopedDaemonAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "public-reader" => kb == "pub_kb" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

#[cfg(unix)]
fn seed_scoped_daemon_library(root: &Path) -> TestResult {
    let pub_dir = root.join("pub_kb");
    let sec_dir = root.join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    let schema = |name: &str| {
        format!(
            concat!(
                "version: 2\nname: {name}\n",
                "relations:\n",
                "  supports: {{ inverse: supported_by, epistemic_role: supports }}\n",
                "  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}\n",
                "  depends_on: {{ inverse: depended_on_by, epistemic_role: depends_on }}\n",
                "types:\n  claim:\n    fields:\n",
                "      status: {{ type: text }}\n",
                "      supports: {{ type: ref_list }}\n",
                "      contradicts: {{ type: ref_list }}\n",
                "      depends_on: {{ type: ref_list }}\n",
            ),
            name = name
        )
    };
    std::fs::write(pub_dir.join("kb.yaml"), schema("pub_kb"))?;
    std::fs::write(sec_dir.join("kb.yaml"), schema("sec_kb"))?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"daemon-scope\"\n\n[kbs.pub_kb]\npath = \"pub_kb\"\n\n[kbs.sec_kb]\npath = \"sec_kb\"\n",
    )?;

    let engine = Engine::new(root).with_cache_dir(root.join("seed-cache"));
    let admin = Principal::local("admin");
    for (kb, id, fields) in [
        ("pub_kb", "claim-1", BTreeMap::new()),
        (
            "pub_kb",
            "claim-2",
            BTreeMap::from([("depends_on".into(), json!(["sec_kb:refuted-secret"]))]),
        ),
        (
            "sec_kb",
            "sup-secret",
            BTreeMap::from([("supports".into(), json!(["pub_kb:claim-1"]))]),
        ),
        (
            "sec_kb",
            "contra-secret",
            BTreeMap::from([("contradicts".into(), json!(["pub_kb:claim-1"]))]),
        ),
        (
            "sec_kb",
            "refuted-secret",
            BTreeMap::from([("status".into(), json!("refuted"))]),
        ),
    ] {
        engine.execute_as(
            &admin,
            Request::Create(CreateRequest {
                kb: Some(kb.into()),
                entry_type: "claim".into(),
                id: Some(id.into()),
                title: id.into(),
                summary: None,
                tags: Vec::new(),
                fields,
                body: format!("Body {kb}:{id}"),
                dry_run: false,
            }),
        )?;
    }
    Ok(())
}

// The daemon's HTTP test stream is Unix-only.
#[cfg(unix)]
#[test]
fn daemon_http_rpc_redacts_restricted_cross_kb_epistemics_across_get_query_orient_meta_list(
) -> TestResult {
    let tmp = TempDir::new()?;
    seed_scoped_daemon_library(tmp.path())?;
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("state/serve.token")),
        sync_interval_ms: 150,
        authorizer: Some(Arc::new(ScopedDaemonAuthorizer)),
    })?;
    let reader_tok = daemon.issue_token("public-reader")?;

    let (st_get1, get1) = http_rpc_as(
        &daemon,
        &reader_tok,
        &json!({"op": "get", "params": {"kb": "pub_kb", "id": "claim-1"}}),
    )?;
    assert_eq!(st_get1, 200);
    assert_eq!(get1["result"]["epistemic"]["state"], "unverified");
    assert!(get1["result"]["epistemic"]["supported_by"].is_null());
    assert!(get1["result"]["epistemic"]["contradicted_by"].is_null());

    let (st_get2, get2) = http_rpc_as(
        &daemon,
        &reader_tok,
        &json!({"op": "get", "params": {"kb": "pub_kb", "id": "claim-2"}}),
    )?;
    assert_eq!(st_get2, 200);
    assert_eq!(get2["result"]["epistemic"]["state"], "compromised");
    assert_eq!(
        get2["result"]["epistemic"]["compromised_premises"][0]["kb"],
        REDACTED
    );
    assert_eq!(
        get2["result"]["epistemic"]["compromised_premises"][0]["id"],
        REDACTED
    );

    let (st_q, q_contested) = http_rpc_as(
        &daemon,
        &reader_tok,
        &json!({"op": "query", "params": {"epistemic_filter": "contested"}}),
    )?;
    assert_eq!(st_q, 200);
    assert_eq!(q_contested["result"]["total"], 0);

    let (st_ori, ori) = http_rpc_as(
        &daemon,
        &reader_tok,
        &json!({"op": "orient", "params": {"kb": "pub_kb", "id": "claim-2"}}),
    )?;
    assert_eq!(st_ori, 200);
    assert_eq!(
        ori["result"]["focal_entry"]["epistemic"]["compromised_premises"][0]["kb"],
        REDACTED
    );

    let (st_meta, meta) = http_rpc_as(
        &daemon,
        &reader_tok,
        &json!({"op": "meta_list", "params": {"kb": "pub_kb", "id": "claim-2"}}),
    )?;
    assert_eq!(st_meta, 200);
    assert_eq!(
        meta["result"]["epistemic"]["compromised_premises"][0]["id"],
        REDACTED
    );

    for ep_slice in [
        &get1["result"]["epistemic"],
        &get2["result"]["epistemic"],
        &q_contested["result"],
        &ori["result"]["focal_entry"]["epistemic"],
        &meta["result"]["epistemic"],
    ] {
        let serialized = ep_slice.to_string();
        assert!(
            !serialized.contains("sec_kb"),
            "leaked sec_kb: {serialized}"
        );
        assert!(
            !serialized.contains("refuted-secret"),
            "leaked id: {serialized}"
        );
        assert!(
            !serialized.contains("sup-secret"),
            "leaked sup-secret: {serialized}"
        );
        assert!(
            !serialized.contains("contra-secret"),
            "leaked contra-secret: {serialized}"
        );
    }
    Ok(())
}
