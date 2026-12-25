#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{CreateRequest, ErrorCode, InitRequest, InitTemplate, QueueClaimRequest, Request};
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

#[test]
fn two_git_worktrees_share_local_lease_and_second_claim_loses_race() {
    let tmp = TempDir::new().unwrap();
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt2");
    let shared_cache = tmp.path().join("shared-cache");

    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("git must be installed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let kb_in_main = repo_dir.join("kb");
    let eng_main = init_sw_kb(&kb_in_main, &shared_cache, "sw");
    create_backlog(&eng_main, "wt-task");

    run_git(&repo_dir, &["init"]);
    run_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    run_git(&repo_dir, &["config", "user.name", "Test User"]);
    run_git(&repo_dir, &["add", "kb"]);
    run_git(&repo_dir, &["commit", "-m", "seed kb"]);
    run_git(
        &repo_dir,
        &[
            "worktree",
            "add",
            "-b",
            "agent-wt2",
            wt_dir.to_str().unwrap(),
        ],
    );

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
