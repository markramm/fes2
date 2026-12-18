#![allow(clippy::unwrap_used)]

use fes2_engine::{discover_library, Engine};
use fes2_model::{
    CommitRequest, CreateRequest, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    MetaListRequest, OrientRequest, Outcome, QueueBoardRequest, QueueClaimRequest,
    QueueReadyRequest, QueueTransitionRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_software_kb(kb_dir: &Path, cache_dir: &Path, name: &str) -> Engine {
    let engine = Engine::new(kb_dir).with_cache_dir(cache_dir);
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.to_path_buf(),
            name: Some(name.to_owned()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    engine
}

fn create_with_fields(
    engine: &Engine,
    kb: Option<&str>,
    entry_type: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    engine
        .execute(Request::Create(CreateRequest {
            kb: kb.map(str::to_owned),
            entry_type: entry_type.to_owned(),
            id: Some(id.to_owned()),
            title: id.to_owned(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: body.to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

#[test]
fn orient_claim_returns_lease_on_profile_and_default_orient() {
    let tmp = TempDir::new().unwrap();
    let engine = init_software_kb(&tmp.path().join("kb"), &tmp.path().join("cache"), "sw");
    for id in ["task-default", "task-profile"] {
        create_with_fields(
            &engine,
            None,
            "backlog_item",
            id,
            BTreeMap::from([
                ("kind".into(), json!("feature")),
                ("status".into(), json!("accepted")),
            ]),
            "Body.",
        );
    }

    let Outcome::Orient(def_out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("task-default".into()),
            claim_worker: Some("worker-default".into()),
            claim_ttl_secs: Some(300),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let def_lease = def_out
        .lease
        .expect("default orient --claim must return lease");
    assert_eq!(def_lease.worker_id, "worker-default");
    assert_eq!(def_lease.id, "task-default");

    let Outcome::Orient(prof_out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("dev".into()),
            id: Some("task-profile".into()),
            claim_worker: Some("worker-profile".into()),
            claim_ttl_secs: Some(300),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let prof_lease = prof_out
        .lease
        .expect("profile orient --claim must return lease");
    assert_eq!(prof_lease.worker_id, "worker-profile");
    assert_eq!(prof_lease.id, "task-profile");
}

fn seed_budget_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: bud
relations:
  depends_on: { inverse: depended_on_by }
types:
  task:
    fields:
      status: { type: text }
      notes_blob: { type: text }
      depends_on: { type: ref_list, target_types: [task], inverse: depended_on_by }
orient_profiles:
  tight:
    budget_words: 15
    sections:
      - name: item
        source: entry
        id: "{id}"
      - name: deps
        source: refs
        follow: [depends_on]
        keep: [status]
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(kb_dir).with_cache_dir(cache_dir);
    for id in ["dep-1", "dep-2"] {
        create_with_fields(
            &engine,
            None,
            "task",
            id,
            BTreeMap::from([("status".into(), json!("open"))]),
            &format!("Dependency body for {id} with descriptive words."),
        );
    }
    let long_body = (0..80)
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let bulky_blob = (0..40)
        .map(|i| format!("blob{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    create_with_fields(
        &engine,
        None,
        "task",
        "focal-big",
        BTreeMap::from([
            ("status".into(), json!("open")),
            ("notes_blob".into(), json!(bulky_blob)),
            ("depends_on".into(), json!(["dep-1", "dep-2"])),
        ]),
        &long_body,
    );
    engine
}

#[test]
fn orient_default_enforces_budget_words_and_truncates_oversized_focal() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_budget_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("focal-big".into()),
            budget_words: Some(20),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = out.focal_entry.as_ref().unwrap();
    assert!(focal.body_truncated);
    assert!(focal.body.split_whitespace().count() <= 20);
    assert!(!focal.fields.contains_key("notes_blob"));
    assert!(focal.fields.contains_key("status"));
    assert_eq!(out.sections.get("outgoing_links").map_or(0, Vec::len), 0);
    assert!(!out.left_out.is_empty());
}

#[test]
fn orient_profile_truncates_oversized_focal_entry_into_left_out() {
    let tmp = TempDir::new().unwrap();
    let engine = seed_budget_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("tight".into()),
            id: Some("focal-big".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = out.focal_entry.as_ref().unwrap();
    assert!(focal.body_truncated);
    assert!(focal.body.split_whitespace().count() <= 15);
    assert!(!focal.fields.contains_key("notes_blob"));
    assert!(!out.left_out.is_empty());
}

#[test]
fn orient_overview_aggregates_epistemic_counts_across_kbs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache_dir = root.join("cache");
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"agg\"\n\n[kbs.kb1]\npath = \"kb1\"\n\n[kbs.kb2]\npath = \"kb2\"\n",
    )
    .unwrap();
    let bootstrap = Engine::new(root).with_cache_dir(&cache_dir);
    for (dir, name) in [(root.join("kb1"), "kb1"), (root.join("kb2"), "kb2")] {
        bootstrap
            .execute(Request::Init(InitRequest {
                dir,
                name: Some(name.into()),
                template: InitTemplate::Notes,
            }))
            .unwrap();
    }

    let engine = Engine::new(root).with_cache_dir(&cache_dir);
    create_with_fields(&engine, Some("kb1"), "claim", "c1", BTreeMap::new(), "C1.");
    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: Some("kb1".into()),
            id: "c1".into(),
            author: "tester".into(),
            kind: MetaKind::Verification,
            target: "entry".into(),
            quote: None,
            source_ref: Some("src-1".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "ok".into(),
        }))
        .unwrap();
    create_with_fields(&engine, Some("kb2"), "note", "n1", BTreeMap::new(), "N1.");

    let Outcome::Orient(overview) = engine
        .execute(Request::Orient(OrientRequest::default()))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(overview.epistemic_counts.get("verified").copied(), Some(1));
    assert_eq!(
        overview.epistemic_counts.get("unverified").copied(),
        Some(1)
    );
}

#[test]
fn queue_transition_records_work_log_when_reason_present() {
    let tmp = TempDir::new().unwrap();
    let engine = init_software_kb(&tmp.path().join("kb"), &tmp.path().join("cache"), "sw");
    create_with_fields(
        &engine,
        None,
        "backlog_item",
        "t-log",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
        ]),
        "Details.",
    );

    for (to, reason) in [
        ("in_progress", "  starting work on slice  "),
        ("review", "   "),
    ] {
        engine
            .execute(Request::QueueTransition(QueueTransitionRequest {
                kb: None,
                id: "t-log".into(),
                to_status: to.into(),
                worker_id: None,
                reason: Some(reason.into()),
                expect_hash: None,
                release_lease: false,
                force: false,
            }))
            .unwrap();
    }

    let Outcome::Meta(meta) = engine
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "t-log".into(),
            kind: Some(MetaKind::WorkLog),
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(meta.records.len(), 2);
    assert_eq!(
        meta.records[0].record.note,
        "accepted -> in_progress: starting work on slice"
    );
    assert_eq!(
        meta.records[0].record.data.get("transition"),
        Some(&json!({"from": "accepted", "to": "in_progress"}))
    );
    assert_eq!(
        meta.records[0].record.data.get("reason"),
        Some(&json!("starting work on slice"))
    );
    assert_eq!(meta.records[1].record.note, "in_progress -> review");
    assert_eq!(
        meta.records[1].record.data.get("transition"),
        Some(&json!({"from": "in_progress", "to": "review"}))
    );
    assert!(!meta.records[1].record.data.contains_key("reason"));
}

#[test]
fn queue_ready_withholds_items_with_unsettled_depends_on() {
    let tmp = TempDir::new().unwrap();
    let engine = init_software_kb(&tmp.path().join("kb"), &tmp.path().join("cache"), "sw");
    for (id, deps) in [
        ("dep-item", None),
        ("waiting-item", Some(json!(["dep-item"]))),
        ("ext-item", Some(json!(["nonexistent-external"]))),
    ] {
        let mut fields = BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
        ]);
        if let Some(d) = deps {
            fields.insert("depends_on".into(), d);
        }
        create_with_fields(&engine, None, "backlog_item", id, fields, "Body.");
    }

    let Outcome::QueueReady(r0) = engine
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 0,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    let ids0: Vec<&str> = r0.items.iter().map(|i| i.id.as_str()).collect();
    assert!(!ids0.contains(&"waiting-item"), "got {ids0:?}");
    assert!(ids0.contains(&"dep-item"), "got {ids0:?}");
    assert!(ids0.contains(&"ext-item"), "got {ids0:?}");

    engine
        .execute(Request::QueueTransition(QueueTransitionRequest {
            kb: None,
            id: "dep-item".into(),
            to_status: "done".into(),
            worker_id: None,
            reason: None,
            expect_hash: None,
            release_lease: false,
            force: false,
        }))
        .unwrap();

    let Outcome::QueueReady(r1) = engine
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 0,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert!(r1.items.iter().any(|i| i.id == "waiting-item"));
}

#[test]
fn queue_board_projects_kb_yaml_board_lanes() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: lanes
types:
  work:
    protocols:
      claimable:
        state: status
        board:
          lanes:
            - { name: Backlog, states: [proposed, planned] }
            - { name: Ready,   states: [accepted] }
            - { name: Active,  states: [in_progress], include_active_leases: true }
            - { name: Done,    states: [done] }
    state_machine:
      field: status
      initial: proposed
      settled: [done]
      states: [proposed, planned, accepted, in_progress, done]
    fields:
      status: { type: select, options: [proposed, planned, accepted, in_progress, done], default: proposed, required: true }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    for (id, status) in [
        ("w-prop", "proposed"),
        ("w-plan", "planned"),
        ("w-ready", "accepted"),
        ("w-leased", "accepted"),
    ] {
        create_with_fields(
            &engine,
            None,
            "work",
            id,
            BTreeMap::from([("status".into(), json!(status))]),
            "Work.",
        );
    }
    engine
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "w-leased".into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: Some(600),
            durable: false,
        }))
        .unwrap();

    let Outcome::QueueBoard(board) = engine
        .execute(Request::QueueBoard(QueueBoardRequest {
            include_settled: true,
            ..QueueBoardRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    let backlog: Vec<&str> = board.lanes["Backlog"]
        .iter()
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(backlog, vec!["w-plan", "w-prop"]);
    let ready: Vec<&str> = board.lanes["Ready"].iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ready, vec!["w-ready"]);
    let active: Vec<&str> = board.lanes["Active"]
        .iter()
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(active, vec!["w-leased"]);
    assert!(board.lanes.contains_key("Done"));
}

#[test]
fn init_adds_write_lock_to_gitignore_and_commit_dry_run_preserves_flag() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join(".gitignore"), "*.bak\n").unwrap();

    let engine = init_software_kb(&kb_dir, &tmp.path().join("cache"), "clean");
    let gi = std::fs::read_to_string(kb_dir.join(".gitignore")).unwrap();
    assert!(gi.lines().any(|l| l.trim() == "*.bak"));
    assert_eq!(
        gi.lines().filter(|l| l.trim() == ".kb/.write.lock").count(),
        1
    );

    create_with_fields(
        &engine,
        None,
        "note",
        "clean-note",
        BTreeMap::new(),
        "Clean.",
    );

    run_git(&repo, &["init"]);
    run_git(&repo, &["config", "user.name", "Test"]);
    run_git(&repo, &["config", "user.email", "test@local"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "initial"]);

    let status = run_git(&repo, &["status", "--porcelain"]);
    assert!(
        status.is_empty(),
        "expected clean git status, got: {status}"
    );

    let Outcome::Commit(commit_dry) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["clean-note".into()],
            message: "Noop dry run".into(),
            dry_run: true,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(commit_dry.dry_run);
    assert!(commit_dry.committed_paths.is_empty());
    assert!(commit_dry.commit_sha.is_none());
}

#[test]
fn discover_library_prefers_standalone_local_kb_over_unrelated_parent_toml() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache_dir = root.join("cache");
    let main_kb = root.join("main_kb");
    let standalone_kb = root.join("scratch").join("local_kb");
    let standalone_sub = standalone_kb.join("notes");
    std::fs::create_dir_all(&standalone_sub).unwrap();

    init_software_kb(&main_kb, &cache_dir, "main_kb");
    init_software_kb(&standalone_kb, &cache_dir, "local_kb");
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"parent-lib\"\n\n[kbs.main_kb]\npath = \"main_kb\"\n",
    )
    .unwrap();

    let standalone_ctx = discover_library(&standalone_kb, Some(&cache_dir)).unwrap();
    assert_eq!(standalone_ctx.library_name, "local-local_kb");
    assert_eq!(standalone_ctx.kb_names(), vec!["local_kb"]);

    let sub_ctx = discover_library(&standalone_sub, Some(&cache_dir)).unwrap();
    assert_eq!(sub_ctx.library_name, "local-local_kb");

    let main_ctx = discover_library(&main_kb, Some(&cache_dir)).unwrap();
    assert_eq!(main_ctx.library_name, "parent-lib");
    assert_eq!(main_ctx.kb_names(), vec!["main_kb"]);
}
