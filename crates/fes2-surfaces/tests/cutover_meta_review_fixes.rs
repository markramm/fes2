#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Cold-review and Round 7 (#15, #16) integration tests for ADR-0055 meta format & init.

use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, GetRequest, InitRequest, InitTemplate, KbSchema, MetaFieldDecl, MetaListRequest,
    MigrateRequest, Outcome, PatchOp, PatchRequest, Request, VerificationStatus,
};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn format1_migrate_refuses_invalid_meta_fields_with_schema_mismatch() {
    for bad_decl in [
        "sources[].url",
        "links[].note",
        "reviews[].score",
        "metadata. _schema-version",
        "sources[ ].verified",
    ] {
        let tmp = TempDir::new().unwrap();
        let cache = TempDir::new().unwrap();
        let src = tmp.path().join("src");
        let dst = tmp.path().join("dst");
        std::fs::create_dir_all(src.join("notes")).unwrap();
        std::fs::write(
            src.join("kb.yaml"),
            format!(
                "version: 1\nmeta_format_version: 1\nname: bad-kb\ntypes:\n  note:\n    meta_fields:\n      - \"{bad_decl}\"\n"
            ),
        )
        .unwrap();
        std::fs::write(
            src.join("notes/n1.md"),
            "---\nid: n1\ntype: note\ntitle: One\n---\nBody.\n",
        )
        .unwrap();

        let err = Engine::new(tmp.path())
            .with_cache_dir(cache.path())
            .execute(Request::Migrate(MigrateRequest {
                source: src,
                out: Some(dst),
                ..Default::default()
            }))
            .expect_err(&format!("expected SCHEMA_MISMATCH for '{bad_decl}'"));
        assert_eq!(err.code, ErrorCode::SchemaMismatch, "decl={bad_decl}");
    }
}

#[test]
fn overlapping_whole_and_subkey_meta_fields_refused() {
    let yaml = "version: 1\nmeta_format_version: 1\nname: ov\ntypes:\n  note:\n    meta_fields:\n      - provenance\n      - provenance.agent_confidence\n";
    let err = KbSchema::parse_yaml(yaml).unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert!(err.message.contains("meta_fields"));
}

fn setup_duplicate_url_sources_kb(src: &std::path::Path) {
    std::fs::create_dir_all(src.join("reports")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: dup-src\ntypes:\n  report:\n    dir: reports\n    meta_fields:\n      - sources[].verified\n      - sources[].archive_url\n    fields:\n      sources: { type: list }\n",
    )
    .unwrap();
    std::fs::write(
        src.join("reports/r1.md"),
        r#"---
id: r1
type: report
title: Duplicate URL Sources
sources:
  - id: src-a
    url: https://example.gov/shared-pdf
    title: Exhibit A (page 3)
    verified: true
    archive_url: https://archive.example/a
  - id: src-b
    url: https://example.gov/shared-pdf
    title: Exhibit B (page 12)
    verified: true
    archive_url: https://archive.example/b
---
Body.
"#,
    )
    .unwrap();
}

#[test]
fn duplicate_url_sources_with_explicit_ids_extract_rebuild_patch_and_verify() {
    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    setup_duplicate_url_sources_kb(&src);

    let mig_engine = Engine::new(tmp.path()).with_cache_dir(cache.path());
    let Outcome::Migrate(mig) = mig_engine
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(dst.clone()),
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.meta_records_written, 2);

    let eng = Engine::new(&dst).with_cache_dir(cache.path());
    let Outcome::Entry(got) = eng
        .execute(Request::Get(GetRequest {
            id: "r1".into(),
            with_meta_fields: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(
        got.meta_field_orphaned.is_empty(),
        "{:?}",
        got.meta_field_orphaned
    );
    assert!(
        got.meta_field_stale.is_empty(),
        "{:?}",
        got.meta_field_stale
    );
    let mf = got.meta_fields.expect("meta_fields");
    assert_eq!(mf["sources"][0]["archive_url"], "https://archive.example/a");
    assert_eq!(mf["sources"][1]["archive_url"], "https://archive.example/b");

    // Verify both records report Fresh under anchor evaluation
    let Outcome::Meta(mlist) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "r1".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(mlist.records.len(), 2);
    for rec in &mlist.records {
        assert_eq!(rec.verification_status, Some(VerificationStatus::Fresh));
    }

    // Patching src-b title while keeping src-a unchanged succeeds cleanly without META_ITEM_UNMATCHED
    let Outcome::Write(patched) = eng
        .execute(Request::Patch(PatchRequest {
            id: "r1".into(),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: json!([
                    { "id": "src-a", "url": "https://example.gov/shared-pdf", "title": "Exhibit A (page 3)" },
                    { "id": "src-b", "url": "https://example.gov/shared-pdf", "title": "Exhibit B (page 14 revised)" }
                ]),
            }],
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert!(
        !patched.warnings.is_empty(),
        "expected stale warning for src-b"
    );

    // get --from-index --with-meta-fields hydrates rebuilt meta_fields from SQLite
    let Outcome::Entry(idx_got) = eng
        .execute(Request::Get(GetRequest {
            id: "r1".into(),
            from_index: true,
            with_meta_fields: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(idx_got.from_index);
    let idx_mf = idx_got.meta_fields.expect("from_index meta_fields");
    assert_eq!(idx_mf["sources"][0]["verified"], true);
    assert!(idx_mf["sources"][1].get("verified").is_none());
    assert_eq!(idx_got.meta_field_stale.len(), 1);
}

#[test]
fn meta_fields_defaults_per_type_override_opt_out_and_writer_tokens() {
    let yaml = r#"version: 1
meta_format_version: 1
name: optin-demo
meta_fields: defaults
types:
  task:
    protocols:
      claimable:
        state: status
    fields:
      status: { type: select, options: [open, done] }
  report:
    meta_fields:
      - reviews
      - qa_assessments
      - sources[].verified
    fields: {}
  note:
    meta_fields: []
    fields: {}
"#;
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    assert!(schema.has_declared_meta_fields());

    let task_decls = schema.effective_meta_fields(Some("task"));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("checkpoints".into())));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("reviews".into())));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("qa_assessments".into())));

    let report_decls = schema.effective_meta_fields(Some("report"));
    assert_eq!(report_decls.len(), 3);
    assert!(report_decls.contains(&MetaFieldDecl::Whole("reviews".into())));
    assert!(report_decls.contains(&MetaFieldDecl::Whole("qa_assessments".into())));
    assert!(!report_decls.contains(&MetaFieldDecl::Whole("checkpoints".into())));

    let note_decls = schema.effective_meta_fields(Some("note"));
    assert!(
        note_decls.is_empty(),
        "types.note.meta_fields: [] must opt note back out of top-level defaults"
    );
}

#[test]
fn init_writes_version_1_with_strict_fields_true() {
    for tpl in [
        InitTemplate::Empty,
        InitTemplate::Notes,
        InitTemplate::Research,
        InitTemplate::Editorial,
        InitTemplate::Software,
        InitTemplate::Vibecheck,
    ] {
        let tmp = TempDir::new().unwrap();
        let kb_dir = tmp.path().join("fresh");
        let cache = TempDir::new().unwrap();
        Engine::new(tmp.path())
            .with_cache_dir(cache.path())
            .execute(Request::Init(InitRequest {
                dir: kb_dir.clone(),
                name: Some("fresh".into()),
                template: tpl,
            }))
            .unwrap();
        let raw = std::fs::read_to_string(kb_dir.join("kb.yaml")).unwrap();
        let schema = KbSchema::parse_yaml(&raw).unwrap();
        assert_eq!(schema.version, 1, "template {tpl:?} must emit version: 1");
        assert_eq!(
            schema.strict_fields,
            Some(true),
            "template {tpl:?} must emit strict_fields: true"
        );
    }
}
