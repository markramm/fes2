//! A `graph.*` walk stops at 50,000 visited entries. Every reply built from such a walk must say so.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::{run_fes, run_fes_json, TestCache};
use fes2::daemon::start_daemon;
use fes2::mcp::handle_mcp_message;
use fes2_model::Principal;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use tempfile::TempDir;

const CAP: usize = 50_000;
const REACHABLE: &str = "graph.reachable(tracks)=demo:hub";
const NOT_REACHABLE: &str = "graph.reachable(tracks)!=demo:hub";
const NOTE: &str = "graph_truncated: a graph walk stopped at its visit cap";

struct Fixture {
    _tmp: TempDir,
    kb: PathBuf,
    cache: TestCache,
}

impl Fixture {
    /// `hub` tracks `refs` entries. Links are walked in id order, so of the two that exist,
    /// `a-first` is reached first and `z-last` last. The hub itself counts as visited.
    fn new(refs: usize) -> Self {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("demo");
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(
            kb.join("kb.yaml"),
            "version: 2\nname: demo\nrelations:\n  tracks: { inverse: tracked_by }\ntypes:\n  \
             packet:\n    fields:\n      tracks: { type: ref_list }\n  task:\n    fields:\n      \
             status: { type: select, options: [todo, done] }\n    protocols:\n      claimable:\n        \
             state: status\n        dispatchable_states: [todo]\n",
        )
        .unwrap();
        let mut hub = "---\nid: hub\ntitle: Hub\ntype: packet\ntracks:\n  - a-first\n".to_owned();
        for i in 0..refs - 2 {
            hub.push_str(&format!("  - n{i:05}\n"));
        }
        hub.push_str("  - z-last\n---\nhub\n");
        std::fs::write(kb.join("hub.md"), hub).unwrap();
        for id in ["a-first", "z-last"] {
            std::fs::write(
                kb.join(format!("{id}.md")),
                format!("---\nid: {id}\ntitle: T\ntype: task\ntags: [t]\nstatus: todo\n---\nx\n"),
            )
            .unwrap();
        }
        Self {
            _tmp: tmp,
            kb,
            cache: TestCache::new(),
        }
    }

    fn json(&self, args: &[&str]) -> Value {
        let (code, val, err) = run_fes_json(&self.kb, self.cache.path(), args);
        assert_eq!(code, 0, "{args:?}: {err} {val}");
        val
    }

    fn rendered(&self, args: &[&str], format: &str) -> String {
        let mut all = args.to_vec();
        all.extend(["--format", format]);
        run_fes(&self.kb, self.cache.path(), &all).1
    }

    fn mcp(&self, tool: &str, args: &Value) -> (String, Value) {
        let engine = self.cache.engine(&self.kb);
        let mut sess = engine.open_standalone_session().unwrap();
        let raw = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": args}})
        .to_string();
        let reply = handle_mcp_message(&mut sess, &self.kb, &Principal::local("t"), &raw)
            .response
            .unwrap();
        let res = &reply["result"];
        assert_eq!(res["isError"], false, "{reply}");
        let text = res["content"][0]["text"].as_str().unwrap().to_owned();
        (text, res["structuredContent"].clone())
    }

    fn http_query(&self) -> Value {
        let daemon = start_daemon(self.cache.daemon_config(&self.kb, None, None)).unwrap();
        let (addr, token) = (daemon.http_addr(), daemon.token());
        let body = json!({"op": "query", "params": {"where_clauses": [REACHABLE]}}).to_string();
        let mut stream = TcpStream::connect(addr).unwrap();
        write!(
            stream,
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        let (_, reply) = resp.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(reply).unwrap()
    }
}

fn hit_ids(val: &Value) -> Vec<&str> {
    let hits = val["hits"].as_array().unwrap();
    hits.iter().filter_map(|h| h["id"].as_str()).collect()
}

#[test]
fn every_surface_reports_a_walk_that_hit_the_visit_cap() {
    let fx = Fixture::new(CAP);
    let query = ["query", "--where", REACHABLE];
    let val = fx.json(&query);
    assert_eq!(hit_ids(&val), ["a-first"]);
    assert_eq!(val["graph_truncated"], true, "{val}");

    // A negated walk is cut short too: it keeps an entry it should have left out.
    let negated = fx.json(&["query", "--where", NOT_REACHABLE]);
    assert!(hit_ids(&negated).contains(&"z-last"), "{negated}");
    assert_eq!(negated["graph_truncated"], true, "{negated}");

    // The flag does not hide, and is not hidden by, the reason the hits themselves were cut.
    let faceted = fx.json(&["query", "--where", REACHABLE, "--facets-only"]);
    assert_eq!(faceted["truncated_by"], "facets_only", "{faceted}");
    assert_eq!(faceted["graph_truncated"], true, "{faceted}");

    let ready = ["queue", "ready", "--where", REACHABLE];
    let val = fx.json(&ready);
    assert_eq!(val["total_ready"], 1, "{val}");
    assert_eq!(val["graph_truncated"], true, "{val}");

    let tags = ["tags", "--where", REACHABLE];
    for args in [&query[..], &ready[..], &tags[..]] {
        for format in ["text", "markdown", "agent"] {
            let out = fx.rendered(args, format);
            assert!(out.contains(NOTE), "{args:?} {format}: {out}");
        }
    }

    for (tool, args) in [
        ("kb_query", json!({"where": [REACHABLE]})),
        (
            "queue_inspect",
            json!({"action": "ready", "where": [REACHABLE]}),
        ),
    ] {
        let (text, sc) = fx.mcp(tool, &args);
        assert_eq!(sc["graph_truncated"], true, "{sc}");
        assert!(text.contains(NOTE), "{text}");
    }

    let reply = fx.http_query();
    assert_eq!(reply["result"]["graph_truncated"], true, "{reply}");
}

#[test]
fn a_walk_that_ends_exactly_at_the_cap_is_complete_and_unmarked() {
    let fx = Fixture::new(CAP - 1);
    let val = fx.json(&["query", "--where", REACHABLE]);
    assert_eq!(hit_ids(&val), ["a-first", "z-last"]);
    assert!(val.get("graph_truncated").is_none(), "{val}");
    let ready = fx.json(&["queue", "ready", "--where", REACHABLE]);
    assert_eq!(ready["total_ready"], 2, "{ready}");
    assert!(ready.get("graph_truncated").is_none(), "{ready}");
    let text = fx.rendered(&["query", "--where", REACHABLE], "text");
    assert!(!text.contains("graph_truncated"), "{text}");
}
