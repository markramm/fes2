use fes2_engine::Engine;
use fes2_model::{
    CommitRequest, CreateRequest, DeleteRequest, ErrorCode, InitRequest, InitTemplate, LintRequest,
    MetaAppendRequest, MetaKind, MoveRequest, Outcome, PatchOp, PatchRequest, Request,
};
use fes2_patch::parse_meta_jsonl;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tempfile::TempDir;

fn run_git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn setup_git_kb(template: InitTemplate) -> Result<(TempDir, PathBuf, PathBuf, PathBuf), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).map_err(|e| e.to_string())?;

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("proj".into()),
            template,
        }))
        .map_err(|e| e.to_string())?;

    run_git(&repo, &["init"])?;
    run_git(&repo, &["config", "user.name", "FeS2 Test"])?;
    run_git(&repo, &["config", "user.email", "test@fes2.local"])?;
    run_git(&repo, &["add", "kb/kb.yaml", "kb/.gitignore"])?;
    run_git(&repo, &["commit", "-m", "initial"])?;

    Ok((tmp, repo, kb_dir, cache_dir))
}

fn create_note(engine: &Engine, id: &str, title: &str, body: &str) -> Result<(), String> {
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: body.into(),
            dry_run: false,
        }))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn append_work_log(engine: &Engine, id: &str, note: &str) -> Result<(), String> {
    engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: id.into(),
            author: "worker-a".into(),
            kind: MetaKind::WorkLog,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: note.into(),
        }))
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn delete_retains_meta_tombstone_by_default_and_commit_succeeds_preserving_unrelated_staged() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(InitTemplate::Software).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "del-keep", "Delete Keep", "Body text.").unwrap();
    append_work_log(&engine, "del-keep", "Initial audit note").unwrap();

    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add del-keep"]).unwrap();

    // Stage an unrelated file that must stay untouched
    std::fs::write(repo.join("other.txt"), "unrelated staged\n").unwrap();
    run_git(&repo, &["add", "other.txt"]).unwrap();

    // Default delete preserves .kb/meta/ and appends a tombstone work_log record
    let Outcome::Write(del_out) = engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "del-keep".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: false,
            force: true,
        }))
        .unwrap()
    else {
        panic!("expected WriteOutcome");
    };
    assert!(del_out.changed);
    assert!(!kb_dir.join("notes/del-keep.md").exists());
    let meta_path = kb_dir.join(".kb/meta/del-keep.jsonl");
    assert!(
        meta_path.exists(),
        "meta ledger must be retained by default"
    );
    let meta_records = parse_meta_jsonl(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(meta_records.len(), 2);
    assert_eq!(meta_records[0].note, "Initial audit note");
    assert_eq!(meta_records[1].kind, MetaKind::WorkLog);
    assert_eq!(meta_records[1].verdict.as_deref(), Some("deleted"));
    assert_eq!(
        meta_records[1].data.get("tombstone"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        meta_records[1].data.get("deleted_path"),
        Some(&serde_json::json!("notes/del-keep.md"))
    );

    // Tombstoned ledger must not trigger orphan_meta warning
    let Outcome::Lint(lint) = engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected LintOutcome");
    };
    assert_eq!(lint.error_count, 0);
    assert_eq!(
        lint.warning_count, 0,
        "unexpected lint findings: {:?}",
        lint.findings
    );

    // Fresh Engine commits the deleted entry cleanly without failing NotFound
    let fresh = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Commit(commit) = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["del-keep".into()],
            message: "Delete del-keep preserving audit trail".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(commit.commit_sha.is_some());
    assert!(commit
        .committed_paths
        .contains(&"kb/notes/del-keep.md".to_owned()));
    assert!(commit
        .committed_paths
        .contains(&"kb/.kb/meta/del-keep.jsonl".to_owned()));

    let head_changes = run_git(&repo, &["show", "--name-status", "--format=", "HEAD"]).unwrap();
    assert!(
        head_changes.contains("D\tkb/notes/del-keep.md"),
        "got: {head_changes}"
    );
    assert!(
        head_changes.contains("M\tkb/.kb/meta/del-keep.jsonl"),
        "got: {head_changes}"
    );
    assert!(!head_changes.contains("other.txt"));

    let status = run_git(&repo, &["status", "--porcelain"]).unwrap();
    assert_eq!(status, "A  other.txt");

    // Re-committing a cleanly tombstoned entry is an idempotent noop
    let Outcome::Commit(noop) = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["del-keep".into()],
            message: "Repeat delete commit".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(noop.commit_sha.is_none());
    assert!(noop.committed_paths.is_empty());
}

#[test]
fn delete_with_purge_meta_removes_ledger_and_commit_stages_both_removals() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(InitTemplate::Software).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "del-purge", "Delete Purge", "Body.").unwrap();
    append_work_log(&engine, "del-purge", "Temp log").unwrap();

    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add del-purge"]).unwrap();

    std::fs::write(repo.join("unrelated.txt"), "keep staged\n").unwrap();
    run_git(&repo, &["add", "unrelated.txt"]).unwrap();

    engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "del-purge".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: true,
            force: true,
        }))
        .unwrap();
    assert!(!kb_dir.join("notes/del-purge.md").exists());
    assert!(!kb_dir.join(".kb/meta/del-purge.jsonl").exists());

    let fresh = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Commit(commit) = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["del-purge".into()],
            message: "Purge del-purge and meta".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(commit.commit_sha.is_some());

    let head_changes = run_git(&repo, &["show", "--name-status", "--format=", "HEAD"]).unwrap();
    assert!(
        head_changes.contains("D\tkb/notes/del-purge.md"),
        "got: {head_changes}"
    );
    assert!(
        head_changes.contains("D\tkb/.kb/meta/del-purge.jsonl"),
        "got: {head_changes}"
    );
    assert!(!head_changes.contains("unrelated.txt"));

    let head_tree = run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    assert!(!head_tree.contains("del-purge"));

    let status = run_git(&repo, &["status", "--porcelain"]).unwrap();
    assert_eq!(status, "A  unrelated.txt");

    // Once completely purged and committed, committing it again returns NotFound
    let err = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["del-purge".into()],
            message: "Should not find purged entry".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[test]
fn move_followed_by_fresh_engine_commit_stages_old_removal_and_new_addition_without_duplicate_id() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(InitTemplate::Notes).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "mov-1", "Movable Note", "Original body.").unwrap();
    append_work_log(&engine, "mov-1", "Before move").unwrap();

    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add mov-1"]).unwrap();

    std::fs::write(repo.join("other.txt"), "unrelated\n").unwrap();
    run_git(&repo, &["add", "other.txt"]).unwrap();

    // Move twice to verify HEAD discovery finds the original tracked path
    engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "mov-1".into(),
            new_rel_path: "archive/step-1.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }))
        .unwrap();
    engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "mov-1".into(),
            new_rel_path: "archive/final-mov-1.md".into(),
            expect_hash: None,
            dry_run: false,
            force: true,
        }))
        .unwrap();

    // Fresh Engine instance simulates a separate CLI invocation after `fes move`
    let fresh = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Commit(dry) = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["mov-1".into()],
            message: "Move mov-1".into(),
            dry_run: true,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(dry.dry_run);
    assert!(dry.commit_sha.is_none());
    assert!(dry
        .committed_paths
        .contains(&"kb/notes/mov-1.md".to_owned()));
    assert!(dry
        .committed_paths
        .contains(&"kb/archive/final-mov-1.md".to_owned()));

    let Outcome::Commit(commit) = fresh
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["mov-1".into()],
            message: "Move mov-1 to archive".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(commit.commit_sha.is_some());
    assert!(commit
        .committed_paths
        .contains(&"kb/notes/mov-1.md".to_owned()));
    assert!(commit
        .committed_paths
        .contains(&"kb/archive/final-mov-1.md".to_owned()));

    let head_tree = run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    assert!(
        !head_tree.contains("kb/notes/mov-1.md"),
        "old path must be removed from HEAD; tree:\n{head_tree}"
    );
    assert!(
        head_tree.contains("kb/archive/final-mov-1.md"),
        "new path must exist in HEAD; tree:\n{head_tree}"
    );
    assert_eq!(
        head_tree.lines().filter(|l| l.contains("mov-1.md")).count(),
        1
    );

    let status = run_git(&repo, &["status", "--porcelain"]).unwrap();
    assert_eq!(status, "A  other.txt");

    let Outcome::Lint(lint) = fresh
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected LintOutcome");
    };
    assert_eq!(lint.error_count, 0);
    assert_eq!(lint.warning_count, 0);
}

#[test]
fn commit_fails_closed_on_mid_merge_mid_rebase_and_symlink_escape() {
    // `tmp` is read only by the Unix symlink-escape check below.
    #[cfg_attr(not(unix), allow(unused_variables))]
    let (tmp, repo, kb_dir, cache_dir) = setup_git_kb(InitTemplate::Notes).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "guard-1", "Guard Note", "Initial.").unwrap();
    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add guard-1"]).unwrap();
    let head_before = run_git(&repo, &["rev-parse", "HEAD"]).unwrap();

    engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "guard-1".into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: serde_json::json!("Updated summary"),
            }],
            ..Default::default()
        }))
        .unwrap();

    // Mid-merge must fail closed
    let merge_head = repo.join(".git/MERGE_HEAD");
    std::fs::write(&merge_head, format!("{head_before}\n")).unwrap();
    let merge_err = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["guard-1".into()],
            message: "Blocked during merge".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(merge_err.code, ErrorCode::Conflict);
    assert!(!merge_err.retryable);
    assert!(merge_err.message.contains("MERGE_HEAD"));
    std::fs::remove_file(&merge_head).unwrap();

    // Mid-rebase must fail closed
    let rebase_head = repo.join(".git/REBASE_HEAD");
    std::fs::write(&rebase_head, format!("{head_before}\n")).unwrap();
    let rebase_err = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["guard-1".into()],
            message: "Blocked during rebase".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(rebase_err.code, ErrorCode::Conflict);
    assert!(!rebase_err.retryable);
    assert!(rebase_err.message.contains("REBASE_HEAD"));
    std::fs::remove_file(&rebase_head).unwrap();
    assert_eq!(run_git(&repo, &["rev-parse", "HEAD"]).unwrap(), head_before);

    // Symlink escaping KB root must fail closed with OutsideKbRoot (both .kb/meta/ and replaced .md)
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        // 1. Companion .kb/meta/ symlink pointing outside KB root
        let outside_meta = outside.join("evil.jsonl");
        std::fs::write(&outside_meta, "").unwrap();
        std::fs::create_dir_all(kb_dir.join(".kb/meta")).unwrap();
        let meta_link = kb_dir.join(".kb/meta/guard-1.jsonl");
        std::os::unix::fs::symlink(&outside_meta, &meta_link).unwrap();

        let meta_esc_err = engine
            .execute(Request::Commit(CommitRequest {
                kb: None,
                ids: vec!["guard-1".into()],
                message: "Should refuse escaping meta symlink".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(meta_esc_err.code, ErrorCode::OutsideKbRoot);
        assert_eq!(run_git(&repo, &["rev-parse", "HEAD"]).unwrap(), head_before);
        std::fs::remove_file(&meta_link).unwrap();

        // 2. Tracked .md entry replaced on disk by a symlink pointing outside KB root
        let outside_md = outside.join("escaped.md");
        std::fs::write(
            &outside_md,
            "---\nid: guard-1\ntitle: Escaped\ntype: note\n---\nOutside KB.\n",
        )
        .unwrap();
        let md_path = kb_dir.join("notes/guard-1.md");
        std::fs::remove_file(&md_path).unwrap();
        std::os::unix::fs::symlink(&outside_md, &md_path).unwrap();

        let esc_err = engine
            .execute(Request::Commit(CommitRequest {
                kb: None,
                ids: vec!["guard-1".into()],
                message: "Should refuse symlink escape".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(esc_err.code, ErrorCode::OutsideKbRoot);
        assert_eq!(run_git(&repo, &["rev-parse", "HEAD"]).unwrap(), head_before);
    }
}

#[test]
fn commit_retries_transient_index_lock_and_handles_concurrent_workers() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(InitTemplate::Notes).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "lock-note", "Lock Retry Note", "Body.").unwrap();

    let worker_count = 6usize;
    for i in 0..worker_count {
        create_note(
            &engine,
            &format!("worker-{i}"),
            &format!("Worker Note {i}"),
            &format!("Body from worker {i}."),
        )
        .unwrap();
    }

    // Part 1: Deterministic transient .git/index.lock released after 120ms
    let lock_path = repo.join(".git/index.lock");
    std::fs::write(&lock_path, "transient lock").unwrap();
    let lock_clone = lock_path.clone();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        let _ = std::fs::remove_file(lock_clone);
    });

    let Outcome::Commit(lock_commit) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["lock-note".into()],
            message: "Commit after transient index.lock".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    releaser.join().unwrap();
    assert!(lock_commit.commit_sha.is_some());
    assert!(run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"])
        .unwrap()
        .contains("kb/notes/lock-note.md"));

    // Part 2: 6 concurrent threads racing on the same Git repository
    let commits_before: usize = run_git(&repo, &["rev-list", "--count", "HEAD"])
        .unwrap()
        .parse()
        .unwrap();
    let barrier = Arc::new(Barrier::new(worker_count));
    let mut handles = Vec::with_capacity(worker_count);
    for i in 0..worker_count {
        let kb_clone = kb_dir.clone();
        let cache_clone = cache_dir.clone();
        let barrier_clone = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let worker_engine = Engine::new(&kb_clone).with_cache_dir(&cache_clone);
            barrier_clone.wait();
            worker_engine.execute(Request::Commit(CommitRequest {
                kb: None,
                ids: vec![format!("worker-{i}")],
                message: format!("Concurrent commit worker-{i}"),
                dry_run: false,
            }))
        }));
    }

    for (i, h) in handles.into_iter().enumerate() {
        let res = h.join().unwrap();
        let Outcome::Commit(out) = res.unwrap_or_else(|e| panic!("worker-{i} failed: {e}")) else {
            panic!("expected CommitOutcome");
        };
        assert!(
            out.commit_sha.is_some(),
            "worker-{i} expected real commit SHA"
        );
    }

    let commits_after: usize = run_git(&repo, &["rev-list", "--count", "HEAD"])
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(commits_after, commits_before + worker_count);

    let head_tree = run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    for i in 0..worker_count {
        assert!(
            head_tree.contains(&format!("kb/notes/worker-{i}.md")),
            "missing worker-{i} in HEAD:\n{head_tree}"
        );
    }
    let status = run_git(&repo, &["status", "--porcelain"]).unwrap();
    assert!(
        status.is_empty(),
        "expected clean git status, got: {status}"
    );
}
