#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    render_init_kb_yaml, CreateRequest, InitRequest, InitTemplate, KbSchema, MetaAppendRequest,
    MetaKind, MetaResolveRequest, OrientRequest, Outcome, QueueReadyRequest, Request,
};
use fes2_protocols::validate_schema_protocols;
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

#[test]
fn all_init_templates_validate_protocols_and_schemas() {
    for tmpl in [
        InitTemplate::Empty,
        InitTemplate::Notes,
        InitTemplate::Research,
        InitTemplate::Editorial,
        InitTemplate::Software,
        InitTemplate::Vibecheck,
    ] {
        let yaml = render_init_kb_yaml("demo-kb", tmpl);
        let parsed = KbSchema::parse_yaml(&yaml).unwrap();
        validate_schema_protocols(&parsed).unwrap();
    }
}

fn create_editorial_entry(
    eng: &Engine,
    entry_type: &str,
    id: &str,
    title: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.into(),
        dry_run: false,
    }))
    .unwrap();
}

#[test]
fn editorial_draft_queue_ready_ignores_unworkflowed_depends_on() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("drafts-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("drafts".into()),
        template: InitTemplate::Editorial,
    }))
    .unwrap();

    create_editorial_entry(
        &eng,
        "source",
        "e-source-1",
        "Official Filing",
        BTreeMap::new(),
        "Primary filing.",
    );
    create_editorial_entry(
        &eng,
        "claim",
        "e-claim-1",
        "Verified Claim",
        BTreeMap::from([("status".into(), json!("verified"))]),
        "Fact-checked figure.",
    );
    create_editorial_entry(
        &eng,
        "draft",
        "d-idea",
        "Idea Draft",
        BTreeMap::from([("status".into(), json!("idea"))]),
        "Idea.",
    );
    create_editorial_entry(
        &eng,
        "draft",
        "d-revising",
        "Revising Draft",
        BTreeMap::from([
            ("status".into(), json!("revising")),
            ("depends_on".into(), json!(["e-source-1", "e-claim-1"])),
        ]),
        "Revising.",
    );
    create_editorial_entry(
        &eng,
        "draft",
        "d-ready",
        "Published Ready Draft",
        BTreeMap::from([("status".into(), json!("ready"))]),
        "Already approved.",
    );

    let Outcome::QueueReady(ready) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    let ready_ids: Vec<&str> = ready.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ready_ids.contains(&"d-idea"), "got {ready_ids:?}");
    assert!(ready_ids.contains(&"d-revising"), "got {ready_ids:?}");
    assert!(!ready_ids.contains(&"d-ready"), "got {ready_ids:?}");
}

#[test]
fn editorial_fact_checker_shows_resolved_comment_in_meta_tail() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("drafts-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("drafts".into()),
        template: InitTemplate::Editorial,
    }))
    .unwrap();

    create_editorial_entry(
        &eng,
        "draft",
        "d-revising",
        "Revising Draft",
        BTreeMap::from([("status".into(), json!("revising"))]),
        "Revising.",
    );

    let Outcome::Meta(ch_out) = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "d-revising".into(),
            author: "checker".into(),
            kind: MetaKind::Challenge,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: Some("contested".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Check paragraph 2 cite".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    let ch_id = ch_out.records.last().unwrap().record.id.clone();

    eng.execute(Request::MetaResolve(MetaResolveRequest {
        kb: None,
        id: "d-revising".into(),
        challenge_id: ch_id,
        author: "reviser".into(),
        note: "Updated cite in paragraph 2".into(),
    }))
    .unwrap();

    let Outcome::Orient(fc) = eng
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: Some("editorial-fact-checker".into()),
            id: Some("d-revising".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let tail = fc.focal_entry.unwrap().meta_tail;
    assert!(
        tail.iter()
            .any(|r| r.record.kind == MetaKind::Comment && r.record.note.contains("Updated cite")),
        "expected resolving comment in editorial-fact-checker meta_tail: {tail:?}"
    );
}
