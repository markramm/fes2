#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    CommitRequest, EntryId, EpistemicState, FieldType, GetRequest, KbSchema, LintRequest,
    MetaAppendRequest, MetaKind, MetaListRequest, MigrateRequest, Outcome, QueuePulseRequest,
    Request,
};
use fes2_patch::{parse_entry, parse_entry_lenient, parse_meta_jsonl};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_migrate(source: &Path, out: Option<&Path>, force: bool) -> fes2_model::MigrateOutcome {
    let Outcome::Migrate(res) = Engine::new(source)
        .execute(Request::Migrate(MigrateRequest {
            source: source.to_path_buf(),
            out: out.map(Path::to_path_buf),
            in_place: out.is_none(),
            force,
            legacy_v1_move: true,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate outcome");
    };
    res
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_lint_zero_errors(kb_dir: &Path, cache_dir: &Path, rules: Vec<String>) {
    let Outcome::Lint(lint) = Engine::new(kb_dir)
        .with_cache_dir(cache_dir)
        .execute(Request::Lint(LintRequest {
            rules,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "lint errors: {:?}", lint.findings);
}

#[test]
fn migrate_root_level_subdirectory_empty_and_file_pattern_passes_lint() {
    let tmp = TempDir::new().unwrap();
    let v1_dir = tmp.path().join("v1-root");
    let out_dir = tmp.path().join("v2-root");
    std::fs::create_dir_all(v1_dir.join("briefs")).unwrap();

    std::fs::write(
        v1_dir.join("kb.yaml"),
        concat!(
            "name: root-kb\n",
            "description: Root-level legacy v1 KB\n",
            "types:\n",
            "  note:\n",
            "    subdirectory: \"\"\n",
            "  meeting:\n",
            "    subdirectory: \"\"\n",
            "    file_pattern: \"{date}--{slug}.md\"\n",
            "  journal:\n",
            "    subdirectory: \"/\"\n",
            "    file_pattern: \"{date}--{slug}\"\n",
            "  memo:\n",
            "    subdirectory: \".\"\n",
            "  brief:\n",
            "    subdirectory: \"briefs/\"\n",
            "    file_pattern: \"{date}--{slug}.md\"\n",
        ),
    )
    .unwrap();
    for (rel, body) in [
        (
            "root-note.md",
            "---\nid: root-note\ntitle: Root Note\ntype: note\n---\n\nBody.\n",
        ),
        (
            "2026-05-01--kickoff.md",
            "---\nid: kickoff\ntitle: Kickoff\ntype: meeting\ndate: \"2026-05-01\"\n---\n\nBody.\n",
        ),
        (
            "2026-05-02--log.md",
            "---\nid: log-1\ntitle: Log 1\ntype: journal\ndate: \"2026-05-02\"\n---\n\nBody.\n",
        ),
        (
            "memo-1.md",
            "---\nid: memo-1\ntitle: Memo 1\ntype: memo\n---\n\nBody.\n",
        ),
        (
            "briefs/2026-05-03--summary.md",
            "---\nid: brief-1\ntitle: Brief 1\ntype: brief\ndate: \"2026-05-03\"\n---\n\nBody.\n",
        ),
    ] {
        std::fs::write(v1_dir.join(rel), body).unwrap();
    }

    let mig = run_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 5);
    assert!(mig.skipped.is_empty(), "skipped: {:?}", mig.skipped);

    let schema =
        KbSchema::parse_yaml(&std::fs::read_to_string(out_dir.join("kb.yaml")).unwrap()).unwrap();
    assert_eq!(
        schema.types["note"].default_path.as_deref(),
        Some("{id}.md")
    );
    assert_eq!(
        schema.types["meeting"].default_path.as_deref(),
        Some("{date}--{slug}.md")
    );
    assert_eq!(
        schema.types["journal"].default_path.as_deref(),
        Some("{date}--{slug}.md")
    );
    assert_eq!(
        schema.types["memo"].default_path.as_deref(),
        Some("{id}.md")
    );
    assert_eq!(
        schema.types["brief"].default_path.as_deref(),
        Some("briefs/{date}--{slug}.md")
    );
    for (tname, tspec) in &schema.types {
        assert!(
            tspec
                .default_path
                .as_deref()
                .is_none_or(|dp| !dp.starts_with('/')),
            "type '{tname}' emitted leading slash default_path: {:?}",
            tspec.default_path
        );
    }

    assert_lint_zero_errors(&out_dir, &tmp.path().join("cache-out"), Vec::new());

    // Also verify --in-place --force succeeds on the same root-level v1 KB.
    let in_place = run_migrate(&v1_dir, None, true);
    assert_eq!(in_place.entries_migrated, 5);
    assert!(
        KbSchema::parse_yaml(&std::fs::read_to_string(v1_dir.join("kb.yaml")).unwrap()).is_ok()
    );
}

fn seed_long_id_v1_kb(v1_dir: &Path) -> (String, String, String) {
    std::fs::create_dir_all(v1_dir.join("records")).unwrap();
    std::fs::write(v1_dir.join("kb.yaml"), "name: long-kb\n").unwrap();

    let shared_prefix = "records/2026-04-12--".to_owned() + &"segment-".repeat(22);
    let long_id_a = format!("{shared_prefix}alpha-record");
    let long_id_b = format!("{shared_prefix}bravo-record");
    let exact_180_id = "r".repeat(180);
    assert!(long_id_a.len() > 180 && long_id_b.len() > 180);

    for (fname, eid, claim_text) in [
        (
            "records/long-a.md",
            long_id_a.as_str(),
            "Primary filing confirms tranche A disbursement of $12.5M.",
        ),
        (
            "records/long-b.md",
            long_id_b.as_str(),
            "Primary filing confirms tranche B disbursement of $8.4M.",
        ),
        (
            "records/exact-180.md",
            exact_180_id.as_str(),
            "Exact 180-character legacy ID keeps direct meta filename.",
        ),
    ] {
        std::fs::write(
            v1_dir.join(fname),
            format!(
                "---\nid: {eid}\ntitle: Record {fname}\ntype: record\nverification: source-verified\nclaims:\n  - id: c1\n    type: amount\n    value: \"{claim_text}\"\n    url: \"https://www.sec.gov/Archives/edgar/data/1001\"\n    tier: 1A\n    read: fetched\nupdates:\n  - date: \"2026-04-12\"\n    heading: \"Initial intake review\"\n---\n\n{claim_text}\n"
            ),
        )
        .unwrap();
    }
    (long_id_a, long_id_b, exact_180_id)
}

fn verify_long_id_sync_meta_and_lint(engine: &Engine, long_id_a: &str) {
    let Outcome::Sync(sync_out) = engine
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap()
    else {
        panic!("expected Sync");
    };
    assert!(sync_out.warnings.is_empty(), "{:?}", sync_out.warnings);

    let Outcome::Entry(ent_a) = engine
        .execute(Request::Get(GetRequest {
            id: long_id_a.to_owned(),
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(ent_a.epistemic.state, EpistemicState::Verified);

    let Outcome::Meta(meta_a) = engine
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: long_id_a.to_owned(),
            kind: None,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(meta_a.records.len(), 2);

    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "{:?}", lint.findings);
    assert_eq!(lint.warning_count, 0, "{:?}", lint.findings);
}

fn verify_long_id_append_pulse_and_commit(engine: &Engine, long_id_a: &str) {
    let eid_a = EntryId::parse_lenient(long_id_a).unwrap();
    let Outcome::Meta(after_append) = engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: long_id_a.to_owned(),
            kind: MetaKind::Comment,
            target: "entry".to_owned(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Incremental meta append on long ID".to_owned(),
            author: "tester".to_owned(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(after_append.records.len(), 3);

    let Outcome::QueuePulse(pulse) = engine
        .execute(Request::QueuePulse(QueuePulseRequest {
            kb: None,
            since: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueuePulse");
    };
    assert!(pulse
        .recent_meta
        .iter()
        .any(|ev| ev.id == long_id_a && ev.record.note == "Incremental meta append on long ID"));

    let Outcome::Lint(lint_after) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint_after.warning_count, 0, "{:?}", lint_after.findings);

    let Outcome::Commit(commit_out) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec![long_id_a.to_owned()],
            message: "commit long id entry with meta".to_owned(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected Commit");
    };
    let expected_meta = format!(".kb/meta/{}", eid_a.encoded_meta_filename());
    assert!(commit_out
        .committed_paths
        .iter()
        .any(|p| p == "records/long-a.md"));
    assert!(commit_out
        .committed_paths
        .iter()
        .any(|p| p == &expected_meta));
}

#[test]
fn migrate_long_id_over_180_chars_preserves_meta_and_roundtrips_sync_meta_lint_commit() {
    let tmp = TempDir::new().unwrap();
    let v1_dir = tmp.path().join("v1-long");
    let out_dir = tmp.path().join("v2-long");
    let (long_id_a, long_id_b, exact_180_id) = seed_long_id_v1_kb(&v1_dir);

    let mig = run_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 3);
    assert!(mig.skipped.is_empty() && mig.warnings.is_empty());
    assert!(mig.meta_records_written >= 6);

    let eid_a = EntryId::parse_lenient(&long_id_a).unwrap();
    let eid_b = EntryId::parse_lenient(&long_id_b).unwrap();
    let eid_180 = EntryId::parse_lenient(&exact_180_id).unwrap();
    assert!(eid_a.encoded_meta_filename().len() <= 180);
    assert_ne!(eid_a.encoded_meta_filename(), eid_b.encoded_meta_filename());
    assert_eq!(
        eid_180.encoded_meta_filename(),
        format!("{exact_180_id}.jsonl")
    );
    for eid in [&eid_a, &eid_b, &eid_180] {
        assert!(out_dir
            .join(".kb/meta")
            .join(eid.encoded_meta_filename())
            .is_file());
    }

    run_git(&out_dir, &["init", "-q"]);
    run_git(&out_dir, &["config", "user.email", "test@example.com"]);
    run_git(&out_dir, &["config", "user.name", "Test User"]);
    run_git(&out_dir, &["add", "kb.yaml", ".gitignore"]);
    run_git(&out_dir, &["commit", "-q", "-m", "baseline"]);

    let engine = Engine::new(&out_dir).with_cache_dir(tmp.path().join("cache-long"));
    verify_long_id_sync_meta_and_lint(&engine, &long_id_a);
    verify_long_id_append_pulse_and_commit(&engine, &long_id_a);
}

#[test]
fn migrate_refuses_to_strip_frontmatter_when_meta_ledger_cannot_be_written() {
    let tmp = TempDir::new().unwrap();
    let v1_dir = tmp.path().join("v1-invalid-id");
    let out_dir = tmp.path().join("v2-invalid-id");
    std::fs::create_dir_all(v1_dir.join("notes")).unwrap();
    std::fs::write(v1_dir.join("kb.yaml"), "name: invalid-id-kb\n").unwrap();

    let original = concat!(
        "---\n",
        "id: \"bad id with spaces\"\n",
        "title: Unwritable Meta Entry\n",
        "type: note\n",
        "claims:\n",
        "  - id: c1\n",
        "    value: \"Must never be stripped when meta cannot be written\"\n",
        "sources:\n",
        "  - title: \"Primary Doc\"\n",
        "    url: \"https://example.org/doc\"\n",
        "---\n\nBody.\n",
    );
    std::fs::write(v1_dir.join("notes/bad.md"), original).unwrap();
    std::fs::write(
        v1_dir.join("notes/good.md"),
        "---\nid: good-1\ntitle: Good\ntype: note\n---\n\nGood body.\n",
    )
    .unwrap();

    let mig = run_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 1);
    assert_eq!(mig.skipped.len(), 1);
    assert!(mig
        .warnings
        .iter()
        .any(|w| w.contains("bad id with spaces")));
    assert_eq!(
        std::fs::read_to_string(out_dir.join("notes/bad.md")).unwrap(),
        original
    );

    let mig_ip = run_migrate(&v1_dir, None, true);
    assert_eq!(mig_ip.skipped.len(), 1);
    assert_eq!(
        std::fs::read_to_string(v1_dir.join("notes/bad.md")).unwrap(),
        original
    );
}

#[test]
fn migrate_omits_empty_optional_defaults_and_never_injects_empty_list_items() {
    let tmp = TempDir::new().unwrap();
    let v1_dir = tmp.path().join("v1-empty-defaults");
    let out_dir = tmp.path().join("v2-empty-defaults");
    std::fs::create_dir_all(v1_dir.join("triage")).unwrap();
    std::fs::write(v1_dir.join("kb.yaml"), "name: triage-kb\n").unwrap();

    std::fs::write(
        v1_dir.join("triage/item-1.md"),
        concat!(
            "---\n",
            "id: item-1\n",
            "title: Triage Item One\n",
            "type: triage_item\n",
            "summary: \"\"\n",
            "owner: \"\"\n",
            "notes: \"   \"\n",
            "agencies: \"\"\n",
            "topics:\n",
            "  - \"\"\n",
            "tags: \"\"\n",
            "labels:\n",
            "  - urgent\n",
            "  - \"\"\n",
            "priority_label: p1\n",
            "---\n\n# Triage Item One\n\nBody.\n",
        ),
    )
    .unwrap();
    std::fs::write(
        v1_dir.join("triage/item-2.md"),
        concat!(
            "---\n",
            "id: item-2\n",
            "title: Triage Item Two\n",
            "type: triage_item\n",
            "summary: Concrete summary\n",
            "owner: analyst-a\n",
            "agencies:\n",
            "  - EPA\n",
            "  - DOE\n",
            "topics:\n",
            "  - water\n",
            "tags:\n",
            "  - triage\n",
            "labels:\n",
            "  - follow-up\n",
            "priority_label: p2\n",
            "---\n\n# Triage Item Two\n\nBody.\n",
        ),
    )
    .unwrap();

    let mig = run_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 2);
    assert!(mig.skipped.is_empty());

    let item1_raw = std::fs::read_to_string(out_dir.join("triage/item-1.md")).unwrap();
    let item1 = parse_entry(&item1_raw).unwrap();
    for omitted in ["summary", "owner", "notes", "agencies", "topics", "tags"] {
        assert!(
            !item1.fields.contains_key(omitted),
            "empty field '{omitted}' must be omitted: {:?}",
            item1.fields
        );
    }
    assert_eq!(item1.fields.get("labels"), Some(&json!(["urgent"])));
    assert_eq!(item1.fields.get("priority_label"), Some(&json!("p1")));
    assert!(!item1_raw.contains(": \"\"") && !item1_raw.contains("- \"\""));

    assert_lint_zero_errors(
        &out_dir,
        &tmp.path().join("cache-empty"),
        vec!["schema_validation".to_owned()],
    );
}

fn seed_nested_obj_v1_kb(v1_dir: &Path) {
    std::fs::create_dir_all(v1_dir.join("triage")).unwrap();
    std::fs::write(v1_dir.join("kb.yaml"), "name: nested-kb\n").unwrap();
    for (rel, body) in [
        (
            "triage/e1.md",
            "---\nid: e1\ntitle: Entry One\ntype: triage_item\ndeadline:\n  date: \"2026-06-15\"\n  source: hearing-notice\n  lost: false\nmixed_meta:\n  date: \"2026-08-01\"\n  note: court-order\n---\n\nBody 1.\n",
        ),
        (
            "triage/e2.md",
            "---\nid: e2\ntitle: Entry Two\ntype: triage_item\ndeadline: \"\"\nmixed_meta: \"2026-09-01\"\n---\n\nBody 2.\n",
        ),
        (
            "triage/e3.md",
            "---\nid: e3\ntitle: Entry Three\ntype: triage_item\ndeadline:\n  date: \"2026-07-01\"\n  source: \"\"\n  lost: true\n---\n\nBody 3.\n",
        ),
    ] {
        std::fs::write(v1_dir.join(rel), body).unwrap();
    }
}

#[test]
fn migrate_preserves_nested_yaml_objects_natively_and_passes_schema_lint() {
    let tmp = TempDir::new().unwrap();
    let v1_dir = tmp.path().join("v1-nested-obj");
    let out_dir = tmp.path().join("v2-nested-obj");
    seed_nested_obj_v1_kb(&v1_dir);

    let mig = run_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 3);
    assert!(mig.skipped.is_empty());

    let schema =
        KbSchema::parse_yaml(&std::fs::read_to_string(out_dir.join("kb.yaml")).unwrap()).unwrap();
    let tspec = &schema.types["triage_item"];
    let deadline_spec = &tspec.fields["deadline"];
    assert_eq!(deadline_spec.field_type, FieldType::Object);
    assert_eq!(deadline_spec.properties["date"].field_type, FieldType::Date);
    assert_eq!(
        deadline_spec.properties["source"].field_type,
        FieldType::Text
    );
    assert_eq!(
        deadline_spec.properties["lost"].field_type,
        FieldType::Boolean
    );
    assert_eq!(tspec.fields["mixed_meta"].field_type, FieldType::Object);

    let e1_raw = std::fs::read_to_string(out_dir.join("triage/e1.md")).unwrap();
    assert!(!e1_raw.contains("{\"date\""), "JSON-stringified:\n{e1_raw}");
    let e1_fields = parse_entry_lenient(&e1_raw, "e1").unwrap().fields;
    assert_eq!(
        e1_fields.get("deadline"),
        Some(&json!({"date": "2026-06-15", "source": "hearing-notice", "lost": false}))
    );
    assert_eq!(
        e1_fields.get("mixed_meta"),
        Some(&json!({"date": "2026-08-01", "note": "court-order"}))
    );

    let e2_fields = parse_entry(&std::fs::read_to_string(out_dir.join("triage/e2.md")).unwrap())
        .unwrap()
        .fields;
    assert!(!e2_fields.contains_key("deadline"));
    assert_eq!(
        e2_fields.get("mixed_meta"),
        Some(&json!({"value": "2026-09-01"}))
    );
    let e2_meta =
        parse_meta_jsonl(&std::fs::read_to_string(out_dir.join(".kb/meta/e2.jsonl")).unwrap())
            .unwrap();
    assert!(e2_meta.iter().any(|r| r
        .data
        .get("v1_coerced_fields")
        .and_then(Value::as_object)
        .is_some()));

    let e3_fields = parse_entry(&std::fs::read_to_string(out_dir.join("triage/e3.md")).unwrap())
        .unwrap()
        .fields;
    assert_eq!(
        e3_fields.get("deadline"),
        Some(&json!({"date": "2026-07-01", "lost": true}))
    );

    assert_lint_zero_errors(
        &out_dir,
        &tmp.path().join("cache-nested"),
        vec!["schema_validation".to_owned()],
    );
}
