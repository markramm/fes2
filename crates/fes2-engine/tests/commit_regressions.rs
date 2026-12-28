use fes2_engine::Engine;
use fes2_model::{
    CommitRequest, CreateRequest, DeleteRequest, ErrorCode, InitRequest, InitTemplate, Outcome,
    PatchOp, PatchRequest, Request,
};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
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

fn setup_git_kb(with_initial_commit: bool) -> Result<(TempDir, PathBuf, PathBuf, PathBuf), String> {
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
            template: InitTemplate::Notes,
        }))
        .map_err(|e| e.to_string())?;

    run_git(&repo, &["init"])?;
    run_git(&repo, &["config", "user.name", "FeS2 Stage3"])?;
    run_git(&repo, &["config", "user.email", "stage3@fes2.local"])?;
    if with_initial_commit {
        run_git(&repo, &["add", "kb/kb.yaml", "kb/.gitignore"])?;
        run_git(&repo, &["commit", "-m", "initial"])?;
    }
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

#[test]
fn literal_pathspec_filenames_with_brackets_never_sweep_sibling_files() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    let notes = kb_dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(
        notes.join("note-[v1].md"),
        "---\nid: bracket-note\ntitle: Bracket\ntype: note\n---\nLiteral.\n",
    )
    .unwrap();
    std::fs::write(
        notes.join("note-v.md"),
        "---\nid: note-v\ntitle: V\ntype: note\n---\nSibling V.\n",
    )
    .unwrap();
    std::fs::write(
        notes.join("note-1.md"),
        "---\nid: note-1\ntitle: One\ntype: note\n---\nSibling 1.\n",
    )
    .unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let Outcome::Commit(added) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["bracket-note".into()],
            message: "Add bracket literal note".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(added.commit_sha.is_some());
    assert_eq!(added.committed_paths, vec!["kb/notes/note-[v1].md"]);

    let head_files = run_git(&repo, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert_eq!(head_files, "kb/notes/note-[v1].md");

    // Deleting and committing bracket-note must not touch note-v.md or note-1.md
    engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "bracket-note".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: true,
            force: true,
        }))
        .unwrap();
    let Outcome::Commit(deleted) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["bracket-note".into()],
            message: "Delete bracket literal note".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(deleted.commit_sha.is_some());
    assert!(notes.join("note-v.md").exists());
    assert!(notes.join("note-1.md").exists());
    let head_tree = run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    assert!(!head_tree.contains("note-[v1].md"));
    assert!(!head_tree.contains("note-v.md"));
    assert!(!head_tree.contains("note-1.md"));
}

#[test]
fn commit_works_when_git_status_show_untracked_files_is_no() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    run_git(&repo, &["config", "status.showUntrackedFiles", "no"]).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "untracked-cfg", "Untracked Cfg", "Body.").unwrap();

    let Outcome::Commit(c1) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["untracked-cfg".into()],
            message: "Commit untracked under showUntrackedFiles=no".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(c1.commit_sha.is_some());
    assert_eq!(c1.committed_paths, vec!["kb/notes/untracked-cfg.md"]);

    // Delete creates an untracked tombstone .kb/meta/untracked-cfg.jsonl -> must also commit
    engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "untracked-cfg".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: false,
            force: true,
        }))
        .unwrap();
    let Outcome::Commit(c2) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["untracked-cfg".into()],
            message: "Delete with untracked tombstone".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(c2.commit_sha.is_some());
    assert!(c2
        .committed_paths
        .contains(&"kb/notes/untracked-cfg.md".to_owned()));
    assert!(c2
        .committed_paths
        .contains(&"kb/.kb/meta/untracked-cfg.jsonl".to_owned()));
}

#[test]
fn concurrent_same_entry_commit_returns_idempotent_noop_for_losers() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "shared-note", "Shared", "v1").unwrap();
    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add shared-note"]).unwrap();

    engine
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "shared-note".into(),
            expect_hash: None,
            reason: None,
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: serde_json::json!("Updated once"),
            }],
            ..Default::default()
        }))
        .unwrap();

    let racers = 4usize;
    let barrier = Arc::new(Barrier::new(racers));
    let mut handles = Vec::with_capacity(racers);
    for i in 0..racers {
        let kb_clone = kb_dir.clone();
        let cache_clone = cache_dir.clone();
        let barrier_clone = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let eng = Engine::new(&kb_clone).with_cache_dir(&cache_clone);
            barrier_clone.wait();
            eng.execute(Request::Commit(CommitRequest {
                kb: None,
                ids: vec!["shared-note".into()],
                message: format!("Racer {i}"),
                dry_run: false,
            }))
        }));
    }

    let mut real_commits = 0usize;
    let mut noops = 0usize;
    for (i, h) in handles.into_iter().enumerate() {
        let Outcome::Commit(out) = h
            .join()
            .unwrap()
            .unwrap_or_else(|e| panic!("racer {i} errored unexpectedly: {e}"))
        else {
            panic!("expected CommitOutcome");
        };
        if out.commit_sha.is_some() {
            real_commits += 1;
        } else {
            assert!(out.committed_paths.is_empty());
            noops += 1;
        }
    }
    assert_eq!(real_commits, 1);
    assert_eq!(noops, racers - 1);
    assert!(run_git(&repo, &["status", "--porcelain"])
        .unwrap()
        .is_empty());
}

#[test]
fn concurrent_unborn_repo_commits_isolate_entries_into_distinct_commits() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(false).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "unborn-a", "Unborn A", "A.").unwrap();
    create_note(&engine, "unborn-b", "Unborn B", "B.").unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::with_capacity(2);
    for id in ["unborn-a", "unborn-b"] {
        let kb_clone = kb_dir.clone();
        let cache_clone = cache_dir.clone();
        let barrier_clone = Arc::clone(&barrier);
        let id_owned = id.to_owned();
        handles.push(std::thread::spawn(move || {
            let eng = Engine::new(&kb_clone).with_cache_dir(&cache_clone);
            barrier_clone.wait();
            eng.execute(Request::Commit(CommitRequest {
                kb: None,
                ids: vec![id_owned.clone()],
                message: format!("Commit {id_owned}"),
                dry_run: false,
            }))
        }));
    }

    let mut shas = Vec::new();
    for h in handles {
        let Outcome::Commit(out) = h.join().unwrap().unwrap() else {
            panic!("expected CommitOutcome");
        };
        assert_eq!(out.committed_paths.len(), 1);
        shas.push(out.commit_sha.unwrap());
    }
    assert_ne!(shas[0], shas[1]);
    assert_eq!(
        run_git(&repo, &["rev-list", "--count", "HEAD"]).unwrap(),
        "2"
    );

    let first_files = run_git(&repo, &["show", "--name-only", "--format=", "HEAD~1"]).unwrap();
    let second_files = run_git(&repo, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert_eq!(first_files.lines().count(), 1, "first:\n{first_files}");
    assert_eq!(second_files.lines().count(), 1, "second:\n{second_files}");
    assert_ne!(first_files, second_files);
}

/// Holds the repository's commit lock with another entry staged, as a second `fes commit` does
/// between its `git add` and `git commit`, while `unborn-b` is committed.
fn commit_while_another_first_commit_is_in_flight(
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(false)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "unborn-a", "Unborn A", "A.")?;
    create_note(&engine, "unborn-b", "Unborn B", "B.")?;

    let lock = std::fs::File::create(repo.join(".git/.fes2-unborn-commit.lock"))?;
    lock.lock()?;
    run_git(&repo, &["add", "kb/notes/unborn-a.md"])?;

    let waiter = std::thread::spawn(move || {
        engine.execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["unborn-b".into()],
            message: "Commit unborn-b".into(),
            dry_run,
        }))
    });
    // Without the lock the waiter fails at once; with it, it is still blocked after this pause.
    for _ in 0..50 {
        if waiter.is_finished() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    run_git(&repo, &["commit", "-m", "Commit unborn-a"])?;
    lock.unlock()?;

    let Outcome::Commit(out) = waiter.join().map_err(|_| "waiter panicked")?? else {
        return Err("expected CommitOutcome".into());
    };
    assert_eq!(out.committed_paths, vec!["kb/notes/unborn-b.md".to_owned()]);
    assert_eq!(out.commit_sha.is_none(), dry_run);
    let expected = if dry_run { "1" } else { "2" };
    assert_eq!(run_git(&repo, &["rev-list", "--count", "HEAD"])?, expected);
    Ok(())
}

#[test]
fn first_commit_waits_for_another_first_commit_in_flight() {
    commit_while_another_first_commit_is_in_flight(false).unwrap();
}

#[test]
fn first_commit_dry_run_waits_for_another_first_commit_in_flight() {
    commit_while_another_first_commit_is_in_flight(true).unwrap();
}

#[cfg(unix)]
#[test]
fn commit_rejects_multi_hop_dangling_symlink_and_purge_meta_removes_dangling_symlink() {
    let (tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "s-hop", "Hop Note", "Body.").unwrap();
    create_note(&engine, "s-purge", "Purge Dangling", "Body.").unwrap();
    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add symlink test entries"]).unwrap();

    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(kb_dir.join(".kb/meta")).unwrap();

    // Delete s-hop .md on disk, then plant a 2-hop dangling symlink at .kb/meta/s-hop.jsonl
    std::fs::remove_file(kb_dir.join("notes/s-hop.md")).unwrap();
    std::os::unix::fs::symlink(
        outside.join("missing.jsonl"),
        kb_dir.join(".kb/meta/hop2.jsonl"),
    )
    .unwrap();
    std::os::unix::fs::symlink("hop2.jsonl", kb_dir.join(".kb/meta/s-hop.jsonl")).unwrap();

    let err = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["s-hop".into()],
            message: "Must refuse 2-hop dangling meta symlink".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::OutsideKbRoot);

    // Plant dangling symlink at .kb/meta/s-purge.jsonl and verify --purge-meta removes it
    let dangling_meta = kb_dir.join(".kb/meta/s-purge.jsonl");
    std::os::unix::fs::symlink(outside.join("nowhere.jsonl"), &dangling_meta).unwrap();
    assert!(dangling_meta.symlink_metadata().is_ok());

    engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "s-purge".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: true,
            force: true,
        }))
        .unwrap();
    assert!(dangling_meta.symlink_metadata().is_err());
}

#[test]
fn commit_fails_closed_on_unmerged_index_and_bisect_log() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "idx-guard", "Index Guard", "Body.").unwrap();

    // Synthesize a real unmerged stage 1/2/3 entry in the Git index
    let blob = {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"conflict\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["update-index", "--index-info"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = format!(
            "100644 {blob} 1\tconflict.txt\n100644 {blob} 2\tconflict.txt\n100644 {blob} 3\tconflict.txt\n"
        );
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    let unmerged_err = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["idx-guard".into()],
            message: "Refuse unmerged index".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(unmerged_err.code, ErrorCode::Conflict);
    assert!(!unmerged_err.retryable);
    assert!(unmerged_err.message.contains("unmerged"));

    run_git(&repo, &["rm", "--cached", "-f", "--", "conflict.txt"]).unwrap();

    // BISECT_LOG must also fail closed
    let bisect_log = repo.join(".git/BISECT_LOG");
    std::fs::write(&bisect_log, "git bisect start\n").unwrap();
    let bisect_err = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["idx-guard".into()],
            message: "Refuse bisect".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(bisect_err.code, ErrorCode::Conflict);
    assert!(!bisect_err.retryable);
    assert!(bisect_err.message.contains("BISECT_LOG"));
    std::fs::remove_file(&bisect_log).unwrap();
}

#[test]
fn commit_sha_handles_core_abbrev_4_bracket_branch_and_dry_run_parity() {
    // Part 1: core.abbrev = 4 + branch name containing `]` + commit message containing `[tag]`
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb(true).unwrap();
    run_git(&repo, &["config", "core.abbrev", "4"]).unwrap();
    run_git(&repo, &["checkout", "-b", "feat/v1]"]).unwrap();

    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    create_note(&engine, "abbr-note", "Abbrev", "Body.").unwrap();
    let Outcome::Commit(out) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["abbr-note".into()],
            message: "Add abbr-note [tag]".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    let expected_sha = run_git(&repo, &["rev-parse", "--short=4", "HEAD"]).unwrap();
    assert_eq!(out.commit_sha.as_deref(), Some(expected_sha.as_str()));

    // Part 2: dry_run excludes AD path absent from HEAD
    create_note(&engine, "ad-note", "AD Note", "Temp.").unwrap();
    run_git(&repo, &["add", "kb/notes/ad-note.md"]).unwrap();
    engine
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "ad-note".into(),
            expect_hash: None,
            dry_run: false,
            purge_meta: true,
            force: true,
        }))
        .unwrap();
    let Outcome::Commit(ad_dry) = engine
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["ad-note".into()],
            message: "Dry run AD".into(),
            dry_run: true,
        }))
        .unwrap()
    else {
        panic!("expected CommitOutcome");
    };
    assert!(ad_dry.dry_run);
    assert!(ad_dry.commit_sha.is_none());
    assert!(
        ad_dry.committed_paths.is_empty(),
        "AD path absent from HEAD must not appear in dry_run committed_paths: {:?}",
        ad_dry.committed_paths
    );

    // Part 3: unborn repo dry_run refuses unrelated staged files just like real commit
    let (_tmp2, repo2, kb_dir2, cache_dir2) = setup_git_kb(false).unwrap();
    let engine2 = Engine::new(&kb_dir2).with_cache_dir(&cache_dir2);
    create_note(&engine2, "u-note", "Unborn", "Body.").unwrap();
    std::fs::write(repo2.join("unrelated.txt"), "staged\n").unwrap();
    run_git(&repo2, &["add", "unrelated.txt"]).unwrap();

    let dry_err = engine2
        .execute(Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["u-note".into()],
            message: "Unborn dry run with unrelated staged".into(),
            dry_run: true,
        }))
        .unwrap_err();
    assert_eq!(dry_err.code, ErrorCode::InvalidArgument);
}
