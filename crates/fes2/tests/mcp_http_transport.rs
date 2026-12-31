//! MCP over Streamable HTTP and stdio: methods, request framing, batches and the protocol version.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::Fes;
#[cfg(unix)]
use fes2::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

fn init_kb(root: &Path) -> PathBuf {
    let kb = root.join("notes");
    let (code, _, err) = Fes::at(root, root.join("cache"))
        .args(["init", "notes", "--template", "notes"])
        .json();
    assert_eq!(code, 0, "{err}");
    kb
}

/// Every line `fes2 mcp` writes when given `messages`, one per line.
fn stdio_replies(kb: &Path, messages: &[String]) -> Vec<Value> {
    let input = format!("{}\n", messages.join("\n"));
    let (code, out, err) = Fes::beside(kb)
        .args(["mcp"])
        .stdin(Some(input.as_str()))
        .text();
    assert_eq!(code, 0, "{err}");
    out.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn initialize(version: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion": version, "capabilities": {}, "clientInfo": {"name":"t","version":"0"}
    }})
}

fn create_call(id: u64, entry: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
        "name":"kb_create","arguments":{"id":entry,"title":entry,"body":"Batch body."}
    }})
}

fn ping(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"ping"})
}

/// A batch with two requests, a notification, a client response and an invalid item.
fn mixed_batch() -> Value {
    json!([
        ping(1),
        {"jsonrpc":"2.0","method":"notifications/initialized"},
        create_call(2, "from-batch"),
        {"jsonrpc":"2.0","id":9,"result":{}},
        7
    ])
}

fn assert_mixed_batch_reply(reply: &Value) {
    let items = reply.as_array().expect("a batch is answered by an array");
    assert_eq!(items.len(), 3, "{reply}");
    assert_eq!(
        (&items[0]["id"], &items[0]["result"]),
        (&json!(1), &json!({}))
    );
    assert_eq!(items[1]["id"], 2);
    assert_eq!(items[1]["result"]["isError"], false, "{reply}");
    assert_eq!(items[2]["id"], Value::Null);
    assert_eq!(items[2]["error"]["code"], -32600);
}

#[test]
fn stdio_answers_a_batch_with_one_array() {
    let tmp = TempDir::new().unwrap();
    let kb = init_kb(tmp.path());
    let replies = stdio_replies(&kb, &[mixed_batch().to_string(), ping(3).to_string()]);
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert_mixed_batch_reply(&replies[0]);
    assert_eq!(replies[1]["id"], 3);
    assert!(kb.join("from-batch.md").exists() || kb.join("notes/from-batch.md").exists());
}

#[test]
fn stdio_refuses_batches_it_cannot_run_and_ignores_silent_ones() {
    let tmp = TempDir::new().unwrap();
    let kb = init_kb(tmp.path());
    let too_long: Vec<Value> = (0..65)
        .map(|n| create_call(n, &format!("over-{n}")))
        .collect();
    let replies = stdio_replies(
        &kb,
        &[
            "[]".to_owned(),
            Value::Array(too_long).to_string(),
            json!([{"jsonrpc":"2.0","method":"notifications/initialized"}]).to_string(),
            json!([initialize("2025-03-26"), ping(2)]).to_string(),
            "7".to_owned(),
            json!({"jsonrpc":"2.0","id":4}).to_string(),
        ],
    );
    assert_eq!(replies.len(), 5, "{replies:?}");
    for (idx, want) in [(0, "empty"), (1, "64")] {
        assert_eq!(replies[idx]["error"]["code"], -32600, "{}", replies[idx]);
        assert_eq!(replies[idx]["id"], Value::Null);
        let msg = replies[idx]["error"]["message"].as_str().unwrap();
        assert!(msg.contains(want), "{msg}");
    }
    // `initialize` must come alone; the rest of its batch still runs.
    assert_eq!(replies[2][0]["error"]["code"], -32600);
    assert_eq!(replies[2][0]["id"], 1);
    assert_eq!(replies[2][1]["result"], json!({}));
    assert_eq!(
        (&replies[3]["id"], &replies[3]["error"]["code"]),
        (&Value::Null, &json!(-32600))
    );
    assert_eq!(
        (&replies[4]["id"], &replies[4]["error"]["code"]),
        (&json!(4), &json!(-32600))
    );
    let (_, listed, _) = Fes::beside(&kb).args(["query", "Batch"]).json();
    assert_eq!(
        listed["total"], 0,
        "an oversized batch runs nothing: {listed}"
    );
}

#[test]
fn initialize_negotiates_the_protocol_version() {
    let tmp = TempDir::new().unwrap();
    let kb = init_kb(tmp.path());
    let cases = [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        // Unknown, or without an `initialize` handshake: the newest one we do support.
        ("2026-07-28", "2025-11-25"),
        ("1999-01-01", "2025-11-25"),
    ];
    let messages: Vec<String> = cases
        .iter()
        .map(|(ask, _)| initialize(ask).to_string())
        .collect();
    let replies = stdio_replies(&kb, &messages);
    assert_eq!(replies.len(), cases.len());
    for ((ask, want), reply) in cases.iter().zip(&replies) {
        assert_eq!(reply["result"]["protocolVersion"], *want, "asked for {ask}");
    }
}

#[cfg(unix)]
struct Served {
    _tmp: TempDir,
    kb: PathBuf,
    daemon: DaemonHandle,
    token: String,
}

#[cfg(unix)]
fn serve() -> Served {
    let tmp = TempDir::new().unwrap();
    let kb = init_kb(tmp.path());
    let daemon = start_daemon(DaemonConfig {
        cwd: kb.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("state/serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let token = daemon.token().to_owned();
    Served {
        _tmp: tmp,
        kb,
        daemon,
        token,
    }
}

#[cfg(unix)]
impl Served {
    /// Sends one request with `headers` (each ending in CRLF) and `payload` exactly as given.
    fn send(&self, line: &str, headers: &str, payload: &[u8]) -> (u16, String, String) {
        let mut stream = self.daemon.open_http_pair_stream().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let head = format!(
            "{line} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n{headers}Connection: close\r\n\r\n",
            self.daemon.http_addr(),
            self.token
        );
        stream.write_all(head.as_bytes()).unwrap();
        // A refused request may be answered and closed before all of it is sent.
        let _ = stream.write_all(payload);
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw);
        let text = String::from_utf8(raw).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head.to_owned(), body.to_owned())
    }

    fn post(&self, extra_headers: &str, body: &str) -> (u16, String) {
        let headers = format!(
            "{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        let (status, _, reply) = self.send("POST /mcp", &headers, body.as_bytes());
        (status, reply)
    }

    fn post_chunked(&self, extra_headers: &str, payload: &[u8]) -> (u16, String) {
        let headers = format!(
            "{extra_headers}Content-Type: application/json\r\nTransfer-Encoding: chunked\r\n"
        );
        let (status, _, reply) = self.send("POST /mcp", &headers, payload);
        (status, reply)
    }
}

#[cfg(unix)]
fn chunked(body: &str, chunk_len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for part in body.as_bytes().chunks(chunk_len) {
        out.extend_from_slice(format!("{:X};ext=1\r\n", part.len()).as_bytes());
        out.extend_from_slice(part);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\nX-Trailer: ignored\r\n\r\n");
    out
}

#[cfg(unix)]
#[test]
fn mcp_path_refuses_other_methods_with_405() {
    let srv = serve();
    for method in ["GET", "DELETE", "PUT"] {
        let (status, head, body) = srv.send(
            &format!("{method} /mcp"),
            "Accept: text/event-stream\r\n",
            b"",
        );
        assert_eq!(status, 405, "{method}: {body}");
        assert!(head.lines().any(|l| l == "Allow: POST"), "{head}");
    }
}

#[cfg(unix)]
#[test]
fn chunked_requests_are_read() {
    let srv = serve();
    let call = create_call(5, "chunked-note").to_string();
    let (status, reply) = srv.post_chunked("", &chunked(&call, 7));
    assert_eq!(status, 200, "{reply}");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        (&reply["id"], &reply["result"]["isError"]),
        (&json!(5), &json!(false)),
        "{reply}"
    );

    // The body is read before routing, so the RPC route takes chunks too.
    let headers = "Content-Type: application/json\r\nTransfer-Encoding: Chunked\r\n";
    let (status, _, reply) = srv.send(
        "POST /api/v2/rpc",
        headers,
        &chunked(r#"{"op":"health"}"#, 4),
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["ok"],
        true,
        "{reply}"
    );
}

#[cfg(unix)]
#[test]
fn malformed_or_oversized_chunked_requests_are_refused() {
    let srv = serve();
    let long_ext = format!("1;{}\r\n7\r\n0\r\n\r\n", "x".repeat(20 * 1024));
    let endless_trailers = format!("1\r\n7\r\n0\r\n{}\r\n", "a: b\r\n".repeat(4 * 1024));
    let cases: [(&str, &[u8], u16); 10] = [
        ("bad size", b"zz\r\n{}\r\n0\r\n\r\n", 400),
        ("signed size", b"+2\r\n{}\r\n0\r\n\r\n", 400),
        ("empty size", b"\r\n{}\r\n0\r\n\r\n", 400),
        ("chunk longer than its size", b"1\r\n{}\r\n0\r\n\r\n", 400),
        ("cut off in a chunk", b"5\r\n{}", 400),
        ("no last chunk", b"2\r\n{}\r\n", 400),
        ("over the body limit", b"400001\r\n", 413),
        ("size overflows", b"fffffffffffffffffffff\r\n", 413),
        ("long extension", long_ext.as_bytes(), 400),
        ("long trailers", endless_trailers.as_bytes(), 400),
    ];
    for (name, payload, want) in cases {
        let (status, reply) = srv.post_chunked("", payload);
        assert_eq!(status, want, "{name}: {reply}");
    }
    let body = chunked(&ping(1).to_string(), 64);
    let both = srv.post_chunked("Content-Length: 4\r\n", &body);
    assert_eq!(both.0, 400, "both lengths given: {}", both.1);
    let twice = srv.post_chunked("Transfer-Encoding: chunked\r\n", &body);
    assert_eq!(twice.0, 400, "{}", twice.1);
    let gzip = "Content-Type: application/json\r\nTransfer-Encoding: gzip, chunked\r\n";
    assert_eq!(srv.send("POST /mcp", gzip, &body).0, 501);
}

#[cfg(unix)]
#[test]
fn http_answers_a_batch_with_one_array() {
    let srv = serve();
    let (status, reply) = srv.post("", &mixed_batch().to_string());
    assert_eq!(status, 200, "{reply}");
    assert_mixed_batch_reply(&serde_json::from_str(&reply).unwrap());
    let (_, got, _) = Fes::beside(&srv.kb).args(["get", "from-batch"]).json();
    assert_eq!(got["id"], "from-batch");

    let (status, reply) = srv.post("", "[]");
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["error"]["code"], -32600);

    let silent = json!([{"jsonrpc":"2.0","method":"notifications/initialized"}]).to_string();
    assert_eq!(srv.post("", &silent), (202, String::new()));
}

#[cfg(unix)]
#[test]
fn http_negotiates_and_checks_the_protocol_version() {
    let srv = serve();
    let (status, reply) = srv.post("", &initialize("2025-11-25").to_string());
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");

    for known in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let header = format!("MCP-Protocol-Version: {known}\r\n");
        assert_eq!(srv.post(&header, &ping(1).to_string()).0, 200, "{known}");
    }
    let (status, reply) = srv.post(
        "MCP-Protocol-Version: 2026-07-28\r\n",
        &create_call(1, "refused").to_string(),
    );
    assert_eq!(status, 400, "{reply}");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    // -32022 would tell a client that this server needs no `initialize`.
    assert_eq!(reply["error"]["code"], -32600);
    let msg = reply["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains("2026-07-28") && msg.contains("2025-11-25"),
        "{msg}"
    );
}
