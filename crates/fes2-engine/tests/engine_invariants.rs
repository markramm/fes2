use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, LintRequest, MoveRequest, Outcome, Request,
};
use std::collections::BTreeMap;
use tempfile::TempDir;

#[test]
fn move_rejects_absolute_parent_and_symlink_escapes_and_enforced_paths() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sec-kb");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("sec".into()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "adr".into(),
            id: None,
            title: "Safe Move Test".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("date".into(), serde_json::json!("2026-12-16"))]),
            body: "Body.".into(),
            dry_run: false,
        }))
        .unwrap();

    // Symlink creation needs privileges on Windows, so the symlink escape is Unix-only.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, kb_dir.join("escape-link")).unwrap();

    let bad_dests: &[&str] = &[
        "/tmp/escape.md",
        "../outside/escape.md",
        #[cfg(unix)]
        "escape-link/evil.md",
    ];
    for &bad_dest in bad_dests {
        let err = engine
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: "adr-0001".into(),
                new_rel_path: bad_dest.into(),
                expect_hash: None,
                dry_run: false,
                force: true,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "dest: {bad_dest}");
    }

    let schema_err = engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "adr-0001".into(),
            new_rel_path: "notes/adr-0001.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }))
        .unwrap_err();
    assert_eq!(schema_err.code, ErrorCode::SchemaMismatch);
}

#[test]
fn lint_surfaces_corrupt_yaml_duplicate_ids_and_orphan_meta() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("hygiene-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("hygiene".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();

    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(
        kb_dir.join("notes/broken.md"),
        "---\nid: [unclosed\n---\nBroken.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/dup-a.md"),
        "---\nid: dup-id\ntitle: A\ntype: note\n---\nFirst.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/dup-b.md"),
        "---\nid: dup-id\ntitle: B\ntype: note\n---\nSecond.\n",
    )
    .unwrap();
    std::fs::write(kb_dir.join(".kb/meta/missing-entry.jsonl"), "").unwrap();

    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(lint.findings.iter().any(|f| f.rule == "frontmatter_syntax"));
    assert!(lint.findings.iter().any(|f| f.rule == "duplicate_id"));
    assert!(lint.findings.iter().any(|f| f.rule == "orphan_meta"));
}

#[test]
fn init_canonicalizes_dot_dir_create_rejects_dup_id_and_dry_run_keeps_contested_precedence() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("My Notes");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let Outcome::Init(init) = engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.join("."),
            name: None,
            template: InitTemplate::Notes,
        }))
        .unwrap()
    else {
        panic!("expected Init");
    };
    assert_eq!(init.kb, "my-notes");

    std::fs::create_dir_all(kb_dir.join("custom")).unwrap();
    std::fs::write(
        kb_dir.join("custom/alt-claim.md"),
        "---\nid: claim-1\ntitle: Alt\ntype: claim\nstatus: hypothesis\n---\n\nValue is 10. ^b1\n",
    )
    .unwrap();
    let dup_err = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".into(),
            id: Some("claim-1".into()),
            title: "Duplicate".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Dup.".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(dup_err.code, ErrorCode::DuplicateId);

    engine
        .execute(Request::MetaAppend(fes2_model::MetaAppendRequest {
            kb: None,
            id: "claim-1".into(),
            author: "tester".into(),
            kind: fes2_model::MetaKind::Verification,
            target: "^b1".into(),
            quote: None,
            source_ref: Some("primary-1".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Verified".into(),
        }))
        .unwrap();
    engine
        .execute(Request::MetaAppend(fes2_model::MetaAppendRequest {
            kb: None,
            id: "claim-1".into(),
            author: "challenger".into(),
            kind: fes2_model::MetaKind::Challenge,
            target: "^b1".into(),
            quote: None,
            source_ref: Some("counter-1".into()),
            scope: None,
            verdict: Some("contested".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Disputed".into(),
        }))
        .unwrap();
    let Outcome::Write(dry) = engine
        .execute(Request::Patch(fes2_model::PatchRequest {
            kb: None,
            id: "claim-1".into(),
            expect_hash: None,
            reason: None,
            ops: vec![fes2_model::PatchOp::ReplaceBlock {
                block_id: "b1".into(),
                content: "Value is 99.".into(),
            }],
            dry_run: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert_eq!(dry.epistemic_state, fes2_model::EpistemicState::Contested);
}
