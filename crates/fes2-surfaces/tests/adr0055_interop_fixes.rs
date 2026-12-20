//! Regression pins for the 2026-12-20 five-KB ADR-0055 interop findings:
//! - F1: Pyrite v1 `kb.yaml` with integer select `values:`/`enum:` and coexisting `values:`+`options:`
//! - F2: Preserving explicit frontmatter `id:` verbatim (leading `_`, uppercase, `:`)
//! - M1: Conservative `meta_fields: defaults` expansion (`#2640`)
//! - M2: Whole-field `data.value` record shape (`whole-field-history.json`)
//! - #2620: Explicit `null` (`~`) in file wins over ledger split sub-keys
//! - F4/F5: `fes migrate` leaves existing `kb.yaml` verbatim and creates no `.gitignore`
//! - F7/F8: Surgical block-list sub-key stripping preserves untouched lines and floats (`2935308.00`)
//! - F9: `fes migrate` refuses moving split sub-keys on duplicate-key items
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    default_meta_fields_for_type, GetRequest, KbSchema, MetaFieldDecl, MigrateRequest, Outcome,
    QueryRequest, Request,
};
use serde_json::Value;
use tempfile::TempDir;

#[test]
fn f1_opens_pyrite_v1_kb_yaml_with_integer_selects_and_dual_values_options() {
    let yaml = r#"name: research-v1
types:
  actor:
    fields:
      actor_tier:
        type: select
        values: [1, 2, 3, 4]
      status:
        type: select
        values: [active, archived]
        options: [active, archived]
      tier_enum:
        type: select
        enum: [1, 2, 3, 4]
"#;
    let schema = KbSchema::parse_yaml(yaml).expect("v1 kb.yaml must parse");
    assert_eq!(
        schema.types["actor"].fields["actor_tier"].options,
        vec!["1", "2", "3", "4"]
    );
    assert_eq!(
        schema.types["actor"].fields["status"].options,
        vec!["active", "archived"]
    );
    assert_eq!(
        schema.types["actor"].fields["tier_enum"].options,
        vec!["1", "2", "3", "4"]
    );

    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("cr");
    std::fs::create_dir_all(kb_dir.join("actors")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("actors/a1.md"),
        "---\nid: a1\ntype: actor\ntitle: Actor One\nactor_tier: 2\nstatus: active\ntier_enum: 3\n---\nBody.\n",
    )
    .unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: "a1".into(),
            ..Default::default()
        }))
        .expect("get succeeds on integer-select kb")
    else {
        panic!("expected Entry");
    };
    assert_eq!(got.fields["actor_tier"], Value::from(2));
}

#[test]
fn f2_preserves_explicit_ids_with_leading_underscore_uppercase_and_colons() {
    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("drafts");
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "name: drafts\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();

    let ids = [
        ("notes/about.md", "_about"),
        ("notes/triage.md", "_triage-wave-B-1"),
        ("notes/fc.md", "worker-loop:sample-item:fact-check:0"),
    ];
    for (rel, id) in ids {
        std::fs::write(
            kb_dir.join(rel),
            format!("---\nid: \"{id}\"\ntype: note\ntitle: Test {id}\n---\nBody.\n"),
        )
        .unwrap();
    }

    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    let Outcome::Query(q) = engine
        .execute(Request::Query(QueryRequest::default()))
        .expect("query succeeds")
    else {
        panic!("expected Query");
    };
    let found: Vec<&str> = q.hits.iter().map(|h| h.id.as_str()).collect();
    for (_, id) in ids {
        assert!(
            found.contains(&id),
            "explicit id '{id}' was rewritten or lost; found: {found:?}"
        );
        let Outcome::Entry(got) = engine
            .execute(Request::Get(GetRequest {
                id: id.to_owned(),
                ..Default::default()
            }))
            .unwrap_or_else(|e| panic!("fes get '{id}' failed: {}", e.message))
        else {
            panic!("expected Entry");
        };
        assert_eq!(got.id, id);
    }
}

#[test]
fn m1_defaults_expansion_is_conservative_and_matches_ruling() {
    assert_eq!(
        default_meta_fields_for_type(false),
        vec!["created_at", "updated_at", "reviews", "qa_assessments"]
    );
    assert_eq!(
        default_meta_fields_for_type(true),
        vec![
            "created_at",
            "updated_at",
            "reviews",
            "qa_assessments",
            "status_change_log",
            "agent_context",
            "evidence",
            "checkpoints",
        ]
    );

    let yaml = "name: d\nmeta_fields: defaults\ntypes:\n  note: {}\n  task: {}\n  backlog_item:\n    protocols:\n      claimable: { state: status }\n    fields:\n      status: { type: select, options: [open, done] }\n";
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    let note_decls = schema.effective_meta_fields(Some("note"));
    assert!(!note_decls
        .iter()
        .any(|d| matches!(d, MetaFieldDecl::ListItemSubKey { .. })));
    assert!(!note_decls.contains(&MetaFieldDecl::Whole("revision_log".into())));
    assert!(!note_decls.contains(&MetaFieldDecl::Whole("status_change_log".into())));

    let task_decls = schema.effective_meta_fields(Some("task"));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("status_change_log".into())));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("agent_context".into())));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("evidence".into())));
    assert!(task_decls.contains(&MetaFieldDecl::Whole("checkpoints".into())));

    let backlog_decls = schema.effective_meta_fields(Some("backlog_item"));
    assert!(!backlog_decls.contains(&MetaFieldDecl::Whole("status_change_log".into())));
}

#[test]
fn f4_f5_f7_f8_m2_migrate_is_surgical_preserves_kb_yaml_and_floats_and_writes_data_value() {
    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("real-kb");
    std::fs::create_dir_all(kb_dir.join("tasks")).unwrap();
    let kb_yaml = concat!(
        "# Important operator comment that migrate must never drop\n",
        "name: real-kb\n",
        "types:\n",
        "  task:\n",
        "    meta_fields:\n",
        "      - status_change_log\n",
        "      - sources[].verified\n",
        "      - claims[].outcome\n",
        "    fields:\n",
        "      status:\n",
        "        type: select\n",
        "        values: [open, in_progress, done]\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();

    let entry_md = concat!(
        "---\n",
        "id: t-1\n",
        "type: task\n",
        "title: Preserve My Bytes\n",
        "status: in_progress\n",
        "status_change_log:\n",
        "  - to: open\n",
        "  - from: open\n",
        "    to: in_progress\n",
        "sources:\n",
        "  - url: https://example.org/doc\n",
        "    title: 'Primary Report' # keep comment\n",
        "    verified: true\n",
        "    tier: 1A\n",
        "claims:\n",
        "  - outcome: supported\n",
        "    id: c1\n",
        "    assertion: Total obligated was exact\n",
        "    value: 2935308.00\n",
        "---\n",
        "Body untouched.\n",
    );
    std::fs::write(kb_dir.join("tasks/t-1.md"), entry_md).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    engine
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            in_place: true,
            force: true,
            ..Default::default()
        }))
        .expect("migrate succeeds");

    // F4: kb.yaml byte-for-byte untouched
    assert_eq!(
        std::fs::read_to_string(kb_dir.join("kb.yaml")).unwrap(),
        kb_yaml
    );
    // F5: no .gitignore created
    assert!(!kb_dir.join(".gitignore").exists());

    // F7 & F8: surgical line removal preserved comment, quotes, key order, and `2935308.00`
    let after_md = std::fs::read_to_string(kb_dir.join("tasks/t-1.md")).unwrap();
    assert!(after_md.contains("title: 'Primary Report' # keep comment"));
    assert!(
        after_md.contains("value: 2935308.00"),
        "float mangled:\n{after_md}"
    );
    assert!(!after_md.contains("verified: true"));
    assert!(!after_md.contains("outcome: supported"));
    assert!(!after_md.contains("status_change_log:"));

    // M2: whole-field records written in `data.value` shape and rebuilt cleanly
    let ledger = std::fs::read_to_string(kb_dir.join(".kb/meta/t-1.jsonl")).unwrap();
    let scl_records: Vec<Value> = ledger
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["data"]["source_key"] == "status_change_log")
        .collect();
    assert_eq!(scl_records.len(), 2);
    assert_eq!(scl_records[0]["data"]["value"]["to"], "open");
    assert_eq!(scl_records[1]["data"]["value"]["from"], "open");
    assert_eq!(scl_records[1]["data"]["value"]["to"], "in_progress");

    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: "t-1".into(),
            with_meta_fields: true,
            include: vec!["all".into()],
            ..Default::default()
        }))
        .expect("get with_meta_fields")
    else {
        panic!("expected Entry");
    };
    let kb_meta = got.kb_meta.expect("kb_meta populated on opted-in type");
    assert_eq!(
        kb_meta.fields["status_change_log"],
        serde_json::json!([{"to": "open"}, {"from": "open", "to": "in_progress"}])
    );
    assert_eq!(
        kb_meta.fields["sources"],
        serde_json::json!([{"verified": true}])
    );
    assert_eq!(
        kb_meta.fields["claims"],
        serde_json::json!([{"outcome": "supported"}])
    );
}

#[test]
fn f9_migrate_refuses_duplicate_key_items_instead_of_dropping_meta() {
    let tmp = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("dup-kb");
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "name: dup-kb\ntypes:\n  note:\n    meta_fields:\n      - sources[].verified\n",
    )
    .unwrap();
    let dup_md = concat!(
        "---\n",
        "id: dup-1\n",
        "type: note\n",
        "title: Duplicate URL\n",
        "sources:\n",
        "  - url: https://example.org/same\n",
        "    title: First cite\n",
        "    verified: true\n",
        "  - url: https://example.org/same\n",
        "    title: Second cite\n",
        "    verified: false\n",
        "---\n",
        "Body.\n",
    );
    std::fs::write(kb_dir.join("notes/dup-1.md"), dup_md).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(cache.path());
    let Outcome::Migrate(mig) = engine
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            in_place: true,
            force: true,
            ..Default::default()
        }))
        .expect("migrate returns report skipping refused entry")
    else {
        panic!("expected Migrate");
    };
    assert_eq!(mig.skipped.len(), 1);
    assert!(
        mig.warnings
            .iter()
            .any(|w| w.contains("duplicate key") && w.contains("id:")),
        "expected duplicate-key refusal warning with id: guidance, got {:?}",
        mig.warnings
    );
    // Original file untouched — no meta silently lost!
    assert_eq!(
        std::fs::read_to_string(kb_dir.join("notes/dup-1.md")).unwrap(),
        dup_md
    );
}
