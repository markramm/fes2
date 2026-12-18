#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::glob::{
    glob_matches, is_dir_ignored_by_globs, is_ignored_by_globs, validate_ignore_globs,
};
use fes2_model::{CreateRequest, ErrorCode, MigrateRequest, OrientRequest, Outcome, Request};
use std::collections::BTreeMap;
use tempfile::TempDir;

#[test]
fn full_migrate_out_preserves_ignored_and_non_md_files_verbatim_even_with_max_entries() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::create_dir_all(src.join("datasets")).unwrap();
    std::fs::create_dir_all(src.join("assets")).unwrap();

    std::fs::write(
        src.join("kb.yaml"),
        "name: mig-copy\nignore_globs:\n  - \"**/README*.md\"\n  - \"**/*.PROVENANCE.md\"\n  - \"datasets/**\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/e1.md"),
        "---\nid: e1\ntitle: Entry One\ntype: note\n---\n\nBody 1.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/e2.md"),
        "---\nid: e2\ntitle: Entry Two\ntype: note\n---\n\nBody 2.\n",
    )
    .unwrap();
    let raw_ds = b"---\nbroken: [unclosed\n---\nRaw dump.\n";
    let raw_readme = b"# Notes README\n";
    let raw_prov = b"Provenance sidecar.\n";
    let raw_csv = b"a,b\n1,2\n";
    std::fs::write(src.join("datasets/raw.md"), raw_ds).unwrap();
    std::fs::write(src.join("notes/README-sub.md"), raw_readme).unwrap();
    std::fs::write(src.join("notes/real.PROVENANCE.md"), raw_prov).unwrap();
    std::fs::write(src.join("assets/table.csv"), raw_csv).unwrap();

    let Outcome::Migrate(res) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(out.clone()),
            max_entries: Some(1),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(res.entries_migrated, 1);
    assert_eq!(std::fs::read(out.join("datasets/raw.md")).unwrap(), raw_ds);
    assert_eq!(
        std::fs::read(out.join("notes/README-sub.md")).unwrap(),
        raw_readme
    );
    assert_eq!(
        std::fs::read(out.join("notes/real.PROVENANCE.md")).unwrap(),
        raw_prov
    );
    assert_eq!(
        std::fs::read(out.join("assets/table.csv")).unwrap(),
        raw_csv
    );
    // Unmigrated second normal entry was capped by max_entries=1 and not leaked as raw file.
    assert!(!out.join("notes/e2.md").exists());
}

#[test]
fn explicit_orient_file_path_honors_ignore_globs_and_falls_back() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();

    let yaml = r#"version: 2
name: orient-ign
ignore_globs:
  - "**/README*.md"
types:
  note:
    fields: {}
orient_profiles:
  p:
    budget_words: 1000
    sections:
      - name: guide
        source: file
        path: "docs/README.md"
        fallback_glob: "docs/*.md"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("docs/README.md"),
        "---\nid: [broken\n---\nShould be ignored.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/fallback.md"),
        "# Fallback\n\nFallback guide.\n",
    )
    .unwrap();

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("n1".into()),
        title: "Focal".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Focal body.".into(),
        dry_run: false,
    }))
    .unwrap();

    let Outcome::Orient(out) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let hits = &out.sections["guide"];
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "docs/fallback.md");
}

#[test]
fn glob_hardening_trailing_slash_brace_rejection_and_deduped_double_star() {
    let pat = vec!["datasets/".to_owned()];
    assert!(is_ignored_by_globs(&pat, "datasets/a.md"));
    assert!(is_ignored_by_globs(&pat, "datasets/nested/b.md"));
    assert!(is_dir_ignored_by_globs(&pat, "datasets"));
    assert!(glob_matches("**/**/**/**/**/leaf.md", "a/b/c/leaf.md"));

    let err = validate_ignore_globs(&["notes/{a,b}.md".to_owned()]).unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert!(err.message.contains("brace alternation"));
}
