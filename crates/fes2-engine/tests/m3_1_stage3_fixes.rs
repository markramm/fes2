#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    render_init_kb_yaml, CreateRequest, ErrorCode, InitRequest, InitTemplate, KbSchema,
    LintRequest, MetaAppendRequest, MetaKind, MetaResolveRequest, MigrateRequest, OrientRequest,
    Outcome, QueueReadyRequest, Request,
};
use fes2_protocols::validate_schema_protocols;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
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

#[test]
fn migrate_preserves_legacy_sources_strings_and_objects_alongside_claims() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-src");
    let out = tmp.path().join("migrated-out");
    std::fs::create_dir_all(src.join("drafts")).unwrap();
    std::fs::create_dir_all(src.join("sources")).unwrap();

    std::fs::write(src.join("kb.yaml"), "name: ed\n").unwrap();
    std::fs::write(
        src.join("sources/primary-report.md"),
        "---\nid: primary-report\ntitle: Primary Report\ntype: source\n---\n\nReport.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("drafts/piece.md"),
        "---\nid: piece-1\ntitle: Piece One\ntype: draft\nsources:\n  - \"[[primary-report]]\"\n  - https://example.com/archive.pdf\n---\n\nDraft body.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("drafts/mixed.md"),
        "---\nid: mixed-1\ntitle: Mixed Entry\ntype: claim\nverification: source-verified\nclaims:\n  - id: c1\n    value: \"$10M awarded in 2026\"\n    url: https://www.sec.gov/1\n    read: fetched\nsources:\n  - title: SEC Exhibit\n    url: https://www.sec.gov/exhibit\n    tier: \"1A\"\n---\n\nMixed body.\n",
    )
    .unwrap();

    let Outcome::Migrate(mig) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out.clone()),
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.relations_normalized, 1);

    let piece_md = std::fs::read_to_string(out.join("drafts/piece.md")).unwrap();
    assert!(piece_md.contains("primary-report"), "piece_md: {piece_md}");

    let piece_meta = std::fs::read_to_string(out.join(".kb/meta/piece-1.jsonl")).unwrap();
    assert!(piece_meta.contains("https://example.com/archive.pdf"));

    let mixed_meta = std::fs::read_to_string(out.join(".kb/meta/mixed-1.jsonl")).unwrap();
    assert!(
        mixed_meta.contains("SEC Exhibit"),
        "mixed_meta: {mixed_meta}"
    );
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

#[test]
fn pin_ids_handles_commented_whitespace_and_null_variants_and_nested_out_guard() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("pin-variants");
    let out = tmp.path().join("pin-out");
    std::fs::create_dir_all(&src).unwrap();

    let cases = [
        (
            "ws.md",
            "---\nid: \"   \"\ntitle: Whitespace\ntype: note\n---\n\nBody.\n",
        ),
        (
            "cmt-empty.md",
            "---\nid:   # missing id\ntitle: Cmt Empty\ntype: note\n---\n\nBody.\n",
        ),
        (
            "cmt-quoted.md",
            "---\nid: \"\" # empty quoted\ntitle: Cmt Quoted\ntype: note\n---\n\nBody.\n",
        ),
        (
            "cmt-null.md",
            "---\nid: Null # upper null\ntitle: Cmt Null\ntype: note\n---\n\nBody.\n",
        ),
        (
            "arr-empty.md",
            "---\nid: []\ntitle: Arr Empty\ntype: note\n---\n\nBody.\n",
        ),
        (
            "obj-empty.md",
            "---\nid: {}\ntitle: Obj Empty\ntype: note\n---\n\nBody.\n",
        ),
    ];
    for (fname, content) in cases {
        std::fs::write(src.join(fname), content).unwrap();
    }

    // Self-nested --out is refused
    let nested_out = src.join("sub-out");
    let err = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(nested_out),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);

    let Outcome::Migrate(res) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(res.ids_pinned, 6);

    // Synthesize clean v2 kb.yaml + lint must report zero errors / unsafe YAML duplicate keys
    let out_v2 = tmp.path().join("pin-v2");
    Engine::new(&out)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: out,
            out: Some(out_v2.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap();

    let Outcome::Lint(lint) = Engine::new(&out_v2)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "lint errors: {:?}", lint.findings);
    let _ = Path::new("ok");
}
