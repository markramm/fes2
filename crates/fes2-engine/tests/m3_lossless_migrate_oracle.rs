#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "m3_lossless_migrate_oracle_helpers/mod.rs"]
mod helpers;

use chrono::{Datelike, Timelike};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, KbSchema, LintRequest, MetaKind, MetaRecord,
    MigrateRequest, NeighborsRequest, Outcome, QueryRequest, Request, WhereClause,
};
use fes2_patch::{parse_entry, parse_meta_jsonl};
use helpers::{
    assert_exact_body_preserved, assert_zero_loss_entry, parse_yaml_fm_map, write_rich_v1_corpus,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn zero_loss_oracle_multi_kb_corpus_preserves_sources_fields_statuses_relations_timestamps_and_comments(
) {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v1-corpus");
    let out = tmp.path().join("v2-corpus");
    let long_texts = write_rich_v1_corpus(&src);

    let Outcome::Migrate(res) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    assert_eq!(
        res.tier3_downgrades, 0,
        "press citations must not auto-downgrade to tier 3"
    );
    assert!(
        res.skipped.is_empty(),
        "unexpected skipped: {:?}",
        res.skipped
    );

    assert_rich_claim_bytes_and_meta(&out, &long_texts);
    assert_tasks_and_synthesized_schema(&out);
    assert_zero_loss_across_all_entries(&src, &out);
    assert_engine_lint_neighbors_queries_and_read_only(&out, &tmp.path().join("cache"));
}

fn assert_rich_claim_bytes_and_meta(out: &Path, long_texts: &(String, String, String, String)) {
    let (long_claim_val, long_claim_span, long_update_heading, long_link_note) = long_texts;
    let migrated_claim_raw =
        std::fs::read_to_string(out.join("research-kb/claims/rich-claim.md")).unwrap();
    assert!(migrated_claim_raw.contains("# Lead YAML comment preserved\n"));
    assert!(migrated_claim_raw.contains("title: Rich Claim Record # inline title comment\n"));
    assert!(migrated_claim_raw.contains("z_marker: keep-order-first # inline z comment\n"));
    assert!(migrated_claim_raw.contains("event_date_claim: \"2024-04-01\" # event claim comment\n"));
    assert!(migrated_claim_raw.contains("source_published_date: \"2024-04-05\"\n"));
    assert!(
        migrated_claim_raw.find("z_marker:").unwrap()
            < migrated_claim_raw.find("a_marker:").unwrap(),
        "custom key order must be preserved by byte-preserving patch"
    );
    assert!(migrated_claim_raw.contains("funded_by:"));
    assert!(migrated_claim_raw.contains("awarded_to:"));
    assert!(!migrated_claim_raw.contains("sources:"));

    let claim_meta_raw =
        std::fs::read_to_string(out.join("research-kb/.kb/meta/rich-claim.jsonl")).unwrap();
    let claim_meta = parse_meta_jsonl(&claim_meta_raw).unwrap();
    let source_recs: Vec<&MetaRecord> = claim_meta
        .iter()
        .filter(|r| r.data.get("source_key").and_then(Value::as_str) == Some("sources"))
        .collect();
    assert_eq!(source_recs.len(), 8, "all 8 sources must be retained");
    assert!(source_recs.iter().all(|r| r.kind == MetaKind::Verification));
    assert!(source_recs
        .iter()
        .all(|r| r.verdict.as_deref() == Some("verified")));
    assert!(source_recs
        .iter()
        .all(|r| r.data.get("source_tier").and_then(Value::as_str) == Some("2")));
    for i in 1..=8 {
        let rec = source_recs
            .iter()
            .find(|r| {
                r.data.get("docket_ref").and_then(Value::as_str)
                    == Some(format!("DKT-2024-0{i}").as_str())
            })
            .unwrap();
        assert_eq!(
            rec.data.get("archive_url").and_then(Value::as_str),
            Some(format!("https://web.archive.org/web/2024050{i}/transit-{i}").as_str())
        );
        assert_eq!(
            rec.data.get("page_number").and_then(Value::as_i64),
            Some(i as i64)
        );
        assert_eq!(
            (rec.ts.year(), rec.ts.month(), rec.ts.day()),
            (2024, 5, i as u32)
        );
    }

    let claim_rec = claim_meta
        .iter()
        .find(|r| r.data.get("v1_claim_id").and_then(Value::as_str) == Some("clm-1"))
        .unwrap();
    assert!(claim_rec.note.contains(long_claim_val.trim()));
    assert_eq!(
        claim_rec.data.get("excerpt").and_then(Value::as_str),
        Some(long_claim_span.trim())
    );
    assert_eq!(
        (
            claim_rec.ts.year(),
            claim_rec.ts.month(),
            claim_rec.ts.day(),
            claim_rec.ts.hour(),
            claim_rec.ts.minute(),
        ),
        (2024, 5, 14, 10, 30)
    );

    let update_rec = claim_meta
        .iter()
        .find(|r| {
            r.kind == MetaKind::WorkLog
                && r.data.get("source_key").and_then(Value::as_str) == Some("updates")
        })
        .unwrap();
    assert!(update_rec.note.contains(long_update_heading.trim()));
    assert_eq!(
        update_rec.data.get("editor").and_then(Value::as_str),
        Some("alice")
    );
    assert_eq!(
        (
            update_rec.ts.year(),
            update_rec.ts.month(),
            update_rec.ts.day()
        ),
        (2024, 6, 20)
    );
    assert!(claim_meta
        .iter()
        .any(|r| r.note.contains(long_link_note.trim())));
    assert!(claim_meta
        .iter()
        .any(|r| r.note.contains("https://records.example.org/exhibit 42")));
    assert!(claim_meta
        .iter()
        .any(|r| r.note.contains("Senate Report 119-4")));
}

fn assert_tasks_and_synthesized_schema(out: &Path) {
    for (id, expected_status) in [
        ("task-backlog", "backlog"),
        ("task-inprog", "in-progress"),
        ("task-claimed", "claimed"),
        ("task-dropped", "dropped"),
        ("task-decided", "decided"),
    ] {
        let task_raw =
            std::fs::read_to_string(out.join(format!("research-kb/tasks/{id}.md"))).unwrap();
        let parsed = parse_entry(&task_raw).unwrap();
        assert_eq!(
            parsed.fields.get("status").and_then(Value::as_str),
            Some(expected_status),
            "task '{id}' status must not reset to open"
        );
    }
    let backlog_raw =
        std::fs::read_to_string(out.join("research-kb/tasks/task-backlog.md")).unwrap();
    assert!(backlog_raw.contains("retest_after: \"2026-11-15\" # keep retest comment\n"));
    assert!(!out.join("research-kb/.kb/meta/task-backlog.jsonl").exists());

    let research_schema =
        KbSchema::parse_yaml(&std::fs::read_to_string(out.join("research-kb/kb.yaml")).unwrap())
            .unwrap();
    let task_spec = research_schema.types.get("task").unwrap();
    let task_sm = task_spec.state_machine.as_ref().unwrap();
    for st in ["backlog", "in-progress", "claimed", "dropped", "decided"] {
        assert!(
            task_sm.states.contains(&st.to_owned()),
            "missing state {st}"
        );
    }
    assert!(task_sm.settled.contains(&"dropped".to_owned()));
    assert!(task_sm.settled.contains(&"decided".to_owned()));
    let claimable = task_spec
        .protocols
        .get("claimable")
        .unwrap()
        .as_mapping()
        .unwrap();
    for slot in ["retest_after", "parked_awaiting", "blocked_by", "assignee"] {
        assert_eq!(
            claimable
                .get(serde_yaml::Value::String(slot.to_owned()))
                .and_then(serde_yaml::Value::as_str),
            Some(slot),
            "claimable missing slot '{slot}'"
        );
    }
    assert!(research_schema.relations.contains_key("funded_by"));
    assert!(research_schema.relations.contains_key("awarded_to"));

    let grant_spec = research_schema.types.get("grant_award").unwrap();
    assert!(grant_spec.protocols.contains_key("temporal"));
    assert!(grant_spec.protocols.contains_key("locatable"));
    assert!(grant_spec.protocols.contains_key("quantifiable"));
    assert!(grant_spec.protocols.contains_key("connective"));

    let archive_schema =
        KbSchema::parse_yaml(&std::fs::read_to_string(out.join("archive-kb/kb.yaml")).unwrap())
            .unwrap();
    assert!(archive_schema.read_only);
}

fn assert_zero_loss_across_all_entries(src: &Path, out: &Path) {
    for (rel, id) in [
        ("claims/rich-claim.md", "rich-claim"),
        ("tasks/task-backlog.md", "task-backlog"),
        ("tasks/task-inprog.md", "task-inprog"),
        ("tasks/task-claimed.md", "task-claimed"),
        ("tasks/task-dropped.md", "task-dropped"),
        ("tasks/task-decided.md", "task-decided"),
        ("events/grant-2024.md", "grant-2024"),
        ("nested/README.md", "nested-readme"),
    ] {
        let v1_raw = std::fs::read_to_string(src.join("research-kb").join(rel)).unwrap();
        let v2_raw = std::fs::read_to_string(out.join("research-kb").join(rel)).unwrap();
        let v1_fm = parse_yaml_fm_map(&v1_raw);
        let v2_fm = parse_entry(&v2_raw).unwrap().fields;
        let meta_path = out.join(format!("research-kb/.kb/meta/{id}.jsonl"));
        let meta = if meta_path.is_file() {
            parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap()
        } else {
            Vec::new()
        };
        assert_exact_body_preserved(rel, &v1_raw, &v2_raw);
        assert_zero_loss_entry(rel, &v1_fm, &v2_fm, &meta);
    }
}

fn assert_engine_lint_neighbors_queries_and_read_only(out: &Path, cache: &Path) {
    let mig_eng = Engine::new(out).with_cache_dir(cache);
    let Outcome::Lint(lint) = mig_eng
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    let schema_errors: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| f.rule == "schema_validation")
        .collect();
    assert!(
        schema_errors.is_empty(),
        "schema_validation errors: {schema_errors:?}"
    );

    let Outcome::Entry(nested) = mig_eng
        .execute(Request::Get(GetRequest {
            kb: Some("research-kb".into()),
            id: "nested-readme".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry for nested/README.md");
    };
    assert_eq!(nested.path, "nested/README.md");
    assert_eq!(
        std::fs::read_to_string(out.join("research-kb/README.md")).unwrap(),
        "# Research Root README\n"
    );

    let Outcome::Neighbors(nbrs) = mig_eng
        .execute(Request::Neighbors(NeighborsRequest {
            kb: Some("research-kb".into()),
            id: "rich-claim".into(),
            ..NeighborsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Neighbors");
    };
    assert!(nbrs
        .edges
        .iter()
        .any(|e| e.kb == "archive-kb" && e.id == "org-acme" && e.relation == "funded_by"));

    let Outcome::Query(q) = mig_eng
        .execute(Request::Query(QueryRequest {
            kbs: vec!["research-kb".into()],
            where_clauses: vec![
                WhereClause::parse_expr("temporal.overlaps=2024").unwrap(),
                WhereClause::parse_expr("locatable.within=30.27,-97.74,5km").unwrap(),
                WhereClause::parse_expr("quantifiable.value>=40000000").unwrap(),
            ],
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.hits.len(), 1);
    assert_eq!(q.hits[0].id, "grant-2024");

    let ro_err = mig_eng
        .execute(Request::Create(CreateRequest {
            kb: Some("archive-kb".into()),
            entry_type: "org".into(),
            id: Some("new-org".into()),
            title: "Blocked Write".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Should be denied.".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(ro_err.code, ErrorCode::PermissionDenied);
}

#[test]
fn migrate_meta_merge_is_idempotent_and_preserves_hand_added_records() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("v1-src");
    let out = tmp.path().join("v2-out");
    write_rich_v1_corpus(&src);

    Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap();

    let meta_path = out.join("research-kb/.kb/meta/rich-claim.jsonl");
    let initial = parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    let initial_count = initial.len();
    assert!(initial_count >= 10);

    let hand_added = "{\"id\":\"m-human-1\",\"ts\":\"2026-01-15T12:00:00Z\",\"author\":\"human-analyst\",\"kind\":\"comment\",\"target\":\"entry\",\"note\":\"Manual review note that must never be clobbered\"}\n";
    let mut combined = std::fs::read_to_string(&meta_path).unwrap();
    combined.push_str(hand_added);
    std::fs::write(&meta_path, combined).unwrap();

    let Outcome::Migrate(rerun_out) = Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            force: true,
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(rerun_out.meta_records_written, 0);

    let after_rerun = parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(after_rerun.len(), initial_count + 1);
    assert!(after_rerun
        .iter()
        .any(|r| r.id == "m-human-1" && r.author == "human-analyst"));

    let Outcome::Migrate(rerun_inp) = Engine::new(&out)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: out.clone(),
            in_place: true,
            force: true,
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(rerun_inp.meta_records_written, 0);
    let after_inp = parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(after_inp.len(), initial_count + 1);
}

#[test]
fn migrate_in_place_fails_closed_on_non_git_and_reports_skipped_and_max_entries() {
    let tmp = TempDir::new().unwrap();
    let non_git = tmp.path().join("non-git-kb");
    std::fs::create_dir_all(non_git.join("notes")).unwrap();
    for (rel, body) in [
        (
            "notes/a.md",
            "---\nid: a\ntitle: A\ntype: note\n---\n\nBody A.\n",
        ),
        (
            "notes/b.md",
            "---\nid: b\ntitle: B\ntype: note\n---\n\nBody B.\n",
        ),
        ("notes/c.md", "---\nid: [broken yaml\n---\n\nBroken.\n"),
    ] {
        std::fs::write(non_git.join(rel), body).unwrap();
    }
    let non_git_eng = Engine::new(&non_git).with_cache_dir(tmp.path().join("cache"));

    let err = non_git_eng
        .execute(Request::Migrate(MigrateRequest {
            source: non_git.clone(),
            in_place: true,
            ..MigrateRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(
        err.message.contains("non-git") && err.message.contains("--force"),
        "unexpected error message: {}",
        err.message
    );

    let out_capped = tmp.path().join("out-capped");
    let Outcome::Migrate(capped) = non_git_eng
        .execute(Request::Migrate(MigrateRequest {
            source: non_git.clone(),
            out: Some(out_capped.clone()),
            max_entries: Some(1),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(capped.entries_migrated, 1);
    assert_eq!(capped.skipped.len(), 2);
    assert!(capped
        .warnings
        .iter()
        .any(|w| w.contains("--max-entries=1")));

    let out_full = tmp.path().join("out-full");
    let Outcome::Migrate(full) = non_git_eng
        .execute(Request::Migrate(MigrateRequest {
            source: non_git.clone(),
            out: Some(out_full.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(full.entries_migrated, 2);
    assert!(full.skipped.iter().any(|s| s.ends_with("notes/c.md")));
    assert_eq!(
        std::fs::read_to_string(out_full.join("notes/c.md")).unwrap(),
        "---\nid: [broken yaml\n---\n\nBroken.\n"
    );

    let git_kb = tmp.path().join("clean-git-kb");
    std::fs::create_dir_all(git_kb.join("notes")).unwrap();
    std::fs::write(
        git_kb.join("notes/a.md"),
        "---\nid: a\ntitle: A\ntype: note\n---\n\nBody A.\n",
    )
    .unwrap();
    for args in [
        &["init"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
        &["add", "notes/a.md"][..],
        &["commit", "-m", "clean baseline"][..],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&git_kb)
            .output()
            .unwrap()
            .status
            .success());
    }
    let Outcome::Migrate(clean_res) = Engine::new(&git_kb)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: git_kb.clone(),
            in_place: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    assert_eq!(clean_res.entries_migrated, 1);
}
