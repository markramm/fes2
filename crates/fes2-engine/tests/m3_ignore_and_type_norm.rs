#![allow(clippy::unwrap_used)]

#[path = "m3_ignore_and_type_norm_edge/mod.rs"]
mod edge_cases;

use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, LintRequest, MigrateRequest, OrientRequest, Outcome, QueryRequest, Request,
};
use std::path::Path;
use tempfile::TempDir;

fn iso_eng(cwd: &Path, tmp: &TempDir) -> Engine {
    Engine::new(cwd).with_cache_dir(tmp.path().join("cache"))
}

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

    for (rel, content) in [
        (
            "notes/valid.md",
            "---\nid: valid-note\ntitle: Valid Note\ntype: note\n---\n\nIndexed body.\n",
        ),
        (
            "README-root.md",
            "# Root Guide\n\nPlain README without frontmatter.\n",
        ),
        (
            "notes/README-broken.md",
            "---\nid: [unclosed\ntitle: Broken\n---\nBad YAML.\n",
        ),
        (
            "notes/item.PROVENANCE.md",
            "Provenance sidecar without frontmatter.\n",
        ),
        (
            "datasets/raw.md",
            "---\nid: \"unclosed\n---\nBroken dataset dump.\n",
        ),
        (
            "datasets/nested/table.md",
            "| col1 | col2 |\n| --- | --- |\n| 1 | 2 |\n",
        ),
        (
            "docs/guide.md",
            "---\nid: guide-doc\ntitle: Guide Doc\ntype: note\n---\n\nGuide body.\n",
        ),
        (
            "docs/README-docs.md",
            "# Docs README\n\nIgnored from fallback_glob too.\n",
        ),
    ] {
        std::fs::write(kb_dir.join(rel), content).unwrap();
    }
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
    let broken_dataset = b"---\nid: [unclosed\n---\nBroken dataset bytes.\n";
    std::fs::write(src.join("datasets/raw.md"), broken_dataset).unwrap();
    for (rel, content) in [
        (
            "notes/real.md",
            "---\ntitle: Real Entry\ntype: note\n---\n\nReal body.\n",
        ),
        (
            "notes/README-sub.md",
            "---\nid: [unclosed\n---\nIgnored README.\n",
        ),
        ("notes/real.PROVENANCE.md", "Plain provenance file.\n"),
    ] {
        std::fs::write(src.join(rel), content).unwrap();
    }

    let Outcome::Migrate(mig_res) = iso_eng(&src, &tmp)
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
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
    assert_eq!(
        std::fs::read(out.join("datasets/raw.md")).unwrap(),
        broken_dataset
    );

    let out_yaml = std::fs::read_to_string(out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("ignore_globs:"), "out_yaml={out_yaml}");
    assert!(out_yaml.contains("datasets/**"), "out_yaml={out_yaml}");

    // Invalid ignore_globs in v1 kb.yaml is rejected by migrate too
    std::fs::write(
        src.join("kb.yaml"),
        "name: bad\nignore_globs:\n  - \"../escape/*.md\"\n",
    )
    .unwrap();
    let err = iso_eng(&src, &tmp)
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            dry_run: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
}
