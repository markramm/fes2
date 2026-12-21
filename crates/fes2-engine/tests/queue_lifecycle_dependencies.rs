//! `depends_on` blocks on unfinished work items, never on long-lived entries with a lifecycle.
#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    LintFinding, LintRequest, LintSeverity, Outcome, QueueCheckReadyRequest, QueueClaimRequest,
    QueueReadyRequest, Request,
};
use std::path::Path;
use tempfile::TempDir;

const SCHEMA: &str = r"
version: 2
name: NAME
relations:
  depends_on: { inverse: depended_on_by }
  blocked_by: { inverse: blocks }
types:
  component:
    fields:
      kind: { type: text }
  product:
    fields:
      stage: { type: select, options: [alpha, beta, retired] }
    state_machine:
      field: stage
      initial: alpha
      settled: [retired]
      states: [alpha, beta, retired]
      transitions:
        - { from: alpha, to: [beta, retired] }
        - { from: beta, to: [retired] }
  backlog_item:
    fields:
      status: { type: select, options: [proposed, accepted, shelved, done] }
      depends_on: { type: ref_list, inverse: depended_on_by }
      blocked_by: { type: ref_list, inverse: blocks }
    state_machine:
      field: status
      initial: proposed
      settled: [done]
      states: [proposed, accepted, shelved, done]
      transitions:
        - { from: proposed, to: [accepted, shelved] }
        - { from: accepted, to: [done] }
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
";

fn entry(root: &Path, kb: &str, id: &str, etype: &str, fields: &str) {
    std::fs::write(
        root.join(kb).join(format!("{id}.md")),
        format!("---\nid: {id}\ntitle: Entry {id}\ntype: {etype}\n{fields}---\n\nBody.\n"),
    )
    .unwrap();
}

/// Library with KBs `main` and `other`; `-k main` reads `other` targets outside the collected queue.
fn workspace() -> (TempDir, Engine) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    for kb in ["main", "other"] {
        std::fs::create_dir_all(root.join(kb)).unwrap();
        std::fs::write(root.join(kb).join("kb.yaml"), SCHEMA.replace("NAME", kb)).unwrap();
        entry(&root, kb, "engine", "product", "stage: alpha\n");
        entry(&root, kb, "part", "component", "kind: module\n");
        entry(&root, kb, "planned", "backlog_item", "status: proposed\n");
        entry(&root, kb, "finished", "backlog_item", "status: done\n");
        entry(&root, kb, "parked", "backlog_item", "status: shelved\n");
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"deps\"\n[kbs]\nmain = \"main\"\nother = \"other\"\n",
    )
    .unwrap();
    let engine = Engine::new(&root).with_cache_dir(tmp.path().join("cache"));
    (tmp, engine)
}

fn work_item(tmp: &TempDir, id: &str, links: &str) {
    let fields = format!("status: accepted\n{links}");
    entry(&tmp.path().join("ws"), "main", id, "backlog_item", &fields);
}

fn ready_ids(engine: &Engine) -> Vec<String> {
    let req = QueueReadyRequest {
        kb: Some("main".into()),
        limit: 50,
        ..QueueReadyRequest::default()
    };
    let Outcome::QueueReady(out) = engine.execute(Request::QueueReady(req)).unwrap() else {
        panic!("expected QueueReady");
    };
    out.items.into_iter().map(|i| i.id).collect()
}

fn check(engine: &Engine, id: &str) -> (bool, Vec<String>) {
    let req = QueueCheckReadyRequest {
        kb: Some("main".into()),
        id: id.into(),
    };
    let Outcome::QueueCheckReady(out) = engine.execute(Request::QueueCheckReady(req)).unwrap()
    else {
        panic!("expected QueueCheckReady");
    };
    (out.ready, out.unresolved_depends_on)
}

fn can_claim(engine: &Engine, id: &str) -> bool {
    engine
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("main".into()),
            id: id.into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: None,
            durable: false,
        }))
        .is_ok()
}

#[test]
fn only_unfinished_work_items_block_through_depends_on() {
    let cases = [
        ("engine", true),
        ("part", true),
        ("finished", true),
        ("missing", true),
        ("planned", false),
    ];
    for prefix in ["", "other:"] {
        let (tmp, engine) = workspace();
        for (target, _) in cases {
            work_item(
                &tmp,
                &format!("on-{target}"),
                &format!("depends_on: [\"{prefix}{target}\"]\n"),
            );
        }
        let ready = ready_ids(&engine);
        for (target, expected) in cases {
            let id = format!("on-{target}");
            let label = format!("{id} -> {prefix}{target}");
            assert_eq!(ready.contains(&id), expected, "ready: {label}");
            let (is_ready, unresolved) = check(&engine, &id);
            assert_eq!(is_ready, expected, "check-ready: {label}");
            assert_eq!(unresolved.is_empty(), expected, "unresolved: {label}");
            assert_eq!(can_claim(&engine, &id), expected, "claim: {label}");
        }
    }
}

#[test]
fn a_mixed_item_lists_only_the_work_item_as_unresolved() {
    let (tmp, engine) = workspace();
    work_item(&tmp, "mixed", "depends_on: [engine, planned]\n");
    assert_eq!(check(&engine, "mixed"), (false, vec!["planned".to_owned()]));
}

#[test]
fn blocked_by_still_waits_for_a_product_to_settle() {
    let (tmp, engine) = workspace();
    work_item(&tmp, "gated", "blocked_by: [engine]\n");
    assert!(!ready_ids(&engine).contains(&"gated".to_owned()));
    assert!(!check(&engine, "gated").0);
    assert!(!can_claim(&engine, "gated"));
}

fn unclearable(engine: &Engine) -> Vec<LintFinding> {
    let req = LintRequest {
        kb: Some("main".into()),
        rules: vec!["unclearable_blocker".into()],
        ..LintRequest::default()
    };
    let Outcome::Lint(out) = engine.execute(Request::Lint(req)).unwrap() else {
        panic!("expected Lint");
    };
    out.findings
}

#[test]
fn lint_warns_only_about_blocking_links_that_can_never_clear() {
    let (tmp, engine) = workspace();
    // Can clear, or does not block.
    work_item(&tmp, "ok-1", "blocked_by: [engine, planned, finished]\n");
    work_item(&tmp, "ok-2", "depends_on: [engine, part, planned]\n");
    assert_eq!(unclearable(&engine), Vec::new());

    // `component` has no state at all; `shelved` has no path to `done`.
    work_item(&tmp, "bad-1", "blocked_by: [part]\n");
    work_item(&tmp, "bad-2", "depends_on: [parked, \"other:parked\"]\n");
    let found = unclearable(&engine);
    let ids: Vec<_> = found.iter().filter_map(|f| f.id.as_deref()).collect();
    assert_eq!(ids, ["bad-1", "bad-2", "bad-2"], "{found:?}");
    assert!(found.iter().all(|f| f.severity == LintSeverity::Warning));
    assert!(found[0].message.contains("blocked_by 'part'"), "{found:?}");
    assert!(
        found[2].message.contains("depends_on 'other:parked'"),
        "{found:?}"
    );

    // A finished item no longer waits for anything.
    let root = tmp.path().join("ws");
    let done = "status: done\nblocked_by: [part]\n";
    entry(&root, "main", "bad-1", "backlog_item", done);
    assert_eq!(unclearable(&engine).len(), 2);
}
