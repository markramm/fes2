use fes2_surfaces::cli_args::Cli;
use fes2_surfaces::cli_convert::into_engine_request;
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_surfaces::render::render_outcome;
use clap::Parser;
use fes2_model::{MigrateOutcome, OrientOutcome, Outcome, Request, WhereClause, WhereOperator};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

fn run_fes(
    cwd: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> Result<(i32, String, String), String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    if let Some(payload) = stdin_data {
        let mut sin = child.stdin.take().ok_or("missing stdin")?;
        sin.write_all(payload.as_bytes())
            .map_err(|e| format!("stdin write failed: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> Result<(u16, String, String), String> {
    let mut stream = daemon
        .open_http_pair_stream()
        .map_err(|e| format!("http pair connect: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(req_raw.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status line: {hdrs}"))?;
    Ok((status, hdrs.to_owned(), body.to_owned()))
}

fn init_two_kb_library(root: &Path) -> Result<(), String> {
    let boyd = root.join("demo-boyd");
    let wardley = root.join("demo-wardley");
    let boyd_str = boyd.to_str().ok_or("non-utf8 boyd path")?;
    let wardley_str = wardley.to_str().ok_or("non-utf8 wardley path")?;
    assert_eq!(
        run_fes(
            root,
            &["init", boyd_str, "--name", "demo-boyd", "--template", "notes"],
            None,
        )?
        .0,
        0
    );
    assert_eq!(
        run_fes(
            root,
            &[
                "init",
                wardley_str,
                "--name",
                "demo-wardley",
                "--template",
                "notes"
            ],
            None,
        )?
        .0,
        0
    );
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"demo-lib\"\n[kbs]\ndemo-boyd = \"demo-boyd\"\ndemo-wardley = \"demo-wardley\"\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn serve_auth_before_404_api_v2_discovery_and_help() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("srv");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    // Unauthenticated unknown route must return 401 (never reveal 404 route topology)
    let (unauth_unknown, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/nonexistent HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(unauth_unknown, 401);

    // Authenticated unknown route returns 404
    let (auth_unknown, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/nonexistent HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(auth_unknown, 404);

    // GET /api/v2 returns route discovery JSON
    let (disc_status, _, disc_body) = http_exchange(
        &daemon,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(disc_status, 200);
    let disc: Value = serde_json::from_str(&disc_body).unwrap();
    assert!(disc["routes"].is_array());
    assert!(disc.get("sse_kb_filter").is_some());
    assert_eq!(disc["mcp_endpoint"], "/mcp");

    daemon.shutdown();

    let (help_code, help_out, _) = run_fes(tmp.path(), &["serve", "--help"], None).unwrap();
    assert_eq!(help_code, 0);
    for expected in [
        "/auth/session",
        "/api/v2",
        "/api/v2/health",
        "/api/v2/rpc",
        "/api/v2/events?kb=<name>",
        "/mcp",
    ] {
        assert!(
            help_out.contains(expected),
            "serve --help missing '{expected}':\n{help_out}"
        );
    }
}

#[cfg(unix)]
#[test]
fn serve_sse_filters_events_by_kb_query_param() {
    let tmp = TempDir::new().unwrap();
    init_two_kb_library(tmp.path()).unwrap();

    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let mut sse_stream = daemon.open_http_pair_stream().unwrap();
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    sse_stream
        .write_all(
            format!(
                "GET /api/v2/events?kb=demo-boyd HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut hdr_buf = String::new();
    while !hdr_buf.ends_with(": connected\n\n") {
        let mut l = String::new();
        sse_reader.read_line(&mut l).unwrap();
        hdr_buf.push_str(&l);
    }

    // Create in demo-wardley first (must be filtered out!), then demo-boyd (must arrive!)
    for (kb, id) in [("demo-wardley", "w-1"), ("demo-boyd", "b-1")] {
        let rpc_body = json!({
            "op": "create",
            "params": {
                "kb": kb,
                "entry_type": "note",
                "id": id,
                "title": format!("Title {id}"),
                "summary": null,
                "tags": [],
                "fields": {},
                "body": "Body.",
                "dry_run": false
            }
        })
        .to_string();
        let (st, _, _) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                rpc_body.len(),
                rpc_body
            ),
        )
        .unwrap();
        assert_eq!(st, 200);
    }

    let mut event_name = String::new();
    let mut first_data = None;
    for _ in 0..30 {
        let mut line = String::new();
        if sse_reader.read_line(&mut line).unwrap() == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(ev) = trimmed.strip_prefix("event: ") {
            event_name = ev.to_owned();
        } else if let Some(data) = trimmed.strip_prefix("data: ") {
            if event_name == "entry.created" {
                first_data = Some(data.to_owned());
                break;
            }
        }
    }
    let payload = first_data.expect("expected entry.created SSE event for demo-boyd");
    assert!(payload.contains("demo-boyd") && payload.contains("b-1"));
    assert!(!payload.contains("demo-wardley") && !payload.contains("w-1"));
    drop(sse_reader);
    daemon.shutdown();
}

#[test]
fn mcp_schemas_have_property_descriptions_compact_text_and_clean_errors() {
    let tmp = TempDir::new().unwrap();
    init_two_kb_library(tmp.path()).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(tmp.path())
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_create","arguments":{"kb":"demo-boyd","title":"Compact Test","id":"cmp-1","body":"Line one\nLine two\nLine three"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_create","arguments":{"kb":"demo-wardley","title":"Duplicate ID","id":"cmp-1","body":"Other"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kb_get","arguments":{"kb":"demo-boyd","id":"cmp-1","include_fields":false}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kb_get","arguments":{"ids":[]}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"kb_query","arguments":{"limit":0}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"kb_get","arguments":{"id":"cmp-1"}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"kb_section","arguments":{"kb":"demo-boyd","id":"cmp-1"}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"kb_query","arguments":{"kbs":["demo-boyd"],"entry_types":["note"],"where":["type=note"],"sort":"id","include_fields":true,"fields":["title"]}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"kb_lint","arguments":{"kb":"demo-boyd","rules":["schema"],"min_severity":"warning","limit":5,"permissive":true}}}),
            json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"kb_neighbors","arguments":{"kb":"demo-boyd","id":"cmp-1","depth":2,"direction":"both","relations":["depends_on"],"limit":10}}}),
        ];
        for r in reqs {
            writeln!(sin, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let resps: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 11);

    // 1. All 15 tools have descriptions on every inputSchema property + kb_orient readOnlyHint=false
    let tools = resps[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    for tool in tools {
        let tname = tool["name"].as_str().unwrap();
        if tname == "kb_orient" {
            assert_eq!(tool["annotations"]["readOnlyHint"], false);
        }
        let props = tool["inputSchema"]["properties"].as_object().unwrap();
        for (pname, pschema) in props {
            assert!(
                pschema
                    .get("description")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty()),
                "tool '{tname}' property '{pname}' missing description"
            );
        }
    }
    let patch_tool = tools.iter().find(|t| t["name"] == "kb_patch").unwrap();
    let ops_one_of = patch_tool["inputSchema"]["properties"]["ops"]["items"]["oneOf"]
        .as_array()
        .expect("kb_patch.ops.items.oneOf must be documented");
    assert_eq!(ops_one_of.len(), 7);

    // 2. Compact 1-6 line content[0].text without duplicating JSON dump
    for idx in [1usize, 3, 8, 9, 10] {
        assert_eq!(resps[idx]["result"]["isError"], false);
        assert!(resps[idx]["result"]["structuredContent"].is_object());
        let txt = resps[idx]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let line_count = txt.lines().count();
        assert!(
            (1..=6).contains(&line_count),
            "MCP response idx={idx} text should be 1..=6 lines, got {line_count}:\n{txt}"
        );
        assert!(
            !txt.trim_start().starts_with('{'),
            "MCP content[0].text should be compact summary, not JSON dump:\n{txt}"
        );
    }

    // 3. Empty ids: [] and limit: 0 fail cleanly
    assert_eq!(resps[4]["result"]["isError"], true);
    assert!(resps[4]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("ids"));
    assert_eq!(resps[5]["result"]["isError"], true);
    assert!(resps[5]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("limit"));

    // 4. No CLI flag leaks (-k, --heading, --block) in MCP errors
    for idx in [6usize, 7] {
        assert_eq!(resps[idx]["result"]["isError"], true);
        let msg = resps[idx]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(!msg.contains("-k "), "leaked -k in MCP error: {msg}");
        assert!(
            !msg.contains("--heading") && !msg.contains("--block"),
            "leaked --heading/--block in MCP error: {msg}"
        );
    }
}

#[test]
fn cli_hyphen_batch_and_text_rendering() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("cli-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    // Batch with hyphen-prefixed --content, --note, --excerpt, --quote
    let batch_lines = concat!(
        "[\"create\", \"-t\", \"claim\", \"--id\", \"c-hyp\", \"--title\", \"Hyphen Test\", \"--body\", \"Initial. ^b1\"]\n",
        "[\"patch\", \"c-hyp\", \"--replace-block\", \"b1\", \"--content\", \"- bullet paragraph\"]\n",
        "[\"meta\", \"verify\", \"c-hyp\", \"--target\", \"quote\", \"--quote\", \"- bullet paragraph\", \"--excerpt\", \"- verbatim line\", \"--source\", \"doc.pdf\", \"--note\", \"- verified bullet\"]\n"
    );
    let (b_code, b_out, b_err) = run_fes(&kb_dir, &["batch"], Some(batch_lines)).unwrap();
    assert_eq!(b_code, 0, "batch stderr: {b_err}\nstdout: {b_out}");
    for line in b_out.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["ok"], true, "step failed: {v}");
    }

    let (g_code, g_txt, _) = run_fes(
        &kb_dir,
        &["--format", "text", "get", "c-hyp", "--no-fields"],
        None,
    )
    .unwrap();
    assert_eq!(g_code, 0);
    assert!(!g_txt.contains("\nfields:"), "unexpected fields line:\n{g_txt}");

    let parsed_get = Cli::try_parse_from(["fes", "get", "c-hyp", "--body-only"]).unwrap();
    let Request::Get(g_req) = into_engine_request(parsed_get.command, &kb_dir).unwrap() else {
        panic!("expected Get");
    };
    assert!(!g_req.include_fields);

    assert_eq!(
        run_fes(
            &kb_dir,
            &[
                "create", "-t", "note", "--id", "multi-line", "--title", "Multi Line", "--body",
                "Line 1\nLine 2\nLine 3",
            ],
            None,
        )
        .unwrap()
        .0,
        0
    );
    let (t_code, t_txt, _) = run_fes(
        &kb_dir,
        &["--format", "text", "get", "multi-line", "--max-lines", "1"],
        None,
    )
    .unwrap();
    assert_eq!(t_code, 0);
    assert!(t_txt.contains("[body truncated — omit --max-lines for full body]"));

    let orient_out: OrientOutcome = serde_json::from_value(json!({
        "library": "lib",
        "epistemic_counts": { "verified": 2 },
        "lease": {
            "kb": "k",
            "id": "e1",
            "worker_id": "w-1",
            "claimed_at": "2026-12-16T00:00:00Z",
            "heartbeat_at": "2026-12-16T00:00:00Z",
            "expires_at": "2026-12-16T01:00:00Z"
        }
    }))
    .unwrap();
    let rendered_orient = render_outcome(
        &Outcome::Orient(Box::new(orient_out)),
        fes2_surfaces::cli_args::OutputFormat::Text,
    );
    assert!(rendered_orient.contains("w-1") && rendered_orient.contains("verified=2"));
}

#[test]
fn cli_wave0_flags_where_operators_migrate_and_skill_help() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("w0-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    let q_cli = Cli::try_parse_from([
        "fes", "query", "-t", "claim", "-t", "note", "--tag", "a", "--tag", "b",
        "--include-fields", "--fields", "status,priority", "--fields", "owner",
        "--sort", "-updated", "--since", "2026-01-01", "--until", "2026-12-31",
        "--where", "score>=10", "--where", "score<=99", "--where", "status!=closed",
        "--where", "rank>1", "--where", "rank<5", "--where", "kind IN a,b",
        "--where", "owner=alice",
    ])
    .unwrap();
    let Request::Query(q_req) = into_engine_request(q_cli.command, &kb_dir).unwrap() else {
        panic!("expected Query");
    };
    assert_eq!(q_req.entry_types, vec!["claim", "note"]);
    assert_eq!(q_req.tags, vec!["a", "b"]);
    assert!(q_req.include_fields);
    assert_eq!(q_req.fields, vec!["status", "priority", "owner"]);
    assert_eq!(q_req.sort.as_deref(), Some("-updated"));
    assert_eq!(q_req.since.as_deref(), Some("2026-01-01"));
    assert_eq!(q_req.until.as_deref(), Some("2026-12-31"));
    assert_eq!(
        q_req.where_clauses,
        vec![
            WhereClause::new("score", WhereOperator::Gte, "10"),
            WhereClause::new("score", WhereOperator::Lte, "99"),
            WhereClause::new("status", WhereOperator::Ne, "closed"),
            WhereClause::new("rank", WhereOperator::Gt, "1"),
            WhereClause::new("rank", WhereOperator::Lt, "5"),
            WhereClause::new("kind", WhereOperator::In, "a,b"),
            WhereClause::new("owner", WhereOperator::Eq, "alice"),
        ]
    );
    let bad_q = Cli::try_parse_from(["fes", "query", "--where", "no_operator"]).unwrap();
    assert!(into_engine_request(bad_q.command, &kb_dir).is_err());

    let l_cli = Cli::try_parse_from([
        "fes", "lint", "--rule", "schema", "--rule", "links", "--severity", "error",
        "--limit", "10", "--permissive",
    ])
    .unwrap();
    let Request::Lint(l_req) = into_engine_request(l_cli.command, &kb_dir).unwrap() else {
        panic!("expected Lint");
    };
    assert_eq!(l_req.rules, vec!["schema", "links"]);
    assert_eq!(l_req.min_severity.as_deref(), Some("error"));
    assert_eq!(l_req.limit, Some(10));
    assert!(l_req.permissive);

    let n_cli = Cli::try_parse_from([
        "fes", "neighbors", "c-hyp", "--depth", "2", "--direction", "out",
        "--relation", "depends_on", "--limit", "5",
    ])
    .unwrap();
    let Request::Neighbors(n_req) = into_engine_request(n_cli.command, &kb_dir).unwrap() else {
        panic!("expected Neighbors");
    };
    assert_eq!(n_req.depth, Some(2));
    assert_eq!(n_req.direction.as_deref(), Some("out"));
    assert_eq!(n_req.relations, vec!["depends_on"]);
    assert_eq!(n_req.limit, Some(5));
}

#[test]
fn cli_migrate_proviso_help_and_skill_tips() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("mig-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    let m_cli = Cli::try_parse_from([
        "fes", "migrate", "./old-kb", "--out", "./new-kb", "--dry-run", "--force",
        "--max-entries", "50", "--name", "migrated-kb",
    ])
    .unwrap();
    let Request::Migrate(m_req) = into_engine_request(m_cli.command, &kb_dir).unwrap() else {
        panic!("expected Migrate");
    };
    assert_eq!(m_req.max_entries, Some(50));
    assert_eq!(m_req.kb_name.as_deref(), Some("migrated-kb"));
    assert!(m_req.dry_run && m_req.force);

    let mig_rendered = render_outcome(
        &Outcome::Migrate(MigrateOutcome {
            source: "./old".into(),
            output_dir: Some("./new".into()),
            dry_run: true,
            entries_migrated: 12,
            meta_records_written: 4,
            ..MigrateOutcome::default()
        }),
        fes2_surfaces::cli_args::OutputFormat::Text,
    );
    assert!(mig_rendered.contains("12") && mig_rendered.contains("./new"));

    let (_, sweep_help, _) = run_fes(&kb_dir, &["meta", "sweep", "--help"], None).unwrap();
    assert!(
        sweep_help.contains("VerifiedAbsence")
            && sweep_help.contains("Hit")
            && sweep_help.contains("is_clean")
    );

    let (sk_code, _, _) =
        run_fes(&kb_dir, &["skill", "install", "--target", "claude"], None).unwrap();
    assert_eq!(sk_code, 0);
    let skill_md = std::fs::read_to_string(kb_dir.join(".claude/skills/fes2/SKILL.md")).unwrap();
    for kw in ["orient_profiles", "budget_words", "claimable", "state_machine"] {
        assert!(skill_md.contains(kw), "SKILL.md missing '{kw}'");
    }
}
