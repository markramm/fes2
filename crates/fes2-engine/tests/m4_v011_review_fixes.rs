#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{ErrorCode, OrientRequest, Outcome, QueueUnparkRequest, Request};
use tempfile::TempDir;

const KB_YAML: &str = r#"version: 2
name: rev
types:
  ticket:
    protocols:
      claimable:
        state: status
        assignee: assignee
        parked_awaiting: parked_awaiting
        dispatchable_states: [open]
        claimed_state: in_progress
        release_state: open
    fields:
      status: { type: select, options: [open, in_progress, done], default: open, required: true }
      assignee: { type: text }
      parked_awaiting: { type: text }
orient_profiles:
  dev:
    budget_words: 5000
    sections:
      - { name: ticket, source: entry, id: "{id}", cap_words: 1500 }
      - { name: related, source: hubs, cap_words: 3000 }
"#;

fn kb_with_ticket(body: &str) -> (TempDir, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("kb");
    std::fs::create_dir_all(&kb).unwrap();
    std::fs::write(kb.join("kb.yaml"), KB_YAML).unwrap();
    std::fs::write(
        kb.join("t-1.md"),
        format!("---\nid: t-1\ntitle: Ticket\ntype: ticket\nstatus: open\n---\n{body}\n"),
    )
    .unwrap();
    let eng = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    (tmp, eng)
}

fn orient(eng: &Engine, budget: usize) -> fes2_model::OrientOutcome {
    let Outcome::Orient(out) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("dev".into()),
            id: Some("t-1".into()),
            budget_words: Some(budget),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected orient outcome");
    };
    *out
}

#[test]
fn small_orient_budget_gives_words_no_section_used_back_to_the_ticket() {
    let body = format!("{}final-criterion", "word ".repeat(500));
    let (_tmp, eng) = kb_with_ticket(&body);

    let fits = orient(&eng, 800);
    assert!(fits.focal_entry.unwrap().body.contains("final-criterion"));
    assert!(fits.left_out.is_empty(), "left_out: {:?}", fits.left_out);

    let tight = orient(&eng, 200);
    let shown = tight.focal_entry.unwrap().body.split_whitespace().count();
    assert!((100..=220).contains(&shown), "shown {shown} of 200");
    assert_eq!(tight.left_out.len(), 1, "left_out: {:?}", tight.left_out);
}

#[test]
fn unpark_answer_is_refused_when_nothing_was_asked() {
    let (tmp, eng) = kb_with_ticket("Body.");
    let err = eng
        .execute(Request::QueueUnpark(QueueUnparkRequest {
            id: "t-1".into(),
            kb: None,
            worker_id: None,
            expect_hash: None,
            force: false,
            dry_run: false,
            answer: Some("yes".into()),
            author: None,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(!tmp.path().join("kb/.kb/meta/t-1.jsonl").exists());
}
