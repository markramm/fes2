#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, MetaAppendRequest, MetaKind, NeighborsRequest, Outcome, Principal,
    Request,
};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::mcp::handle_mcp_message;
use fes2_surfaces::render::render_outcome;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tempfile::TempDir;

const QUEUE_LEAF_KB_YAML: &str = r#"version: 2
name: workq
relations:
  subtask_of: { inverse: subtasks }
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: assignee
        priority: priority
        rank: rank
        dispatchable_states: [open, accepted]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: done
        exclude_id_prefixes: [umbrella-]
        exclude_assignees: [operator]
        exclude_fields:
          human_step: true
    state_machine:
      field: status
      initial: open
      states: [open, accepted, in_progress, review, done]
      settled: [done]
    fields:
      status: { type: select, options: [open, accepted, in_progress, review, done] }
      priority: { type: select, options: [critical, high, medium, low] }
      rank: { type: number }
      kind: { type: text }
      assignee: { type: text }
      owner: { type: text }
      human_step: { type: boolean }
      subtask_of: { type: ref, target_types: [task], inverse: subtasks }
      parent: { type: text }
"#;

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

fn seed_entry(
    eng: &Engine,
    kb: Option<&str>,
    entry_type: &str,
    id: &str,
    fields: &[(&str, Value)],
    body: &str,
) {
    let map: BTreeMap<String, Value> = fields
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    eng.execute(Request::Create(CreateRequest {
        kb: kb.map(str::to_owned),
        entry_type: entry_type.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: None,
        tags: Vec::new(),
        fields: map,
        body: body.to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn seed_queue_leaf_fixture(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), QUEUE_LEAF_KB_YAML).unwrap();
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    let open_crit = [("status", json!("open")), ("priority", json!("critical"))];
    let open_high = [("status", json!("open")), ("priority", json!("high"))];

    seed_entry(&eng, None, "task", "umbrella-q1", &open_crit, "Umbrella.");
    seed_entry(
        &eng,
        None,
        "task",
        "t-human-step",
        &[
            open_crit[0].clone(),
            open_crit[1].clone(),
            ("human_step", json!(true)),
        ],
        "Human step.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "t-owner-human",
        &[
            open_crit[0].clone(),
            open_crit[1].clone(),
            ("owner", json!("Operator")),
        ],
        "Owner fallback.",
    );
    seed_entry(&eng, None, "task", "epic-alpha", &open_crit, "Epic prefix.");
    seed_entry(
        &eng,
        None,
        "task",
        "goal-milestone",
        &[
            open_crit[0].clone(),
            open_crit[1].clone(),
            ("kind", json!("milestone")),
        ],
        "Milestone container.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "tracker-subtask-parent",
        &open_high,
        "Subtask parent.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "tracker-parent-field",
        &open_high,
        "Parent field target.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "spike-explore",
        &open_high,
        "Spike item.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "leaf-first",
        &[
            ("status", json!("open")),
            ("priority", json!("medium")),
            ("rank", json!(1)),
            ("subtask_of", json!("tracker-subtask-parent")),
        ],
        "Leaf subtask 1.",
    );
    seed_entry(
        &eng,
        None,
        "task",
        "leaf-second",
        &[
            ("status", json!("open")),
            ("priority", json!("medium")),
            ("rank", json!(2)),
            ("parent", json!("tracker-parent-field")),
        ],
        "Leaf subtask 2.",
    );
    eng
}

fn json_item_ids(raw: &str) -> Vec<String> {
    let parsed: Value = serde_json::from_str(raw).unwrap();
    parsed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn queue_ready_and_pull_next_support_declarative_exclusions_exclude_prefix_and_leaf_only() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let _eng = seed_queue_leaf_fixture(&kb_dir, &cache_dir);

    let (chk_code, chk_out, chk_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "check-ready", "t-owner-human", "--format", "text"],
    );
    assert_eq!(chk_code, 0, "stderr: {chk_err}");
    assert!(chk_out.contains("ready=false"), "{chk_out}");
    assert!(chk_out.contains("assignee 'Operator'"), "{chk_out}");

    let (code_def, out_def, err_def) =
        run_fes(&kb_dir, &cache_dir, &["queue", "ready", "--format", "json"]);
    assert_eq!(code_def, 0, "stderr: {err_def}");
    let def_ids = json_item_ids(&out_def);
    assert!(!def_ids.iter().any(|id| id == "umbrella-q1"));
    assert!(!def_ids.iter().any(|id| id == "t-human-step"));
    assert!(!def_ids.iter().any(|id| id == "t-owner-human"));
    assert!(def_ids.iter().any(|id| id == "epic-alpha"));
    assert!(def_ids.iter().any(|id| id == "goal-milestone"));
    assert!(def_ids.iter().any(|id| id == "tracker-subtask-parent"));
    assert!(def_ids.iter().any(|id| id == "tracker-parent-field"));

    let (code_leaf, out_leaf, err_leaf) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "ready",
            "--leaf-only",
            "--exclude-prefix",
            "spike-",
            "--format",
            "json",
        ],
    );
    assert_eq!(code_leaf, 0, "stderr: {err_leaf}");
    assert_eq!(json_item_ids(&out_leaf), vec!["leaf-first", "leaf-second"]);

    let (code_pull, out_pull, err_pull) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "pull-next",
            "--worker",
            "bot-1",
            "--leaf-only",
            "--exclude-prefix",
            "spike-",
            "--format",
            "json",
        ],
    );
    assert_eq!(code_pull, 0, "stderr: {err_pull}");
    let pull_json: Value = serde_json::from_str(&out_pull).unwrap();
    assert_eq!(pull_json["claimed"], true);
    assert_eq!(pull_json["item"]["id"], "leaf-first");
}

#[test]
fn mcp_queue_tools_keep_15_tools_and_support_leaf_only_and_exclude_prefixes() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = seed_queue_leaf_fixture(&kb_dir, &cache_dir);
    let mut sess = eng.open_session().unwrap();

    let tools_list = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &Principal::local("mcp-w"),
        r#"{"jsonrpc":"2.0","id":0,"method":"tools/list","params":{}}"#,
    )
    .response
    .unwrap();
    assert_eq!(tools_list["result"]["tools"].as_array().unwrap().len(), 15);

    let mcp_ready = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &Principal::local("mcp-w"),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"ready","leaf_only":true,"exclude_prefixes":["spike-"]}}}"#,
    )
    .response
    .unwrap();
    let ready_ids: Vec<&str> = mcp_ready["result"]["structuredContent"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ready_ids, vec!["leaf-first", "leaf-second"]);

    let mcp_pull = handle_mcp_message(
        &mut sess,
        &kb_dir,
        &Principal::local("mcp-w"),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"pull_next","worker_id":"mcp-w","leaf_only":true,"exclude_prefixes":["spike-"]}}}"#,
    )
    .response
    .unwrap();
    assert_eq!(
        mcp_pull["result"]["structuredContent"]["item"]["id"],
        "leaf-first"
    );
}

#[test]
fn queue_asks_emits_truncation_footer_and_supports_limit_zero() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = r#"version: 2
name: triage
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: assignee
    fields:
      status: { type: text }
      assignee: { type: text }
      ask_kind: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    for idx in 1..=7 {
        seed_entry(
            &eng,
            None,
            "task",
            &format!("ask-{idx:02}"),
            &[
                ("status", json!("open")),
                ("assignee", json!("operator")),
                ("ask_kind", json!("decision")),
            ],
            "Open ask.",
        );
    }

    let (code_trunc, out_trunc, err_trunc) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "asks", "--limit", "3", "--format", "text"],
    );
    assert_eq!(code_trunc, 0, "stderr: {err_trunc}");
    assert!(out_trunc.contains("asks: 7"), "{out_trunc}");
    assert!(
        out_trunc.contains("... (+4 more; pass --limit 0 for all)"),
        "expected truncation hint in:\n{out_trunc}"
    );

    let (code_all, out_all, err_all) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "asks", "--limit", "0", "--format", "text"],
    );
    assert_eq!(code_all, 0, "stderr: {err_all}");
    assert!(out_all.contains("asks: 7"), "{out_all}");
    assert!(out_all.contains("ask-07"), "{out_all}");
    assert!(
        !out_all.contains("pass --limit 0 for all"),
        "unexpected truncation footer when --limit 0:\n{out_all}"
    );
}

struct ReadOnlyKbAAuthorizer;

impl Authorizer for ReadOnlyKbAAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "restricted" => kb == "kb-a" && cap == Capability::Read,
            _ => false,
        }
    }
}

fn seed_multi_kb_neighbors_fixture(root: &Path, cache_dir: &Path) {
    for kb in ["kb-a", "kb-b", "kb-c"] {
        let dir = root.join(kb);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("kb.yaml"),
            format!("version: 2\nname: {kb}\ntypes:\n  note:\n    fields: {{}}\n"),
        )
        .unwrap();
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"multi\"\n\n[kbs.kb-a]\npath = \"kb-a\"\n\n[kbs.kb-b]\npath = \"kb-b\"\n\n[kbs.kb-c]\npath = \"kb-c\"\n",
    )
    .unwrap();
    let eng = Engine::new(root).with_cache_dir(cache_dir);
    seed_entry(&eng, Some("kb-b"), "note", "target-b", &[], "In kb-b.");
    seed_entry(&eng, Some("kb-b"), "note", "shared-id", &[], "In kb-b.");
    seed_entry(&eng, Some("kb-c"), "note", "shared-id", &[], "In kb-c.");
    seed_entry(
        &eng,
        Some("kb-a"),
        "note",
        "source-a",
        &[],
        "Links to [[target-b]], [[shared-id]], and [[truly-gone]].",
    );
}

#[test]
fn neighbors_hints_cross_kb_targets_and_respects_read_scope() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache_dir = root.join("cache");
    seed_multi_kb_neighbors_fixture(root, &cache_dir);

    let (code, txt, err) = run_fes(
        root,
        &cache_dir,
        &["neighbors", "kb-a:source-a", "--format", "text"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        txt.contains("kb-a:target-b [missing in kb-a; exists in kb-b]"),
        "{txt}"
    );
    assert!(
        txt.contains("kb-a:shared-id [missing in kb-a; exists in kb-b, kb-c]"),
        "{txt}"
    );
    assert!(txt.contains("kb-a:truly-gone [missing]"), "{txt}");

    let (j_code, j_out, _) = run_fes(
        root,
        &cache_dir,
        &["neighbors", "kb-a:source-a", "--format", "json"],
    );
    assert_eq!(j_code, 0);
    let parsed: Value = serde_json::from_str(&j_out).unwrap();
    let edges = parsed["edges"].as_array().unwrap();
    assert_eq!(
        edges.iter().find(|e| e["id"] == "target-b").unwrap()["candidate_kbs"],
        json!(["kb-b"])
    );
    assert_eq!(
        edges.iter().find(|e| e["id"] == "shared-id").unwrap()["candidate_kbs"],
        json!(["kb-b", "kb-c"])
    );
    assert!(edges
        .iter()
        .find(|e| e["id"] == "truly-gone")
        .unwrap()
        .get("candidate_kbs")
        .is_none());

    let auth: Arc<dyn Authorizer> = Arc::new(ReadOnlyKbAAuthorizer);
    let scoped_eng = Engine::new(root)
        .with_cache_dir(&cache_dir)
        .with_authorizer(auth);
    let out = scoped_eng
        .execute_as(
            &Principal::token("restricted"),
            Request::Neighbors(NeighborsRequest {
                kb: Some("kb-a".to_owned()),
                id: "source-a".to_owned(),
                depth: Some(1),
                direction: None,
                relations: Vec::new(),
                limit: None,
            }),
        )
        .unwrap();
    let Outcome::Neighbors(ref nb) = out else {
        panic!("expected Neighbors outcome");
    };
    assert!(nb.edges.iter().all(|e| e.candidate_kbs.is_empty()));
    let rendered = render_outcome(&out, OutputFormat::Text);
    assert!(
        !rendered.contains("kb-b") && !rendered.contains("kb-c"),
        "{rendered}"
    );
    assert!(rendered.contains("kb-a:target-b [missing]"), "{rendered}");
}

#[test]
fn timeline_supports_epistemic_filter_parity() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: chrono\ntypes:\n  event:\n    fields:\n      date: { type: date }\n",
    )
    .unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    seed_entry(
        &eng,
        None,
        "event",
        "ev-verified",
        &[("date", json!("2026-12-05"))],
        "Verified.",
    );
    seed_entry(
        &eng,
        None,
        "event",
        "ev-unverified",
        &[("date", json!("2026-12-10"))],
        "Unverified.",
    );
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "ev-verified".to_owned(),
        author: "verifier".to_owned(),
        kind: MetaKind::Verification,
        target: "entry".to_owned(),
        quote: None,
        source_ref: Some("https://example.org/primary-record".to_owned()),
        scope: None,
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([("source_tier".to_owned(), json!("1A"))]),
        note: "Confirmed against primary record.".to_owned(),
    }))
    .unwrap();

    let (code, out, err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "timeline",
            "2026-12-01..2026-12-16",
            "--epistemic",
            "verified",
            "--format",
            "json",
        ],
    );
    assert_eq!(code, 0, "stderr: {err}");
    let parsed: Value = serde_json::from_str(&out).unwrap();
    let hits = parsed["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "hits={hits:?}");
    assert_eq!(hits[0]["id"], "ev-verified");
    assert_eq!(hits[0]["epistemic_state"], "verified");
}
