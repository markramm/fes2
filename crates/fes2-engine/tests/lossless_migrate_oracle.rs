#![allow(clippy::unwrap_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    CommitRequest, EntryId, EpistemicState, ErrorCode, GetRequest, LintRequest, MetaAppendRequest,
    MetaKind, MetaListRequest, MigrateOutcome, MigrateRequest, Outcome, QueuePulseRequest, Request,
};
use fes2_patch::parse_meta_jsonl;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn migrate_meta_merge_is_idempotent_and_preserves_hand_added_records() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-kb");
    let out = tmp.path().join("out-kb");
    std::fs::create_dir_all(src.join("claims")).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: research-kb\n",
            "types:\n",
            "  claim:\n",
            "    dir: claims\n",
            "    meta_fields:\n",
            "      - sources[].verified\n",
            "      - claims[].outcome\n",
            "      - pass_log\n",
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("claims/rich-claim.md"),
        concat!(
            "---\n",
            "id: rich-claim\n",
            "title: Rich Claim\n",
            "type: claim\n",
            "sources:\n",
            "  - url: https://example.org/a\n",
            "    verified: true\n",
            "claims:\n",
            "  - id: c1\n",
            "    text: Fact 1\n",
            "    outcome: verified\n",
            "pass_log:\n",
            "  - pass: 1\n",
            "    note: First pass\n",
            "---\n\nBody.\n",
        ),
    )
    .unwrap();

    Engine::new(&src)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: src.clone(),
            out: Some(out.clone()),
            ..MigrateRequest::default()
        }))
        .unwrap();

    let meta_path = out.join(".kb/meta/rich-claim.jsonl");
    let initial = parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    let initial_count = initial.len();
    assert_eq!(initial_count, 3);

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
    Engine::new(&git_kb)
        .with_cache_dir(tmp.path().join("cache"))
        .execute(Request::Migrate(MigrateRequest {
            source: git_kb.clone(),
            in_place: true,
            ..MigrateRequest::default()
        }))
        .unwrap();
    assert!(git_kb.join("kb.yaml").is_file());
}

fn run_declared_migrate(source: &Path, out: Option<&Path>, force: bool) -> MigrateOutcome {
    let Outcome::Migrate(mig) = Engine::new(source)
        .execute(Request::Migrate(MigrateRequest {
            source: source.to_path_buf(),
            out: out.map(Path::to_path_buf),
            in_place: out.is_none(),
            force,
            ..MigrateRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Migrate");
    };
    mig
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn seed_long_id_declared_kb(v1_dir: &Path) -> (String, String, String) {
    std::fs::create_dir_all(v1_dir.join("records")).unwrap();
    std::fs::write(
        v1_dir.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: long-kb\n",
            "types:\n",
            "  record:\n",
            "    dir: records\n",
            "    meta_fields:\n",
            "      - claims[].read\n",
            "      - claims[].outcome\n",
            "      - updates\n",
            "    fields:\n",
            "      claims:\n",
            "        type: list\n",
        ),
    )
    .unwrap();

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
                "---\nid: {eid}\ntitle: Record {fname}\ntype: record\nclaims:\n  - id: c1\n    type: amount\n    value: \"{claim_text}\"\n    url: \"https://www.sec.gov/Archives/edgar/data/1001\"\n    tier: 1A\n    read: fetched\n    outcome: verified\nupdates:\n  - date: \"2026-04-12\"\n    heading: \"Initial intake review\"\n---\n\n{claim_text}\n"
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
    // The move carried `outcome: verified`, but moving it checked nothing.
    assert_eq!(ent_a.epistemic.state, EpistemicState::Unverified);

    let Outcome::Meta(meta_a) = engine
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: long_id_a.to_owned(),
            kind: None,
            stale_only: false,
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
    let (long_id_a, long_id_b, exact_180_id) = seed_long_id_declared_kb(&v1_dir);

    let mig = run_declared_migrate(&v1_dir, Some(&out_dir), false);
    assert_eq!(mig.entries_migrated, 3);
    assert!(mig.skipped.is_empty() && mig.warnings.is_empty());
    assert_eq!(mig.meta_records_written, 6);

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
    run_git(&out_dir, &["add", "kb.yaml"]);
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
    std::fs::write(
        v1_dir.join("kb.yaml"),
        "version: 1\nname: invalid-id-kb\ntypes:\n  note:\n    meta_fields:\n      - sources[].verified\n      - claims[].outcome\n",
    )
    .unwrap();

    let original = concat!(
        "---\n",
        "id: \"bad id with spaces\"\n",
        "title: Unwritable Meta Entry\n",
        "type: note\n",
        "claims:\n",
        "  - id: c1\n",
        "    value: \"Must never be stripped when meta cannot be written\"\n",
        "    outcome: verified\n",
        "sources:\n",
        "  - title: \"Primary Doc\"\n",
        "    url: \"https://example.org/doc\"\n",
        "    verified: true\n",
        "---\n\nBody.\n",
    );
    std::fs::write(v1_dir.join("notes/bad.md"), original).unwrap();
    std::fs::write(
        v1_dir.join("notes/good.md"),
        "---\nid: good-1\ntitle: Good\ntype: note\n---\n\nGood body.\n",
    )
    .unwrap();

    let mig = run_declared_migrate(&v1_dir, Some(&out_dir), false);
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

    let mig_ip = run_declared_migrate(&v1_dir, None, true);
    assert_eq!(mig_ip.skipped.len(), 1);
    assert_eq!(
        std::fs::read_to_string(v1_dir.join("notes/bad.md")).unwrap(),
        original
    );
}
