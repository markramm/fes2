#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, DeleteRequest, EntryProjection, EpistemicState, ErrorCode, GetRequest,
    MetaAppendRequest, MetaKind, Outcome, PatchOp, PatchRequest, QueryOutcome, QueryRequest,
    Request, VerificationStatus, WriteOutcome,
};
use fes2_patch::compute_layer_hashes;
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

fn unwrap_write(out: Outcome) -> WriteOutcome {
    let Outcome::Write(w) = out else {
        unreachable!("expected Write, got {}", out.kind_name());
    };
    w
}

fn unwrap_entry(out: Outcome) -> EntryProjection {
    let Outcome::Entry(e) = out else {
        unreachable!("expected Entry, got {}", out.kind_name());
    };
    *e
}

fn unwrap_query(out: Outcome) -> QueryOutcome {
    let Outcome::Query(q) = out else {
        unreachable!("expected Query, got {}", out.kind_name());
    };
    *q
}

const TEST_KB_YAML: &str = r#"
version: 2
name: cas-kb
types:
  claim:
    default_path: "claims/{id}.md"
    fields:
      status:
        type: select
        options: [draft, active, archived]
        default: draft
      priority:
        type: select
        options: [low, medium, high]
        default: medium
  note:
    default_path: "notes/{id}.md"
    fields: {}
"#;

fn setup_engine() -> (TempDir, std::path::PathBuf, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), TEST_KB_YAML).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    (tmp, kb_dir, eng)
}

#[test]
fn get_create_and_patch_populate_layer_hashes_and_changed_layers() {
    let (_tmp, kb_dir, eng) = setup_engine();

    let created = unwrap_write(
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".into(),
            id: Some("doc-1".into()),
            title: "Doc One".into(),
            summary: None,
            tags: vec!["v1".into()],
            fields: BTreeMap::new(),
            body: "Initial paragraph.".into(),
            dry_run: false,
        }))
        .unwrap(),
    );
    let raw_created = std::fs::read_to_string(kb_dir.join("claims/doc-1.md")).unwrap();
    let (exp_fm, exp_body) = compute_layer_hashes(&raw_created);
    assert_eq!(created.frontmatter_hash, exp_fm);
    assert_eq!(created.body_hash, exp_body);
    assert_eq!(created.changed_layers, vec!["frontmatter", "body"]);

    let got = unwrap_entry(
        eng.execute(Request::Get(GetRequest {
            id: "doc-1".into(),
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(got.content_hash, created.content_hash);
    assert_eq!(got.frontmatter_hash, exp_fm);
    assert_eq!(got.body_hash, exp_body);

    let fm_patch = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "doc-1".into(),
            expect_frontmatter_hash: Some(got.frontmatter_hash.clone()),
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!("active"),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(fm_patch.changed);
    assert_ne!(fm_patch.frontmatter_hash, got.frontmatter_hash);
    assert_eq!(fm_patch.body_hash, got.body_hash);
    assert_eq!(fm_patch.changed_layers, vec!["frontmatter"]);

    let body_patch = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "doc-1".into(),
            expect_body_hash: Some(got.body_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nLead prose.\n\n# Doc One\n\nUpdated body.\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(body_patch.changed);
    assert_eq!(body_patch.frontmatter_hash, fm_patch.frontmatter_hash);
    assert_ne!(body_patch.body_hash, fm_patch.body_hash);
    assert_eq!(body_patch.changed_layers, vec!["body"]);

    let noop = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "doc-1".into(),
            expect_body_hash: Some(body_patch.body_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nLead prose.\n\n# Doc One\n\nUpdated body.\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(!noop.changed);
    assert!(noop.changed_layers.is_empty());
}

#[test]
fn disjoint_human_body_and_agent_frontmatter_coedit_never_conflicts() {
    let (_tmp, kb_dir, eng) = setup_engine();
    let entry_path = kb_dir.join("claims/coedit.md");
    std::fs::create_dir_all(entry_path.parent().unwrap()).unwrap();
    let initial_raw = concat!(
        "---\n",
        "# Keep this comment verbatim\n",
        "id: coedit\n",
        "title: \"Co-Edit Entry\"\n",
        "type: claim\n",
        "status: draft\n",
        "tags:\n",
        "  - initial\n",
        "---\n",
        "\n",
        "# Co-Edit Entry\n",
        "\n",
        "Draft paragraph.\n",
    );
    std::fs::write(&entry_path, initial_raw).unwrap();

    let initial = unwrap_entry(
        eng.execute(Request::Get(GetRequest {
            id: "coedit".into(),
            ..Default::default()
        }))
        .unwrap(),
    );

    let agent_out = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "coedit".into(),
            expect_frontmatter_hash: Some(initial.frontmatter_hash.clone()),
            ops: vec![
                PatchOp::Set {
                    field: "status".into(),
                    value: json!("active"),
                },
                PatchOp::Append {
                    field: "tags".into(),
                    value: json!("triaged"),
                },
            ],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(agent_out.changed_layers, vec!["frontmatter"]);
    assert_ne!(agent_out.content_hash, initial.content_hash);

    let new_body = "\nLead summary above H1.\n\n# Co-Edit Entry\n\nHuman revised prose.\n";
    let human_out = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "coedit".into(),
            expect_body_hash: Some(initial.body_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: new_body.to_owned(),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(human_out.changed);
    assert_eq!(human_out.changed_layers, vec!["body"]);
    assert_eq!(human_out.frontmatter_hash, agent_out.frontmatter_hash);

    let merged_disk = std::fs::read_to_string(&entry_path).unwrap();
    assert!(merged_disk.contains("# Keep this comment verbatim"));
    assert!(merged_disk.contains("status: active"));
    assert!(merged_disk.contains("  - triaged"));
    assert!(merged_disk.ends_with(new_body));

    let agent_out_2 = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "coedit".into(),
            expect_frontmatter_hash: Some(agent_out.frontmatter_hash.clone()),
            ops: vec![PatchOp::Set {
                field: "priority".into(),
                value: json!("high"),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(agent_out_2.changed);
    assert_eq!(agent_out_2.body_hash, human_out.body_hash);
    assert_eq!(agent_out_2.changed_layers, vec!["frontmatter"]);
}

fn create_claim(eng: &Engine, id: &str, title: &str, body: &str) -> WriteOutcome {
    unwrap_write(
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: body.into(),
            dry_run: false,
        }))
        .unwrap(),
    )
}

#[test]
fn cas_conflicts_return_structured_layer_hashes() {
    let (_tmp, _kb_dir, eng) = setup_engine();
    let created = create_claim(&eng, "conflict-1", "Conflict Case", "Original body.");

    let whole_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "conflict-1".into(),
            expect_hash: Some("blake3:deadbeef".into()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nNew\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(whole_err.code, ErrorCode::Conflict);
    assert!(whole_err.retryable);
    assert_eq!(
        whole_err.current_hash(),
        Some(created.content_hash.as_str())
    );
    assert_eq!(
        whole_err.current_body_hash(),
        Some(created.body_hash.as_str())
    );
    assert_eq!(
        whole_err.current_frontmatter_hash(),
        Some(created.frontmatter_hash.as_str())
    );
    let err_json = serde_json::to_value(&whole_err).unwrap();
    assert_eq!(err_json["current_hash"], created.content_hash);
    assert_eq!(err_json["current_body_hash"], created.body_hash);
    assert_eq!(
        err_json["current_frontmatter_hash"],
        created.frontmatter_hash
    );

    let body_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "conflict-1".into(),
            expect_body_hash: Some("blake3:stalebody".into()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nConflicting body\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(body_err.code, ErrorCode::Conflict);
    assert_eq!(
        body_err.current_body_hash(),
        Some(created.body_hash.as_str())
    );

    let fm_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "conflict-1".into(),
            expect_frontmatter_hash: Some("blake3:stalefm".into()),
            ops: vec![PatchOp::Set {
                field: "status".into(),
                value: json!("active"),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(fm_err.code, ErrorCode::Conflict);
    assert_eq!(
        fm_err.current_frontmatter_hash(),
        Some(created.frontmatter_hash.as_str())
    );

    let del_err = eng
        .execute(Request::Delete(DeleteRequest {
            kb: None,
            id: "conflict-1".into(),
            expect_hash: Some("blake3:wrong".into()),
            dry_run: false,
            purge_meta: false,
            force: false,
        }))
        .unwrap_err();
    assert_eq!(del_err.code, ErrorCode::Conflict);
    assert_eq!(del_err.current_hash(), Some(created.content_hash.as_str()));
    assert_eq!(
        del_err.current_body_hash(),
        Some(created.body_hash.as_str())
    );
}

#[test]
fn cross_layer_guards_refuse_unguarded_mutations_and_truncated_sentinels() {
    let (_tmp, _kb_dir, eng) = setup_engine();
    let created = create_claim(&eng, "guard-1", "Guard Case", "Original body.");

    let unguarded_fm = eng
        .execute(Request::Patch(PatchRequest {
            id: "guard-1".into(),
            expect_body_hash: Some(created.body_hash.clone()),
            ops: vec![
                PatchOp::Set {
                    field: "status".into(),
                    value: json!("active"),
                },
                PatchOp::ReplaceBody {
                    content: "\nUpdated\n".into(),
                },
            ],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(unguarded_fm.code, ErrorCode::InvalidArgument);

    let unguarded_body = eng
        .execute(Request::Patch(PatchRequest {
            id: "guard-1".into(),
            expect_frontmatter_hash: Some(created.frontmatter_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nUpdated\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(unguarded_body.code, ErrorCode::InvalidArgument);

    let both_ok = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "guard-1".into(),
            expect_body_hash: Some(created.body_hash.clone()),
            expect_frontmatter_hash: Some(created.frontmatter_hash.clone()),
            ops: vec![
                PatchOp::Set {
                    field: "status".into(),
                    value: json!("active"),
                },
                PatchOp::ReplaceBody {
                    content: "\n# Guard Case\n\nBoth updated.\n".into(),
                },
            ],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(both_ok.changed_layers, vec!["frontmatter", "body"]);

    let trunc_err = eng
        .execute(Request::Patch(PatchRequest {
            id: "guard-1".into(),
            expect_body_hash: Some("truncated".into()),
            ops: vec![PatchOp::ReplaceBody {
                content: "\nX\n".into(),
            }],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(trunc_err.code, ErrorCode::TruncatedReadWriteRefused);
}

#[test]
fn post_merge_reparse_updates_sqlite_and_epistemic_staleness_after_disjoint_merge() {
    let (_tmp, _kb_dir, eng) = setup_engine();
    let created = create_claim(&eng, "ep-1", "Verified Claim", "GDP grew 3.2% in Q4. ^b1");

    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "ep-1".into(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "^b1".into(),
        quote: None,
        source_ref: Some("table-4".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Matches Table 4.".into(),
    }))
    .unwrap();

    let agent_out = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "ep-1".into(),
            expect_frontmatter_hash: Some(created.frontmatter_hash.clone()),
            ops: vec![PatchOp::Append {
                field: "tags".into(),
                value: json!("macro"),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(agent_out.epistemic_state, EpistemicState::Verified);

    let revised_body = concat!(
        "\n# Verified Claim\n\n",
        "GDP grew 4.9% in Q4 after revision. ^b1\n\n",
        "## Revision Notes\n\n",
        "Added unique_post_merge_token for FTS verification.\n",
    );

    let dry = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "ep-1".into(),
            expect_body_hash: Some(created.body_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: revised_body.to_owned(),
            }],
            dry_run: true,
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(dry.epistemic_state, EpistemicState::Stale);
    assert_eq!(dry.changed_layers, vec!["body"]);

    let live = unwrap_write(
        eng.execute(Request::Patch(PatchRequest {
            id: "ep-1".into(),
            expect_body_hash: Some(created.body_hash.clone()),
            ops: vec![PatchOp::ReplaceBody {
                content: revised_body.to_owned(),
            }],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert!(live.changed);
    assert_eq!(live.changed_layers, vec!["body"]);
    assert_eq!(live.epistemic_state, EpistemicState::Stale);

    let after = unwrap_entry(
        eng.execute(Request::Get(GetRequest {
            id: "ep-1".into(),
            include: vec!["meta".into()],
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(after.epistemic.state, EpistemicState::Stale);
    assert!(after.meta_tail.iter().any(|m| matches!(
        m.verification_status,
        Some(VerificationStatus::Stale { .. })
    )));
    assert_eq!(after.fields.get("tags"), Some(&json!(["macro"])));
    assert!(after
        .spans
        .iter()
        .any(|s| s.kind == "heading" && s.selector == "revision-notes"));

    let q = unwrap_query(
        eng.execute(Request::Query(QueryRequest {
            text: Some("unique_post_merge_token".into()),
            ..Default::default()
        }))
        .unwrap(),
    );
    assert_eq!(q.total, 1);
    assert_eq!(q.hits[0].id, "ep-1");
}
