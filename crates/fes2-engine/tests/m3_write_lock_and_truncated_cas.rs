#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, OrientRequest,
    Outcome, PatchOp, PatchRequest, Request,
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
        let err_content = eng
            .execute(Request::Patch(PatchRequest {
                id: "long-1".into(),
                expect_hash: Some(trunc_content_hash.to_owned()),
                ops: vec![body_op.clone()],
                ..PatchRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err_content.code, ErrorCode::TruncatedReadWriteRefused);
        assert!(err_content.suggestion().is_some());

        let err_body = eng
            .execute(Request::Patch(PatchRequest {
                id: "long-1".into(),
                expect_body_hash: Some(trunc_body_hash.to_owned()),
                ops: vec![body_op],
                ..PatchRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err_body.code, ErrorCode::TruncatedReadWriteRefused);
        assert!(err_body.suggestion().is_some());
    }
}

#[test]
fn truncated_get_and_orient_emit_truncated_hashes_and_refuse_body_writes() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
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

    let expected_trunc_content = format!("truncated:{}", created.content_hash);
    let expected_trunc_body = format!("truncated:{}", created.body_hash);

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

    let del_err = eng
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "long-1".into(),
            expect_hash: Some(trunc_get.content_hash),
            force: false,
            dry_run: false,
            purge_meta: false,
        }))
        .unwrap_err();
    assert_eq!(del_err.code, ErrorCode::TruncatedReadWriteRefused);

    let Outcome::Write(fm_patched) = eng
        .execute(Request::Patch(PatchRequest {
            id: "long-1".into(),
            expect_frontmatter_hash: Some(trunc_get.frontmatter_hash),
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
    assert!(fm_patched.changed);
    assert_eq!(fm_patched.changed_layers, vec!["frontmatter"]);
    assert_eq!(fm_patched.body_hash, created.body_hash);
}
