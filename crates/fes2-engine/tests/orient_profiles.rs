#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EntryProjection, EpistemicState, ErrorCode, MetaAppendRequest, MetaKind,
    OrientRequest, Outcome, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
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

fn setup_rich_kb(root: &Path) -> Engine {
    let kb_dir = root.join("kb");
    let cache_dir = root.join("cache");
    std::fs::create_dir_all(kb_dir.join("docs")).unwrap();
    let yaml = r#"version: 2
name: work
relations:
  parent: { inverse: children }
  hubs: { inverse: hub_members }
types:
  hub:
    fields:
      status: { type: text }
  epic:
    fields:
      status: { type: text }
  task:
    fields:
      status: { type: text }
      parent: { type: ref, target_types: [epic], inverse: children }
      hubs: { type: ref_list, target_types: [hub], inverse: hub_members }
      secret_field: { type: text }
orient_profiles:
  worker:
    budget_words: 1500
    sections:
      - name: focal
        source: entry
        id: "{id}"
        keep: [id, title, status]
        meta_tail: { verification: 5, pass_log: 5, work_log: 5 }
        meta_tail_cap_words: 45
        priority_kinds: [verification, pass_log]
      - name: parent_epic
        source: entry
        id: "{parent}"
        keep: [id, status]
      - name: peer_tasks
        source: siblings
        from: parent
        max: 2
        keep: [id, status]
      - name: topic_hubs
        source: hubs
        max: 2
        keep: [id, status]
      - name: guide
        source: file
        path: "docs/missing.md#Overview"
        fallback_glob: "docs/*.md#Overview"
        cap_words: 60
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("docs/alpha-guide.md"),
        "# Intro\n\nSkip intro.\n\n## Overview\n\nAlpha map guidance for workers.\n\n## Tail\n\nSkip tail.\n",
    )
    .unwrap();
    Engine::new(&kb_dir).with_cache_dir(&cache_dir)
}

#[test]
fn orient_interpolates_parent_resolves_siblings_hubs_and_fallback_file_heading() {
    let tmp = TempDir::new().unwrap();
    let engine = setup_rich_kb(tmp.path());

    create_entry(
        &engine,
        None,
        "epic",
        "epic-1",
        BTreeMap::from([("status".into(), json!("active"))]),
        "Epic body.",
    );
    create_entry(
        &engine,
        None,
        "hub",
        "hub-1",
        BTreeMap::from([("status".into(), json!("curated"))]),
        "Hub one body.",
    );
    create_entry(
        &engine,
        None,
        "hub",
        "hub-2",
        BTreeMap::from([("status".into(), json!("curated"))]),
        "Hub two body.",
    );
    create_entry(
        &engine,
        None,
        "hub",
        "hub-3",
        BTreeMap::from([("status".into(), json!("curated"))]),
        "Hub three body.",
    );

    create_entry(
        &engine,
        None,
        "task",
        "t-focal",
        BTreeMap::from([
            ("status".into(), json!("open")),
            ("parent".into(), json!("epic-1")),
            ("hubs".into(), json!(["hub-1", "hub-2", "hub-3"])),
            ("secret_field".into(), json!("confidential")),
        ]),
        "Focal task prose body with clear instructions.",
    );
    for peer in ["t-peer-1", "t-peer-2", "t-peer-3"] {
        create_entry(
            &engine,
            None,
            "task",
            peer,
            BTreeMap::from([
                ("status".into(), json!("open")),
                ("parent".into(), json!("epic-1")),
            ]),
            "Sibling body.",
        );
    }
    create_entry(
        &engine,
        None,
        "task",
        "t-orphan",
        BTreeMap::from([("status".into(), json!("open"))]),
        "Orphan task with no parent or hubs.",
    );

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("worker".into()),
            id: Some("t-focal".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };

    // Parent resolved via {parent} even though focal keep=[id, title, status] stripped parent
    let parents = &out.sections["parent_epic"];
    assert_eq!(parents.len(), 1);
    assert_eq!(parents[0].id, "epic-1");

    // Siblings excluded focal itself and bounded by max=2
    let peers = &out.sections["peer_tasks"];
    assert_eq!(peers.len(), 2);
    assert!(peers.iter().all(|h| h.id != "t-focal"));
    assert!(out.left_out.iter().any(|l| l.section == "peer_tasks"));

    // Hubs expanded with max=2 and lenient keep=[id, status]
    let hubs = &out.sections["topic_hubs"];
    assert_eq!(hubs.len(), 2);
    assert!(out.left_out.iter().any(|l| l.section == "topic_hubs"));

    // File fallback_glob + #Overview section extract
    let guide = &out.sections["guide"];
    assert_eq!(guide.len(), 1);
    let snip = guide[0].snippet.as_deref().unwrap();
    assert!(snip.contains("Alpha map guidance"), "snip={snip}");
    assert!(!snip.contains("Skip intro"), "snip={snip}");
    assert!(!snip.contains("Skip tail"), "snip={snip}");

    // Missing optional {parent}, siblings, and hubs skip gracefully without erroring
    assert_missing_optional_refs_skip_gracefully(&engine);
}

fn assert_missing_optional_refs_skip_gracefully(engine: &Engine) {
    let outcome = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("worker".into()),
            id: Some("t-orphan".into()),
            ..OrientRequest::default()
        }))
        .unwrap();
    if let Outcome::Orient(orphan_out) = outcome {
        assert!(!orphan_out.sections.contains_key("parent_epic"));
        assert!(!orphan_out.sections.contains_key("peer_tasks"));
        assert!(!orphan_out.sections.contains_key("topic_hubs"));
        assert!(orphan_out.sections.contains_key("guide"));
    } else {
        assert_eq!("Orient", "non-Orient");
    }
}

#[test]
fn orient_file_source_blocks_traversal_and_symlink_escapes_with_outside_kb_root() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let outside_dir = tmp.path().join("outside");
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(outside_dir.join("secret.md"), "# Secret\n\nPrivate.\n").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            outside_dir.join("secret.md"),
            kb_dir.join("notes/escape-file.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside_dir, kb_dir.join("notes/escape-dir")).unwrap();
        std::os::unix::fs::symlink(
            outside_dir.join("nonexistent.md"),
            kb_dir.join("notes/broken-escape.md"),
        )
        .unwrap();
    }

    #[allow(unused_mut)]
    let mut cases = vec![
        ("dotdot", "../outside/secret.md", None),
        ("nested_dotdot", "notes/../../outside/secret.md", None),
        ("abs_path", "/etc/passwd", None),
        ("glob_dotdot", "notes/missing.md", Some("../outside/*.md")),
    ];
    // The symlink fixtures above only exist on Unix.
    #[cfg(unix)]
    cases.extend([
        ("symlink_file", "notes/escape-file.md", None),
        ("symlink_dir", "notes/escape-dir/secret.md", None),
        ("broken_symlink", "notes/broken-escape.md", None),
        ("glob_symlink", "notes/missing.md", Some("notes/*.md")),
    ]);

    let init_yaml = "version: 2\nname: sec\ntypes:\n  note:\n    fields: {}\n";
    std::fs::write(kb_dir.join("kb.yaml"), init_yaml).unwrap();
    let init_eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_entry(&init_eng, None, "note", "n1", BTreeMap::new(), "Body.");

    for (label, path, fallback) in cases {
        let fb_line = fallback.map_or(String::new(), |g| {
            format!("        fallback_glob: \"{g}\"\n")
        });
        let yaml = format!(
            "version: 2\nname: sec\ntypes:\n  note:\n    fields: {{}}\norient_profiles:\n  p:\n    budget_words: 1000\n    sections:\n      - name: f\n        source: file\n        path: \"{path}\"\n{fb_line}"
        );
        std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
        let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
        let err = eng
            .execute(Request::Orient(OrientRequest {
                profile: Some("p".into()),
                id: Some("n1".into()),
                ..OrientRequest::default()
            }))
            .unwrap_err();
        assert_eq!(
            err.code,
            ErrorCode::OutsideKbRoot,
            "case '{label}' expected OutsideKbRoot, got {:?}: {}",
            err.code,
            err.message
        );
    }
}

#[test]
fn orient_word_capped_meta_tail_honors_priority_kinds_and_summarizes_omitted() {
    let tmp = TempDir::new().unwrap();
    let engine = setup_rich_kb(tmp.path());
    create_entry(
        &engine,
        None,
        "task",
        "t-meta",
        BTreeMap::from([("status".into(), json!("open"))]),
        "Short body.",
    );

    // Append 3 long work_log (low priority), 2 pass_log, and 2 verification (high priority)
    for i in 1..=3 {
        let long_note = format!(
            "worklog {i} {}",
            (0..15)
                .map(|n| format!("w{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        engine
            .execute(Request::MetaAppend(MetaAppendRequest {
                kb: None,
                id: "t-meta".into(),
                kind: MetaKind::WorkLog,
                target: "entry".into(),
                note: long_note,
                author: "worker-a".into(),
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
    for i in 1..=2 {
        engine
            .execute(Request::MetaAppend(MetaAppendRequest {
                kb: None,
                id: "t-meta".into(),
                kind: MetaKind::PassLog,
                target: "entry".into(),
                note: format!("pass {i} tight summary"),
                author: "reviser".into(),
                quote: None,
                source_ref: None,
                scope: None,
                verdict: Some("revised".into()),
                resolved: false,
                supersedes: None,
                data: BTreeMap::new(),
            }))
            .unwrap();
    }
    for i in 1..=2 {
        engine
            .execute(Request::MetaAppend(MetaAppendRequest {
                kb: None,
                id: "t-meta".into(),
                kind: MetaKind::Verification,
                target: "entry".into(),
                note: format!("verif {i} confirmed"),
                author: "checker".into(),
                quote: None,
                source_ref: Some("src-1".into()),
                scope: None,
                verdict: Some("verified".into()),
                resolved: false,
                supersedes: None,
                data: BTreeMap::new(),
            }))
            .unwrap();
    }

    let Outcome::Orient(out) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("worker".into()),
            id: Some("t-meta".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = out.focal_entry.unwrap();
    // Priority kinds verification + pass_log fit inside 45-word meta_tail cap; long work_logs omitted
    assert!(focal
        .meta_tail
        .iter()
        .any(|m| m.record.kind == MetaKind::Verification));
    assert!(focal
        .meta_tail
        .iter()
        .any(|m| m.record.kind == MetaKind::PassLog));
    assert_eq!(focal.meta_tail_omitted.get("work_log").copied(), Some(3));
    assert!(out
        .left_out
        .iter()
        .any(|l| l.reason.contains("omitted 3 older 'work_log'")));
}

#[test]
fn orient_cold_copy_strips_fields_meta_epistemic_and_sections_while_honoring_budget() {
    let tmp = TempDir::new().unwrap();
    let engine = setup_rich_kb(tmp.path());
    create_entry(
        &engine,
        None,
        "epic",
        "epic-c",
        BTreeMap::from([("status".into(), json!("active"))]),
        "Epic body.",
    );
    let long_prose = (0..40)
        .map(|i| format!("prose{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    create_entry(
        &engine,
        None,
        "task",
        "t-cold",
        BTreeMap::from([
            ("status".into(), json!("open")),
            ("parent".into(), json!("epic-c")),
            ("secret_field".into(), json!("do-not-leak")),
        ]),
        &long_prose,
    );
    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "t-cold".into(),
            kind: MetaKind::Challenge,
            target: "entry".into(),
            note: "Secret reviewer challenge".into(),
            author: "reviewer".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
        }))
        .unwrap();

    let Outcome::Orient(cold) = engine
        .execute(Request::Orient(OrientRequest {
            profile: Some("worker".into()),
            id: Some("t-cold".into()),
            budget_words: Some(12),
            cold_copy: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(cold.cold_copy);
    assert!(cold.sections.is_empty());
    let focal: EntryProjection = cold.focal_entry.unwrap();
    assert!(focal.fields.is_empty());
    assert!(focal.meta_tail.is_empty());
    assert!(focal.meta_tail_omitted.is_empty());
    assert_eq!(focal.epistemic.state, EpistemicState::Unverified);
    assert_eq!(focal.epistemic.open_challenges, 0);
    assert!(focal.body_truncated);
    assert_eq!(focal.body.split_whitespace().count(), 12);

    // Cold copy without ID fails cleanly with InvalidArgument
    let err = engine
        .execute(Request::Orient(OrientRequest {
            cold_copy: true,
            ..OrientRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}
