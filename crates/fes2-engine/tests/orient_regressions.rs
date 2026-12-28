#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, ErrorCode, KbSchema, MetaAppendRequest, MetaKind, OrientRequest,
    Outcome, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::path::Path;
use tempfile::TempDir;

fn create_note(engine: &Engine, id: &str, body: &str) {
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".to_owned(),
            id: Some(id.to_owned()),
            title: format!("Title for {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: body.to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

fn append_comment(engine: &Engine, id: &str, note: &str) {
    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: id.to_owned(),
            kind: MetaKind::Comment,
            target: "entry".to_owned(),
            note: note.to_owned(),
            author: "reviewer".to_owned(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
        }))
        .unwrap();
}

#[cfg(unix)]
fn write_file_profile_kb(kb_dir: &Path, fallback_glob: &str) {
    let yaml = format!(
        r#"version: 2
name: filefix
types:
  note:
    fields: {{}}
orient_profiles:
  p:
    budget_words: 1000
    sections:
      - name: guide
        source: file
        path: "docs/missing.md"
        fallback_glob: "{fallback_glob}"
"#
    );
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
}

#[cfg(unix)]
#[test]
fn fallback_glob_breaks_internal_symlink_cycles_and_isolates_unrelated_symlinks() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(kb_dir.join("docs/sub")).unwrap();
    std::fs::create_dir_all(kb_dir.join("scratch")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(kb_dir.join("docs/good.md"), "# Good\n\nValid doc.\n").unwrap();

    // Unrelated broken/external symlinks in scratch/ and KB root.
    std::os::unix::fs::symlink(
        outside.join("dangling.md"),
        kb_dir.join("scratch/broken.md"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.join("dangling.md"), kb_dir.join("root-broken.md")).unwrap();

    // Internal symlink directory cycle under docs/sub/.
    std::os::unix::fs::symlink(&kb_dir, kb_dir.join("docs/sub/up")).unwrap();
    std::os::unix::fs::symlink(kb_dir.join("docs"), kb_dir.join("docs/sub/loop")).unwrap();

    write_file_profile_kb(&kb_dir, "docs/**/*.md");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&eng, "n-1", "Focal body.");

    let Outcome::Orient(out) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient outcome");
    };
    let paths: Vec<&str> = out.sections["guide"]
        .iter()
        .map(|h| h.path.as_str())
        .collect();
    assert!(
        paths.contains(&"docs/good.md"),
        "expected docs/good.md, got {paths:?}"
    );

    // Matching broken symlink inside docs/ still fails closed with OutsideKbRoot.
    std::os::unix::fs::symlink(
        outside.join("dangling.md"),
        kb_dir.join("docs/bad-target.md"),
    )
    .unwrap();
    let err = Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::OutsideKbRoot);
}

#[test]
fn file_hit_does_not_collide_with_indexed_entry_having_same_stem() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("_templates")).unwrap();

    let yaml = r#"version: 2
name: collide
types:
  task:
    default_path: "tasks/{id}.md"
    fields: {}
orient_profiles:
  p:
    budget_words: 1000
    sections:
      - name: plain_file
        source: file
        path: "_templates/t-focal.md"
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "task".into(),
        id: Some("t-focal".into()),
        title: "Indexed Task".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Task body.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "t-focal".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        note: "verified".into(),
        author: "auditor".into(),
        quote: None,
        source_ref: Some("src-1".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
    }))
    .unwrap();

    // Unindexed plain workspace file at _templates/t-focal.md shares stem `t-focal`
    // with tasks/t-focal.md but must keep its relative path and Unverified state.
    std::fs::write(
        kb_dir.join("_templates/t-focal.md"),
        "# Plain Guide\n\nSeparate workspace file.\n",
    )
    .unwrap();

    let Outcome::Orient(out) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("t-focal".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient outcome");
    };
    let hit = &out.sections["plain_file"][0];
    assert_eq!(hit.entry_ref, "collide:_templates/t-focal.md");
    assert_eq!(hit.epistemic_state, EpistemicState::Unverified);
}

#[test]
fn oversized_newer_meta_record_stops_admitting_older_records_of_same_kind() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: ordercap
types:
  note:
    fields: {}
orient_profiles:
  p:
    budget_words: 1000
    sections:
      - name: focal
        source: entry
        id: "{id}"
        meta_tail: { comment: 5 }
        meta_tail_cap_words: 20
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&eng, "n-1", "Body.");

    // Older small comment, followed by a newer oversized comment (~30 words).
    append_comment(&eng, "n-1", "small old");
    append_comment(
        &eng,
        "n-1",
        "w1 w2 w3 w4 w5 w6 w7 w8 w9 w10 w11 w12 w13 w14 w15 w16 w17 w18 w19 w20 w21 w22 w23 w24",
    );

    let Outcome::Orient(out) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("p".into()),
            id: Some("n-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient outcome");
    };
    let focal = out.focal_entry.unwrap();
    assert!(
        focal.meta_tail.is_empty(),
        "older small comment must not overtake skipped newer oversized comment"
    );
    assert_eq!(focal.meta_tail_omitted.get("comment").copied(), Some(2));
}

#[test]
fn orient_schema_rejects_duplicate_section_names_and_malformed_fallback_glob() {
    let dup_yaml = r#"version: 2
name: dup
types:
  note:
    fields: {}
orient_profiles:
  p:
    budget_words: 500
    sections:
      - name: sec
        source: hubs
      - name: sec
        source: hubs
"#;
    let err_dup = KbSchema::parse_yaml(dup_yaml).unwrap_err();
    assert_eq!(err_dup.code, ErrorCode::SchemaMismatch);
    assert!(err_dup.message.contains("duplicate section name 'sec'"));

    let bad_glob = r#"version: 2
name: badglob
types:
  note:
    fields: {}
orient_profiles:
  p:
    budget_words: 500
    sections:
      - name: g
        source: file
        path: "docs/a.md"
        fallback_glob: "docs/[unclosed"
"#;
    let err_glob = KbSchema::parse_yaml(bad_glob).unwrap_err();
    assert_eq!(err_glob.code, ErrorCode::SchemaMismatch);
    assert!(err_glob.message.contains("malformed fallback_glob"));
}
