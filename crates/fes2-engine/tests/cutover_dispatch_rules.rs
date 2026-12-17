#![allow(clippy::unwrap_used)]

use chrono::{Duration, Utc};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, OrientRequest, Outcome, QueueCheckReadyRequest, QueueClaimRequest,
    QueuePullNextRequest, QueueReadyRequest, QueueRetestDueRequest, Request,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const DISPATCH_RULES_KB_YAML: &str = r#"version: 2
name: research_dispatch
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        priority: priority
        rank: rank
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        dispatchable_states: [open, accepted]
        claimed_state: in_progress
        release_state: open
        exclude_id_prefixes: ["epic-"]
        exclude_types: ["epic"]
        exclude_assignees: ["alice", "conductor:*", "*-conductor:*"]
        exclude_if_present: ["parked_awaiting", "human_step"]
        exclude_blocked: true
    state_machine:
      field: status
      initial: open
      settled: [done, closed, verified, cancelled]
      states: [open, accepted, in_progress, review, done, closed, verified, cancelled]
    fields:
      status: { type: select, options: [open, accepted, in_progress, review, done, closed, verified, cancelled], default: open, required: true }
      priority: { type: select, options: [critical, high, medium, low], default: medium }
      rank: { type: number }
      kind: { type: text }
      assignee: { type: text }
      parked_awaiting: { type: text }
      human_step: { type: text }
      retest_after: { type: text }
      blocked_by: { type: ref_list, target_types: [task, epic] }
  epic:
    default_path: "epics/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        dispatchable_states: [open, accepted]
        exclude_types: ["epic"]
        exclude_assignees: ["alice", "conductor:*", "*-conductor:*"]
        exclude_if_present: ["parked_awaiting", "human_step"]
        exclude_blocked: true
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, accepted, in_progress, done, closed]
    fields:
      status: { type: select, options: [open, accepted, in_progress, done, closed], default: open, required: true }
      assignee: { type: text }
      parked_awaiting: { type: text }
      retest_after: { type: text }
      blocked_by: { type: ref_list, target_types: [task, epic] }
"#;

fn setup_kb() -> (TempDir, std::path::PathBuf, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(kb_dir.join("tasks")).unwrap();
    std::fs::create_dir_all(kb_dir.join("epics")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), DISPATCH_RULES_KB_YAML).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    (tmp, kb_dir, eng)
}

fn seed(eng: &Engine, etype: &str, id: &str, kv: &[(&str, Value)]) {
    let mut fields = BTreeMap::from([("status".to_owned(), json!("open"))]);
    for (k, v) in kv {
        fields.insert((*k).to_owned(), v.clone());
    }
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: etype.into(),
        id: Some(id.into()),
        title: format!("Entry {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: format!("Body for {id}."),
        dry_run: false,
    }))
    .unwrap();
}

fn write_raw_task(kb_dir: &Path, id: &str, extra_frontmatter: &str) {
    let md = format!(
        "---\nid: {id}\ntitle: Entry {id}\ntype: task\nstatus: open\n{extra_frontmatter}---\n\nBody.\n"
    );
    std::fs::write(kb_dir.join("tasks").join(format!("{id}.md")), md).unwrap();
}

fn ready_ids(eng: &Engine) -> Vec<String> {
    let out = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 100,
            ..QueueReadyRequest::default()
        }))
        .unwrap();
    let r = if let Outcome::QueueReady(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    r.items.into_iter().map(|i| i.id).collect()
}

fn retest_due_ids(eng: &Engine, undated: bool) -> Vec<String> {
    let out = eng
        .execute(Request::QueueRetestDue(QueueRetestDueRequest {
            kb: None,
            undated,
            limit: 100,
        }))
        .unwrap();
    let r = if let Outcome::QueueRetestDue(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    r.items.into_iter().map(|i| i.item.id).collect()
}

fn seed_ready_mix(eng: &Engine, kb_dir: &Path) {
    seed(eng, "task", "b-done", &[("status", json!("done"))]);
    seed(eng, "task", "b-verified", &[("status", json!("verified"))]);
    seed(eng, "task", "b-open", &[("status", json!("in_progress"))]);

    seed(
        eng,
        "task",
        "t-clean-1",
        &[("priority", json!("high")), ("rank", json!(1))],
    );
    seed(
        eng,
        "task",
        "t-clean-2",
        &[
            ("priority", json!("medium")),
            ("rank", json!(2)),
            ("assignee", json!("worker-pool")),
        ],
    );
    seed(
        eng,
        "task",
        "t-resolved-blocker",
        &[
            ("priority", json!("medium")),
            ("rank", json!(3)),
            ("blocked_by", json!(["b-done", "b-verified"])),
        ],
    );
    write_raw_task(
        kb_dir,
        "t-human-step-false",
        "priority: low\nrank: 4\nhuman_step: false\n",
    );
    write_raw_task(
        kb_dir,
        "t-human-step-null",
        "priority: low\nrank: 5\nhuman_step: null\n",
    );
    write_raw_task(
        kb_dir,
        "t-human-step-empty",
        "priority: low\nrank: 6\nhuman_step: \"   \"\n",
    );

    let crit = ("priority", json!("critical"));
    seed(eng, "task", "epic-umbrella", std::slice::from_ref(&crit));
    seed(eng, "epic", "ep-roadmap", &[]);
    seed(
        eng,
        "task",
        "t-kind-epic",
        &[crit.clone(), ("kind", json!("epic"))],
    );
    seed(
        eng,
        "task",
        "t-alice",
        &[crit.clone(), ("assignee", json!("Alice"))],
    );
    seed(
        eng,
        "task",
        "t-cond-auto",
        &[crit.clone(), ("assignee", json!("conductor:auto"))],
    );
    seed(
        eng,
        "task",
        "t-res-cond",
        &[crit.clone(), ("assignee", json!("research-conductor:epic"))],
    );
    seed(
        eng,
        "task",
        "t-parked",
        &[crit.clone(), ("parked_awaiting", json!("client reply"))],
    );
    seed(
        eng,
        "task",
        "t-human-str",
        &[crit.clone(), ("human_step", json!("approve draft"))],
    );
    write_raw_task(
        kb_dir,
        "t-human-bool-true",
        "priority: critical\nhuman_step: true\n",
    );
    seed(
        eng,
        "task",
        "t-blocked-open",
        &[crit.clone(), ("blocked_by", json!(["b-open"]))],
    );
    seed(
        eng,
        "task",
        "t-blocked-missing",
        &[crit, ("blocked_by", json!(["does-not-exist"]))],
    );
}

fn seed_retest_mix(eng: &Engine, kb_dir: &Path, due_date: &str, future_date: &str) {
    let due = ("retest_after", json!(due_date));
    seed(eng, "task", "r-due-clean", std::slice::from_ref(&due));
    seed(
        eng,
        "task",
        "r-due-resolved",
        &[due.clone(), ("blocked_by", json!(["b-done"]))],
    );
    write_raw_task(
        kb_dir,
        "r-due-human-false",
        &format!("retest_after: \"{due_date}\"\nhuman_step: false\n"),
    );

    seed(eng, "task", "epic-due", std::slice::from_ref(&due));
    seed(eng, "epic", "ep-due", std::slice::from_ref(&due));
    seed(
        eng,
        "task",
        "r-due-alice",
        &[due.clone(), ("assignee", json!("alice"))],
    );
    seed(
        eng,
        "task",
        "r-due-cond",
        &[due.clone(), ("assignee", json!("conductor:sweep"))],
    );
    seed(
        eng,
        "task",
        "r-due-res-cond",
        &[due.clone(), ("assignee", json!("research-conductor:epic"))],
    );
    seed(
        eng,
        "task",
        "r-due-parked",
        &[due.clone(), ("parked_awaiting", json!("waiting"))],
    );
    seed(
        eng,
        "task",
        "r-due-human-str",
        &[due.clone(), ("human_step", json!("manual verify"))],
    );
    write_raw_task(
        kb_dir,
        "r-due-human-true",
        &format!("retest_after: \"{due_date}\"\nhuman_step: true\n"),
    );
    seed(
        eng,
        "task",
        "r-due-blocked-open",
        &[due.clone(), ("blocked_by", json!(["b-open"]))],
    );
    seed(
        eng,
        "task",
        "r-due-blocked-missing",
        &[due, ("blocked_by", json!(["ghost-dep"]))],
    );
    seed(
        eng,
        "task",
        "r-future",
        &[("retest_after", json!(future_date))],
    );
}

fn assert_excluded_on_check_claim_and_orient(eng: &Engine) {
    for (id, expected_substr) in [
        ("epic-umbrella", "id prefix 'epic-'"),
        ("ep-roadmap", "type 'epic'"),
        ("t-kind-epic", "kind 'epic'"),
        ("t-alice", "assignee 'Alice'"),
        ("t-cond-auto", "assignee 'conductor:auto'"),
        ("t-res-cond", "assignee 'research-conductor:epic'"),
        ("t-human-str", "field 'human_step' is present"),
        ("t-human-bool-true", "field 'human_step' is present"),
    ] {
        let out = eng
            .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
                kb: None,
                id: id.into(),
            }))
            .unwrap();
        let chk = if let Outcome::QueueCheckReady(v) = out {
            Some(v)
        } else {
            None
        }
        .unwrap();
        assert!(!chk.ready, "{id} must not be ready");
        assert!(
            chk.reasons.iter().any(|r| r.contains(expected_substr)),
            "id={id} expected '{expected_substr}' in {:?}",
            chk.reasons
        );

        let claim_err = eng
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: id.into(),
                worker_id: "w-x".into(),
                run_id: None,
                ttl_secs: Some(300),
                durable: false,
            }))
            .unwrap_err();
        assert_eq!(claim_err.code, ErrorCode::ValidationFailed, "claim {id}");

        let orient_err = eng
            .execute(Request::Orient(OrientRequest {
                id: Some(id.into()),
                claim_worker: Some("w-x".into()),
                ..OrientRequest::default()
            }))
            .unwrap_err();
        assert_eq!(orient_err.code, ErrorCode::ValidationFailed, "orient {id}");
    }
}

#[test]
fn declarative_dispatch_rules_apply_consistently_to_ready_retest_due_pull_next_and_claim() {
    let (_tmp, kb_dir, eng) = setup_kb();
    let today = Utc::now().date_naive();
    let due_date = (today - Duration::days(3)).format("%Y-%m-%d").to_string();
    let future_date = (today + Duration::days(10)).format("%Y-%m-%d").to_string();

    seed_ready_mix(&eng, &kb_dir);
    seed_retest_mix(&eng, &kb_dir, &due_date, &future_date);

    let mut got_ready = ready_ids(&eng);
    got_ready.sort();
    let mut expected_ready = vec![
        "r-due-clean",
        "r-due-human-false",
        "r-due-resolved",
        "t-clean-1",
        "t-clean-2",
        "t-human-step-empty",
        "t-human-step-false",
        "t-human-step-null",
        "t-resolved-blocker",
    ];
    expected_ready.sort();
    assert_eq!(got_ready, expected_ready);

    let mut got_due = retest_due_ids(&eng, false);
    got_due.sort();
    assert_eq!(
        got_due,
        vec!["r-due-clean", "r-due-human-false", "r-due-resolved"]
    );
    assert_eq!(retest_due_ids(&eng, true), vec!["t-parked"]);

    let pull_out = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            worker_id: Some("w-dispatch".into()),
            ..QueuePullNextRequest::default()
        }))
        .unwrap();
    let pulled = if let Outcome::QueuePullNext(v) = pull_out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert!(pulled.claimed);
    assert_eq!(pulled.item.unwrap().id, "t-clean-1");

    assert_excluded_on_check_claim_and_orient(&eng);
}
