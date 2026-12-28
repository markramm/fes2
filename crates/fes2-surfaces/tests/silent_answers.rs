//! Replies that used to be wrong or incomplete without saying so: a protocol binding that indexes
//! nothing, an inline `field:value` filter searched as text, a claim other machines cannot see,
//! lint warnings that bury errors, and entry files left out because they do not parse.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::{run_fes, run_fes_json};
use fes2_engine::Engine;
use fes2_model::Principal;
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Fixture {
    _tmp: TempDir,
    kb: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new(kb_yaml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let (kb, cache) = (tmp.path().join("demo"), tmp.path().join("cache"));
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(kb.join("kb.yaml"), kb_yaml).unwrap();
        Self {
            _tmp: tmp,
            kb,
            cache,
        }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.kb.join(name), text).unwrap();
    }

    fn json_with(&self, cache: &Path, args: &[&str]) -> Value {
        let (code, val, err) = run_fes_json(&self.kb, cache, args);
        assert_eq!(code, 0, "{args:?}: {err} {val}");
        val
    }

    fn json(&self, args: &[&str]) -> Value {
        self.json_with(&self.cache, args)
    }

    fn text(&self, args: &[&str]) -> String {
        let mut all = args.to_vec();
        all.extend(["--format", "text"]);
        run_fes(&self.kb, &self.cache, &all).1
    }

    /// `lint` exits 5 when it finds errors, so only the reply is returned.
    fn lint(&self, args: &[&str]) -> Value {
        let mut all = vec!["lint"];
        all.extend(args);
        run_fes_json(&self.kb, &self.cache, &all).1
    }

    fn add_git_remote(&self) {
        let git = self.kb.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(
            git.join("config"),
            "[remote \"origin\"]\n\turl = https://example.com/x.git\n",
        )
        .unwrap();
    }
}

fn strings(list: &Value) -> Vec<&str> {
    list.as_array()
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

// --- list-of-object protocol bindings -----------------------------------------------------------

fn figures_kb(binding: &str) -> Fixture {
    let fx = Fixture::new(&format!(
        "version: 2\nname: demo\ntypes:\n  event:\n    fields:\n      claims: {{ type: list }}\n      \
         cost: {{ type: number }}\n    protocols:\n      quantifiable: {binding}\n"
    ));
    fx.write(
        "e1.md",
        "---\nid: e1\ntitle: E\ntype: event\ncost: 7\nclaims:\n  - { type: figure, value: 5 }\n---\nx\n",
    );
    fx
}

#[test]
fn lint_reports_a_quantity_list_key_that_indexes_nothing() {
    for (binding, key) in [
        ("{ figures: claims }", "figures"),
        ("{ entries: claims }", "entries"),
        ("{ slots: claims }", "slots"),
        ("{ entries: { cost: { value: cost } } }", "entries"),
        ("{ entries: [ { value: cost }, claims ] }", "entries"),
    ] {
        let fx = figures_kb(binding);
        let lint = fx.lint(&[]);
        assert_eq!(lint["error_count"], 1, "{binding}: {lint}");
        let finding = &lint["findings"][0];
        assert_eq!(finding["path"], "kb.yaml");
        assert_eq!(finding["rule"], "schema_validation");
        let msg = finding["message"].as_str().unwrap();
        assert!(msg.contains(&format!("quantifiable.{key}")), "{msg}");
        let hint = finding["hint"].as_str().unwrap();
        assert!(hint.contains("each:"), "{hint}");
    }
}

#[test]
fn supported_quantity_bindings_stay_clean_and_index() {
    for binding in [
        "{ each: claims, value: value }",
        "{ entries: [ { each: claims, value: value } ] }",
        "{ figures: [ { slot: cost, value: cost } ] }",
        "{ value: cost }",
    ] {
        let fx = figures_kb(binding);
        assert_eq!(fx.lint(&[])["error_count"], 0, "{binding}");
        let hits = fx.json(&["query", "--where", "quantifiable.value>=1"]);
        assert_eq!(hits["total"], 1, "{binding}");
    }
}

// --- inline field:value filters -----------------------------------------------------------------

fn filter_kb() -> Fixture {
    let fx = Fixture::new(
        "version: 2\nname: demo\ntypes:\n  task:\n    fields:\n      status: { type: text }\n      \
         demo: { type: text }\n      http: { type: text }\n",
    );
    for (id, status) in [("a", "open"), ("b", "done")] {
        fx.write(
            &format!("{id}.md"),
            &format!("---\nid: {id}\ntitle: T {id}\ntype: task\nstatus: {status}\n---\nx\n"),
        );
    }
    fx
}

#[test]
fn an_inline_filter_is_reported_with_the_flag_that_would_apply_it() {
    let fx = filter_kb();
    let val = fx.json(&["query", "type:task status:open tags:x"]);
    let notes = strings(&val["filters_dropped"]);
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[0].starts_with("type:task ") && notes[0].contains("`-t task`"));
    assert!(notes[0].contains("`entry_type`"), "{}", notes[0]);
    assert!(notes[1].starts_with("status:open ") && notes[1].contains("`--where status=open`"));
    assert!(notes[2].starts_with("tags:x ") && notes[2].contains("`--tag x`"));
    assert!(fx
        .text(&["query", "type:task"])
        .contains("filters_dropped: type:task"));
    let agent = run_fes(
        &fx.kb,
        &fx.cache,
        &["query", "type:task", "--format", "agent"],
    )
    .1;
    assert!(agent.contains("filter_dropped: type:task"), "{agent}");

    let quoted = fx.json(&["query", "status:\"in progress\""]);
    let notes = strings(&quoted["filters_dropped"]);
    assert!(
        notes[0].contains("`--where 'status=in progress'`"),
        "{notes:?}"
    );
}

#[test]
fn text_with_colons_that_is_not_a_filter_gets_no_note() {
    let fx = filter_kb();
    for text in [
        "\"type:task\"",
        "\"see status:open here\"",
        "http://example.com/a",
        "demo:a",
        "[[demo:a]]",
        "note: later",
        "status: open",
        "status::open",
        "unknown:thing",
        "12:30",
        "plain words",
    ] {
        let val = fx.json(&["query", text]);
        assert_eq!(strings(&val["filters_dropped"]), [""; 0], "{text}");
    }
    // The real filter is applied, so there is nothing to report.
    let val = fx.json(&["query", "-t", "task", "--where", "status=open"]);
    assert_eq!(val["total"], 1);
    assert_eq!(strings(&val["filters_dropped"]), [""; 0]);
}

#[test]
fn a_field_used_only_in_frontmatter_counts_as_a_filter() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("notes"), tmp.path().join("cache"));
    std::fs::create_dir_all(&kb).unwrap();
    std::fs::write(kb.join("a.md"), "---\ntitle: A\nstage: beta\n---\nx\n").unwrap();
    let (code, val, err) = run_fes_json(&kb, &cache, &["query", "stage:beta"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(strings(&val["filters_dropped"]).len(), 1, "{val}");
}

/// Returns the text and the structured reply of one MCP tool call.
fn mcp(fx: &Fixture, tool: &str, args: &Value) -> (String, Value) {
    let mut sess = Engine::new(&fx.kb)
        .with_cache_dir(&fx.cache)
        .open_standalone_session()
        .unwrap();
    let raw = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": args}})
    .to_string();
    let reply = handle_mcp_message(&mut sess, &fx.kb, &Principal::local("t"), &raw)
        .response
        .unwrap();
    let res = &reply["result"];
    assert_eq!(res["isError"], false, "{reply}");
    let text = res["content"][0]["text"].as_str().unwrap().to_owned();
    (text, res["structuredContent"].clone())
}

#[test]
fn mcp_query_reports_an_inline_filter_too() {
    let (text, sc) = mcp(&filter_kb(), "kb_query", &json!({"text": "status:open"}));
    assert_eq!(strings(&sc["filters_dropped"]).len(), 1, "{sc}");
    assert!(text.contains("status:open (searched as text"), "{text}");
}

// --- lease scope --------------------------------------------------------------------------------

fn queue_kb(write_through: bool) -> Fixture {
    let fx = Fixture::new(&format!(
        "version: 2\nname: demo\ntypes:\n  task:\n    fields:\n      status: {{ type: select, \
         options: [accepted, in_progress, done], default: accepted }}\n      assignee: {{ type: text }}\n    \
         protocols:\n      claimable: {{ state: status, assignee: assignee, write_through: {write_through} }}\n"
    ));
    for id in ["t1", "t2", "t3"] {
        fx.write(
            &format!("{id}.md"),
            &format!("---\nid: {id}\ntitle: T {id}\ntype: task\nstatus: accepted\n---\nx\n"),
        );
    }
    fx
}

const LOCAL: &str = "local_cache";

#[test]
fn every_claim_reply_says_where_the_lease_lives() {
    let fx = queue_kb(false);
    let claim = fx.json(&["queue", "claim", "t1", "--worker", "w"]);
    assert_eq!(claim["lease"]["scope"], LOCAL);
    let pull = fx.json(&["queue", "pull-next", "--worker", "w"]);
    assert_eq!(pull["lease"]["scope"], LOCAL);
    assert_eq!(pull["item"]["lease"]["scope"], LOCAL);
    let orient = fx.json(&["orient", "t3", "--claim", "w"]);
    assert_eq!(orient["lease"]["scope"], LOCAL);
    let board = fx.json(&["queue", "board"]);
    let leases = board["active_leases"].as_array().unwrap();
    assert_eq!(leases.len(), 3);
    assert!(leases.iter().all(|l| l["scope"] == LOCAL), "{board}");
    for args in [
        &["queue", "claim", "t1", "--worker", "w"][..],
        &["queue", "board"],
        &["orient", "t3", "--claim", "w"],
    ] {
        let text = fx.text(args);
        assert!(text.contains("this machine only"), "{args:?}: {text}");
    }
}

#[test]
fn a_durable_claim_says_it_is_on_disk() {
    let fx = queue_kb(false);
    fx.add_git_remote();
    let claim = fx.json(&["queue", "claim", "t1", "--worker", "w", "--durable"]);
    assert_eq!(claim["lease"]["scope"], "durable");
    assert!(claim.get("warnings").is_none(), "{claim}");
    let board = fx.json(&["queue", "board"]);
    assert_eq!(board["active_leases"][0]["scope"], "durable");
    assert!(board.get("warnings").is_none(), "{board}");
    assert!(fx.text(&["queue", "board"]).contains("durable: on disk"));

    let fx = queue_kb(true);
    fx.add_git_remote();
    let pull = fx.json(&["queue", "pull-next", "--worker", "w"]);
    assert_eq!(pull["lease"]["scope"], "durable");
    assert!(pull.get("warnings").is_none(), "{pull}");
}

#[test]
fn two_lease_stores_both_claim_with_a_warning_and_a_durable_claim_is_refused() {
    let fx = queue_kb(false);
    fx.add_git_remote();
    let other = fx.cache.with_file_name("other-cache");
    for (cache, worker) in [(&fx.cache, "mac"), (&other, "cloud")] {
        let claim = fx.json_with(cache, &["queue", "claim", "t1", "--worker", worker]);
        let warnings = strings(&claim["warnings"]);
        assert_eq!(warnings.len(), 1, "{claim}");
        assert!(warnings[0].contains("other machines"), "{warnings:?}");
        assert!(warnings[0].contains("durable"), "{warnings:?}");
        assert!(!warnings[0].contains("daemon"), "{warnings:?}");
    }
    fx.json(&["queue", "claim", "t2", "--worker", "mac"]);
    let board = fx.json(&["queue", "board"]);
    assert_eq!(
        strings(&board["warnings"]).len(),
        1,
        "once per reply: {board}"
    );
    assert!(fx.text(&["queue", "board"]).contains("warning: "));

    fx.json(&["queue", "claim", "t3", "--worker", "mac", "--durable"]);
    let args = ["queue", "claim", "t3", "--worker", "cloud"];
    let (code, val, _) = run_fes_json(&fx.kb, &other, &args);
    assert_ne!(code, 0, "{val}");
}

#[test]
fn no_warning_without_a_git_remote_and_mcp_replies_match() {
    let fx = queue_kb(false);
    let claim = fx.json(&["queue", "claim", "t1", "--worker", "w"]);
    assert!(claim.get("warnings").is_none(), "{claim}");
    let board = fx.json(&["queue", "board"]);
    assert!(board.get("warnings").is_none(), "{board}");
    fx.add_git_remote();
    let (text, sc) = mcp(&fx, "queue_inspect", &json!({"action": "board"}));
    assert_eq!(strings(&sc["warnings"]).len(), 1, "{sc}");
    assert!(text.contains("other machines"), "{text}");
}

// --- grouped undeclared-field warnings ----------------------------------------------------------

/// 60 entries with two undeclared fields each, one entry with a third, and one broken link.
fn foreign_kb() -> Fixture {
    let fx = Fixture::new("name: demo\ntypes:\n  note:\n    fields: {}\n");
    for i in 0..60 {
        fx.write(
            &format!("n{i:02}.md"),
            &format!("---\nid: n{i:02}\ntitle: N\ntype: note\nowner: me\narea: x\n---\nx\n"),
        );
    }
    fx.write(
        "z.md",
        "---\nid: z\ntitle: Z\ntype: note\nrare: 1\n---\nSee [[gone]].\n",
    );
    fx
}

#[test]
fn undeclared_fields_are_one_finding_per_type_and_field_after_the_errors() {
    let fx = foreign_kb();
    let lint = fx.lint(&[]);
    assert_eq!(
        (&lint["error_count"], &lint["warning_count"]),
        (&json!(1), &json!(3))
    );
    let findings = lint["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 4);
    assert_eq!(findings[0]["severity"], "error");
    let owner = findings
        .iter()
        .find(|f| f["message"].as_str().unwrap().contains("'owner'"))
        .unwrap();
    assert_eq!(owner["count"], 60);
    assert_eq!(strings(&owner["examples"]), ["n00", "n01", "n02"]);
    assert_eq!(
        (&owner["path"], &owner["id"]),
        (&json!("kb.yaml"), &Value::Null)
    );
    // A field used once still points at its entry.
    let rare = findings
        .iter()
        .find(|f| f["id"] == "z" && f["severity"] == "warning");
    assert_eq!(rare.unwrap()["path"], "z.md");
    assert!(rare.unwrap().get("count").is_none());

    let text = fx.text(&["lint"]);
    assert!(
        text.contains("60 entries") && text.contains("--ungrouped"),
        "{text}"
    );
}

#[test]
fn ungrouped_lists_every_entry_and_mcp_agrees() {
    let fx = foreign_kb();
    let lint = fx.lint(&["--ungrouped"]);
    assert_eq!(lint["warning_count"], 121);
    assert_eq!(lint["findings"].as_array().unwrap().len(), 122);
    assert_eq!(lint["findings"][0]["severity"], "error");

    let (text, sc) = mcp(&fx, "kb_lint", &json!({}));
    assert_eq!(sc["warning_count"], 3);
    assert!(text.contains("60 entries"), "{text}");
    let (_, sc) = mcp(&fx, "kb_lint", &json!({"ungrouped": true}));
    assert_eq!(sc["warning_count"], 121);
}

// --- entry files that do not parse ----------------------------------------------------------------

/// An unquoted colon in `title` is a YAML error, so the index has no row for `dj.md`.
fn unreadable_file_kb() -> Fixture {
    let fx = Fixture::new(
        "version: 2\nname: demo\ntypes:\n  task:\n    fields:\n      \
         status: { type: select, options: [todo, done] }\n    protocols:\n      claimable:\n        \
         state: status\n        dispatchable_states: [todo]\n",
    );
    fx.write(
        "ice.md",
        "---\nid: ice\ntype: task\ntitle: Buy ice\nstatus: todo\n---\nparty\n",
    );
    fx.write(
        "dj.md",
        "---\nid: dj\ntype: task\ntitle: Call the DJ: ask price\nstatus: todo\n---\nparty\n",
    );
    fx
}

#[test]
fn ready_and_query_name_a_file_they_could_not_read() {
    let fx = unreadable_file_kb();
    let ready = fx.json(&["queue", "ready"]);
    assert_eq!(ready["total_ready"], 1, "{ready}");
    assert_eq!(strings(&ready["skipped_files"]), ["demo:dj.md"], "{ready}");
    let query = fx.json(&["query", "party"]);
    assert_eq!(query["total"], 1, "{query}");
    assert_eq!(strings(&query["skipped_files"]), ["demo:dj.md"], "{query}");

    for args in [&["queue", "ready"][..], &["query", "party"][..]] {
        let text = fx.text(args);
        assert!(
            text.contains("skipped 1 unreadable file: demo:dj.md"),
            "{text}"
        );
    }
    let (text, sc) = mcp(&fx, "kb_query", &json!({"text": "party"}));
    assert_eq!(strings(&sc["skipped_files"]), ["demo:dj.md"], "{sc}");
    assert!(text.contains("demo:dj.md"), "{text}");

    // Once the title is quoted, the task is back and nothing is reported.
    fx.write(
        "dj.md",
        "---\nid: dj\ntype: task\ntitle: \"Call the DJ: ask price\"\nstatus: todo\n---\nparty\n",
    );
    let ready = fx.json(&["queue", "ready"]);
    assert_eq!(ready["total_ready"], 2, "{ready}");
    assert!(ready.get("skipped_files").is_none(), "{ready}");
}
