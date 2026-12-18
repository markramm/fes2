#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, LintRequest, MetaListRequest,
    MigrateRequest, Outcome, QueryRequest, QueueReadyRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

#[cfg(unix)]
#[test]
fn migrate_blocks_escaping_symlinks_across_pin_ids_and_full_migrate_and_nested_out() {
    let tmp = TempDir::new().unwrap();
    let outside_dir = tmp.path().join("outside");
    let kb_dir = tmp.path().join("kb-src");
    let out_dir = tmp.path().join("kb-out");
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();

    let victim_md = outside_dir.join("victim.md");
    let victim_before = "---\ntitle: External Victim\ntype: note\n---\n\nDo not touch.\n";
    std::fs::write(&victim_md, victim_before).unwrap();
    std::fs::write(
        kb_dir.join("notes/ok.md"),
        "---\ntitle: Safe Note\ntype: note\n---\n\nSafe.\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&victim_md, kb_dir.join("notes/escape.md")).unwrap();

    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let pin_err = eng
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            out: None,
            in_place: true,
            force: true,
            dry_run: false,
            max_entries: None,
            kb_name: Some("testkb".into()),
            pin_ids: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(pin_err.code, ErrorCode::ValidationFailed);
    assert_eq!(std::fs::read_to_string(&victim_md).unwrap(), victim_before);

    let full_err = eng
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            out: Some(out_dir),
            in_place: false,
            force: false,
            dry_run: false,
            max_entries: None,
            kb_name: Some("testkb".into()),
            pin_ids: false,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(full_err.code, ErrorCode::ValidationFailed);

    std::fs::remove_file(kb_dir.join("notes/escape.md")).unwrap();
    let nested_err = eng
        .execute(Request::Migrate(MigrateRequest {
            source: kb_dir.clone(),
            out: Some(kb_dir.join("nested-out")),
            in_place: false,
            force: false,
            dry_run: false,
            max_entries: None,
            kb_name: Some("testkb".into()),
            pin_ids: false,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(nested_err.code, ErrorCode::InvalidArgument);
}

#[test]
fn corrupt_meta_jsonl_is_isolated_to_lint_and_healthy_entries_stay_readable() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("sw".into()),
        template: InitTemplate::Software,
    }))
    .unwrap();

    for id in ["healthy-task", "corrupt-task"] {
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "backlog_item".into(),
            id: Some(id.into()),
            title: format!("Title {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([
                ("kind".into(), json!("bug")),
                ("status".into(), json!("accepted")),
            ]),
            body: "Body text.\n".into(),
            dry_run: false,
        }))
        .unwrap();
    }

    std::fs::write(
        kb_dir.join(".kb/meta/corrupt-task.jsonl"),
        "{not valid json\n",
    )
    .unwrap();

    let Outcome::Entry(healthy) = eng
        .execute(Request::Get(GetRequest {
            kb: None,
            id: "healthy-task".into(),
            include_fields: true,
            max_body_lines: None,
            from_index: false,
            with_meta_fields: false,
            outline: false,
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(healthy.id, "healthy-task");

    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            kbs: Vec::new(),
            text: Some("Title".into()),
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.total, 2);

    let Outcome::QueueReady(ready) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(ready.items.len(), 2);

    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            kb: None,
            rules: Vec::new(),
            min_severity: None,
            limit: None,
            permissive: false,
            summary: false,
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    let corrupt: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "corrupt_meta")
        .collect();
    assert_eq!(corrupt.len(), 1, "{:?}", lint.findings);
    assert!(corrupt[0].path.contains(".kb/meta/corrupt-task.jsonl"));
    assert!(corrupt[0].message.contains("line 1"), "{:?}", corrupt[0]);

    let meta_err = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "corrupt-task".into(),
            kind: None,
        }))
        .unwrap_err();
    assert!(meta_err.message.contains(".kb/meta/corrupt-task.jsonl"));
}

#[test]
fn concurrent_unique_while_open_create_stress_has_zero_sqlite_lock_errors() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: dedupe
types:
  ticket:
    default_path: "tickets/{id}.md"
    unique_while_open:
      path: external_ref
      settled_states: [done]
    fields:
      status: { type: select, options: [open, done], default: open, required: true }
      external_ref: { type: text }
"#,
    )
    .unwrap();
    Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap();

    let barrier = Arc::new(Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|i| {
            let kb = kb_dir.clone();
            let cache = cache_dir.clone();
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                b.wait();
                Engine::new(&kb)
                    .with_cache_dir(&cache)
                    .execute(Request::Create(CreateRequest {
                        kb: None,
                        entry_type: "ticket".into(),
                        id: Some(format!("race-{i}")),
                        title: format!("Race Ticket {i}"),
                        summary: None,
                        tags: Vec::new(),
                        fields: BTreeMap::from([("external_ref".into(), json!("SHARED-KEY-1"))]),
                        body: "Body.".into(),
                        dry_run: false,
                    }))
            })
        })
        .collect();

    let mut wins = 0usize;
    let mut conflicts = 0usize;
    for h in handles {
        match h.join().unwrap() {
            Ok(_) => wins += 1,
            Err(e) if e.code == ErrorCode::Conflict => conflicts += 1,
            Err(e) => panic!("unexpected non-Conflict error under contention: {e:?}"),
        }
    }
    assert_eq!(wins, 1);
    assert_eq!(conflicts, 5);
}
