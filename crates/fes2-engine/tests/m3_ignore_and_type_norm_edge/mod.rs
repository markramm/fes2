use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, LintRequest, MigrateRequest, OrientRequest, Outcome, QueryRequest, Request,
};
use std::path::Path;
use tempfile::TempDir;

fn write_char_class_fixture(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("notes/sub")).unwrap();
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    std::fs::create_dir_all(kb_dir.join("datasets/nested")).unwrap();

    let kb_yaml = r#"version: 2
name: edge-globs
ignore_globs:
  - "notes/draft-[a-z].md"
  - "notes/item-[!0-9].md"
  - "**/README*.md"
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
      - name: docs_alpha
        source: file
        path: "docs/missing.md"
        fallback_glob: "docs/part-[!0-9].md"
      - name: docs_all
        source: file
        path: "docs/missing-2.md"
        fallback_glob: "docs/*.md"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();

    // Ignored by character classes, **/README*.md, and datasets/**
    // (Use draft-b.md rather than draft-a.md so draft-A.md remains distinct on case-insensitive filesystems.)
    std::fs::write(
        kb_dir.join("notes/draft-b.md"),
        "---\nid: [broken-draft-b\n---\nIgnored by [a-z].\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/item-x.md"),
        "---\nid: [broken-item-x\n---\nIgnored by [!0-9].\n",
    )
    .unwrap();
    std::fs::write(kb_dir.join("README-top.md"), "# Top README\n").unwrap();
    std::fs::write(
        kb_dir.join("notes/sub/README-sub.md"),
        "---\nid: [broken-readme\n---\nIgnored README.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/README-docs.md"),
        "# Ignored Docs README\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("datasets/raw.md"),
        "---\nid: [broken-dataset\n---\nIgnored dataset.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("datasets/nested/table.md"),
        "| a | b |\n| - | - |\n",
    )
    .unwrap();

    // Non-matching entries MUST still be indexed and linted
    std::fs::write(
        kb_dir.join("notes/draft-1.md"),
        "---\nid: draft-1\ntitle: Draft 1\ntype: note\n---\n\nDigit does not match [a-z].\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/draft-A.md"),
        "---\nid: draft-upper\ntitle: Draft Upper\ntype: note\n---\n\nUppercase does not match [a-z].\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("notes/item-5.md"),
        "---\nid: item-5\ntitle: Item 5\ntype: note\n---\n\nDigit does not match [!0-9].\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/part-a.md"),
        "---\nid: part-a\ntitle: Part A\ntype: note\n---\n\nAlpha part.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/part-1.md"),
        "---\nid: part-1\ntitle: Part 1\ntype: note\n---\n\nNumeric part.\n",
    )
    .unwrap();
}

#[test]
fn character_classes_readme_and_datasets_honored_across_sync_lint_orient_and_migrate() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    write_char_class_fixture(&kb_dir);

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Sync(sync) = eng
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert_eq!(sync.files_indexed, 5);

    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest::default()))
        .unwrap()
    else {
        panic!("expected Query");
    };
    let mut ids: Vec<&str> = q.hits.iter().map(|h| h.id.as_str()).collect();
    ids.sort();
    assert_eq!(
        ids,
        vec!["draft-1", "draft-upper", "item-5", "part-1", "part-a"]
    );

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default())).unwrap() else {
        panic!("expected Lint");
    };
    assert_eq!(lint.checked_entries, 5);
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);
    assert_eq!(lint.warning_count, 0, "findings: {:?}", lint.findings);

    let Outcome::Orient(prof) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("reader".into()),
            id: Some("draft-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let alpha_paths: Vec<&str> = prof.sections["docs_alpha"]
        .iter()
        .map(|h| h.path.as_str())
        .collect();
    assert_eq!(alpha_paths, vec!["docs/part-a.md"]);

    let all_docs_paths: Vec<&str> = prof.sections["docs_all"]
        .iter()
        .map(|h| h.path.as_str())
        .collect();
    assert_eq!(all_docs_paths, vec!["docs/part-1.md", "docs/part-a.md"]);

    // Verify migrate (both --pin-ids and full migrate) honors the exact same globs
    let v1_src = tmp.path().join("v1-src");
    let v1_pinned = tmp.path().join("v1-pinned");
    let v2_out = tmp.path().join("v2-out");
    write_char_class_fixture(&v1_src);
    std::fs::write(
        v1_src.join("kb.yaml"),
        "name: edge-globs-v1\nignore_globs:\n  - \"notes/draft-[a-z].md\"\n  - \"notes/item-[!0-9].md\"\n  - \"**/README*.md\"\n  - \"datasets/**\"\n",
    )
    .unwrap();
    // Remove id from notes/draft-1.md so --pin-ids pins exactly one file
    std::fs::write(
        v1_src.join("notes/draft-1.md"),
        "---\ntitle: Draft 1\ntype: note\n---\n\nDigit does not match [a-z].\n",
    )
    .unwrap();

    let Outcome::Migrate(pin) = Engine::new(&v1_src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: v1_src.clone(),
            out: Some(v1_pinned.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(pin.files_scanned, 5);
    assert_eq!(pin.ids_pinned, 1);
    assert_eq!(pin.ids_preserved, 4);
    assert!(pin.skipped.is_empty(), "skipped: {:?}", pin.skipped);
    assert_eq!(
        std::fs::read_to_string(v1_pinned.join("notes/draft-b.md")).unwrap(),
        "---\nid: [broken-draft-b\n---\nIgnored by [a-z].\n"
    );

    let Outcome::Migrate(mig) = Engine::new(&v1_pinned)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: v1_pinned,
            out: Some(v2_out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.files_scanned, 5);
    assert_eq!(mig.entries_migrated, 5);
    assert!(mig.skipped.is_empty(), "skipped: {:?}", mig.skipped);
    let out_yaml = std::fs::read_to_string(v2_out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("notes/draft-[a-z].md"), "{out_yaml}");
    assert!(out_yaml.contains("notes/item-[!0-9].md"), "{out_yaml}");
    assert!(out_yaml.contains("**/README*.md"), "{out_yaml}");
    assert!(out_yaml.contains("datasets/**"), "{out_yaml}");
}

#[test]
fn bom_crlf_commented_quoted_frontmatter_preserved_under_normalize_types_and_type_map_only() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let out_map_only = tmp.path().join("out-map-only");
    let out_both = tmp.path().join("out-both");
    std::fs::create_dir_all(src.join("notes")).unwrap();

    // Wrapper YAML form (`type_map:`) mapping legacy_memo -> note and overriding research_note -> brief
    let map_path = tmp.path().join("type-map.yaml");
    std::fs::write(
        &map_path,
        "type_map:\n  legacy_memo: note\n  research_note: brief\n",
    )
    .unwrap();

    // BOM + CRLF + top & mid comments + double-quoted type + inline comment + custom order + ^anchor
    let mut e1 = Vec::from(&[0xEF, 0xBB, 0xBF][..]);
    e1.extend_from_slice(
        b"---\r\n# Top header comment\r\nid: bom-quoted-1\r\ntitle: \"Quoted Research\"\r\n# Mid comment\r\ntype: \"research_note\" # keep inline\r\nz_tail: omega\r\na_head: alpha\r\n---\r\n\r\nCRLF body line ^anchor-1\r\n",
    );
    std::fs::write(src.join("notes/e1.md"), &e1).unwrap();

    // Single-quoted mixed-case type with spaces (normalized by --normalize-types, NOT in --type-map)
    let e2 = "---\n# Keep single-quote doc comments\nid: single-quoted-2\ntitle: Single Quoted\ntype: 'Research Note'\nz_key: 1\na_key: 2\n---\n\nBody 2.\n";
    std::fs::write(src.join("notes/e2.md"), e2).unwrap();

    // Explicit --type-map match with BOM + CRLF
    let mut e3 = Vec::from(&[0xEF, 0xBB, 0xBF][..]);
    e3.extend_from_slice(
        b"---\r\n# Mapped entry\r\nid: mapped-3\r\ntitle: Mapped\r\ntype: 'legacy_memo' # inline mapped\r\n---\r\n\r\nBody 3.\r\n",
    );
    std::fs::write(src.join("notes/e3.md"), &e3).unwrap();

    // 1. --type-map ONLY (normalize_types: false) leaves 'Research Note' unchanged
    let Outcome::Migrate(map_only) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out_map_only.clone()),
            normalize_types: false,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(map_only.types_normalized, 2);
    assert_eq!(
        std::fs::read_to_string(out_map_only.join("notes/e2.md")).unwrap(),
        e2
    );
    let e1_map_only = std::fs::read(out_map_only.join("notes/e1.md")).unwrap();
    assert!(e1_map_only.starts_with(&[0xEF, 0xBB, 0xBF]));
    let e1_map_str = std::str::from_utf8(&e1_map_only[3..]).unwrap();
    assert!(e1_map_str.contains("# Top header comment\r\n"));
    assert!(e1_map_str.contains("# Mid comment\r\n"));
    assert!(e1_map_str.contains("type: brief # keep inline\r\n"));
    assert!(e1_map_str.ends_with("\r\n\r\nCRLF body line ^anchor-1\r\n"));
    assert!(!e1_map_str.replace("\r\n", "").contains('\n'));

    // 2. --normalize-types + --type-map together: map overrides research_note -> brief, while 'Research Note' -> research-note
    let Outcome::Migrate(both) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out_both.clone()),
            normalize_types: true,
            type_map: Some(map_path.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(both.types_normalized, 3);

    let e2_both = std::fs::read_to_string(out_both.join("notes/e2.md")).unwrap();
    assert!(e2_both.contains("# Keep single-quote doc comments\n"));
    assert!(e2_both.contains("type: research-note\n"));
    assert!(e2_both.find("z_key").unwrap() < e2_both.find("a_key").unwrap());

    let e3_both = std::fs::read(out_both.join("notes/e3.md")).unwrap();
    assert!(e3_both.starts_with(&[0xEF, 0xBB, 0xBF]));
    let e3_str = std::str::from_utf8(&e3_both[3..]).unwrap();
    assert!(e3_str.contains("type: note # inline mapped\r\n"));
    assert!(!e3_str.replace("\r\n", "").contains('\n'));

    // Re-running is strictly idempotent
    let Outcome::Migrate(second) = Engine::new(&out_both)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: out_both,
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
fn type_map_errors_reject_missing_dir_syntax_non_mapping_and_invalid_entries() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("n.md"),
        "---\nid: n1\ntitle: N1\ntype: note\n---\n\nBody.\n",
    )
    .unwrap();

    // Missing file -> NotFound
    let err_missing = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            type_map: Some(tmp.path().join("missing.yaml")),
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_missing.code, ErrorCode::NotFound);

    // Directory instead of file -> InvalidArgument
    let map_dir = tmp.path().join("map-dir");
    std::fs::create_dir_all(&map_dir).unwrap();
    let err_dir = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            type_map: Some(map_dir),
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_dir.code, ErrorCode::InvalidArgument);

    let invalid_cases = [
        ("bad_syntax.yaml", "foo: [unclosed\n"),
        ("seq.yaml", "- legacy\n- note\n"),
        ("scalar.yaml", "\"just-a-string\"\n"),
        ("num_val.yaml", "legacy: 123\n"),
        ("empty_key.yaml", "\"\": note\n"),
        ("bad_wrapper.yaml", "type_map:\n  legacy: \"\"\n"),
        ("bad_json.json", "{not valid json"),
    ];
    for (fname, content) in invalid_cases {
        let path = tmp.path().join(fname);
        std::fs::write(&path, content).unwrap();
        let err = Engine::new(&src)
            .with_cache_dir(tmp.path().join("cache"))
            .execute(Request::Migrate(MigrateRequest {
                source: src.clone(),
                dry_run: true,
                type_map: Some(path),
                ..MigrateRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationFailed, "case={fname}");
    }
}
