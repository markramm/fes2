#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
#[cfg(unix)]
use fes2_model::ErrorCode;
use fes2_model::{
    Capability, CreateRequest, MetaAppendRequest, MetaKind, OrientRequest, Outcome, Principal,
    Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

fn create_entry(
    engine: &Engine,
    kb: Option<&str>,
    entry_type: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    engine
        .execute(Request::Create(CreateRequest {
            kb: kb.map(str::to_owned),
            entry_type: entry_type.to_owned(),
            id: Some(id.to_owned()),
            title: format!("Title for {id}"),
            summary: Some(format!("Summary for {id}")),
            tags: Vec::new(),
            fields,
            body: body.to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

fn append_meta(engine: &Engine, id: &str, kind: MetaKind, note: &str, verdict: Option<&str>) {
    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: id.to_owned(),
            kind,
            target: "entry".to_owned(),
            note: note.to_owned(),
            author: "agent-a".to_owned(),
            quote: None,
            source_ref: (kind == MetaKind::Verification).then(|| "audit.log".to_owned()),
            scope: None,
            verdict: verdict.map(str::to_owned),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
        }))
        .unwrap();
}

fn seed_file_source_fixture(kb_dir: &Path, outside_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("docs/maps")).unwrap();
    std::fs::create_dir_all(outside_dir).unwrap();
    std::fs::write(outside_dir.join("secret.md"), "# Secret\n\nOutside.\n").unwrap();

    let fenced_doc = concat!(
        "# Top\n\n",
        "```markdown\n",
        "## Overview\n\nFake fenced overview.\n",
        "```\n\n",
        "## Overview\n\n",
        "Real overview intro.\n\n",
        "~~~\n",
        "## Sibling\n\nFake tilde fence boundary.\n",
        "~~~\n\n",
        "### Nested Detail\n\n",
        "Included nested detail.\n\n",
        "## Sibling\n\n",
        "Must not appear.\n",
    );
    std::fs::write(kb_dir.join("docs/fenced.md"), fenced_doc).unwrap();
    std::fs::write(
        kb_dir.join("docs/maps/a-first.md"),
        "# First\n\nAlpha map one two three four five six seven eight nine ten.\n",
    )
    .unwrap();
    std::fs::write(
        kb_dir.join("docs/maps/b-second.md"),
        "# Second\n\nBeta map.\n",
    )
    .unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(
        kb_dir.join("docs/fenced.md"),
        kb_dir.join("docs/in-kb-link.md"),
    )
    .unwrap();
}

#[test]
fn file_source_fenced_nested_headings_primary_vs_fallback_and_symlinks() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let outside_dir = tmp.path().join("outside");
    seed_file_source_fixture(&kb_dir, &outside_dir);

    let yaml = r#"version: 2
name: filetest
types:
  note:
    fields: {}
orient_profiles:
  reader:
    budget_words: 1500
    sections:
      - name: fenced_extract
        source: file
        path: "docs/fenced.md"
        heading: "Overview"
      - name: primary_skips_glob
        source: file
        path: "docs/maps/a-first.md"
        fallback_glob: "docs/maps/*.md"
      - name: fallback_bounded
        source: file
        path: "docs/maps/missing.md"
        fallback_glob: "docs/maps/*.md"
        max: 1
        cap_words: 20
      - name: missing_heading
        source: file
        path: "docs/fenced.md#DoesNotExist"
      - name: in_kb_symlink
        source: file
        path: "docs/in-kb-link.md#Overview"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_entry(&engine, None, "note", "n-1", BTreeMap::new(), "Focal.");

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("reader".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };

    let snip = out.sections["fenced_extract"][0]
        .snippet
        .as_deref()
        .unwrap();
    assert!(snip.contains("Real overview intro."), "snip={snip}");
    assert!(snip.contains("Included nested detail."), "snip={snip}");
    assert!(!snip.contains("Fake fenced overview"), "snip={snip}");
    assert!(!snip.contains("Must not appear"), "snip={snip}");

    assert_eq!(out.sections["primary_skips_glob"].len(), 1);
    assert_eq!(
        out.sections["primary_skips_glob"][0].path,
        "docs/maps/a-first.md"
    );
    assert_eq!(out.sections["fallback_bounded"].len(), 1);
    assert!(out.left_out.iter().any(
        |l| l.section == "fallback_bounded" && l.reason.contains("exceeded 1-item section max")
    ));
    assert!(!out.sections.contains_key("missing_heading"));
    // The in-KB symlink fixture is only created on Unix.
    #[cfg(unix)]
    assert_eq!(out.sections["in_kb_symlink"].len(), 1);

    #[cfg(unix)]
    assert_glob_symlink_escapes_blocked(&kb_dir, &cache_dir, &outside_dir);
}

#[cfg(unix)]
fn assert_glob_symlink_escapes_blocked(kb_dir: &Path, cache_dir: &Path, outside_dir: &Path) {
    let sub_dir = kb_dir.join("docs/sub");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::os::unix::fs::symlink(outside_dir, sub_dir.join("escape-dir")).unwrap();
    let yaml_dir = "version: 2\nname: filetest\ntypes:\n  note:\n    fields: {}\norient_profiles:\n  p:\n    budget_words: 500\n    sections:\n      - name: g\n        source: file\n        path: \"docs/sub/missing.md\"\n        fallback_glob: \"docs/sub/**/*.md\"\n";
    std::fs::write(kb_dir.join("kb.yaml"), yaml_dir).unwrap();
    let err = Engine::new(kb_dir)
        .with_cache_dir(cache_dir)
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::OutsideKbRoot);

    std::fs::remove_file(sub_dir.join("escape-dir")).unwrap();
    std::os::unix::fs::symlink(outside_dir.join("nope.md"), sub_dir.join("broken.md")).unwrap();
    let err_broken = Engine::new(kb_dir)
        .with_cache_dir(cache_dir)
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_broken.code, ErrorCode::OutsideKbRoot);
}

fn seed_interpolation_kb(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir.join("guides/editorial")).unwrap();
    std::fs::write(
        kb_dir.join("guides/editorial/map.md"),
        "# Map\n\n## Rules\n\nEditorial rules text.\n",
    )
    .unwrap();
    let yaml = r#"version: 2
name: interp
relations:
  related: { inverse: related }
types:
  ref_item:
    fields: {}
  task:
    fields:
      related: { type: ref_list, target_types: [ref_item], inverse: related }
      issue_num: { type: number }
      track: { type: text }
      optional_empty: { type: text }
orient_profiles:
  worker:
    budget_words: 1500
    sections:
      - name: related_list
        source: entry
        id: "{related}"
        keep: [id, title]
      - name: numbered_item
        source: entry
        id: "issue-{issue_num}"
      - name: missing_field_ref
        source: entry
        id: "{nonexistent_ref}"
      - name: empty_field_ref
        source: entry
        id: "{optional_empty}"
      - name: composite_missing
        source: entry
        id: "issue-{missing_num}"
      - name: track_guide
        source: file
        path: "guides/{track}/map.md#Rules"
      - name: missing_track_guide
        source: file
        path: "guides/{missing_track}/map.md#Rules"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
}

#[test]
fn interpolation_handles_list_scalar_composite_and_missing_optional_fields() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    seed_interpolation_kb(&kb_dir);
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    for id in ["rel-1", "rel-2", "issue-42"] {
        create_entry(&engine, None, "ref_item", id, BTreeMap::new(), "Target.");
    }
    create_entry(
        &engine,
        None,
        "task",
        "t-1",
        BTreeMap::from([
            ("related".into(), json!(["rel-1", "rel-2"])),
            ("issue_num".into(), json!(42)),
            ("track".into(), json!("editorial")),
            ("optional_empty".into(), json!("")),
        ]),
        "Task body.",
    );

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("worker".into()),
            id: Some("t-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };

    let rel_ids: Vec<&str> = out.sections["related_list"]
        .iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(rel_ids, vec!["rel-1", "rel-2"]);
    assert_eq!(out.sections["numbered_item"][0].id, "issue-42");
    assert_eq!(out.sections["track_guide"].len(), 1);
    assert!(out.sections["track_guide"][0]
        .snippet
        .as_deref()
        .unwrap()
        .contains("Editorial rules text."));
    for absent in [
        "missing_field_ref",
        "empty_field_ref",
        "composite_missing",
        "missing_track_guide",
    ] {
        assert!(!out.sections.contains_key(absent), "unexpected {absent}");
    }
}

struct PublicOnlyAuthorizer;

impl Authorizer for PublicOnlyAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "public" && cap == Capability::Read,
            _ => false,
        }
    }
}

fn setup_scoped_library(root: &Path) -> Engine {
    let pub_dir = root.join("public");
    let sec_dir = root.join("secret");
    std::fs::create_dir_all(&pub_dir).unwrap();
    std::fs::create_dir_all(&sec_dir).unwrap();

    let schema = r#"version: 2
name: scoped
relations:
  parent: { inverse: children }
  hubs: { inverse: hub_members }
types:
  epic:
    fields: {}
  hub:
    fields: {}
  task:
    fields:
      parent: { type: ref, target_types: [epic, "secret:epic", "public:epic"], inverse: children }
      hubs: { type: ref_list, target_types: [hub, "secret:hub", "public:hub"], inverse: hub_members }
orient_profiles:
  bounded:
    budget_words: 2000
    sections:
      - name: parent_epic
        source: entry
        id: "{parent}"
      - name: peers
        source: siblings
        from: parent
        max: 2
      - name: topic_hubs
        source: hubs
        max: 2
  unbounded:
    budget_words: 2000
    sections:
      - name: parent_epic
        source: entry
        id: "{parent}"
      - name: peers
        source: siblings
        from: parent
        max: 10
      - name: topic_hubs
        source: hubs
        max: 10
"#;
    std::fs::write(pub_dir.join("kb.yaml"), schema).unwrap();
    std::fs::write(sec_dir.join("kb.yaml"), schema).unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"scoped-lib\"\n[kbs.public]\npath = \"public\"\n[kbs.secret]\npath = \"secret\"\n",
    )
    .unwrap();

    let engine = Engine::new(root)
        .with_cache_dir(root.join("cache"))
        .with_authorizer(Arc::new(PublicOnlyAuthorizer));
    seed_scoped_entries(&engine);
    engine
}

fn seed_scoped_entries(engine: &Engine) {
    type ScopedSeed<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, &'a [&'a str]);
    let admin = Principal::local("admin");
    let entries: &[ScopedSeed<'_>] = &[
        ("secret", "epic", "ep-sec", None, &[]),
        ("secret", "hub", "h-sec", None, &[]),
        ("public", "hub", "h-1", None, &[]),
        ("public", "hub", "h-2", None, &[]),
        ("public", "hub", "h-3", None, &[]),
        ("secret", "task", "t-sec", Some("secret:ep-sec"), &[]),
        (
            "public",
            "task",
            "t-1",
            Some("secret:ep-sec"),
            &["secret:h-sec", "public:h-1", "public:h-2", "public:h-3"],
        ),
        ("public", "task", "t-2", Some("secret:ep-sec"), &[]),
        ("public", "task", "t-3", Some("secret:ep-sec"), &[]),
        ("public", "task", "t-4", Some("secret:ep-sec"), &[]),
    ];
    for (kb, etype, id, parent, hubs) in entries {
        let mut fields = BTreeMap::new();
        if let Some(p) = parent {
            fields.insert("parent".into(), json!(p));
        }
        if !hubs.is_empty() {
            fields.insert("hubs".into(), json!(hubs));
        }
        engine
            .execute_as(
                &admin,
                Request::Create(CreateRequest {
                    kb: Some((*kb).into()),
                    entry_type: (*etype).into(),
                    id: Some((*id).into()),
                    title: (*id).into(),
                    summary: None,
                    tags: Vec::new(),
                    fields,
                    body: "Body.".into(),
                    dry_run: false,
                }),
            )
            .unwrap();
    }
}

#[test]
fn siblings_and_hubs_enforce_max_cap_and_read_scope_across_kbs() {
    let tmp = TempDir::new().unwrap();
    let engine = setup_scoped_library(tmp.path());
    let admin = Principal::local("admin");
    let reader = Principal::token("reader-agent");

    let Outcome::Orient(reader_out) = engine
        .execute_as(
            &reader,
            Request::Orient(OrientRequest {
                profile: Some("bounded".into()),
                id: Some("public:t-1".into()),
                ..OrientRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(!reader_out.sections.contains_key("parent_epic"));
    let peers = &reader_out.sections["peers"];
    assert_eq!(peers.len(), 2);
    assert!(peers.iter().all(|h| h.kb == "public" && h.id != "t-1"));
    assert!(reader_out
        .left_out
        .iter()
        .any(|l| l.section == "peers" && l.reason.contains("exceeded 2-item section max")));

    let hubs = &reader_out.sections["topic_hubs"];
    assert_eq!(hubs.len(), 2);
    assert!(hubs.iter().all(|h| h.kb == "public"));
    assert!(reader_out
        .left_out
        .iter()
        .any(|l| l.section == "topic_hubs" && l.reason.contains("exceeded 2-item section max")));

    let Outcome::Orient(admin_out) = engine
        .execute_as(
            &admin,
            Request::Orient(OrientRequest {
                profile: Some("unbounded".into()),
                id: Some("public:t-1".into()),
                ..OrientRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(
        admin_out.sections["parent_epic"][0].entry_ref,
        "secret:ep-sec"
    );
    assert!(admin_out.sections["peers"]
        .iter()
        .any(|h| h.entry_ref == "secret:t-sec"));
    assert!(admin_out.sections["topic_hubs"]
        .iter()
        .any(|h| h.entry_ref == "secret:h-sec"));
}

#[test]
fn profile_meta_tail_words_alias_partial_omission_and_budget_trim_accumulate() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: metacap
types:
  note:
    fields:
      status: { type: text }
orient_profiles:
  profile_level:
    budget_words: 500
    meta_tail_words: 24
    priority_kinds: [verification, pass_log]
    sections: []
  tight_budget:
    budget_words: 28
    sections:
      - name: focal
        source: entry
        id: "{id}"
        keep: [id, title, status]
        meta_tail: { verification: 5, comment: 5 }
        meta_tail_cap_words: 34
        priority_kinds: [verification]
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_entry(
        &engine,
        None,
        "note",
        "n-meta",
        BTreeMap::from([("status".into(), json!("open"))]),
        "One two three four five six.",
    );

    // 3 comments (~10 words each with overhead 8) + 1 verification (~10 words)
    append_meta(&engine, "n-meta", MetaKind::Comment, "c1 a b", None);
    append_meta(&engine, "n-meta", MetaKind::Comment, "c2 a b", None);
    append_meta(&engine, "n-meta", MetaKind::Comment, "c3 a b", None);
    append_meta(
        &engine,
        "n-meta",
        MetaKind::Verification,
        "v1 ok",
        Some("verified"),
    );

    let Outcome::Orient(prof_out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("profile_level".into()),
            id: Some("n-meta".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let f1 = prof_out.focal_entry.unwrap();
    // 24 words fits verification (10w) + newest comment c3 (11w) = 21w; c1 and c2 omitted
    assert_eq!(f1.meta_tail.len(), 2);
    assert_eq!(f1.meta_tail[0].record.note, "c3 a b");
    assert_eq!(f1.meta_tail[1].record.note, "v1 ok");
    assert_eq!(f1.meta_tail_omitted.get("comment").copied(), Some(2));
    assert!(prof_out
        .left_out
        .iter()
        .any(|l| l.section == "focal_entry" && l.reason.contains("omitted 2 older 'comment'")));

    // Under tight budget_words=28, meta_tail_cap_words=34 omits 1 comment first, then budget_words trims 2 more -> total 3
    let Outcome::Orient(tight_out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("tight_budget".into()),
            id: Some("n-meta".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let f2 = tight_out.focal_entry.unwrap();
    assert!(f2
        .meta_tail
        .iter()
        .any(|m| m.record.kind == MetaKind::Verification));
    assert_eq!(f2.meta_tail_omitted.get("comment").copied(), Some(3));
    assert!(tight_out
        .left_out
        .iter()
        .any(|l| l.reason.contains("omitted 1 older 'comment'")));
    assert!(tight_out
        .left_out
        .iter()
        .any(|l| l.reason.contains("omitted 2 older 'comment'")));
}
