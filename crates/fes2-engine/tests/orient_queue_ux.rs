#![allow(clippy::unwrap_used)]

use chrono::{Duration, Utc};
use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::LintRequest;
use fes2_model::{
    CreateRequest, ErrorCode, MetaAppendRequest, MetaKind, OrientOutcome, OrientRequest, Outcome,
    QueueAsksOutcome, QueueAsksRequest, QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest,
    QueueReadyOutcome, QueueReadyRequest, Request, WhereClause,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use tempfile::TempDir;

const EDITORIAL_KB_YAML: &str = r#"version: 2
name: editorial
relations:
  supports: { inverse: supported_by }
types:
  source:
    fields:
      status: { type: text }
      supports: { type: ref_list, target_types: [draft], inverse: supported_by }
  draft:
    fields:
      subtitle: { type: text }
      status: { type: text }
      readiness: { type: text }
      draft_status: { type: text }
      fact_check_status: { type: text }
      last_reviewed: { type: text }
      word_count: { type: number }
      editor_owner: { type: text }
      desk_section: { type: text }
      legal_status: { type: text }
      art_status: { type: text }
orient_profiles:
  editorial-reviser:
    budget_words: 400
    sections:
      - name: draft
        source: entry
        id: "{id}"
        keep: [id, title, subtitle, status, readiness, draft_status, fact_check_status, last_reviewed, word_count, editor_owner, desk_section, legal_status, art_status]
        cap_words: 300
        meta_tail: { pass_log: 5 }
      - name: sources
        source: refs
        follow: [supported_by]
        keep: [id, title, status]
        cap_words: 100
"#;

const QUEUE_KB_YAML: &str = r#"version: 2
name: workq
types:
  task:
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
        exclude_id_prefixes: [epic-]
        exclude_assignees: [human]
        exclude_fields: { manual: true }
        board:
          lanes:
            - { name: Ready, states: [open, accepted] }
            - { name: Active, states: [in_progress], include_active_leases: true }
            - { name: Done, states: [done, cancelled, wont_do, retired] }
    state_machine:
      field: status
      initial: open
      states: [open, accepted, in_progress, review, done, cancelled, wont_do, retired]
      settled: [done, cancelled, wont_do, retired]
    fields:
      status: { type: select, options: [open, accepted, in_progress, review, done, cancelled, wont_do, retired] }
      priority: { type: select, options: [critical, high, medium, low] }
      rank: { type: number }
      kind: { type: text }
      assignee: { type: list }
      manual: { type: boolean }
      parked_awaiting: { type: text }
      retest_after: { type: text }
      ask: { type: object }
  draft:
    protocols:
      claimable: { state: status, dispatchable_states: [open], approved_state: done }
    fields: { status: { type: text }, priority: { type: text }, rank: { type: number }, kind: { type: text } }
"#;

const CUSTOM_ASK_SLOT_KB_YAML: &str = r#"version: 2
name: custom_asks
types:
  ticket:
    protocols:
      claimable:
        state: status
        assignee: owner
        dispatchable_states: [open]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: closed
        ask_fields: { for: owner, kind: ask_category, park_until: snooze_until }
    state_machine:
      field: status
      initial: open
      states: [open, in_progress, review, closed]
      settled: [closed]
    fields:
      status: { type: select, options: [open, in_progress, review, closed] }
      owner: { type: text }
      ask_category: { type: text }
      snooze_until: { type: text }
"#;

fn setup_kb(yaml: &str) -> (TempDir, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    (tmp, eng)
}

fn create_entry(
    eng: &Engine,
    etype: &str,
    id: &str,
    tags: &[&str],
    kv: &[(&str, Value)],
    body: &str,
) {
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
        body: body.to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn run_orient(eng: &Engine, req: OrientRequest) -> OrientOutcome {
    if let Outcome::Orient(o) = eng.execute(Request::Orient(req)).unwrap() {
        Some(*o)
    } else {
        None
    }
    .unwrap()
}

fn run_board(eng: &Engine, req: QueueBoardRequest) -> QueueBoardOutcome {
    if let Outcome::QueueBoard(b) = eng.execute(Request::QueueBoard(req)).unwrap() {
        Some(b)
    } else {
        None
    }
    .unwrap()
}

fn run_ready(eng: &Engine, req: QueueReadyRequest) -> QueueReadyOutcome {
    if let Outcome::QueueReady(r) = eng.execute(Request::QueueReady(req)).unwrap() {
        Some(r)
    } else {
        None
    }
    .unwrap()
}

fn run_asks(eng: &Engine, for_actor: Option<&str>, kind: Option<&str>) -> QueueAsksOutcome {
    let req = QueueAsksRequest {
        kb: None,
        for_actor: for_actor.map(str::to_owned),
        kind: kind.map(str::to_owned),
        limit: 20,
    };
    if let Outcome::QueueAsks(a) = eng.execute(Request::QueueAsks(req)).unwrap() {
        Some(a)
    } else {
        None
    }
    .unwrap()
}

#[test]
fn cold_copy_strips_appendices_html_comments_redacts_json_and_pins_subtitle() {
    let (tmp, eng) = setup_kb(EDITORIAL_KB_YAML);
    let body = concat!(
        "Opening prose <!-- inline note --> continues.\n\n",
        "<!--\nmulti-line secret todo\n-->\n\n",
        "```markdown\n## Work Log\n<!-- keep inside code fence -->\n```\n\n",
        "## Work Log\n\n- 2026-05-01: agent scrubbed lead\n\n### Nested Log\n\n- hidden child\n\n",
        "## Real Section\n\nKept manuscript paragraph.\n\n",
        "## Revision Log\n\n- rev 1\n\n## Fact-Check Log\n\n- checked stat\n\n## Open Items\n\n- [ ] call\n",
    );
    create_entry(
        &eng,
        "draft",
        "piece-1",
        &[],
        &[
            ("subtitle", json!("Protected deck line that never evicts")),
            ("status", json!("revising")),
        ],
        body,
    );

    let cold_short = run_orient(
        &eng,
        OrientRequest {
            id: Some("piece-1".into()),
            cold_copy: true,
            ..OrientRequest::default()
        },
    );
    let focal = cold_short.focal_entry.unwrap();
    assert!(focal.body.contains("Opening prose continues."));
    assert!(focal.body.contains("## Real Section"));
    assert!(focal.body.contains("<!-- keep inside code fence -->"));
    for leak in [
        "inline note",
        "multi-line secret",
        "agent scrubbed",
        "hidden child",
        "rev 1",
        "checked stat",
        "call",
    ] {
        assert!(!focal.body.contains(leak), "leaked '{leak}'");
    }
    assert!(focal.spans.is_empty() && focal.path.is_empty() && cold_short.left_out.is_empty());

    // Shadow Review #1: subtitle is never evicted under tight budget
    let tight = run_orient(
        &eng,
        OrientRequest {
            profile: Some("editorial-reviser".into()),
            id: Some("piece-1".into()),
            budget_words: Some(10),
            cold_copy: true,
            ..OrientRequest::default()
        },
    );
    assert!(tight.left_out.is_empty());
    let f2 = tight.focal_entry.unwrap();
    assert_eq!(
        f2.fields.get("subtitle"),
        Some(&json!("Protected deck line that never evicts"))
    );
    assert!(f2.body_truncated && f2.spans.is_empty() && f2.path.is_empty());

    // Custom cold_copy_strip_sections in kb.yaml strips configured sections (e.g. Sources)
    let kb_dir = tmp.path().join("kb");
    std::fs::write(
        kb_dir.join("kb.yaml"),
        format!("cold_copy_strip_sections: [Work Log, Sources]\n{EDITORIAL_KB_YAML}"),
    )
    .unwrap();
    let eng2 = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    create_entry(
        &eng2,
        "draft",
        "piece-src",
        &[],
        &[("status", json!("draft"))],
        "Lead.\n\n## Sources\n\n- Secret dossier\n",
    );
    let c_out = run_orient(
        &eng2,
        OrientRequest {
            id: Some("piece-src".into()),
            cold_copy: true,
            ..OrientRequest::default()
        },
    );
    let fb = c_out.focal_entry.unwrap().body;
    assert!(fb.contains("Lead.") && !fb.contains("Secret dossier") && !fb.contains("## Sources"));
}

#[test]
fn orient_budget_pins_workflow_fields_and_meta_tail_ahead_of_large_body() {
    let (_tmp, eng) = setup_kb(EDITORIAL_KB_YAML);
    let big_body = (0..3000)
        .map(|i| format!("manuscriptword{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let wf_fields: Vec<(&str, Value)> = [
        ("subtitle", json!("Feature subtitle")),
        ("status", json!("revising")),
        ("readiness", json!("near_ready")),
        ("draft_status", json!("second_pass")),
        ("fact_check_status", json!("pending")),
        ("last_reviewed", json!("2026-12-10")),
        ("word_count", json!(3000)),
        ("editor_owner", json!("desk-a")),
        ("desk_section", json!("investigations")),
        ("legal_status", json!("cleared")),
        ("art_status", json!("commissioned")),
    ]
    .into();
    create_entry(&eng, "draft", "big-piece", &[], &wf_fields, &big_body);
    create_entry(
        &eng,
        "source",
        "src-1",
        &[],
        &[
            ("status", json!("verified")),
            ("supports", json!(["big-piece"])),
        ],
        "Filing text.",
    );
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "big-piece".into(),
        kind: MetaKind::PassLog,
        target: "entry".into(),
        note: "Trimmed section two redundancy".into(),
        author: "reviser-1".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: Some("revised".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
    }))
    .unwrap();

    let out = run_orient(
        &eng,
        OrientRequest {
            profile: Some("editorial-reviser".into()),
            id: Some("big-piece".into()),
            ..OrientRequest::default()
        },
    );
    let focal = out.focal_entry.unwrap();
    assert!(focal.body_truncated && focal.meta_tail.len() == 1);
    for (key, _) in &wf_fields {
        assert!(
            focal.fields.contains_key(*key),
            "pinned field '{key}' dropped"
        );
    }
    assert_eq!(out.sections.get("sources").map(Vec::len), Some(1));
    assert!(out
        .left_out
        .iter()
        .any(|l| l.reason.contains("truncated body") && l.reason.contains("400")));
}

#[cfg(unix)]
#[test]
fn static_lint_flags_symlink_escape_prefix_in_interpolated_path_and_fallback_glob() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("leak.md"), "# Leak\n").unwrap();
    std::os::unix::fs::symlink(&outside, kb_dir.join("docs/esc-dir")).unwrap();

    let yaml = concat!(
        "version: 2\nname: symprefix\ntypes:\n  note:\n    fields:\n      track: { type: text }\n",
        "orient_profiles:\n  bad:\n    budget_words: 800\n    sections:\n",
        "      - { name: interp_sym, source: file, path: \"docs/esc-dir/{track}/guide.md\" }\n",
        "      - { name: glob_sym, source: file, path: \"docs/missing.md\", fallback_glob: \"docs/esc-dir/*.md\" }\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    create_entry(&eng, "note", "n-1", &[], &[], "Body.");

    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            rules: vec!["outside_kb_root".into()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(lint
        .findings
        .iter()
        .any(|f| f.message.contains("interp_sym")));
    assert!(lint.findings.iter().any(|f| f.message.contains("glob_sym")));
}

#[test]
fn queue_board_bounds_settled_lanes_and_ready_filters_by_type_tag_and_where() {
    let (_tmp, eng) = setup_kb(QUEUE_KB_YAML);
    for i in 1..=25 {
        let prio = if i <= 5 { "high" } else { "low" };
        let tag = if i % 2 == 0 { "backend" } else { "frontend" };
        let kind = if i <= 3 { "bug" } else { "feature" };
        create_entry(
            &eng,
            "task",
            &format!("t-{i:02}"),
            &[tag],
            &[
                ("status", json!("open")),
                ("priority", json!(prio)),
                ("rank", json!(i)),
                ("kind", json!(kind)),
            ],
            "Body.",
        );
    }
    create_entry(
        &eng,
        "draft",
        "d-01",
        &["backend"],
        &[
            ("status", json!("open")),
            ("priority", json!("high")),
            ("rank", json!(1)),
            ("kind", json!("essay")),
        ],
        "Draft.",
    );
    for (id, st) in [
        ("s-done", "done"),
        ("s-cancel", "cancelled"),
        ("s-wont", "wont_do"),
        ("s-ret", "retired"),
    ] {
        create_entry(&eng, "task", id, &[], &[("status", json!(st))], "Settled.");
    }

    let board = run_board(&eng, QueueBoardRequest::default());
    assert!(!board.lanes.contains_key("Done") && !board.lanes.contains_key("cancelled"));
    assert_eq!(board.lanes["Ready"].len(), 20);
    assert_eq!(board.lane_totals.get("Ready"), Some(&25));

    let with_settled = run_board(
        &eng,
        QueueBoardRequest {
            include_settled: true,
            limit: Some(0),
            ..QueueBoardRequest::default()
        },
    );
    assert_eq!(with_settled.lanes["Ready"].len(), 25);
    assert_eq!(with_settled.lanes["Done"].len(), 4);

    let sum_ready = run_board(
        &eng,
        QueueBoardRequest {
            lane: Some("ready".into()),
            summary: true,
            ..QueueBoardRequest::default()
        },
    );
    assert_eq!(sum_ready.lanes.len(), 1);
    assert!(sum_ready.lanes["Ready"].is_empty() && sum_ready.summary);
    assert_eq!(sum_ready.lane_totals.get("Ready"), Some(&25));

    let only_drafts = run_ready(
        &eng,
        QueueReadyRequest {
            entry_types: vec!["draft".into()],
            ..QueueReadyRequest::default()
        },
    );
    assert_eq!(only_drafts.total_ready, 1);
    assert_eq!(only_drafts.items[0].id, "d-01");

    let filtered = run_ready(
        &eng,
        QueueReadyRequest {
            entry_types: vec!["task".into()],
            tags: vec!["backend".into()],
            where_clauses: vec![
                WhereClause::parse_expr("priority=high").unwrap(),
                WhereClause::parse_expr("rank<=4").unwrap(),
                WhereClause::parse_expr("kind IN bug,feature").unwrap(),
            ],
            ..QueueReadyRequest::default()
        },
    );
    let ids: Vec<&str> = filtered.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["t-02", "t-04"]);
}

fn claim_req(id: &str, worker: &str, durable: bool) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: None,
        ttl_secs: Some(300),
        durable,
    })
}

#[test]
fn shadow_review_gates_enforce_exclusions_retest_and_asks_invariants() {
    let (_tmp, eng) = setup_kb(QUEUE_KB_YAML);
    let future = (Utc::now().date_naive() + Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    create_entry(
        &eng,
        "task",
        "epic-root",
        &[],
        &[("status", json!("open"))],
        "E",
    );
    create_entry(
        &eng,
        "task",
        "t-manual",
        &[],
        &[("status", json!("open")), ("manual", json!(true))],
        "M",
    );
    create_entry(
        &eng,
        "task",
        "t-future",
        &[],
        &[("status", json!("open")), ("retest_after", json!(future))],
        "F",
    );
    create_entry(
        &eng,
        "task",
        "t-array-ask",
        &[],
        &[
            ("status", json!("open")),
            ("ask", json!({})),
            ("assignee", json!(["", "alex", "bob"])),
            ("kind", json!("decision")),
        ],
        "A",
    );

    // Shadow #2: queue claim and orient --claim reject excluded and future-retest items
    for blocked_id in ["epic-root", "t-manual", "t-future"] {
        assert_eq!(
            eng.execute(claim_req(blocked_id, "bot-1", false))
                .unwrap_err()
                .code,
            ErrorCode::ValidationFailed
        );
        let err_o = eng
            .execute(Request::Orient(OrientRequest {
                id: Some(blocked_id.into()),
                claim_worker: Some("bot-1".into()),
                ..OrientRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err_o.code, ErrorCode::ValidationFailed);
    }

    // Shadow #6/#9: empty ask: {}, array assignee, and monotonic --kind
    let by_for_kind = run_asks(&eng, Some("alex"), Some("decision"));
    let by_kind_only = run_asks(&eng, None, Some("decision"));
    assert_eq!(by_for_kind.total, 1);
    assert_eq!(by_for_kind.items[0].id, "t-array-ask");
    assert!(by_for_kind.items[0].from_fallback);
    assert!(by_kind_only.items.iter().any(|i| i.id == "t-array-ask"));

    // Shadow #3: durable claim on ask_fields.for == assignee_field does NOT leak into asks
    let (_tmp2, eng2) = setup_kb(CUSTOM_ASK_SLOT_KB_YAML);
    create_entry(
        &eng2,
        "ticket",
        "tk-bot",
        &[],
        &[("status", json!("open"))],
        "B",
    );
    eng2.execute(claim_req("tk-bot", "bot-worker", true))
        .unwrap();
    assert_eq!(run_asks(&eng2, None, None).total, 0);
}
