#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_engine::Authorizer;
#[cfg(unix)]
use fes2_model::{Capability, Principal};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::Arc;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SEED_FILES: &[(&str, &str)] = &[
    (".fes2-library.toml", "library = \"m3-test-lib\"\n[kbs]\nalpha = { path = \"alpha\" }\nscratch = { path = \"scratch\" }\nsecret = { path = \"secret\" }\n"),
    ("alpha/kb.yaml", "schema_version: 2\nkb: alpha\ntypes:\n  note:\n    fields:\n      tags: { type: list }\n      priority: { type: integer }\n  conductor-tick:\n    aliases: [conductor_tick, tick]\n    fields:\n      tags: { type: list }\n"),
    ("scratch/kb.yaml", "schema_version: 2\nkb: scratch\ntypes:\n  note:\n    fields:\n      tags: { type: list }\n"),
    ("secret/kb.yaml", "schema_version: 2\nkb: secret\ntypes:\n  note:\n    fields:\n      tags: { type: list }\n"),
    ("alpha/note-wip.md", "---\nid: note-wip\ntitle: Draft Cobalt Experiment\ntype: note\ntags: [wip, core]\npriority: 4\n---\nCobalt catalyst draft experiment.\n"),
    ("alpha/tick-canon.md", "---\nid: tick-canon\ntitle: Conductor Tick Canonical\ntype: conductor-tick\ntags: [ops]\n---\nCobalt catalyst conductor heartbeat canonical.\n"),
    ("alpha/tick-alias.md", "---\nid: tick-alias\ntitle: Conductor Tick Aliased\ntype: conductor_tick\ntags: [ops]\n---\nCobalt catalyst conductor heartbeat aliased.\n"),
    ("scratch/scratch-1.md", "---\nid: scratch-1\ntitle: Scratch Cobalt Memo\ntype: note\ntags: [scratch]\n---\nCobalt catalyst scratchpad notes.\n"),
    ("secret/secret-1.md", "---\nid: secret-1\ntitle: Secret Cobalt Memo\ntype: note\ntags: [classified]\n---\nCobalt catalyst restricted dossier.\n"),
];

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    cache_dir: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let root = tmp.path().to_path_buf();
        let cache_dir = root.join(".test-cache");
        for kb in ["alpha", "scratch", "secret"] {
            std::fs::create_dir_all(root.join(kb))?;
        }
        for (rel, body) in SEED_FILES {
            std::fs::write(root.join(rel), body)?;
        }
        let long_body = format!(
            "# Executive Overview\n\nPrimary cobalt catalyst benchmark note. ^claim-main\n\n## Deep Analysis\n\n{}\n\nDetail finding paragraph.\n^detail-block\n\n### Edge Cases\n\nFinal caveat line.\n",
            "Cobalt catalyst thermal stability measurement repeated under controlled flow. ".repeat(24)
        );
        std::fs::write(
            root.join("alpha/note-long.md"),
            format!("---\nid: note-long\ntitle: Cobalt Catalyst Benchmark\ntype: note\ntags: [core, verified]\npriority: 9\n---\n{long_body}"),
        )?;
        Ok(Self {
            _tmp: tmp,
            root,
            cache_dir,
        })
    }

    fn run_cli(
        &self,
        args: &[&str],
        stdin_data: Option<&str>,
        env: &[(&str, &str)],
    ) -> TestResult<(i32, String, String)> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
        cmd.env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .args(["-C", self.root.to_str().unwrap()])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn()?;
        if let Some(input) = stdin_data {
            child
                .stdin
                .as_mut()
                .ok_or("missing stdin")?
                .write_all(input.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    fn run_json(&self, args: &[&str], env: &[(&str, &str)]) -> TestResult<(i32, Value, String)> {
        let mut full = vec!["--format", "json"];
        full.extend_from_slice(args);
        let (code, stdout, stderr) = self.run_cli(&full, None, env)?;
        let val = serde_json::from_str::<Value>(&stdout)
            .or_else(|_| serde_json::from_str::<Value>(&stderr))
            .unwrap_or(Value::Null);
        Ok((code, val, stderr))
    }

    fn run_json_str(
        &self,
        cmdline: &str,
        env: &[(&str, &str)],
    ) -> TestResult<(i32, Value, String)> {
        let args: Vec<&str> = cmdline.split_whitespace().collect();
        self.run_json(&args, env)
    }

    #[cfg(unix)]
    fn daemon(&self, tag: &str, authz: Option<Arc<dyn Authorizer>>) -> TestResult<DaemonHandle> {
        Ok(start_daemon(DaemonConfig {
            cwd: self.root.clone(),
            cache_dir: Some(self.cache_dir.clone()),
            bind: "127.0.0.1:0".into(),
            socket: None,
            token_file: Some(self.root.join(format!("{tag}.token"))),
            sync_interval_ms: 60_000,
            authorizer: authz,
        })?)
    }
}

#[cfg(unix)]
struct AlphaScratchAuthorizer;
#[cfg(unix)]
impl Authorizer for AlphaScratchAuthorizer {
    fn permits(&self, _p: &Principal, kb: &str, _c: Capability) -> bool {
        matches!(kb, "alpha" | "scratch")
    }
}

fn str_list<'a>(val: &'a Value, key: &str) -> Vec<&'a str> {
    val[key]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

#[cfg(unix)]
fn http_req(
    daemon: &DaemonHandle,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let raw = match body {
        Some(p) => {
            let s = p.to_string();
            format!(
                "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
                s.len()
            )
        }
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    };
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, resp_body) = resp.split_once("\r\n\r\n").ok_or("malformed HTTP resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing status")?;
    Ok((
        status,
        serde_json::from_str(resp_body).unwrap_or(Value::Null),
    ))
}

#[cfg(unix)]
fn run_mcp_batch(cwd: &Path, cache_dir: &Path, requests: &[Value]) -> TestResult<Vec<Value>> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_DENY_DEFAULT_CACHE", "1")
        .args(["-C", cwd.to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let sin = child.stdin.as_mut().ok_or("missing stdin")?;
        for r in requests {
            writeln!(sin, "{r}")?;
        }
    }
    let out = child.wait_with_output()?;
    assert_eq!(out.status.code(), Some(0));
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect())
}

#[test]
fn exclusions_work_across_lexical_facets_and_hash_semantic_hybrid() -> TestResult {
    let fx = Fixture::new()?;

    // 1. Lexical exclusions: alias expansion on --exclude-type, --exclude-tag, --exclude-kb
    let (code, val, err) = fx.run_json_str(
        "query cobalt --exclude-type conductor_tick --exclude-tag wip --exclude-kb scratch,secret",
        &[],
    )?;
    assert_eq!(code, 0, "lexical query failed: {err}");
    assert_eq!(val["total"], 1, "{val}");
    assert_eq!(val["hits"][0]["id"], "note-long");
    assert_eq!(val["searched"], json!(["alpha"]));
    let ns = str_list(&val, "not_searched");
    assert!(ns.contains(&"scratch") && ns.contains(&"secret"), "{ns:?}");
    let applied = str_list(&val, "filters_applied");
    for exp in [
        "exclude_kb=scratch",
        "exclude_type=conductor-tick",
        "exclude_tag=wip",
        "mode=lexical",
    ] {
        assert!(applied.contains(&exp), "missing {exp} in {applied:?}");
    }
    assert!(val.get("filters_dropped").is_none(), "{val}");

    // 2. Facets respect exclusions
    let (fc, fval, ferr) = fx.run_json_str(
        "query --exclude-type conductor_tick --exclude-kb secret --group-by type --facets-only",
        &[],
    )?;
    assert_eq!(fc, 0, "facet query failed: {ferr}");
    assert_eq!(fval["total"], 3, "{fval}");
    assert_eq!(fval["truncated_by"], "facets_only");
    let buckets = fval["facets"]["type"].as_array().unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0], json!({"value": "note", "count": 3}));

    // 3. Hash-embedder semantic & hybrid modes exclude BEFORE top-K and flag body_truncated_by_model
    #[cfg(feature = "semantic")]
    {
        let hash_env = [("FES2_EMBEDDER", "hash")];
        let (sc, sval, serr) = fx.run_json_str("sync --embed", &hash_env)?;
        assert_eq!(sc, 0, "sync --embed failed: {serr} {sval}");
        for mode in ["semantic", "hybrid"] {
            let mut args = vec!["query", "cobalt catalyst", "--mode", mode];
            args.extend(
                "--exclude-type conductor_tick --exclude-tag wip --exclude-kb scratch,secret --limit 1"
                    .split_whitespace(),
            );
            let (mc, mval, merr) = fx.run_json(&args, &hash_env)?;
            assert_eq!(mc, 0, "{mode} failed: {merr}");
            assert_eq!(mval["total"], 1, "{mode}: {mval}");
            assert_eq!(mval["hits"][0]["id"], "note-long");
            assert_eq!(mval["hits"][0]["body_truncated_by_model"], true, "{mval}");
            assert_eq!(mval["body_truncated_by_model"], true, "{mval}");
        }
    }

    // 4. Reject empty/whitespace exclusion values with INVALID_ARGUMENT
    for bad in [
        &["query", "--exclude-type", "   "][..],
        &["query", "--exclude-tag", ""][..],
        &["query", "--exclude-kb", "alpha,"][..],
    ] {
        let (ec, eval, _) = fx.run_json(bad, &[])?;
        assert_eq!(ec, 2, "expected exit 2 for {bad:?}");
        assert_eq!(eval["error"]["code"], "INVALID_ARGUMENT");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn transparency_reports_dropped_filters_truncation_and_text_sanitization() -> TestResult {
    let fx = Fixture::new()?;
    let (c1, j1, e1) = fx.run_json_str(
        "query cobalt --exclude-type nonexistent-type --exclude-kb missing-kb --limit 1",
        &[],
    )?;
    assert_eq!(c1, 0, "query failed: {e1}");
    assert_eq!(j1["truncated_by"], "limit");
    assert!(j1["total"].as_u64().unwrap() > 1);
    assert_eq!(j1["hits"].as_array().unwrap().len(), 1);
    let dropped = str_list(&j1, "filters_dropped");
    assert!(dropped
        .iter()
        .any(|s| s.contains("exclude_type=nonexistent-type")));
    assert!(dropped.iter().any(|s| s.contains("exclude_kb=missing-kb")));

    // Text rendering shows transparency signals and sanitizes ANSI ESC sequences
    let (tc, tout, terr) = fx.run_cli(
        &[
            "--format",
            "text",
            "query",
            "cobalt",
            "--exclude-kb",
            "evil\x1b[31m-kb",
            "--limit",
            "1",
        ],
        None,
        &[],
    )?;
    assert_eq!(tc, 0, "text query failed: {terr}");
    assert!(
        tout.contains("filters:")
            && tout.contains("filters_dropped:")
            && tout.contains("truncated_by: limit"),
        "{tout}"
    );
    assert!(
        !tout.contains('\x1b') && tout.contains("\\x1b[31m"),
        "{tout}"
    );

    // Unauthorized KB vs unknown KB in exclude_kbs must not leak unauthorized KB existence
    let daemon = fx.daemon("authz", Some(Arc::new(AlphaScratchAuthorizer)))?;
    let tok = daemon.token().to_owned();
    let (s1, r1) = http_req(
        &daemon,
        &tok,
        "POST",
        "/api/v2/rpc",
        Some(&json!({"op": "query", "params": {"text": "cobalt", "exclude_kbs": ["secret"]}})),
    )?;
    let (s2, r2) = http_req(
        &daemon,
        &tok,
        "POST",
        "/api/v2/rpc",
        Some(&json!({"op": "query", "params": {"text": "cobalt", "exclude_kbs": ["no-such-kb"]}})),
    )?;
    assert_eq!((s1, s2), (200, 200));
    assert_eq!(
        r1["result"]["filters_dropped"],
        json!(["exclude_kb=secret (not in scope)"])
    );
    assert_eq!(
        r2["result"]["filters_dropped"],
        json!(["exclude_kb=no-such-kb (not in scope)"])
    );

    #[cfg(feature = "semantic")]
    {
        let (hc, hval, herr) = fx.run_json_str(
            "query cobalt --mode hybrid -k alpha",
            &[("FES2_EMBEDDER", "hash")],
        )?;
        assert_eq!(hc, 0, "unembedded hybrid failed: {herr}");
        assert!(str_list(&hval, "filters_dropped")
            .iter()
            .any(|s| s.contains("degraded to lexical")));
    }
    daemon.shutdown();
    Ok(())
}

#[test]
fn cli_query_batch_merges_defaults_handles_plain_and_json_and_rejects_bad_input() -> TestResult {
    let fx = Fixture::new()?;
    let stdin_payload = "\n# comment line\ncobalt\n{\"text\":\"cobalt\",\"exclude_tags\":[]}\n{\"exclude_types\":[],\"group_by\":\"type\",\"facets_only\":true}\n";

    let (code, stdout, stderr) = fx.run_cli(
        &[
            "--format",
            "json",
            "query",
            "--batch",
            "-k",
            "alpha",
            "--exclude-type",
            "conductor_tick",
            "--exclude-tag",
            "wip",
        ],
        Some(stdin_payload),
        &[],
    )?;
    assert_eq!(code, 0, "batch json failed: {stderr}");
    let parsed: Value = serde_json::from_str(&stdout)?;
    assert_eq!(parsed["count"], 3);
    let results = parsed["results"].as_array().unwrap();
    assert_eq!(results[0]["result"]["total"], 1);
    assert_eq!(results[0]["result"]["hits"][0]["id"], "note-long");
    assert_eq!(results[1]["result"]["total"], 2);
    assert_eq!(results[2]["result"]["total"], 3);
    assert_eq!(results[2]["result"]["truncated_by"], "facets_only");

    let (lc, lout, _) = fx.run_cli(
        &["--format", "jsonl", "query", "--batch", "-k", "alpha"],
        Some("cobalt\nheartbeat\n"),
        &[],
    )?;
    assert_eq!(lc, 0);
    let jlines: Vec<Value> = lout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(jlines.len(), 2);
    assert_eq!(
        (jlines[0]["index"].as_u64(), jlines[1]["index"].as_u64()),
        (Some(0), Some(1))
    );

    let (tc, tout, _) = fx.run_cli(
        &["--format", "text", "query", "--batch", "-k", "alpha"],
        Some("cobalt\nheartbeat\n"),
        &[],
    )?;
    assert_eq!(tc, 0);
    assert!(
        tout.contains("=== [1/2] cobalt ===") && tout.contains("=== [2/2] heartbeat ==="),
        "{tout}"
    );

    for bad_stdin in ["# only comments\n\n", "{\"text\": broken_json}\n"] {
        let (ec, _, err_out) = fx.run_cli(
            &["--format", "json", "query", "--batch"],
            Some(bad_stdin),
            &[],
        )?;
        assert_eq!(ec, 2);
        let ev: Value = serde_json::from_str(&err_out)?;
        assert_eq!(ev["error"]["code"], "INVALID_ARGUMENT");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn get_outline_works_across_cli_http_mcp_and_matches_section_spans() -> TestResult {
    let fx = Fixture::new()?;
    let (code, jval, err) = fx.run_json_str("get alpha:note-long --outline", &[])?;
    assert_eq!(code, 0, "get --outline failed: {err}");
    assert_eq!(jval["body"], "");
    assert_eq!(jval["id"], "note-long");
    assert!(jval["content_hash"]
        .as_str()
        .unwrap()
        .starts_with("blake3:"));
    assert!(jval["frontmatter_hash"]
        .as_str()
        .unwrap()
        .starts_with("blake3:"));
    assert!(jval["body_hash"].as_str().unwrap().starts_with("blake3:"));
    assert_eq!(jval["fields"]["priority"], 9);

    let headings = jval["outline"]["headings"].as_array().unwrap();
    let anchors = jval["outline"]["block_anchors"].as_array().unwrap();
    assert_eq!((headings.len(), anchors.len()), (3, 2));
    assert!(jval["outline"]["total_bytes"].as_u64().unwrap() > 1500);

    for h in headings {
        let anchor = h["anchor"].as_str().unwrap();
        let (sc, sval, _) =
            fx.run_json(&["section", "alpha:note-long", "--heading", anchor], &[])?;
        assert_eq!(sc, 0);
        assert_eq!(
            (&sval["start_line"], &sval["end_line"]),
            (&h["start_line"], &h["end_line"])
        );
    }
    for b in anchors {
        let bid = b["block_id"].as_str().unwrap();
        let (sc, sval, _) = fx.run_json(&["section", "alpha:note-long", "--block", bid], &[])?;
        assert_eq!(sc, 0);
        assert_eq!(
            (&sval["start_line"], &sval["end_line"]),
            (&b["start_line"], &b["end_line"])
        );
    }

    let (fic, fival, _) = fx.run_json_str("get alpha:note-long --outline --from-index", &[])?;
    assert_eq!(fic, 0);
    assert_eq!(fival["body"], "");
    assert_eq!(fival["outline"]["headings"], jval["outline"]["headings"]);
    assert_eq!(
        fival["outline"]["block_anchors"],
        jval["outline"]["block_anchors"]
    );

    let (tc, tout, _) = fx.run_cli(
        &["--format", "text", "get", "alpha:note-long", "--outline"],
        None,
        &[],
    )?;
    assert_eq!(tc, 0);
    assert!(
        tout.contains("# Executive Overview [L")
            && tout.contains("^claim-main [L")
            && !tout.contains("thermal stability measurement repeated")
    );
    let (mc, md_out, _) = fx.run_cli(
        &[
            "--format",
            "markdown",
            "get",
            "alpha:note-long",
            "--outline",
        ],
        None,
        &[],
    )?;
    assert_eq!(mc, 0);
    assert!(
        md_out.contains("## Headings")
            && md_out.contains("## Block Anchors")
            && md_out.contains("`^claim-main`")
    );

    assert_http_outline_and_schema(&fx, &jval["outline"]["headings"])?;
    assert_mcp_outline_and_exclusions(&fx, &jval["outline"]["headings"])?;
    Ok(())
}

#[cfg(unix)]
fn assert_http_outline_and_schema(fx: &Fixture, expected_headings: &Value) -> TestResult {
    let daemon = fx.daemon("http", None)?;
    let tok = daemon.token().to_owned();
    let (hs, hval) = http_req(
        &daemon,
        &tok,
        "POST",
        "/api/v2/rpc",
        Some(&json!({"op": "get", "params": {"kb": "alpha", "id": "note-long", "outline": true}})),
    )?;
    assert_eq!(hs, 200);
    assert_eq!(hval["result"]["body"], "");
    assert_eq!(&hval["result"]["outline"]["headings"], expected_headings);
    let (ds, disc) = http_req(&daemon, &tok, "GET", "/api/v2", None)?;
    assert_eq!(ds, 200);
    assert!(
        disc["rpc_ops"]["query"]["params"]
            .get("exclude_types")
            .is_some()
            && disc["rpc_ops"]["get"]["params"].get("outline").is_some()
    );
    let (ss, sdoc) = http_req(&daemon, &tok, "GET", "/api/v2/schema.json", None)?;
    assert_eq!(ss, 200);
    let defs = &sdoc["$defs"];
    assert!(defs["QueryRequest"]["properties"]
        .get("exclude_types")
        .is_some());
    assert!(defs["QueryOutcome"]["properties"]
        .get("filters_applied")
        .is_some());
    assert!(defs["QueryOutcome"]["properties"]
        .get("filters_dropped")
        .is_some());
    assert!(defs["QueryOutcome"]["properties"]
        .get("truncated_by")
        .is_some());
    assert!(
        defs["GetRequest"]["properties"].get("outline").is_some()
            && defs.get("EntryOutline").is_some()
    );
    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
fn assert_mcp_outline_and_exclusions(fx: &Fixture, expected_headings: &Value) -> TestResult {
    let mcp = run_mcp_batch(
        &fx.root,
        &fx.cache_dir,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "kb_get", "arguments": {"kb": "alpha", "id": "note-long", "outline": true}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "kb_query", "arguments": {"text": "cobalt", "exclude_types": ["conductor_tick"], "exclude_tags": ["wip"], "exclude_kbs": ["scratch", "secret"]}}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "kb_query", "arguments": {"exclude_types": ["   "]}}}),
        ],
    )?;
    assert_eq!(mcp[0]["result"]["tools"].as_array().unwrap().len(), 15);
    assert_eq!(mcp[1]["result"]["isError"], false);
    assert_eq!(mcp[1]["result"]["structuredContent"]["body"], "");
    assert_eq!(
        &mcp[1]["result"]["structuredContent"]["outline"]["headings"],
        expected_headings
    );
    assert_eq!(mcp[2]["result"]["isError"], false);
    assert_eq!(mcp[2]["result"]["structuredContent"]["total"], 1);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["hits"][0]["id"],
        "note-long"
    );
    assert_eq!(mcp[3]["result"]["isError"], true);
    assert!(mcp[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("INVALID_ARGUMENT"));
    Ok(())
}
