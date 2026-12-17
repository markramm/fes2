#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, InitRequest, InitTemplate, LintRequest, MetaKind, MetaListRequest,
    MigrateRequest, OrientRequest, Outcome, Request,
};
use std::path::Path;
use tempfile::TempDir;

fn write_pin_ids_fixture(src: &Path) {
    std::fs::create_dir_all(src.join("notes/sub")).unwrap();
    std::fs::create_dir_all(src.join("archive/sub")).unwrap();
    std::fs::create_dir_all(src.join("_templates")).unwrap();

    // Preserved ID + body + wikilinks
    std::fs::write(
        src.join("notes/existing.md"),
        "---\nid: custom-stable-id\ntitle: Existing Entry\ntype: note\n---\n\nSee [[notes/sub/item]] and [[plain-doc]].\n",
    )
    .unwrap();

    // Missing ID with CRLF and YAML comment preserved
    std::fs::write(
        src.join("notes/sub/item.md"),
        "---\r\n# Important header comment\r\ntitle: Item in Subdir\r\ntype: note\r\n---\r\n\r\nBody line with CRLF.\r\n",
    )
    .unwrap();

    // Colliding stem in another subdirectory (must disambiguate cleanly)
    std::fs::write(
        src.join("archive/sub/item.md"),
        "---\ntitle: Archive Item\ntype: note\n---\n\nSecond item sharing basename.\n",
    )
    .unwrap();

    // Frontmatter-less plain Markdown with H1
    std::fs::write(
        src.join("notes/plain-doc.md"),
        "# Plain Title Here\n\nJust markdown prose.\n",
    )
    .unwrap();

    // Template directory must be ignored by walk
    std::fs::write(
        src.join("_templates/note.md"),
        "---\ntitle: Template\n---\nTemplate body\n",
    )
    .unwrap();
}

#[test]
fn migrate_pin_ids_dry_run_preserves_existing_avoids_collisions_and_lints_clean() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-pin");
    let out_pin = tmp.path().join("pinned");
    let out_v2 = tmp.path().join("migrated-v2");
    write_pin_ids_fixture(&src);

    let before_existing = std::fs::read(src.join("notes/existing.md")).unwrap();
    let engine = Engine::new(&src).with_cache_dir(tmp.path().join("cache"));

    let Outcome::Migrate(dry) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            dry_run: true,
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert!(dry.pin_ids);
    assert!(dry.dry_run);
    assert_eq!(dry.files_scanned, 4);
    assert_eq!(dry.ids_preserved, 1);
    assert_eq!(dry.ids_pinned, 3);
    assert_eq!(dry.diffs.len(), 3);
    assert!(
        dry.diffs
            .iter()
            .any(|d| d.contains("notes/sub/item.md") && d.contains("+id: ")),
        "expected diff for notes/sub/item.md: {:?}",
        dry.diffs
    );
    // Dry run must not modify source files
    assert_eq!(
        std::fs::read(src.join("notes/existing.md")).unwrap(),
        before_existing
    );
    assert!(!out_pin.exists());

    let Outcome::Migrate(pin_res) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out_pin.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert_eq!(pin_res.ids_preserved, 1);
    assert_eq!(pin_res.ids_pinned, 3);
    assert_eq!(
        std::fs::read(out_pin.join("notes/existing.md")).unwrap(),
        before_existing
    );

    // Check CRLF and comment preservation
    let item_raw = std::fs::read_to_string(out_pin.join("notes/sub/item.md")).unwrap();
    assert!(item_raw.contains("# Important header comment\r\n"));
    assert!(item_raw.ends_with("\r\n\r\nBody line with CRLF.\r\n"));

    // Plain markdown got frontmatter with H1 title and id
    let plain_raw = std::fs::read_to_string(out_pin.join("notes/plain-doc.md")).unwrap();
    assert!(plain_raw.starts_with("---\nid: plain-doc\ntitle: Plain Title Here\ntype: note\n---\n"));

    // Full v1 -> v2 migration after pinning produces 0 schema/duplicate/broken_link errors
    let Outcome::Migrate(v2_res) = Engine::new(&out_pin)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: out_pin,
            out: Some(out_v2.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert_eq!(v2_res.entries_migrated, 4);

    let v2_engine = Engine::new(&out_v2).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint) = v2_engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint outcome");
    };
    assert_eq!(
        lint.error_count, 0,
        "unexpected lint errors: {:?}",
        lint.findings
    );
}

fn write_editorial_fixture(src: &Path) {
    std::fs::create_dir_all(src.join("drafts")).unwrap();
    std::fs::create_dir_all(src.join("sources")).unwrap();

    std::fs::write(
        src.join("kb.yaml"),
        "name: newsroom\ndescription: Legacy editorial KB\n",
    )
    .unwrap();
    std::fs::write(
        src.join("sources/primary-doc.md"),
        "---\nid: primary-doc\ntitle: Official Record\ntype: source\nsummary: Primary docket filing.\n---\n\nPrimary text.\n",
    )
    .unwrap();

    let draft_md = r#"---
id: feature-draft
title: Regional Infrastructure Audit
type: draft
summary: Investigation of regional rail procurement.
status: revising
revision_log:
  - pass: 1
    date: 2026-10-01
    actor: editor-a
    decision: revise
    summary: Tighten methodology section and verify cost figures
  - pass: 2
    date: 2026-10-05
    actor: editor-b
    verdict: approved_for_fact_check
    summary: Narrative structure solid
fact_check_log:
  - pass: 1
    date: 2026-10-08
    verdict: needs_primary_cite
    note: Paragraph 3 needs direct contract citation
drafter_log: "Initial draft assembled from archival records"
editorial_notes:
  - "Check appendix table totals before publication"
links:
  - target: primary-doc
    relation: supports
---

# Regional Infrastructure Audit

Procurement exceeded baseline estimates by 14 percent. ^p3
"#;
    std::fs::write(src.join("drafts/feature-draft.md"), draft_md).unwrap();
}

#[test]
fn editorial_migration_preserves_all_pass_logs_and_supports_role_profiles() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("ed-src");
    let out = tmp.path().join("ed-v2");
    write_editorial_fixture(&src);

    let engine = Engine::new(&src).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Migrate(mig) = engine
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
    assert_eq!(mig.entries_migrated, 2);

    let v2 = Engine::new(&out).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Meta(meta_list) = v2
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "feature-draft".into(),
            kind: Some(MetaKind::PassLog),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    // 2 revision_log + 1 fact_check_log + 1 drafter_log + 1 editorial_notes = 5 individual pass_log records
    assert_eq!(
        meta_list.records.len(),
        5,
        "expected 5 preserved pass_log records, got: {:?}",
        meta_list.records
    );
    assert!(meta_list
        .records
        .iter()
        .any(|r| r.record.verdict.as_deref() == Some("approved_for_fact_check")));
    assert!(meta_list
        .records
        .iter()
        .any(|r| r.record.note.contains("Tightened")
            || r.record.note.contains("Tighten methodology")));
    assert!(meta_list
        .records
        .iter()
        .all(|r| r.record.data.contains_key("source_key")));

    for prof in [
        "editorial-reviser",
        "editorial-fact-checker",
        "research-worker",
    ] {
        let Outcome::Orient(or_out) = v2
            .execute(Request::Orient(OrientRequest {
                kb: None,
                profile: Some(prof.into()),
                id: Some("feature-draft".into()),
                ..OrientRequest::default()
            }))
            .unwrap()
        else {
            panic!("expected Orient for profile {prof}");
        };
        assert_eq!(or_out.profile.as_deref(), Some(prof));
        assert!(or_out.focal_entry.is_some());
    }

    let Outcome::Orient(rev) = v2
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: Some("editorial-reviser".into()),
            id: Some("feature-draft".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = rev.focal_entry.unwrap();
    assert_eq!(focal.meta_tail.len(), 5);
    assert!(rev.sections.contains_key("sources"));
}

#[test]
fn init_editorial_and_research_templates_support_role_profiles() {
    let tmp = TempDir::new().unwrap();
    let res_dir = tmp.path().join("research-kb");
    let ed_dir = tmp.path().join("editorial-kb");

    for (dir, name, tmpl) in [
        (&res_dir, "research", InitTemplate::Research),
        (&ed_dir, "drafts", InitTemplate::Editorial),
    ] {
        Engine::new(tmp.path())
            .with_cache_dir(tmp.path().join("cache"))
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.into()),
                template: tmpl,
            }))
            .unwrap();
    }

    let res_eng = Engine::new(&res_dir).with_cache_dir(tmp.path().join("cache-res"));
    res_eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "hypothesis".into(),
            id: Some("hyp-1".into()),
            title: "Hypothesis One".into(),
            summary: Some("Initial hypothesis".into()),
            tags: Vec::new(),
            fields: Default::default(),
            body: "Observation body.".into(),
            dry_run: false,
        }))
        .unwrap();
    let Outcome::Orient(rw) = res_eng
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: Some("research-worker".into()),
            id: Some("hyp-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(rw.profile.as_deref(), Some("research-worker"));
    assert!(rw.focal_entry.is_some());

    let ed_eng = Engine::new(&ed_dir).with_cache_dir(tmp.path().join("cache-ed"));
    ed_eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "draft".into(),
            id: Some("piece-1".into()),
            title: "Editorial Piece".into(),
            summary: Some("Draft summary".into()),
            tags: Vec::new(),
            fields: Default::default(),
            body: "Draft body.".into(),
            dry_run: false,
        }))
        .unwrap();
    for prof in ["editorial-reviser", "editorial-fact-checker"] {
        let Outcome::Orient(or_out) = ed_eng
            .execute(Request::Orient(OrientRequest {
                kb: None,
                profile: Some(prof.into()),
                id: Some("piece-1".into()),
                ..OrientRequest::default()
            }))
            .unwrap()
        else {
            panic!("expected Orient for {prof}");
        };
        assert_eq!(or_out.profile.as_deref(), Some(prof));
        assert!(or_out.focal_entry.is_some());
    }
}

#[test]
fn migrate_pin_ids_preserves_utf8_bom_crlf_and_replaces_empty_or_null_ids() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("bom-crlf-src");
    let out = tmp.path().join("bom-crlf-out");
    std::fs::create_dir_all(src.join("notes")).unwrap();

    let bom_fm = b"\xEF\xBB\xBF---\r\n# keep comment\r\ntitle: BOM Frontmatter\r\ntype: note\r\n---\r\n\r\nLine 1\r\nLine 2\r\n";
    let bom_plain = b"\xEF\xBB\xBF# BOM Plain Heading\r\n\r\nPlain CRLF body.\r\n";
    std::fs::write(src.join("notes/bom-fm.md"), bom_fm).unwrap();
    std::fs::write(src.join("notes/bom-plain.md"), bom_plain).unwrap();
    std::fs::write(
        src.join("notes/empty-colon.md"),
        "---\nid:\ntitle: Empty Colon\ntype: note\n---\nBody A\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/empty-quotes.md"),
        "---\r\nid: \"\"\r\ntitle: Empty Quotes\r\ntype: note\r\n---\r\nBody B\r\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/null-word.md"),
        "---\nid: null\ntitle: Null Word\ntype: note\n---\nBody C\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/null-tilde.md"),
        "---\nid: ~\ntitle: Null Tilde\ntype: note\n---\nBody D\n",
    )
    .unwrap();

    let Outcome::Migrate(res) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert_eq!(res.files_scanned, 6);
    assert_eq!(res.ids_pinned, 6);
    assert_eq!(res.ids_preserved, 0);

    for (rel, expected_id) in [
        ("notes/bom-fm.md", "bom-fm"),
        ("notes/bom-plain.md", "bom-plain"),
    ] {
        let raw = std::fs::read(out.join(rel)).unwrap();
        assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]), "{rel} lost UTF-8 BOM");
        let text = std::str::from_utf8(&raw[3..]).unwrap();
        assert!(text.contains("\r\n"), "{rel} lost CRLF");
        assert!(
            !text.replace("\r\n", "").contains('\n'),
            "{rel} introduced bare LF: {text:?}"
        );
        assert!(
            text.contains(&format!("id: {expected_id}\r\n")),
            "{rel} missing id line: {text:?}"
        );
    }

    for (rel, expected_id) in [
        ("notes/empty-colon.md", "empty-colon"),
        ("notes/empty-quotes.md", "empty-quotes"),
        ("notes/null-word.md", "null-word"),
        ("notes/null-tilde.md", "null-tilde"),
    ] {
        let text = std::fs::read_to_string(out.join(rel)).unwrap();
        let id_lines: Vec<&str> = text
            .lines()
            .filter(|l| l.trim_end_matches('\r').starts_with("id:"))
            .collect();
        assert_eq!(id_lines, vec![format!("id: {expected_id}")], "file={rel}");
    }
    let eq_raw = std::fs::read_to_string(out.join("notes/empty-quotes.md")).unwrap();
    assert!(eq_raw.contains("id: empty-quotes\r\n"));
}

#[test]
fn migrate_pin_ids_second_run_is_idempotent() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-idem");
    let pinned = tmp.path().join("pinned-idem");
    write_pin_ids_fixture(&src);

    let Outcome::Migrate(first) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src,
            out: Some(pinned.clone()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert_eq!(first.ids_pinned, 3);
    assert_eq!(first.ids_preserved, 1);

    let before_bytes: Vec<Vec<u8>> = [
        "notes/existing.md",
        "notes/sub/item.md",
        "archive/sub/item.md",
        "notes/plain-doc.md",
    ]
    .iter()
    .map(|rel| std::fs::read(pinned.join(rel)).unwrap())
    .collect();

    for req in [
        MigrateRequest {
            source: pinned.clone(),
            dry_run: true,
            pin_ids: true,
            ..MigrateRequest::default()
        },
        MigrateRequest {
            source: pinned.clone(),
            in_place: true,
            force: true,
            pin_ids: true,
            ..MigrateRequest::default()
        },
    ] {
        let Outcome::Migrate(again) = Engine::new(&pinned)
            .with_cache_dir(tmp.path().join("cache"))
            .execute(Request::Migrate(req))
            .unwrap()
        else {
            panic!("expected Migrate outcome");
        };
        assert_eq!(again.files_scanned, 4);
        assert_eq!(again.ids_pinned, 0);
        assert_eq!(again.ids_preserved, 4);
        assert_eq!(again.entries_migrated, 0);
        assert!(again.diffs.is_empty());
    }

    let after_bytes: Vec<Vec<u8>> = [
        "notes/existing.md",
        "notes/sub/item.md",
        "archive/sub/item.md",
        "notes/plain-doc.md",
    ]
    .iter()
    .map(|rel| std::fs::read(pinned.join(rel)).unwrap())
    .collect();
    assert_eq!(before_bytes, after_bytes);
}

#[test]
fn migrate_pin_ids_multi_kb_preserves_kb_yaml_meta_and_emits_library_toml() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("multi-src");
    let out = tmp.path().join("multi-out");

    Engine::new(tmp.path())
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Init(InitRequest {
            dir: src.join("alpha"),
            name: Some("alpha".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();
    std::fs::create_dir_all(src.join("alpha/notes")).unwrap();
    std::fs::create_dir_all(src.join("alpha/.kb/meta")).unwrap();
    std::fs::write(
        src.join("alpha/notes/existing-entry.md"),
        "---\nid: existing-entry\ntitle: Existing Alpha\ntype: note\n---\n\nAlpha existing body.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("alpha/notes/new-alpha.md"),
        "---\ntitle: New Alpha\ntype: note\n---\n\nNeeds pin.\n",
    )
    .unwrap();
    let meta_line = "{\"id\":\"m-1\",\"ts\":\"2026-10-01T00:00:00Z\",\"kind\":\"work_log\",\"target\":\"entry\",\"author\":\"tester\",\"note\":\"keep verbatim\"}\n";
    std::fs::write(src.join("alpha/.kb/meta/existing-entry.jsonl"), meta_line).unwrap();

    std::fs::create_dir_all(src.join("beta/notes")).unwrap();
    let beta_kb_yaml = "name: beta\ndescription: Legacy v1 KB\n";
    std::fs::write(src.join("beta/kb.yaml"), beta_kb_yaml).unwrap();
    std::fs::write(
        src.join("beta/notes/new-beta.md"),
        "---\ntitle: New Beta\ntype: note\n---\n\nBeta needs pin.\n",
    )
    .unwrap();

    let alpha_kb_yaml = std::fs::read(src.join("alpha/kb.yaml")).unwrap();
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
        panic!("expected Migrate outcome");
    };
    assert_eq!(res.kbs_migrated, vec!["alpha", "beta"]);
    assert_eq!(res.ids_preserved, 1);
    assert_eq!(res.ids_pinned, 2);
    assert!(res.warnings.iter().any(|w| w.contains("beta")));

    assert_eq!(
        std::fs::read(out.join("alpha/kb.yaml")).unwrap(),
        alpha_kb_yaml
    );
    assert_eq!(
        std::fs::read_to_string(out.join("beta/kb.yaml")).unwrap(),
        beta_kb_yaml
    );
    assert_eq!(
        std::fs::read_to_string(out.join("alpha/.kb/meta/existing-entry.jsonl")).unwrap(),
        meta_line
    );
    let lib_toml = std::fs::read_to_string(out.join(".fes2-library.toml")).unwrap();
    assert!(lib_toml.contains("[kbs.alpha]") && lib_toml.contains("[kbs.beta]"));
    let a_new = std::fs::read_to_string(out.join("alpha/notes/new-alpha.md")).unwrap();
    let b_new = std::fs::read_to_string(out.join("beta/notes/new-beta.md")).unwrap();
    assert!(a_new.contains("id: new-alpha") && b_new.contains("id: new-beta"));
}
