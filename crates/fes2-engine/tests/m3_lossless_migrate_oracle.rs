#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{ErrorCode, MigrateRequest, Outcome, Request};
use fes2_patch::parse_meta_jsonl;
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
