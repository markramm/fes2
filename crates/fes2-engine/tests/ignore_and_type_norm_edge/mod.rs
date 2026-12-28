use fes2_engine::Engine;
use fes2_model::{LintRequest, MigrateRequest, OrientRequest, Outcome, QueryRequest, Request};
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

    // Verify migrate honors the exact same ignore_globs
    let v1_src = tmp.path().join("v1-src");
    let v2_out = tmp.path().join("v2-out");
    write_char_class_fixture(&v1_src);
    std::fs::write(
        v1_src.join("kb.yaml"),
        "name: edge-globs-v1\nignore_globs:\n  - \"notes/draft-[a-z].md\"\n  - \"notes/item-[!0-9].md\"\n  - \"**/README*.md\"\n  - \"datasets/**\"\n",
    )
    .unwrap();

    let Outcome::Migrate(mig) = Engine::new(&v1_src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: v1_src,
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
    assert_eq!(
        std::fs::read_to_string(v2_out.join("notes/draft-b.md")).unwrap(),
        "---\nid: [broken-draft-b\n---\nIgnored by [a-z].\n"
    );
    let out_yaml = std::fs::read_to_string(v2_out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("notes/draft-[a-z].md"), "{out_yaml}");
    assert!(out_yaml.contains("notes/item-[!0-9].md"), "{out_yaml}");
    assert!(out_yaml.contains("**/README*.md"), "{out_yaml}");
    assert!(out_yaml.contains("datasets/**"), "{out_yaml}");
}
