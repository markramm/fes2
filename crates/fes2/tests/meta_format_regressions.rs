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

/// Writes a one-entry KB declaring two `provenance` sub-keys, migrates it, and returns the
/// migrated KB, an engine on it, and the migrate outcome.
fn migrate_provenance_kb(
    tmp: &TempDir,
    provenance: &str,
) -> (std::path::PathBuf, Engine, fes2_model::MigrateOutcome) {
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: maps\ntypes:\n  note:\n    dir: notes\n    meta_fields:\n      - provenance.agent_confidence\n      - provenance.review_note\n",
    )
    .unwrap();
    std::fs::write(src.join("notes/n1.md"), provenance_entry(provenance)).unwrap();
    let cache = tmp.path().join("cache");
    let out = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(dst.clone()),
            ..Default::default()
        }))
        .unwrap();
    let Outcome::Migrate(out) = out else {
        panic!("expected Outcome::Migrate");
    };
    (dst.clone(), Engine::new(&dst).with_cache_dir(&cache), out)
}

fn provenance_entry(provenance: &str) -> String {
    format!("---\nid: n1\ntype: note\ntitle: Mapping\n{provenance}---\nBody.\n")
}

/// Writes the ledger record `fes migrate` makes for `agent_confidence`, hashed over `mapping`.
fn write_moved_confidence_record(kb: &std::path::Path, mapping: &serde_json::Value) {
    let hash = fes2_model::compute_field_value_hash("provenance", mapping).unwrap();
    let record = json!({
        "id": "m-mig-0000000000000001", "ts": "2026-02-01T09:00:00Z",
        "author": "fes-migrate", "kind": "comment", "target": "field:provenance",
        "note": "Moved declared sub-key provenance.agent_confidence", "value_hash": hash,
        "data": {"source_key": "provenance.agent_confidence", "subkey": "agent_confidence", "value": 0.9}
    });
    std::fs::create_dir_all(kb.join(".kb/meta")).unwrap();
    std::fs::write(kb.join(".kb/meta/n1.jsonl"), format!("{record}\n")).unwrap();
}

fn inline_all(eng: &Engine) -> fes2_model::MetaInlineOutcome {
    let Outcome::MetaInline(out) = eng
        .execute(Request::MetaInline(fes2_model::MetaInlineRequest::default()))
        .unwrap()
    else {
        panic!("expected Outcome::MetaInline");
    };
    out
}

#[test]
fn migrate_keeps_a_mapping_whose_every_sub_key_is_declared() {
    let tmp = TempDir::new().unwrap();
    let yaml = "provenance:\n  agent_confidence: 0.9\n";
    let (dst, _eng, out) = migrate_provenance_kb(&tmp, yaml);
    assert!(out.moved_fields.is_empty(), "{:?}", out.moved_fields);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("n1") && w.contains("provenance") && w.contains("empty mapping")),
        "{:?}",
        out.warnings
    );
    assert_eq!(
        std::fs::read_to_string(dst.join("notes/n1.md")).unwrap(),
        provenance_entry(yaml)
    );
    assert!(!dst.join(".kb/meta/n1.jsonl").exists());
}

#[test]
fn migrate_leaves_an_explicit_null_sub_key_in_the_file() {
    let tmp = TempDir::new().unwrap();
    let (dst, _eng, out) = migrate_provenance_kb(
        &tmp,
        "provenance:\n  agent_confidence: 0.9\n  review_note: ~\n",
    );
    assert_eq!(out.moved_fields["provenance.agent_confidence"], 1);
    let raw = std::fs::read_to_string(dst.join("notes/n1.md")).unwrap();
    assert!(raw.contains("  review_note:"), "{raw}");
    assert!(!raw.contains("agent_confidence"), "{raw}");
}

#[test]
fn inline_restores_mapping_sub_keys_and_leaves_no_stale_record() {
    let tmp = TempDir::new().unwrap();
    let (dst, eng, _) =
        migrate_provenance_kb(&tmp, "provenance:\n  model: m1\n  agent_confidence: 0.9\n");
    let first = inline_all(&eng);
    assert_eq!(first.entries_updated, 1);
    let raw = std::fs::read_to_string(dst.join("notes/n1.md")).unwrap();
    assert!(raw.contains("agent_confidence: 0.9"), "{raw}");
    let again = inline_all(&eng);
    assert_eq!(again.entries_updated, 0);
    assert!(again.stale_records.is_empty(), "{:?}", again.stale_records);
}

#[test]
fn inline_never_replaces_a_value_that_is_not_a_mapping() {
    for value in [
        "provenance: From the archivist\n",
        "provenance:\n  - a\n  - b\n",
    ] {
        let tmp = TempDir::new().unwrap();
        let (dst, eng, _) = migrate_provenance_kb(&tmp, value);
        write_moved_confidence_record(&dst, &json!({"model": "m1"}));
        let out = inline_all(&eng);
        assert_eq!(out.entries_updated, 0, "{value}");
        assert_eq!(out.stale_records.len(), 1, "{value}: {out:?}");

        let ledger = dst.join(".kb/meta/n1.jsonl");
        let mut record: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&ledger).unwrap()).unwrap();
        record.as_object_mut().unwrap().remove("value_hash");
        std::fs::write(&ledger, format!("{record}\n")).unwrap();
        assert_eq!(inline_all(&eng).entries_updated, 0, "no hash: {value}");
        assert_eq!(
            std::fs::read_to_string(dst.join("notes/n1.md")).unwrap(),
            provenance_entry(value)
        );
    }
}

#[test]
fn inline_does_not_spell_a_removed_mapping_twice() {
    let tmp = TempDir::new().unwrap();
    let nested = "metadata:\n  provenance:\n    model: m1\n";
    let (dst, eng, _) = migrate_provenance_kb(&tmp, nested);
    write_moved_confidence_record(&dst, &json!({}));
    assert_eq!(inline_all(&eng).entries_updated, 0);
    assert_eq!(
        std::fs::read_to_string(dst.join("notes/n1.md")).unwrap(),
        provenance_entry(nested)
    );
}

/// Earlier releases removed a mapping that a move emptied, and recorded the hash of `{}`.
#[test]
fn inline_restores_a_mapping_an_earlier_migrate_removed() {
    let tmp = TempDir::new().unwrap();
    let (dst, eng, _) = migrate_provenance_kb(&tmp, "");
    write_moved_confidence_record(&dst, &json!({}));
    let out = inline_all(&eng);
    assert_eq!(out.entries_updated, 1, "{out:?}");
    assert!(out.stale_records.is_empty(), "{:?}", out.stale_records);
    let raw = std::fs::read_to_string(dst.join("notes/n1.md")).unwrap();
    assert!(
        raw.contains("provenance:\n  agent_confidence: 0.9\n"),
        "{raw}"
    );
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
