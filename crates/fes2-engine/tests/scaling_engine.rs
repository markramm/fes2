use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactLayerKind, Capability,
    CreateRequest, EpistemicState, ErrorCode, GetRequest, InitRequest, InitTemplate,
    MetaAppendRequest, MetaKind, Outcome, Principal, QueueClaimRequest, QueueReviewRequest,
    QueueSubmitRequest, QueueTransitionRequest, Request, ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

type FesErrorBox = Box<dyn std::error::Error>;
type TestResult = Result<(), FesErrorBox>;

fn init_research_kb(kb_dir: &Path, cache_dir: &Path, name: &str) -> Result<Engine, FesErrorBox> {
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Research,
    }))?;
    Ok(eng)
}

fn attach_raw_and_ocr(
    eng: &Engine,
    raw_file: &Path,
    source_ref: &str,
    ocr_text: &str,
) -> Result<(String, String), FesErrorBox> {
    let Outcome::ArtifactAttach(raw_out) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(raw_file.to_path_buf()),
            source_ref: Some(source_ref.to_owned()),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    let Outcome::ArtifactAttach(layer_out) =
        eng.execute(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: None,
            source_hash: raw_out.source_hash.clone(),
            layer_kind: ArtifactLayerKind::OcrText,
            file: None,
            content: Some(ocr_text.to_owned()),
            archive_root: None,
            layer_hash: None,
            processor: Some("tesseract-4".to_owned()),
            verbatim_text_layer: Some(false),
            supersedes_layer_hash: None,
            source_ref: None,
            capture_id: None,
            data: BTreeMap::new(),
        }))?
    else {
        return Err("expected ArtifactAttachLayer".into());
    };
    let layer_hash = layer_out.layer_hash.ok_or("missing layer_hash")?;
    Ok((raw_out.source_hash, layer_hash))
}

fn seed_artifact_claims(eng: &Engine) -> TestResult {
    for (id, body, deps) in [
        ("c-target", "Amount is $10,000. ^b1", Vec::new()),
        ("c-dependent", "Derived total.", vec!["c-target"]),
        ("c-other-art", "Doc 2 claim. ^b1", Vec::new()),
    ] {
        let mut fields = BTreeMap::new();
        if !deps.is_empty() {
            fields.insert("depends_on".to_owned(), json!(deps));
        }
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".to_owned(),
            id: Some(id.to_owned()),
            title: id.to_owned(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: body.to_owned(),
            dry_run: false,
        }))?;
    }
    for i in 0..15usize {
        let id = format!("c-sibling-{i:02}");
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".to_owned(),
            id: Some(id.clone()),
            title: id.clone(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: format!("Sibling claim {i}. ^b1"),
            dry_run: false,
        }))?;
        eng.execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id,
            author: "auditor".to_owned(),
            kind: MetaKind::Verification,
            target: "block:^b1".to_owned(),
            quote: None,
            source_ref: Some("https://records.example.gov/filing.pdf".to_owned()),
            scope: None,
            verdict: Some("verified".to_owned()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([("source_tier".to_owned(), json!("1A"))]),
            note: "Verified sibling.".to_owned(),
        }))?;
    }
    Ok(())
}

#[test]
fn wave_d_scaling_artifact_attach_layer_targets_only_affected_hashes() -> TestResult {
    let tmp = TempDir::new()?;
    let eng = init_research_kb(
        &tmp.path().join("art-kb"),
        &tmp.path().join("cache"),
        "art-kb",
    )?;
    let (raw_1, raw_2) = (
        tmp.path().join("scan-1.tiff"),
        tmp.path().join("scan-2.tiff"),
    );
    std::fs::write(&raw_1, b"II*\x00primary-scan-1")?;
    std::fs::write(&raw_2, b"II*\x00primary-scan-2")?;

    let (s1, l1_v1_hash) = attach_raw_and_ocr(
        &eng,
        &raw_1,
        "https://archive.example.gov/scan-1.tiff",
        "OCR v1 amount $10,000\n",
    )?;
    let (s2, l2_v1_hash) = attach_raw_and_ocr(
        &eng,
        &raw_2,
        "https://archive.example.gov/scan-2.tiff",
        "OCR v1 doc 2 intact\n",
    )?;
    seed_artifact_claims(&eng)?;

    // Record uppercase bare hex on c-target to verify SQL hash normalization.
    let bare_upper_l1 = l1_v1_hash
        .trim_start_matches("sha256:")
        .to_ascii_uppercase();
    for (id, src_ref, src_h, lay_h) in [
        (
            "c-target",
            "https://archive.example.gov/scan-1.tiff",
            &s1,
            &bare_upper_l1,
        ),
        (
            "c-other-art",
            "https://archive.example.gov/scan-2.tiff",
            &s2,
            &l2_v1_hash,
        ),
    ] {
        eng.execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: id.to_owned(),
            author: "auditor".to_owned(),
            kind: MetaKind::Verification,
            target: "block:^b1".to_owned(),
            quote: None,
            source_ref: Some(src_ref.to_owned()),
            scope: None,
            verdict: Some("verified".to_owned()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([
                ("source_tier".to_owned(), json!("1A")),
                ("source_hash".to_owned(), json!(src_h)),
                ("layer_hash".to_owned(), json!(lay_h)),
            ]),
            note: "Verified from OCR v1.".to_owned(),
        }))?;
    }

    let Outcome::ArtifactAttach(l1_v2) =
        eng.execute(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: None,
            source_hash: s1,
            layer_kind: ArtifactLayerKind::OcrText,
            file: None,
            content: Some("OCR v2 corrected amount $18,000\n".to_owned()),
            archive_root: None,
            layer_hash: None,
            processor: Some("tesseract-5".to_owned()),
            verbatim_text_layer: Some(false),
            supersedes_layer_hash: Some(l1_v1_hash.clone()),
            source_ref: None,
            capture_id: None,
            data: BTreeMap::new(),
        }))?
    else {
        return Err("expected ArtifactAttachLayer".into());
    };
    assert_eq!(l1_v2.superseded_layers, vec![l1_v1_hash]);
    assert_eq!(l1_v2.stale_entries, vec!["c-target".to_owned()]);

    for (id, expected) in [
        ("c-target", EpistemicState::Stale),
        ("c-dependent", EpistemicState::Compromised),
        ("c-other-art", EpistemicState::Verified),
        ("c-sibling-00", EpistemicState::Verified),
    ] {
        let Outcome::Entry(e) = eng.execute(Request::Get(GetRequest {
            id: id.to_owned(),
            ..GetRequest::default()
        }))?
        else {
            return Err("expected Entry".into());
        };
        assert_eq!(e.epistemic.state, expected, "id={id}");
    }
    Ok(())
}

struct DenySecretAuthorizer;
impl Authorizer for DenySecretAuthorizer {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb != "secret"
    }
}

const QUEUE_KB_YAML: &str = r#"version: 2
name: ops
types:
  ticket:
    state_machine:
      field: lifecycle
      initial: open
      states: [open, in_progress, review, shipped]
      settled: [shipped]
    protocols:
      claimable:
        state: lifecycle
        dispatchable_states: [open]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: shipped
        board:
          gates:
            ready: [no_unresolved_blockers]
            review: [no_unresolved_blockers]
            done: [no_unresolved_blockers]
    fields:
      lifecycle: { type: select, options: [open, in_progress, review, shipped] }
      blocked_by: { type: ref_list }
      depends_on: { type: ref_list }
  doc:
    fields:
      topic: { type: text }
"#;

fn setup_scoped_queue_workspace(tmp: &TempDir) -> Result<Engine, FesErrorBox> {
    let ws = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    for name in ["ops", "shared", "secret"] {
        let dir = ws.join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("kb.yaml"),
            QUEUE_KB_YAML.replace("name: ops", &format!("name: {name}")),
        )?;
    }
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"scale-q\"\n[kbs]\nops = \"ops\"\nshared = \"shared\"\nsecret = \"secret\"\n",
    )?;
    let full_eng = Engine::new(&ws).with_cache_dir(&cache_dir);
    full_eng.execute(Request::Create(CreateRequest {
        kb: Some("secret".to_owned()),
        entry_type: "ticket".to_owned(),
        id: Some("sec-settled".to_owned()),
        title: "Secret Settled".to_owned(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("lifecycle".to_owned(), json!("shipped"))]),
        body: "Settled in secret KB.".to_owned(),
        dry_run: false,
    }))?;

    let scoped_eng = Engine::new(&ws)
        .with_cache_dir(&cache_dir)
        .with_authorizer(Arc::new(DenySecretAuthorizer));
    for (kb, etype, id, fields) in [
        (
            "shared",
            "ticket",
            "prereq-1",
            BTreeMap::from([("lifecycle".into(), json!("open"))]),
        ),
        ("ops", "doc", "design-doc", BTreeMap::new()),
        (
            "ops",
            "ticket",
            "t-sec-blocked",
            BTreeMap::from([
                ("lifecycle".into(), json!("open")),
                ("blocked_by".into(), json!(["secret:sec-settled"])),
            ]),
        ),
        (
            "ops",
            "ticket",
            "t-work",
            BTreeMap::from([
                ("lifecycle".into(), json!("open")),
                ("blocked_by".into(), json!(["shared:prereq-1"])),
                (
                    "depends_on".into(),
                    json!(["design-doc", "nonexistent-note", "secret:sec-settled"]),
                ),
            ]),
        ),
    ] {
        scoped_eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.to_owned()),
            entry_type: etype.to_owned(),
            id: Some(id.to_owned()),
            title: id.to_owned(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Queue fixture item.".to_owned(),
            dry_run: false,
        }))?;
    }
    Ok(scoped_eng)
}

#[test]
fn wave_d_scaling_direct_queue_blocker_lookups_respect_scope_and_custom_settled() -> TestResult {
    let tmp = TempDir::new()?;
    let scoped_eng = setup_scoped_queue_workspace(&tmp)?;

    let sec_err = scoped_eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("ops".to_owned()),
            id: "t-sec-blocked".to_owned(),
            worker_id: "w1".to_owned(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }))
        .err()
        .ok_or("expected out-of-scope blocker claim to fail")?;
    assert_eq!(sec_err.code, ErrorCode::ValidationFailed);
    assert!(sec_err.message.contains("secret:sec-settled"));

    let pre_err = scoped_eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("ops".to_owned()),
            id: "t-work".to_owned(),
            worker_id: "w1".to_owned(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }))
        .err()
        .ok_or("expected unsettled cross-KB blocker to fail")?;
    assert_eq!(pre_err.code, ErrorCode::ValidationFailed);
    assert!(pre_err.message.contains("shared:prereq-1"));

    scoped_eng.execute(Request::QueueTransition(QueueTransitionRequest {
        kb: Some("shared".to_owned()),
        id: "prereq-1".to_owned(),
        to_status: "shipped".to_owned(),
        worker_id: Some("w0".to_owned()),
        reason: Some("completed prereq".to_owned()),
        expect_hash: None,
        release_lease: true,
        force: true,
    }))?;

    scoped_eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: Some("ops".to_owned()),
        id: "t-work".to_owned(),
        worker_id: "w1".to_owned(),
        run_id: None,
        ttl_secs: Some(300),
        durable: false,
    }))?;
    scoped_eng.execute(Request::QueueSubmit(QueueSubmitRequest {
        kb: Some("ops".to_owned()),
        id: "t-work".to_owned(),
        worker_id: Some("w1".to_owned()),
        note: Some("ready for review".to_owned()),
        expect_hash: None,
        force: false,
    }))?;
    scoped_eng.execute(Request::QueueReview(QueueReviewRequest {
        kb: Some("ops".to_owned()),
        id: "t-work".to_owned(),
        verdict: ReviewVerdict::Approved,
        reviewer: Some("w2".to_owned()),
        reason: Some("ship it".to_owned()),
        expect_hash: None,
        force: false,
    }))?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn wave_d_scaling_fast_meta_scan_keeps_symlink_containment_airtight() -> TestResult {
    use fes2_model::{LintRequest, MetaListRequest};
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir, outside_dir) = (
        tmp.path().join("kb"),
        tmp.path().join("cache"),
        tmp.path().join("outside"),
    );
    std::fs::create_dir_all(&outside_dir)?;
    let secret = outside_dir.join("leak.jsonl");
    std::fs::write(&secret, "DO_NOT_READ_OUTSIDE_SECRET\n")?;

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("fast-meta".to_owned()),
        template: InitTemplate::Notes,
    }))?;

    for i in 0..30usize {
        let id = format!("n-{i:02}");
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "claim".to_owned(),
            id: Some(id.clone()),
            title: id.clone(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: format!("Body {i}."),
            dry_run: false,
        }))?;
        if i < 29 {
            eng.execute(Request::MetaAppend(MetaAppendRequest {
                kb: None,
                id,
                author: "bot".to_owned(),
                kind: MetaKind::WorkLog,
                target: "entry".to_owned(),
                quote: None,
                source_ref: None,
                scope: None,
                verdict: None,
                resolved: false,
                supersedes: None,
                data: BTreeMap::new(),
                note: "work log".to_owned(),
            }))?;
        }
    }

    symlink(&secret, kb_dir.join(".kb").join("meta").join("n-29.jsonl"))?;

    eng.execute(Request::Sync {
        kb: None,
        embed: false,
    })?;

    let err_meta = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "n-29".to_owned(),
            kind: None,
            stale_only: false,
        }))
        .err()
        .ok_or("expected MetaList on symlinked meta file to fail")?;
    assert_eq!(err_meta.code, ErrorCode::OutsideKbRoot);

    let err_lint = eng
        .execute(Request::Lint(LintRequest::default()))
        .err()
        .ok_or("expected Lint on symlinked meta file to fail")?;
    assert_eq!(err_lint.code, ErrorCode::OutsideKbRoot);
    Ok(())
}
