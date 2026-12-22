#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fes2_engine::Engine;
use fes2_model::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactLayerKind, ArtifactVerifyRequest,
    CreateRequest, DeleteRequest, EpistemicState, ErrorCode, GetRequest, InitRequest, InitTemplate,
    LintRequest, LintSeverity, MetaAppendRequest, MetaKind, MetaListRequest, MetaResolveRequest,
    Outcome, PatchOp, PatchRequest, QueueClaimRequest, QueueReadyRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

const CLAIMABLE_KB_YAML: &str = r#"version: 1
name: delkb
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [open]
        claimed_state: in_progress
        approved_state: done
        assignee: assignee
        write_through: true
    state_machine:
      field: status
      initial: open
      states: [open, in_progress, done]
      settled: [done]
    fields:
      status: { type: select, options: [open, in_progress, done] }
      assignee: { type: text }
"#;

fn seed_contested_claim_with_corrupt_tail(eng: &Engine, kb_dir: &Path) -> String {
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some("res".into()),
        template: InitTemplate::Research,
    }))
    .unwrap();

    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("claim-1".into()),
        title: "Quarterly Revenue Claim".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("unverified"))]),
        body: "Revenue grew 14% YoY in Q3. ^b1\n".into(),
        dry_run: false,
    }))
    .unwrap();

    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "claim-1".into(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "^b1".into(),
        quote: None,
        source_ref: Some("https://sec.gov/10q".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
        note: "Matches 10-Q Table 2.".into(),
    }))
    .unwrap();

    let Outcome::Meta(after_ch) = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "claim-1".into(),
            author: "critic".into(),
            kind: MetaKind::Challenge,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Check FX adjustment.".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(after_ch.epistemic.state, EpistemicState::Contested);
    let challenge_id = after_ch.records.last().unwrap().record.id.clone();

    let mut f = OpenOptions::new()
        .append(true)
        .open(kb_dir.join(".kb/meta/claim-1.jsonl"))
        .unwrap();
    // Torn multibyte UTF-8 sequence (0xF0 0x9F half of a 4-byte emoji) without trailing '\n'.
    f.write_all(b"{\"id\":\"m-partial\",\"note\":\"torn-emoji-\xf0\x9f")
        .unwrap();
    f.sync_all().unwrap();
    challenge_id
}

#[test]
fn tolerant_meta_reads_preserve_contested_and_verified_while_lint_flags_corrupt_line() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let challenge_id = seed_contested_claim_with_corrupt_tail(&eng, &kb_dir);

    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();

    let Outcome::Entry(got_default) = eng
        .execute(Request::Get(GetRequest {
            id: "claim-1".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(got_default.epistemic.state, EpistemicState::Contested);
    assert_eq!(got_default.epistemic.verified_anchors, 1);
    assert_eq!(got_default.epistemic.open_challenges, 1);
    assert!(got_default.meta_tail.is_empty());
    assert_eq!(got_default.omitted, vec!["meta_tail".to_owned()]);
    assert!(got_default
        .warnings
        .iter()
        .any(|w| w.contains("claim-1.jsonl")));

    let Outcome::Entry(got) = eng
        .execute(Request::Get(GetRequest {
            id: "claim-1".into(),
            include: vec!["meta".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(got.meta_tail.len(), 2);
    assert!(got.omitted.is_empty());
    assert!(got.warnings.iter().any(|w| w.contains("claim-1.jsonl")));

    let Outcome::Meta(listed) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "claim-1".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(listed.records.len(), 2);
    assert_eq!(listed.epistemic.state, EpistemicState::Contested);

    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            kb: None,
            rules: vec!["corrupt_meta".into()],
            min_severity: None,
            limit: None,
            permissive: false,
            summary: false,
            ungrouped: false,
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert_eq!(lint.findings.len(), 1);
    assert_eq!(lint.findings[0].rule, "corrupt_meta");
    assert_eq!(lint.findings[0].severity, LintSeverity::Error);
    assert!(lint.findings[0].message.contains("line 3"));

    let Outcome::Meta(resolved) = eng
        .execute(Request::MetaResolve(MetaResolveRequest {
            kb: None,
            id: "claim-1".into(),
            challenge_id,
            author: "auditor".into(),
            note: "FX adjustment confirmed immaterial.".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(resolved.records.len(), 3);
    assert_eq!(resolved.epistemic.state, EpistemicState::Verified);
}

fn attach_ocr_layer(
    eng: &Engine,
    source_hash: &str,
    file: std::path::PathBuf,
    supersedes_layer_hash: Option<String>,
) -> fes2_model::ArtifactAttachOutcome {
    let Outcome::ArtifactAttach(out) = eng
        .execute(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: None,
            source_hash: source_hash.to_owned(),
            layer_kind: ArtifactLayerKind::OcrText,
            file: Some(file),
            content: None,
            archive_root: None,
            layer_hash: None,
            processor: Some("tesseract-5".into()),
            verbatim_text_layer: None,
            supersedes_layer_hash,
            source_ref: None,
            capture_id: None,
            data: BTreeMap::new(),
        }))
        .unwrap()
    else {
        panic!("expected ArtifactAttach");
    };
    out
}

fn seed_and_delete_reused_task(
    tmp: &Path,
    kb_dir: &Path,
    eng: &Engine,
) -> (String, String, String) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "task".into(),
        id: Some("reused-1".into()),
        title: "Original Task".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("open"))]),
        body: "Fact to check. ^b1\n".into(),
        dry_run: false,
    }))
    .unwrap();

    let art_file = tmp.join("raw.txt");
    std::fs::write(&art_file, "raw primary text\n").unwrap();
    let Outcome::ArtifactAttach(att) = eng
        .execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(art_file),
            ..ArtifactAttachRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected ArtifactAttach");
    };
    let layer_v1 = tmp.join("ocr-v1.txt");
    std::fs::write(&layer_v1, "ocr layer v1\n").unwrap();
    let l1_hash = attach_ocr_layer(eng, &att.source_hash, layer_v1, None)
        .layer_hash
        .unwrap();

    let fake_sha = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    let Outcome::Meta(verif_out) = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "reused-1".into(),
            author: "auditor".into(),
            kind: MetaKind::Verification,
            target: "^b1".into(),
            quote: None,
            source_ref: Some("https://example.org/src".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([
                ("source_hash".into(), json!(fake_sha)),
                ("layer_hash".into(), json!(l1_hash.clone())),
            ]),
            note: "Pre-delete verification.".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    let old_verif_id = verif_out.records[0].record.id.clone();

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "reused-1".into(),
        worker_id: "worker-old".into(),
        ttl_secs: Some(3600),
        run_id: None,
        durable: true,
    }))
    .unwrap();

    let Outcome::Entry(before_del) = eng
        .execute(Request::Get(GetRequest {
            id: "reused-1".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    eng.execute(Request::Delete(DeleteRequest {
        kb: None,
        id: "reused-1".into(),
        expect_hash: Some(before_del.content_hash),
        force: false,
        dry_run: false,
        purge_meta: false,
    }))
    .unwrap();

    std::fs::write(
        kb_dir.join("tasks/reused-1.md"),
        "---\nid: reused-1\ntitle: Recreated Task\ntype: task\nstatus: open\nassignee: worker-old\n---\n\nFact to check. ^b1\n",
    )
    .unwrap();
    (old_verif_id, att.source_hash, l1_hash)
}

fn assert_no_resurrected_verif_or_artifacts(
    tmp: &Path,
    eng2: &Engine,
    old_verif_id: String,
    source_hash: &str,
    l1_hash: String,
) {
    let sup_err = eng2
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "reused-1".into(),
            author: "auditor".into(),
            kind: MetaKind::Verification,
            target: "^b1".into(),
            quote: None,
            source_ref: Some("https://example.org/new-src".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: Some(old_verif_id),
            data: BTreeMap::new(),
            note: "Must fail against pre-delete record.".into(),
        }))
        .unwrap_err();
    assert_eq!(sup_err.code, ErrorCode::NotFound);

    let Outcome::Meta(fresh_verif) = eng2
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "reused-1".into(),
            author: "auditor".into(),
            kind: MetaKind::Verification,
            target: "^b1".into(),
            quote: None,
            source_ref: Some("https://example.org/new-src".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Fresh post-recreation verification.".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(fresh_verif.records.last().unwrap().record.supersedes, None);

    let layer_v2 = tmp.join("ocr-v2.txt");
    std::fs::write(&layer_v2, "ocr layer v2\n").unwrap();
    let l2 = attach_ocr_layer(eng2, source_hash, layer_v2, Some(l1_hash));
    assert!(l2.stale_entries.is_empty(), "{:?}", l2.stale_entries);

    let Outcome::ArtifactVerify(av) = eng2
        .execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))
        .unwrap()
    else {
        panic!("expected ArtifactVerify");
    };
    assert!(av.issues.is_empty(), "{:?}", av.issues);
}

#[test]
fn delete_boundary_prevents_resurrecting_durable_claim_verification_and_artifact_records() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), CLAIMABLE_KB_YAML).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let (old_verif_id, source_hash, l1_hash) =
        seed_and_delete_reused_task(tmp.path(), &kb_dir, &eng);

    let eng2 = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache2"));
    eng2.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();

    let Outcome::QueueReady(ready) = eng2
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(ready.items.len(), 1);

    eng2.execute(Request::Patch(PatchRequest {
        id: "reused-1".into(),
        ops: vec![PatchOp::Unset {
            field: "assignee".into(),
        }],
        ..PatchRequest::default()
    }))
    .unwrap();
    let Outcome::Meta(after_unset) = eng2
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "reused-1".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert!(after_unset.records.is_empty());

    eng2.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "reused-1".into(),
        worker_id: "worker-new".into(),
        ttl_secs: Some(3600),
        run_id: None,
        durable: true,
    }))
    .unwrap();

    assert_no_resurrected_verif_or_artifacts(
        tmp.path(),
        &eng2,
        old_verif_id,
        &source_hash,
        l1_hash,
    );
}

fn create_verified_claim(eng: &Engine, id: &str) -> String {
    let Outcome::Write(created) = eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".into(),
            id: Some(id.into()),
            title: format!("Claim {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("status".into(), json!("unverified"))]),
            body: "Claim statement. ^b1\n".into(),
            dry_run: false,
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "^b1".into(),
        quote: None,
        source_ref: Some("https://sec.gov/filing".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
        note: "Verified pre-delete.".into(),
    }))
    .unwrap();
    created.content_hash
}

#[test]
fn tombstoned_meta_with_torn_tail_skips_orphan_meta_and_corrupt_tombstone_blocks_resurrection() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("res".into()),
        template: InitTemplate::Research,
    }))
    .unwrap();

    // 1. Delete `claim-del` cleanly, then append a torn trailing line to its tombstoned ledger.
    let del_hash = create_verified_claim(&eng, "claim-del");
    eng.execute(Request::Delete(DeleteRequest {
        kb: None,
        id: "claim-del".into(),
        expect_hash: Some(del_hash),
        force: false,
        dry_run: false,
        purge_meta: false,
    }))
    .unwrap();
    let mut del_meta = OpenOptions::new()
        .append(true)
        .open(kb_dir.join(".kb/meta/claim-del.jsonl"))
        .unwrap();
    del_meta
        .write_all(b"{\"id\":\"m-torn\",\"note\":\"torn-utf8-\xc3")
        .unwrap();

    // 2. Corrupt the tombstone line itself on `claim-corrupt-tomb`, then recreate the entry.
    let _ = create_verified_claim(&eng, "claim-corrupt-tomb");
    let mut tomb_meta = OpenOptions::new()
        .append(true)
        .open(kb_dir.join(".kb/meta/claim-corrupt-tomb.jsonl"))
        .unwrap();
    tomb_meta
        .write_all(
            b"{\"id\":\"m-del\",\"kind\":\"work_log\",\"verdict\":\"deleted\",\"note\":\"torn-\xf0\x9f\n",
        )
        .unwrap();
    std::fs::write(
        kb_dir.join("claims/claim-corrupt-tomb.md"),
        "---\nid: claim-corrupt-tomb\ntitle: Recreated Claim\ntype: claim\nstatus: unverified\n---\n\nClaim statement. ^b1\n",
    )
    .unwrap();

    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })
    .unwrap();

    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            kb: None,
            rules: Vec::new(),
            min_severity: None,
            limit: None,
            permissive: false,
            summary: false,
            ungrouped: false,
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(
        lint.findings
            .iter()
            .any(|f| f.rule == "corrupt_meta" && f.id.as_deref() == Some("claim-del")),
        "{:?}",
        lint.findings
    );
    assert!(
        !lint
            .findings
            .iter()
            .any(|f| f.rule == "orphan_meta" && f.id.as_deref() == Some("claim-del")),
        "tombstoned ledger with torn tail must not trigger false orphan_meta: {:?}",
        lint.findings
    );

    let Outcome::Entry(recreated) = eng
        .execute(Request::Get(GetRequest {
            id: "claim-corrupt-tomb".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(recreated.epistemic.state, EpistemicState::Unverified);
    assert!(recreated.meta_tail.is_empty());
    assert!(recreated
        .warnings
        .iter()
        .any(|w| w.contains("claim-corrupt-tomb.jsonl")));
}
