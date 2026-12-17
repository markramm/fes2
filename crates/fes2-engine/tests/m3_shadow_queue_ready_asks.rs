#![allow(clippy::unwrap_used)]

use chrono::{Duration, Utc};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, Outcome, QueueAsksOutcome, QueueAsksRequest, QueueBoardRequest,
    QueueCheckReadyOutcome, QueueCheckReadyRequest, QueueClaimRequest, QueueOldestRequest,
    QueuePullNextRequest, QueueReadyOutcome, QueueReadyRequest, Request,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use tempfile::TempDir;

const EXCLUSIONS_KB_YAML: &str = r#"version: 2
name: shadow_ops
types:
  task:
    folder: tasks
    protocols:
      claimable:
        state: status
        assignee: assignee
        priority: priority
        rank: rank
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        dispatchable_states: [open, accepted]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: done
        exclude_id_prefixes: [epic-, container-]
        exclude_assignees: [human, operator]
        exclude_fields:
          kind: [epic, container]
          human_only: [true]
          manual: true
          tags: [human-gated]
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
      human_only: { type: boolean }
      manual: { type: boolean }
      parked_awaiting: { type: text }
      retest_after: { type: text }
      ask_kind: { type: text }
      park_until: { type: text }
      ask: { type: object }
"#;

const TRIAGE_CUSTOM_ASK_KB_YAML: &str = r#"version: 2
name: triage_custom
types:
  triage_item:
    folder: items
    protocols:
      claimable:
        state: status
        assignee: owner
        dispatchable_states: [open]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: closed
        ask_fields:
          for: owner
          kind: category
          park_until: snooze_until
    state_machine:
      field: status
      initial: open
      states: [open, in_progress, review, closed]
      settled: [closed]
    fields:
      status: { type: select, options: [open, in_progress, review, closed] }
      owner: { type: text }
      category: { type: text }
      snooze_until: { type: text }
      parked_awaiting: { type: text }
      ask: { type: object }
  triage_note:
    folder: notes
    fields:
      status: { type: text }
      assignee: { type: text }
      ask_kind: { type: text }
      park_until: { type: text }
"#;

fn setup_kb(yaml: &str) -> (TempDir, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    (tmp, eng)
}

fn seed_task(eng: &Engine, id: &str, tags: &[&str], kv: &[(&str, Value)]) {
    let mut fields: BTreeMap<String, Value> =
        BTreeMap::from([("status".to_owned(), json!("open"))]);
    for (k, v) in kv {
        fields.insert((*k).to_owned(), v.clone());
    }
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "task".to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: None,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        fields,
        body: format!("Body for {id}."),
        dry_run: false,
    }))
    .unwrap();
}

fn board_ready_count(eng: &Engine) -> usize {
    let out = eng
        .execute(Request::QueueBoard(QueueBoardRequest::default()))
        .unwrap();
    if let Outcome::QueueBoard(b) = out {
        Some(b.ready_count)
    } else {
        None
    }
    .unwrap()
}

fn pull_next_id(eng: &Engine, worker: &str) -> String {
    let out = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some(worker.to_owned()),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
            ..QueuePullNextRequest::default()
        }))
        .unwrap();
    let p = if let Outcome::QueuePullNext(p) = out {
        Some(p)
    } else {
        None
    }
    .unwrap();
    assert!(p.claimed);
    p.item.unwrap().id
}

fn seed(eng: &Engine, etype: &str, id: &str, tags: &[&str], kv: &[(&str, Value)]) {
    let fields: BTreeMap<String, Value> = kv
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: etype.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: None,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        fields,
        body: format!("Body for {id}."),
        dry_run: false,
    }))
    .unwrap();
}

fn queue_ready(eng: &Engine, include_future_retest: bool) -> QueueReadyOutcome {
    let out = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 50,
            include_future_retest,
            ..QueueReadyRequest::default()
        }))
        .unwrap();
    if let Outcome::QueueReady(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap()
}

fn check_ready(eng: &Engine, id: &str) -> QueueCheckReadyOutcome {
    let out = eng
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: id.to_owned(),
        }))
        .unwrap();
    if let Outcome::QueueCheckReady(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap()
}

fn queue_asks(eng: &Engine, for_actor: Option<&str>, kind: Option<&str>) -> QueueAsksOutcome {
    let out = eng
        .execute(Request::QueueAsks(QueueAsksRequest {
            kb: None,
            for_actor: for_actor.map(str::to_owned),
            kind: kind.map(str::to_owned),
            limit: 50,
        }))
        .unwrap();
    if let Outcome::QueueAsks(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap()
}

#[test]
fn future_retest_after_excluded_by_default_and_opt_in_visible() {
    let (_tmp, eng) = setup_kb(EXCLUSIONS_KB_YAML);
    let today = Utc::now().date_naive();
    let yesterday_s = (today - Duration::days(1)).format("%Y-%m-%d").to_string();
    let today_s = today.format("%Y-%m-%d").to_string();
    let future_s = (today + Duration::days(7)).format("%Y-%m-%d").to_string();

    seed_task(
        &eng,
        "t-past",
        &[],
        &[
            ("priority", json!("medium")),
            ("retest_after", json!(yesterday_s)),
        ],
    );
    seed_task(
        &eng,
        "t-today",
        &[],
        &[
            ("priority", json!("high")),
            ("retest_after", json!(today_s)),
        ],
    );
    seed_task(
        &eng,
        "t-future",
        &[],
        &[
            ("priority", json!("critical")),
            ("retest_after", json!(future_s)),
        ],
    );
    seed_task(
        &eng,
        "t-parked-future",
        &[],
        &[
            ("priority", json!("critical")),
            ("parked_awaiting", json!("vendor")),
            ("retest_after", json!(future_s)),
        ],
    );

    let default_ready = queue_ready(&eng, false);
    let default_ids: Vec<&str> = default_ready.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(default_ids, vec!["t-today", "t-past"]);
    assert_eq!(default_ready.total_ready, 2);

    let with_future = queue_ready(&eng, true);
    let future_ids: Vec<&str> = with_future.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(future_ids, vec!["t-future", "t-today", "t-past"]);
    assert!(!future_ids.contains(&"t-parked-future"));

    let chk_fut = check_ready(&eng, "t-future");
    assert!(!chk_fut.ready);
    assert_eq!(chk_fut.retest_after.as_deref(), Some(future_s.as_str()));
    assert!(
        chk_fut
            .reasons
            .iter()
            .any(|r| r.contains("retest_after in future") && r.contains(&future_s)),
        "reasons={:?}",
        chk_fut.reasons
    );
    assert!(check_ready(&eng, "t-today").ready);
    assert!(check_ready(&eng, "t-past").ready);

    assert_eq!(board_ready_count(&eng), 2);

    let Outcome::QueueOldest(oldest) = eng
        .execute(Request::QueueOldest(QueueOldestRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueOldest");
    };
    assert_eq!(oldest.total_ready, 2);
    assert!(!oldest.items.iter().any(|i| i.item.id == "t-future"));
    assert_eq!(pull_next_id(&eng, "w-1"), "t-today");
}

#[test]
fn declarative_claimable_exclusions_filter_ready_pull_board_and_check_ready() {
    let (_tmp, eng) = setup_kb(EXCLUSIONS_KB_YAML);
    let crit = ("priority", json!("critical"));

    seed_task(&eng, "epic-umbrella", &[], std::slice::from_ref(&crit));
    seed_task(&eng, "container-q4", &[], std::slice::from_ref(&crit));
    seed_task(
        &eng,
        "t-human-assignee",
        &[],
        &[crit.clone(), ("assignee", json!("Human"))],
    );
    seed_task(
        &eng,
        "t-kind-container",
        &[],
        &[crit.clone(), ("kind", json!("Container"))],
    );
    seed_task(
        &eng,
        "t-human-only-flag",
        &[],
        &[crit.clone(), ("human_only", json!(true))],
    );
    seed_task(
        &eng,
        "t-manual-scalar",
        &[],
        &[crit.clone(), ("manual", json!(true))],
    );
    seed_task(&eng, "t-tagged-gated", &["human-gated"], &[crit]);
    seed_task(
        &eng,
        "t-dispatchable",
        &["normal"],
        &[
            ("priority", json!("medium")),
            ("kind", json!("task")),
            ("assignee", json!("agent-pool")),
            ("human_only", json!(false)),
            ("manual", json!(false)),
        ],
    );

    let ready = queue_ready(&eng, false);
    assert_eq!(ready.total_ready, 1);
    assert_eq!(ready.items[0].id, "t-dispatchable");

    // Opt-in include_future_retest must NOT bypass declarative claimable exclusions.
    let ready_opt_in = queue_ready(&eng, true);
    assert_eq!(ready_opt_in.total_ready, 1);
    assert_eq!(ready_opt_in.items[0].id, "t-dispatchable");
    assert_eq!(board_ready_count(&eng), 1);

    for (id, expected_substr) in [
        ("epic-umbrella", "id prefix 'epic-'"),
        ("container-q4", "id prefix 'container-'"),
        ("t-human-assignee", "assignee 'Human'"),
        ("t-kind-container", "field 'kind'=container"),
        ("t-human-only-flag", "field 'human_only'=true"),
        ("t-manual-scalar", "field 'manual'=true"),
        ("t-tagged-gated", "field 'tags'=human-gated"),
    ] {
        let chk = check_ready(&eng, id);
        assert!(!chk.ready, "{id} should not be ready");
        assert!(
            chk.reasons
                .iter()
                .any(|r| r.contains("excluded by claimable rule") && r.contains(expected_substr)),
            "id={id} reasons={:?}",
            chk.reasons
        );
    }
    assert!(check_ready(&eng, "t-dispatchable").ready);
    assert_eq!(pull_next_id(&eng, "w-2"), "t-dispatchable");
}

fn seed_flat_asks_fixture(eng: &Engine) {
    seed_task(
        eng,
        "ask-flat-kind",
        &[],
        &[
            ("assignee", json!("alex")),
            ("kind", json!("decision")),
            ("park_until", json!("2027-01-15")),
        ],
    );
    seed_task(
        eng,
        "ask-flat-ask-kind",
        &[],
        &[
            ("assignee", json!("alex")),
            ("kind", json!("triage")),
            ("ask_kind", json!("approval")),
            ("retest_after", json!("2027-02-01")),
        ],
    );
    seed_task(
        eng,
        "ask-flat-assignee-only",
        &[],
        &[("assignee", json!("alex"))],
    );
    seed(
        eng,
        "task",
        "ask-settled",
        &[],
        &[
            ("status", json!("done")),
            ("assignee", json!("alex")),
            ("ask_kind", json!("approval")),
        ],
    );
    seed_task(
        eng,
        "ask-nested",
        &[],
        &[(
            "ask",
            json!({ "for": "alex", "kind": "signoff", "unblocks": ["t-1"] }),
        )],
    );
    seed_task(
        eng,
        "ask-parked",
        &[],
        &[("parked_awaiting", json!("vendor"))],
    );
    seed_task(
        eng,
        "ask-operator",
        &[],
        &[
            ("assignee", json!("operator")),
            ("kind", json!("escalation")),
        ],
    );
    seed_task(eng, "agent-claimed", &[], &[("kind", json!("task"))]);
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "agent-claimed".into(),
        worker_id: "bot-worker".into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: true,
    }))
    .unwrap();
}

#[test]
fn flat_field_asks_match_assignee_kind_park_until_and_preserve_nested_and_parked() {
    let (_tmp, eng) = setup_kb(EXCLUSIONS_KB_YAML);
    seed_flat_asks_fixture(&eng);

    let alex_asks = queue_asks(&eng, Some("ALEX"), None);
    let alex_ids: Vec<&str> = alex_asks.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        alex_ids,
        vec![
            "ask-flat-ask-kind",
            "ask-flat-assignee-only",
            "ask-flat-kind",
            "ask-nested",
        ]
    );
    let fk = alex_asks
        .items
        .iter()
        .find(|i| i.id == "ask-flat-kind")
        .unwrap();
    assert!(fk.from_fallback);
    assert_eq!(fk.ask.for_actor.as_deref(), Some("alex"));
    assert_eq!(fk.ask.kind.as_deref(), Some("decision"));
    assert_eq!(fk.ask.expires.as_deref(), Some("2027-01-15"));
    assert_eq!(fk.retest_after.as_deref(), Some("2027-01-15"));

    let ak = alex_asks
        .items
        .iter()
        .find(|i| i.id == "ask-flat-ask-kind")
        .unwrap();
    assert!(ak.from_fallback);
    assert_eq!(ak.ask.kind.as_deref(), Some("approval"));
    assert_eq!(ak.ask.expires.as_deref(), Some("2027-02-01"));

    let nested = alex_asks
        .items
        .iter()
        .find(|i| i.id == "ask-nested")
        .unwrap();
    assert!(!nested.from_fallback);
    assert_eq!(nested.ask.unblocks, vec!["t-1"]);

    let alex_approval = queue_asks(&eng, Some("alex"), Some("approval"));
    assert_eq!(alex_approval.total, 1);
    assert_eq!(alex_approval.items[0].id, "ask-flat-ask-kind");

    // Durable agent claim is never returned as an ask even when querying --for bot-worker.
    assert_eq!(queue_asks(&eng, Some("bot-worker"), None).total, 0);

    let all = queue_asks(&eng, None, None);
    let all_ids: Vec<&str> = all.items.iter().map(|i| i.id.as_str()).collect();
    for expected in [
        "ask-nested",
        "ask-parked",
        "ask-flat-kind",
        "ask-flat-ask-kind",
        "ask-operator",
    ] {
        assert!(
            all_ids.contains(&expected),
            "missing {expected} in {all_ids:?}"
        );
    }
    assert!(!all_ids.contains(&"ask-settled"));
    assert!(!all_ids.contains(&"agent-claimed"));
}

#[test]
fn custom_ask_fields_slots_and_non_claimable_flat_asks_work() {
    let (_tmp, eng) = setup_kb(TRIAGE_CUSTOM_ASK_KB_YAML);

    seed(
        &eng,
        "triage_item",
        "ti-1",
        &[],
        &[
            ("status", json!("open")),
            ("owner", json!("dana")),
            ("category", json!("budget")),
            ("snooze_until", json!("2027-03-01")),
        ],
    );
    seed(
        &eng,
        "triage_item",
        "ti-closed",
        &[],
        &[
            ("status", json!("closed")),
            ("owner", json!("dana")),
            ("category", json!("budget")),
        ],
    );
    seed(
        &eng,
        "triage_note",
        "tn-1",
        &[],
        &[
            ("status", json!("open")),
            ("assignee", json!("dana")),
            ("ask_kind", json!("followup")),
            ("park_until", json!("2027-04-01")),
        ],
    );

    let dana = queue_asks(&eng, Some("dana"), None);
    let ids: Vec<&str> = dana.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["ti-1", "tn-1"]);
    assert_eq!(dana.items[0].ask.kind.as_deref(), Some("budget"));
    assert_eq!(dana.items[0].ask.expires.as_deref(), Some("2027-03-01"));
    assert_eq!(dana.items[0].retest_after.as_deref(), Some("2027-03-01"));
    assert_eq!(dana.items[1].ask.kind.as_deref(), Some("followup"));
    assert_eq!(dana.items[1].retest_after.as_deref(), Some("2027-04-01"));

    let all = queue_asks(&eng, None, Some("budget"));
    assert_eq!(all.total, 1);
    assert_eq!(all.items[0].id, "ti-1");
}
