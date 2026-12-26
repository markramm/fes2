#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, FesError, InitRequest, InitTemplate, Outcome, QueueClaimRequest,
    QueueReleaseRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

fn init_sw_kb(kb_dir: &Path, cache_dir: &Path, name: &str) -> Engine {
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Software,
    }))
    .unwrap();
    eng
}

fn create_backlog(eng: &Engine, id: &str) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".to_owned(),
        id: Some(id.to_owned()),
        title: format!("Task {id}"),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
        ]),
        body: "Body.".to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn run_git(cwd: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Commits `repo/kb` and checks it out again at `wt`.
fn add_worktree(repo: &Path, wt: &Path) {
    run_git(repo, &["init"]);
    run_git(repo, &["config", "user.email", "test@example.com"]);
    run_git(repo, &["config", "user.name", "Test User"]);
    run_git(repo, &["add", "kb"]);
    run_git(repo, &["commit", "-m", "seed kb"]);
    run_git(
        repo,
        &["worktree", "add", "-b", "agent-wt2", wt.to_str().unwrap()],
    );
}

#[test]
fn two_git_worktrees_share_local_lease_and_second_claim_loses_race() {
    let tmp = TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt2");
    let shared_cache = tmp.path().join("shared-cache");

    let kb_in_main = repo_dir.join("kb");
    let eng_main = init_sw_kb(&kb_in_main, &shared_cache, "sw");
    create_backlog(&eng_main, "wt-task");

    add_worktree(&repo_dir, &wt_dir);

    let eng_wt1 = Engine::new(&kb_in_main).with_cache_dir(&shared_cache);
    let eng_wt2 = Engine::new(wt_dir.join("kb")).with_cache_dir(&shared_cache);

    eng_wt1
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("sw".into()),
            id: "wt-task".into(),
            worker_id: "w-wt1".into(),
            run_id: Some("run-1".into()),
            ttl_secs: Some(600),
            durable: false,
        }))
        .unwrap();

    let rival_err = eng_wt2
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("sw".into()),
            id: "wt-task".into(),
            worker_id: "w-wt2".into(),
            run_id: Some("run-2".into()),
            ttl_secs: Some(600),
            durable: false,
        }))
        .unwrap_err();
    assert_eq!(rival_err.code, ErrorCode::LeaseHeld);
}

const WRITE_THROUGH_KB: &str = r#"version: 2
name: wt
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: assignee
        dispatchable_states: [open]
        claimed_state: in_progress
        release_state: open
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done], default: open, required: true }
      assignee: { type: text }
"#;

fn claim(eng: &Engine, worker: &str) -> Result<Outcome, FesError> {
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: Some("wt".into()),
        id: "t-1".into(),
        worker_id: worker.into(),
        run_id: None,
        ttl_secs: Some(600),
        durable: false,
    }))
}

fn release(eng: &Engine, worker: &str) {
    eng.execute(Request::QueueRelease(QueueReleaseRequest {
        kb: Some("wt".into()),
        id: "t-1".into(),
        worker_id: Some(worker.into()),
        force: false,
    }))
    .unwrap();
}

#[test]
fn write_through_claim_in_one_worktree_blocks_the_other_until_released() {
    let tmp = TempDir::new().unwrap();
    let (repo, wt) = (tmp.path().join("repo"), tmp.path().join("wt2"));
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(repo.join("kb")).unwrap();
    std::fs::write(repo.join("kb/kb.yaml"), WRITE_THROUGH_KB).unwrap();
    std::fs::write(
        repo.join("kb/t-1.md"),
        "---\nid: t-1\ntitle: T\ntype: task\nstatus: open\n---\nBody.\n",
    )
    .unwrap();
    add_worktree(&repo, &wt);
    let main = Engine::new(repo.join("kb")).with_cache_dir(&cache);
    let linked = Engine::new(wt.join("kb")).with_cache_dir(&cache);

    claim(&main, "w-main").unwrap();
    assert_eq!(
        claim(&linked, "w-linked").unwrap_err().code,
        ErrorCode::LeaseHeld
    );
    claim(&main, "w-main").expect("the holder keeps its lease and can renew");

    release(&main, "w-main");
    claim(&linked, "w-linked").expect("a released item is free in every worktree");
    assert_eq!(
        claim(&main, "w-main").unwrap_err().code,
        ErrorCode::LeaseHeld
    );
}
