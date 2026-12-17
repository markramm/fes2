#![allow(clippy::unwrap_used)]

#[path = "m3_ignore_and_type_norm_edge/mod.rs"]
mod edge_cases;

use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, LintRequest, MigrateRequest, OrientRequest, Outcome, QueryRequest, Request,
};
use std::path::Path;
use tempfile::TempDir;

fn write_ignored_kb_fixture(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::create_dir_all(kb_dir.join("datasets/nested")).unwrap();
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();

    let kb_yaml = r#"version: 2
name: filtered-kb
ignore_globs:
  - "**/README*.md"
  - "**/*.PROVENANCE.md"
  - "datasets/**"
types:
  note:
    fields: {}
orient_profiles:
  reader:
    budget_words: 1500
    sections:
      - name: focal
        source: entry
        id: "{id}"
      - name: docs_fallback
        source: file
        path: "docs/missing.md"
        fallback_glob: "docs/*.md"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();

    // Valid indexed entry
    std::fs::write(
        kb_dir.join("notes/valid.md"),
        "---\nid: valid-note\ntitle: Valid Note\ntype: note\n---\n\nIndexed body.\n",
    )
    .unwrap();

    // Ignored non-entry files (broken YAML or plain markdown without frontmatter)
    std::fs::write(
        kb_dir.join("README-root.md"),
        "# Root Guide\n\nPlain README without frontmatter.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/README-broken.md"),
        "---\nid: [unclosed\ntitle: Broken\n---\nBad YAML.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/item.PROVENANCE.md"),
        "Provenance sidecar without frontmatter.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("datasets/raw.md"),
        "---\nid: \"unclosed\n---\nBroken dataset dump.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("datasets/nested/table.md"),
        "| col1 | col2 |\n| --- | --- |\n| 1 | 2 |\n",
    )
    .unwrap();

    // Files in docs/: one matching fallback_glob, one ignored by **/README*.md
    std::fs::write(
        kb_dir.join("docs/guide.md"),
        "---\nid: guide-doc\ntitle: Guide Doc\ntype: note\n---\n\nGuide body.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/README-docs.md"),
        "# Docs README\n\nIgnored from fallback_glob too.\n",
    )
    .unwrap();
}

#[test]
fn ignore_globs_honored_consistently_across_sync_lint_and_orient() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    write_ignored_kb_fixture(&kb_dir);

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    let req = Request::Sync {
        kb: None,
        embed: false,
    };
    let Outcome::Sync(sync) = eng.execute(req).unwrap() else {
        panic!("expected Sync");
    };
    assert_eq!(sync.files_indexed, 2, "only valid-note and guide-doc");

    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest::default()))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.total, 2);

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default())).unwrap() else {
        panic!("expected Lint");
    };
    assert_eq!(lint.checked_entries, 2);
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);
    assert_eq!(lint.warning_count, 0, "findings: {:?}", lint.findings);

    let Outcome::Orient(overview) = eng
        .execute(Request::Orient(OrientRequest::default()))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(overview.kbs[0].total_entries, 2);

    let Outcome::Orient(prof) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("reader".into()),
            id: Some("valid-note".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let docs_hits = &prof.sections["docs_fallback"];
    assert_eq!(docs_hits.len(), 1);
    assert_eq!(docs_hits[0].path, "docs/guide.md");
}

#[test]
fn adding_ignore_globs_to_kb_yaml_purges_previously_broken_indexed_files() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("datasets")).unwrap();

    let yaml_before = "version: 2\nname: purgetest\ntypes:\n  note:\n    fields: {}\n";
    std::fs::write(kb_dir.join("kb.yaml"), yaml_before).unwrap();
    std::fs::write(
        kb_dir.join("ok.md"),
        "---\nid: ok\ntitle: Ok\ntype: note\n---\n\nOk.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("datasets/bad.md"),
        "---\nid: [broken\n---\nBad.\n",
    )
    .unwrap();

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Lint(before_lint) = eng.execute(Request::Lint(LintRequest::default())).unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(before_lint.error_count, 1);
    assert_eq!(before_lint.findings[0].rule, "frontmatter_syntax");

    let yaml_after = "version: 2\nname: purgetest\nignore_globs:\n  - \"datasets/**\"\ntypes:\n  note:\n    fields: {}\n";
    std::fs::write(kb_dir.join("kb.yaml"), yaml_after).unwrap();

    let Outcome::Lint(after_lint) = eng.execute(Request::Lint(LintRequest::default())).unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(
        after_lint.error_count, 0,
        "findings: {:?}",
        after_lint.findings
    );
    assert_eq!(after_lint.warning_count, 0);
    assert_eq!(after_lint.checked_entries, 1);
}

#[test]
fn ignore_globs_honored_in_migrate_and_pin_ids_and_preserved_into_v2_kb_yaml() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v1-src");
    let pinned = tmp.path().join("pinned");
    let out = tmp.path().join("v2-out");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::create_dir_all(src.join("datasets")).unwrap();

    let v1_yaml = r#"name: legacy-filtered
description: Legacy KB with ignore_globs
ignore_globs:
  - "**/README*.md"
  - "**/*.PROVENANCE.md"
  - "datasets/**"
"#;
    std::fs::write(src.join("kb.yaml"), v1_yaml).unwrap();
    std::fs::write(
        src.join("notes/real.md"),
        "---\ntitle: Real Entry\ntype: note\n---\n\nReal body.\n",
    )
    .unwrap();
    let broken_dataset = b"---\nid: [unclosed\n---\nBroken dataset bytes.\n";
    std::fs::write(src.join("datasets/raw.md"), broken_dataset).unwrap();
    std::fs::write(
        src.join("notes/README-sub.md"),
        "---\nid: [unclosed\n---\nIgnored README.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/real.PROVENANCE.md"),
        "Plain provenance file.\n",
    )
    .unwrap();

    let Outcome::Migrate(pin_res) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(pinned.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(pin_res.files_scanned, 1);
    assert_eq!(pin_res.ids_pinned, 1);
    assert!(pin_res
        .warnings
        .iter()
        .all(|w| !w.contains("datasets/raw.md")));
    assert_eq!(
        std::fs::read(pinned.join("datasets/raw.md")).unwrap(),
        broken_dataset
    );

    let Outcome::Migrate(mig_res) = Engine::new(&pinned)
        .execute(Request::Migrate(MigrateRequest {
            source: pinned,
            out: Some(out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig_res.files_scanned, 1);
    assert_eq!(mig_res.entries_migrated, 1);
    assert!(
        mig_res.warnings.is_empty(),
        "warnings: {:?}",
        mig_res.warnings
    );
    assert!(mig_res.skipped.is_empty(), "skipped: {:?}", mig_res.skipped);

    let out_yaml = std::fs::read_to_string(out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("ignore_globs:"), "out_yaml={out_yaml}");
    assert!(out_yaml.contains("datasets/**"), "out_yaml={out_yaml}");

    // Invalid ignore_globs in v1 kb.yaml is rejected by migrate too
    std::fs::write(
        src.join("kb.yaml"),
        "name: bad\nignore_globs:\n  - \"../escape/*.md\"\n",
    )
    .unwrap();
    let err = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            dry_run: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
}

fn write_pin_type_norm_fixture(src: &Path, map_path: &Path) -> (Vec<u8>, &'static str) {
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::write(map_path, "legacy_memo: note\n").unwrap();

    // Entry 1: BOM + CRLF + comments + custom field order + inline comment on type
    let mut bom_crlf_doc = Vec::from(&[0xEF, 0xBB, 0xBF][..]);
    bom_crlf_doc.extend_from_slice(
        b"---\r\n# Preserve header comment\r\nid: keep-me\r\ntitle: Keep Comments\r\ntype: research_note # inline comment\r\nz_custom: last-key\r\na_custom: first-key\r\n---\r\n\r\nExact CRLF body.\r\n",
    );
    std::fs::write(src.join("notes/e1.md"), &bom_crlf_doc).unwrap();

    // Entry 2: missing id + spaced/mixed-case type
    std::fs::write(
        src.join("notes/e2.md"),
        "---\ntitle: Missing ID And Type Drift\ntype: \"Research Note\"\n---\n\nBody 2.\n",
    )
    .unwrap();

    // Entry 3: explicit --type-map target
    std::fs::write(
        src.join("notes/e3.md"),
        "---\nid: mapped-1\ntitle: Mapped Entry\ntype: legacy_memo\n---\n\nBody 3.\n",
    )
    .unwrap();

    // Entry 4: already canonical -> untouched verbatim
    let untouched = "---\n# Keep untouched\nid: canonical-1\ntitle: Canonical\ntype: claim\nz_order: 1\na_order: 2\n---\n\nUntouched body.\n";
    std::fs::write(src.join("notes/e4.md"), untouched).unwrap();
    (bom_crlf_doc, untouched)
}

#[test]
fn migrate_pin_ids_normalize_types_and_type_map_is_byte_preserving_and_idempotent() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("pin-type-src");
    let out = tmp.path().join("pin-type-out");
    let map_path = tmp.path().join("type-map.yaml");
    let (bom_crlf_doc, untouched) = write_pin_type_norm_fixture(&src, &map_path);

    let Outcome::Migrate(dry) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            pin_ids: true,
            normalize_types: true,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(dry.files_scanned, 4);
    assert_eq!(dry.ids_pinned, 1);
    assert_eq!(dry.ids_preserved, 3);
    assert_eq!(dry.types_normalized, 3);
    assert_eq!(dry.entries_migrated, 3);
    assert_eq!(dry.diffs.len(), 3);
    assert!(
        dry.diffs
            .iter()
            .any(|d| d.contains("-type: research_note # inline comment")
                && d.contains("+type: research-note # inline comment")),
        "diffs: {:?}",
        dry.diffs
    );
    assert_eq!(
        std::fs::read(src.join("notes/e1.md")).unwrap(),
        bom_crlf_doc
    );

    let Outcome::Migrate(res) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out.clone()),
            pin_ids: true,
            normalize_types: true,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(res.ids_pinned, 1);
    assert_eq!(res.types_normalized, 3);

    let e1_after = std::fs::read(out.join("notes/e1.md")).unwrap();
    assert!(e1_after.starts_with(&[0xEF, 0xBB, 0xBF]));
    let e1_str = std::str::from_utf8(&e1_after[3..]).unwrap();
    assert!(e1_str.contains("# Preserve header comment\r\n"));
    assert!(e1_str.contains("type: research-note # inline comment\r\n"));
    assert!(e1_str.find("z_custom").unwrap() < e1_str.find("a_custom").unwrap());
    assert!(e1_str.ends_with("\r\n\r\nExact CRLF body.\r\n"));
    assert!(!e1_str.replace("\r\n", "").contains('\n'));

    assert_eq!(
        std::fs::read_to_string(out.join("notes/e4.md")).unwrap(),
        untouched
    );

    // Second run is strictly idempotent
    let before_all: Vec<Vec<u8>> = ["notes/e1.md", "notes/e2.md", "notes/e3.md", "notes/e4.md"]
        .iter()
        .map(|rel| std::fs::read(out.join(rel)).unwrap())
        .collect();
    let Outcome::Migrate(second) = Engine::new(&out)
        .execute(Request::Migrate(MigrateRequest {
            source: out.clone(),
            in_place: true,
            force: true,
            pin_ids: true,
            normalize_types: true,
            type_map: Some(map_path),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(second.ids_pinned, 0);
    assert_eq!(second.types_normalized, 0);
    assert_eq!(second.entries_migrated, 0);
    assert!(second.diffs.is_empty());
    let after_all: Vec<Vec<u8>> = ["notes/e1.md", "notes/e2.md", "notes/e3.md", "notes/e4.md"]
        .iter()
        .map(|rel| std::fs::read(out.join(rel)).unwrap())
        .collect();
    assert_eq!(before_all, after_all);
}

#[test]
fn full_migrate_normalize_types_and_type_map_consolidates_schema_preserves_bytes_and_is_idempotent()
{
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v1-types");
    let out = tmp.path().join("v2-types");
    std::fs::create_dir_all(src.join("notes")).unwrap();

    let map_path = tmp.path().join("map.json");
    std::fs::write(&map_path, r#"{"old_memo": "note"}"#).unwrap();

    // Clean entry with comments and custom key order + underscore type
    let clean_drift = "---\n# Keep comment\nid: clean-drift\ntitle: Clean Drift\ntype: research_note # keep inline\nz_field: zeta\na_field: alpha\n---\n\nVerbatim body.\n";
    std::fs::write(src.join("notes/clean-drift.md"), clean_drift).unwrap();

    // Legacy entry with v1 claims + spaced type
    std::fs::write(
        src.join("notes/legacy-drift.md"),
        "---\nid: legacy-drift\ntitle: Legacy Drift\ntype: \"Research Note\"\nverification: source-verified\nsources:\n  - title: Official\n    url: https://example.org/doc\n    tier: \"1A\"\n---\n\nLegacy body.\n",
    )
    .unwrap();

    // Explicit type-map entry + unmatched entry
    std::fs::write(
        src.join("notes/memo.md"),
        "---\nid: memo-1\ntitle: Memo One\ntype: old_memo\n---\n\nMemo body.\n",
    )
    .unwrap();
    let exact_note =
        "---\n# Untouched note\nid: plain-1\ntitle: Plain\ntype: note\n---\n\nPlain body.\n";
    std::fs::write(src.join("notes/plain.md"), exact_note).unwrap();

    let Outcome::Migrate(dry) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            dry_run: true,
            normalize_types: true,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(dry.types_normalized, 3);
    assert_eq!(dry.diffs.len(), 3);
    assert!(!out.exists());

    let Outcome::Migrate(mig) = Engine::new(&src)
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out.clone()),
            normalize_types: true,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.types_normalized, 3);
    assert_eq!(mig.entries_migrated, 4);

    // Clean entry kept comment, inline comment, key order, and body verbatim
    let clean_after = std::fs::read_to_string(out.join("notes/clean-drift.md")).unwrap();
    assert!(clean_after.contains("# Keep comment\n"));
    assert!(clean_after.contains("type: research-note # keep inline\n"));
    assert!(clean_after.find("z_field").unwrap() < clean_after.find("a_field").unwrap());
    assert!(clean_after.ends_with("\nVerbatim body.\n"));
    assert_eq!(
        std::fs::read_to_string(out.join("notes/plain.md")).unwrap(),
        exact_note
    );

    // Synthesized kb.yaml collapsed all variants into canonical research-note and note
    let out_yaml = std::fs::read_to_string(out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("research-note:"), "{out_yaml}");
    assert!(!out_yaml.contains("research_note:"), "{out_yaml}");
    assert!(!out_yaml.contains("old_memo:"), "{out_yaml}");

    // Lint passes cleanly
    let eng_v2 = Engine::new(&out).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint) = eng_v2
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);

    // Second run on migrated v2 KB is idempotent
    let Outcome::Migrate(second) = Engine::new(&out)
        .execute(Request::Migrate(MigrateRequest {
            source: out,
            in_place: true,
            force: true,
            normalize_types: true,
            type_map: Some(map_path),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(second.types_normalized, 0);
    assert_eq!(second.entries_migrated, 0);
    assert!(second.diffs.is_empty());
}

#[test]
fn migrate_on_existing_v2_kb_preserves_schema_and_matches_declared_snake_case_types() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("v2-kb");
    std::fs::create_dir_all(kb_dir.join("items")).unwrap();

    let v2_yaml = r#"version: 2
name: existing-v2
types:
  backlog_item:
    fields: {}
  research-note:
    fields: {}
"#;
    std::fs::write(kb_dir.join("kb.yaml"), v2_yaml).unwrap();
    std::fs::write(
        kb_dir.join("items/b1.md"),
        "---\nid: b1\ntitle: B1\ntype: \"Backlog Item\"\n---\n\nBody b1.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("items/b2.md"),
        "---\nid: b2\ntitle: B2\ntype: backlog_item\n---\n\nBody b2.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("items/r1.md"),
        "---\nid: r1\ntitle: R1\ntype: research_note\n---\n\nBody r1.\n",
    )
    .unwrap();

    let Outcome::Migrate(res) = Engine::new(&kb_dir)
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            in_place: true,
            force: true,
            normalize_types: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(res.types_normalized, 2);
    assert_eq!(res.entries_migrated, 2);
    assert_eq!(
        std::fs::read_to_string(kb_dir.join("kb.yaml")).unwrap(),
        v2_yaml
    );
    assert!(std::fs::read_to_string(kb_dir.join("items/b1.md"))
        .unwrap()
        .contains("type: backlog_item\n"));
    assert!(std::fs::read_to_string(kb_dir.join("items/r1.md"))
        .unwrap()
        .contains("type: research-note\n"));
    let missing_map_err = Engine::new(&kb_dir)
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            dry_run: true,
            type_map: Some(tmp.path().join("does-not-exist.yaml")),
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(missing_map_err.code, ErrorCode::NotFound);
    let bad_map = tmp.path().join("bad-map.yaml");
    std::fs::write(&bad_map, "foo: \"\"\n").unwrap();
    let bad_map_err = Engine::new(&kb_dir)
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir,
            dry_run: true,
            type_map: Some(bad_map),
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(bad_map_err.code, ErrorCode::ValidationFailed);
}
