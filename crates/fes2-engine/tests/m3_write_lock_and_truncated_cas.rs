#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, MoveRequest,
    OrientRequest, Outcome, PatchOp, PatchRequest, QueueClaimRequest, QueueHeartbeatRequest,
    QueueTransitionRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn exec_patch_resolves_entry_path_strictly_inside_kb_write_lock() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng_a = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache_a"));

    eng_a
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("sw".into()),
            template: InitTemplate::Software,
        }))
        .unwrap();

    eng_a
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some("movable-1".into()),
            title: "Movable Note".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Initial body.\n".into(),
            dry_run: false,
        }))
        .unwrap();

    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache_b"));
    let Outcome::Entry(before) = eng_b
        .execute(Request::Get(GetRequest {
            id: "movable-1".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(before.path, "notes/movable-1.md");

    std::fs::create_dir_all(kb_dir.join(".kb")).unwrap();
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(kb_dir.join(".kb/.write.lock"))
        .unwrap();
    lock_file.lock().unwrap();

    let patch_entered = Arc::new(Barrier::new(2));
    let patch_entered_b = Arc::clone(&patch_entered);
    let patch_thread = std::thread::spawn(move || {
        patch_entered_b.wait();
        eng_b.execute(Request::Patch(PatchRequest {
            kb: None,
            id: "movable-1".into(),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("patched-after-move"),
            }],
            ..PatchRequest::default()
        }))
    });

    patch_entered.wait();
    // Bounded wait so `patch_thread` reaches `KbWriteLock::acquire` before we rename the file.
    // Note: if scheduling ever delayed `patch_thread` beyond 80ms, it could only cause a false
    // pass (never a flaky false failure), because `notes/movable-1.md` is gone regardless.
    std::thread::sleep(Duration::from_millis(80));

    std::fs::create_dir_all(kb_dir.join("archive")).unwrap();
    std::fs::rename(
        kb_dir.join("notes/movable-1.md"),
        kb_dir.join("archive/movable-1.md"),
    )
    .unwrap();

    lock_file.unlock().unwrap();
    drop(lock_file);

    let Outcome::Write(patched) = patch_thread
        .join()
        .unwrap()
        .expect("exec_patch must resolve moved path inside KbWriteLock")
    else {
        panic!("expected Write");
    };
    assert_eq!(patched.path, "archive/movable-1.md");
    let disk_after = std::fs::read_to_string(kb_dir.join("archive/movable-1.md")).unwrap();
    assert!(disk_after.contains("patched-after-move"));
}

fn setup_claimable_move_reuse_kb(tmp: &TempDir) -> (std::path::PathBuf, Engine, Engine) {
    let kb_dir = tmp.path().join("kb");
    let eng_a = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache_a"));
    eng_a
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("sw".into()),
            template: InitTemplate::Software,
        }))
        .unwrap();

    for id in ["t-target", "t-bystander"] {
        eng_a
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "backlog_item".into(),
                id: Some(id.into()),
                title: format!("Item {id}"),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([
                    ("kind".into(), json!("bug")),
                    ("status".into(), json!("accepted")),
                ]),
                body: "Task body.\n".into(),
                dry_run: false,
            }))
            .unwrap();
    }

    // Prime `eng_b` (ID-addressed transition + durable heartbeat) and `eng_c` (path-addressed transition)
    // while `t-target` is at `backlog/t-target.md`.
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache_b"));
    eng_b
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "t-target".into(),
            worker_id: "w-1".into(),
            ttl_secs: Some(3600),
            run_id: None,
            durable: true,
        }))
        .unwrap();
    let eng_c = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache_c"));
    eng_c
        .execute(Request::Get(GetRequest {
            id: "t-target".into(),
            ..GetRequest::default()
        }))
        .unwrap();
    (kb_dir, eng_b, eng_c)
}

#[test]
fn queue_transition_and_heartbeat_handle_concurrent_move_and_refuse_wrong_entry_on_path_reuse() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, eng_b, eng_c) = setup_claimable_move_reuse_kb(&tmp);

    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(kb_dir.join(".kb/.write.lock"))
        .unwrap();
    lock_file.lock().unwrap();

    // 1. Spawn durable heartbeat + ID-addressed transition on `eng_b` and path-addressed transition on `eng_c`.
    let b1 = Arc::new(Barrier::new(3));
    let b1_hb = Arc::clone(&b1);
    let hb_thread = std::thread::spawn(move || {
        b1_hb.wait();
        let hb = eng_b.execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-target".into(),
            worker_id: "w-1".into(),
            ttl_secs: Some(3600),
        }))?;
        let tr = eng_b.execute(Request::QueueTransition(QueueTransitionRequest {
            kb: None,
            id: "t-target".into(),
            to_status: "done".into(),
            worker_id: Some("w-1".into()),
            reason: Some("fixed".into()),
            expect_hash: None,
            release_lease: true,
            force: true,
        }))?;
        Ok::<_, fes2_model::FesError>((hb, tr))
    });

    let b1_path = Arc::clone(&b1);
    let path_thread = std::thread::spawn(move || {
        b1_path.wait();
        eng_c.execute(Request::QueueTransition(QueueTransitionRequest {
            kb: None,
            id: "backlog/t-target.md".into(),
            to_status: "done".into(),
            worker_id: Some("w-1".into()),
            reason: Some("attempted by stale path".into()),
            expect_hash: None,
            release_lease: true,
            force: true,
        }))
    });

    b1.wait();
    // Bounded wait so worker threads enter `KbWriteLock::acquire` before we swap paths on disk.
    // A worker that starts later resolves the path after the swap and rightly finds `t-bystander`,
    // so the wait must outlast a slow start while other tests share the CPU.
    std::thread::sleep(Duration::from_millis(1000));

    // Move `t-target` to `backlog/moved-target.md` AND reuse `backlog/t-target.md` for `t-bystander`!
    std::fs::rename(
        kb_dir.join("backlog/t-target.md"),
        kb_dir.join("backlog/moved-target.md"),
    )
    .unwrap();
    std::fs::rename(
        kb_dir.join("backlog/t-bystander.md"),
        kb_dir.join("backlog/t-target.md"),
    )
    .unwrap();

    lock_file.unlock().unwrap();
    drop(lock_file);

    hb_thread
        .join()
        .unwrap()
        .expect("ID-addressed heartbeat & transition must follow moved t-target cleanly");

    let path_err = path_thread
        .join()
        .unwrap()
        .expect_err("path-addressed transition must refuse mutating t-bystander at reused path");
    assert_eq!(path_err.code, ErrorCode::Conflict, "{path_err:?}");

    let target_disk = std::fs::read_to_string(kb_dir.join("backlog/moved-target.md")).unwrap();
    assert!(target_disk.contains("status: done"), "{target_disk}");
    let bystander_disk = std::fs::read_to_string(kb_dir.join("backlog/t-target.md")).unwrap();
    assert!(
        bystander_disk.contains("status: accepted"),
        "bystander at reused path was mutated: {bystander_disk}"
    );
}

fn assert_body_ops_refused_on_truncated_hashes(
    eng: &Engine,
    trunc_content_hash: &str,
    trunc_body_hash: &str,
) {
    for body_op in [
        PatchOp::ReplaceBody {
            content: "\nOverwritten!\n".into(),
        },
        PatchOp::ReplaceSection {
            heading: "Section 1".into(),
            content: "Replaced section.\n".into(),
        },
        PatchOp::AppendSection {
            heading: "Section 1".into(),
            content: "Appended text.\n".into(),
        },
        PatchOp::ReplaceBlock {
            block_id: "blk1".into(),
            content: "Replaced block.".into(),
        },
    ] {
        for force in [false, true] {
            let err_content = eng
                .execute(Request::Patch(PatchRequest {
                    id: "long-1".into(),
                    expect_hash: Some(trunc_content_hash.to_owned()),
                    ops: vec![body_op.clone()],
                    force,
                    ..PatchRequest::default()
                }))
                .unwrap_err();
            assert_eq!(err_content.code, ErrorCode::TruncatedReadWriteRefused);
            let hint = err_content.suggestion().unwrap();
            assert!(
                hint.contains("fes get res:long-1") && hint.contains("--expect-frontmatter-hash")
            );
        }

        let err_body = eng
            .execute(Request::Patch(PatchRequest {
                id: "long-1".into(),
                expect_body_hash: Some(trunc_body_hash.to_owned()),
                ops: vec![body_op],
                ..PatchRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err_body.code, ErrorCode::TruncatedReadWriteRefused);
    }
}

fn assert_whole_entry_and_bare_truncated_refusals(eng: &Engine, trunc_content_hash: &str) {
    for force in [false, true] {
        let mv_err = eng
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: "long-1".into(),
                new_rel_path: "claims/moved-long-1.md".into(),
                expect_hash: Some(trunc_content_hash.to_owned()),
                dry_run: false,
                force,
            }))
            .unwrap_err();
        assert_eq!(mv_err.code, ErrorCode::TruncatedReadWriteRefused);
        let mv_hint = mv_err.suggestion().unwrap();
        assert!(mv_hint.contains("fes get res:long-1") && !mv_hint.contains("frontmatter"));

        let del_err = eng
            .execute(Request::Delete(DeleteRequest {
                kb: None,
                id: "long-1".into(),
                expect_hash: Some(trunc_content_hash.to_owned()),
                force,
                dry_run: false,
                purge_meta: false,
            }))
            .unwrap_err();
        assert_eq!(del_err.code, ErrorCode::TruncatedReadWriteRefused);
        let del_hint = del_err.suggestion().unwrap();
        assert!(del_hint.contains("fes get res:long-1") && !del_hint.contains("frontmatter"));
    }

    // Bare `"truncated"` (with no underlying `blake3:<hex>`) is refused even on frontmatter-only patches.
    let bare_fm_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "long-1".into(),
            expect_hash: Some("truncated".into()),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("nope"),
            }],
            ..PatchRequest::default()
        }))
        .unwrap_err();
    assert_eq!(bare_fm_err.code, ErrorCode::TruncatedReadWriteRefused);
}

fn seed_long_claim_kb(tmp: &TempDir) -> (Engine, fes2_model::WriteOutcome) {
    let kb_dir = tmp.path().join("kb");
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    eng.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("res".into()),
        template: InitTemplate::Research,
    }))
    .unwrap();

    let full_body = (1..=30)
        .map(|i| {
            format!(
                "## Section {i}\n\nParagraph {i} with multiple words for budget testing. ^blk{i}\n"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let Outcome::Write(created) = eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".into(),
            id: Some("long-1".into()),
            title: "Long Claim Document".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("status".into(), json!("unverified"))]),
            body: full_body,
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    (eng, created)
}

fn assert_frontmatter_only_patches_with_truncated_tokens(
    eng: &Engine,
    created_body_hash: &str,
    live_fm_hash: String,
    stale_trunc_content_hash: String,
) {
    // Frontmatter-only patch succeeds with `expect_frontmatter_hash` AND with `truncated:blake3:<hex>`
    // `expect_hash` (supporting `--from-index`), and still catches stale `truncated:blake3:<hex>` with CONFLICT!
    let Outcome::Write(fm_patched) = eng
        .execute(Request::Patch(PatchRequest {
            id: "long-1".into(),
            expect_frontmatter_hash: Some(live_fm_hash),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("triaged"),
            }],
            ..PatchRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert_eq!(fm_patched.body_hash, created_body_hash);

    let stale_trunc_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "long-1".into(),
            expect_hash: Some(stale_trunc_content_hash),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("stale"),
            }],
            ..PatchRequest::default()
        }))
        .unwrap_err();
    assert_eq!(stale_trunc_err.code, ErrorCode::Conflict);

    let fresh_trunc_token = format!("truncated:{}", fm_patched.content_hash);
    let Outcome::Write(fm_via_trunc_expect) = eng
        .execute(Request::Patch(PatchRequest {
            id: "long-1".into(),
            expect_hash: Some(fresh_trunc_token),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("from-index-ok"),
            }],
            ..PatchRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert!(fm_via_trunc_expect.changed);
    assert_eq!(fm_via_trunc_expect.body_hash, created_body_hash);
}

#[test]
fn truncated_get_orient_from_index_and_outline_cas_contracts() {
    let tmp = TempDir::new().unwrap();
    let (eng, created) = seed_long_claim_kb(&tmp);

    let expected_trunc_content = format!("truncated:{}", created.content_hash);
    let expected_trunc_body = format!("truncated:{}", created.body_hash);

    // 1. `--outline` omits body by request (`body_truncated == false`) and leaves hashes unmarked.
    let Outcome::Entry(outline_get) = eng
        .execute(Request::Get(GetRequest {
            id: "long-1".into(),
            outline: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(!outline_get.body_truncated);
    assert_eq!(outline_get.content_hash, created.content_hash);
    assert_eq!(outline_get.body_hash, created.body_hash);
    assert_eq!(outline_get.frontmatter_hash, created.frontmatter_hash);

    // 2. Live `get --max-lines 3`, `--from-index --max-lines 3`, and `orient` mark truncated hashes.
    let Outcome::Entry(trunc_get) = eng
        .execute(Request::Get(GetRequest {
            id: "long-1".into(),
            max_body_lines: Some(3),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(trunc_get.body_truncated);
    assert_eq!(trunc_get.content_hash, expected_trunc_content);
    assert_eq!(trunc_get.body_hash, expected_trunc_body);
    assert_eq!(trunc_get.frontmatter_hash, created.frontmatter_hash);

    let Outcome::Entry(trunc_idx) = eng
        .execute(Request::Get(GetRequest {
            id: "long-1".into(),
            max_body_lines: Some(3),
            from_index: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(trunc_idx.body_truncated && trunc_idx.from_index);
    assert_eq!(trunc_idx.content_hash, expected_trunc_content);
    assert!(trunc_idx.body_hash.starts_with("truncated:blake3:"));
    assert_eq!(trunc_idx.frontmatter_hash, "");

    let Outcome::Orient(orient_out) = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("long-1".into()),
            budget_words: Some(25),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = orient_out.focal_entry.expect("expected focal_entry");
    assert!(focal.body_truncated);
    assert_eq!(focal.content_hash, expected_trunc_content);
    assert_eq!(focal.body_hash, expected_trunc_body);
    assert_eq!(focal.frontmatter_hash, created.frontmatter_hash);

    assert_body_ops_refused_on_truncated_hashes(&eng, &trunc_get.content_hash, &focal.body_hash);
    assert_whole_entry_and_bare_truncated_refusals(&eng, &trunc_get.content_hash);
    assert_frontmatter_only_patches_with_truncated_tokens(
        &eng,
        &created.body_hash,
        trunc_get.frontmatter_hash,
        trunc_idx.content_hash,
    );
}
