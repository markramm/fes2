use chrono::Utc;
use fes2_engine::sha256::sha256_bytes_hex;
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    compute_superseded_layers, parse_artifact_manifest_jsonl, ArtifactAttachLayerRequest,
    ArtifactAttachRequest, ArtifactIngestProvisoRequest, ArtifactLayerKind, ArtifactLayerRecord,
    ArtifactRecordKind, ArtifactSliceRequest, ArtifactStorageLocation, Capability, CreateRequest,
    ErrorCode, InitRequest, InitTemplate, MetaAppendRequest, MetaKind, Outcome, Principal, Request,
};
#[cfg(unix)]
use fes2_model::{ArtifactVerifyIssueKind, ArtifactVerifyRequest};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn init_research_kb(kb_dir: &Path, cache_dir: &Path, name: &str) -> Result<Engine, String> {
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Research,
    }))
    .map_err(|e| e.to_string())?;
    Ok(eng)
}

fn create_claim(eng: &Engine, id: &str, title: &str, body: &str) -> TestResult {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".to_owned(),
        id: Some(id.to_owned()),
        title: title.to_owned(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: body.to_owned(),
        dry_run: false,
    }))?;
    Ok(())
}

fn attach_layer_content(
    eng: &Engine,
    source_hash: &str,
    content: &str,
    supersedes: Option<String>,
) -> Result<fes2_model::ArtifactAttachOutcome, Box<dyn std::error::Error>> {
    let Outcome::ArtifactAttach(out) =
        eng.execute(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: None,
            source_hash: source_hash.to_owned(),
            layer_kind: ArtifactLayerKind::OcrText,
            file: None,
            content: Some(content.to_owned()),
            archive_root: None,
            layer_hash: None,
            processor: Some("ocr-v1".to_owned()),
            verbatim_text_layer: Some(false),
            supersedes_layer_hash: supersedes,
            source_ref: None,
            capture_id: None,
            data: BTreeMap::new(),
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    Ok(out)
}

fn append_verif(
    eng: &Engine,
    id: &str,
    source_hash: &str,
    layer_hash: &str,
    verdict: &str,
    resolved: bool,
) -> TestResult {
    let mut data = BTreeMap::new();
    data.insert("source_tier".to_owned(), json!("1A"));
    data.insert("source_hash".to_owned(), json!(source_hash));
    data.insert("layer_hash".to_owned(), json!(layer_hash));
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: id.to_owned(),
        author: "auditor".to_owned(),
        kind: MetaKind::Verification,
        target: "block:^b1".to_owned(),
        quote: None,
        source_ref: Some("https://records.example.gov/doc.pdf".to_owned()),
        scope: None,
        verdict: Some(verdict.to_owned()),
        resolved,
        supersedes: None,
        data,
        note: format!("verif {verdict}"),
    }))?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn high1_local_blob_store_refuses_predictable_tmp_symlink_overwrite() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("h1-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "h1-kb")?;

    let victim = tmp.path().join("victim.txt");
    std::fs::write(&victim, "untouched")?;
    let payload = b"authentic local artifact payload\n";
    let hex = sha256_bytes_hex(payload);
    let shard_dir = kb_dir.join(".kb/artifacts/blobs").join(&hex[..2]);
    std::fs::create_dir_all(&shard_dir)?;

    let pid = std::process::id();
    for seq in 0..4 {
        symlink(&victim, shard_dir.join(format!(".fes2-tmp-{pid}-{seq}")))?;
    }

    let src_file = tmp.path().join("src.txt");
    std::fs::write(&src_file, payload)?;
    let Outcome::ArtifactAttach(att) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(src_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    assert_eq!(att.created_blobs, 1);
    assert_eq!(std::fs::read_to_string(&victim)?, "untouched");

    let layer_text = "inline layer payload\n";
    let lhex = sha256_bytes_hex(layer_text.as_bytes());
    let lshard = kb_dir.join(".kb/artifacts/blobs").join(&lhex[..2]);
    std::fs::create_dir_all(&lshard)?;
    for seq in 0..4 {
        let link = lshard.join(format!(".fes2-tmp-{pid}-{seq}"));
        if !link.exists() {
            let _ = symlink(&victim, link);
        }
    }
    let layer_out = attach_layer_content(&eng, &att.source_hash, layer_text, None)?;
    assert_eq!(layer_out.created_blobs, 1);
    assert_eq!(std::fs::read_to_string(&victim)?, "untouched");
    Ok(())
}

struct PublicOnlyAuthorizer;
impl Authorizer for PublicOnlyAuthorizer {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb == "public_kb"
    }
}

#[test]
fn high2_cross_kb_archive_root_isolation_and_authz() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let pub_dir = ws.join("public_kb");
    let res_dir = ws.join("restricted_kb");
    let cache_dir = tmp.path().join("cache");
    init_research_kb(&pub_dir, &cache_dir, "public_kb")?;
    init_research_kb(&res_dir, &cache_dir, "restricted_kb")?;

    let secret_arch = res_dir.join("secret-cas");
    std::fs::create_dir_all(&secret_arch)?;
    let secret_bytes = b"TOP SECRET RESTRICTED EVIDENCE\n";
    let secret_hex = sha256_bytes_hex(secret_bytes);
    std::fs::write(secret_arch.join(&secret_hex), secret_bytes)?;

    let mut res_yaml = std::fs::read_to_string(res_dir.join("kb.yaml"))?;
    res_yaml.push_str("\narchives:\n  secret_arch:\n    path: secret-cas\n    kind: cas_sha256\n");
    std::fs::write(res_dir.join("kb.yaml"), res_yaml)?;

    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\npublic_kb = \"public_kb\"\nrestricted_kb = \"restricted_kb\"\n",
    )?;

    let eng_pub = Engine::new(&ws)
        .with_cache_dir(&cache_dir)
        .with_authorizer(Arc::new(PublicOnlyAuthorizer));

    // Public-only principal cannot attach, slice, or ingest restricted_kb's kb.yaml archive.
    let err_att = eng_pub
        .execute(Request::ArtifactAttach(ArtifactAttachRequest {
            kb: Some("public_kb".to_owned()),
            archive_root: Some("secret_arch".to_owned()),
            source_hash: Some(secret_hex.clone()),
            ..ArtifactAttachRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_att.code, ErrorCode::NotFound);

    let err_slice = eng_pub
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: Some("public_kb".to_owned()),
            hash: format!("sha256:{secret_hex}"),
            layer_hash: None,
            locator: "line:1".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(err_slice.code, ErrorCode::NotFound);

    let err_ing = eng_pub
        .execute(Request::ArtifactIngestProviso(
            ArtifactIngestProvisoRequest {
                kb: Some("public_kb".to_owned()),
                payload: json!({ "raw_sha256": secret_hex }),
                archive_root: Some("secret_arch".to_owned()),
                processor: None,
                supersedes_layer_hash: None,
            },
        ))
        .unwrap_err();
    assert_eq!(err_ing.code, ErrorCode::NotFound);

    // Even an allow-all caller on public_kb cannot resolve restricted_kb's private kb.yaml archive.
    let eng_all = Engine::new(&ws).with_cache_dir(&cache_dir);
    let err_cross = eng_all
        .execute(Request::ArtifactAttach(ArtifactAttachRequest {
            kb: Some("public_kb".to_owned()),
            archive_root: Some("secret_arch".to_owned()),
            source_hash: Some(secret_hex.clone()),
            ..ArtifactAttachRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_cross.code, ErrorCode::NotFound);

    // restricted_kb itself CAN resolve its own kb.yaml archive when authorized.
    let Outcome::ArtifactAttach(ok_own) =
        eng_all.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            kb: Some("restricted_kb".to_owned()),
            archive_root: Some("secret_arch".to_owned()),
            source_hash: Some(secret_hex),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    assert!(ok_own.zero_copy);
    Ok(())
}

#[test]
fn high3_cycle_reactivation_and_dedup_prevent_self_supersession() -> TestResult {
    let src = format!("sha256:{}", "a".repeat(64));
    let l1 = format!("sha256:{}", "1".repeat(64));
    let l2 = format!("sha256:{}", "2".repeat(64));
    let mk = |layer: &str, kind: ArtifactLayerKind, sup: Option<&str>| ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Layer,
        source_hash: src.clone(),
        layer_hash: Some(layer.to_owned()),
        layer_kind: Some(kind),
        processor: None,
        verbatim_text_layer: None,
        source_ref: None,
        capture_id: None,
        supersedes_layer_hash: sup.map(str::to_owned),
        size_bytes: 4,
        location: ArtifactStorageLocation::LocalBlob {
            rel_path: ".kb/artifacts/blobs/11/x".to_owned(),
        },
        attached_at: Utc::now(),
        actor: "test".to_owned(),
        data: BTreeMap::new(),
    };

    // Re-activating L1 in [L1, L2, L1] removes stale reverse edge L1->L2, yielding only L2->L1.
    let idx = compute_superseded_layers(&[
        mk(&l1, ArtifactLayerKind::OcrText, None),
        mk(&l2, ArtifactLayerKind::OcrText, None),
        mk(&l1, ArtifactLayerKind::OcrText, None),
    ]);
    assert_eq!(idx.replacement_for(Some(&src), &l1), None);
    assert_eq!(idx.replacement_for(Some(&src), &l2), Some(l1.as_str()));

    // Adversarial explicit 2-cycle never produces self-supersession L1->L1 or L2->L2.
    let cyc = compute_superseded_layers(&[
        mk(&l1, ArtifactLayerKind::OcrText, Some(&l2)),
        mk(&l2, ArtifactLayerKind::ExtractedText, Some(&l1)),
    ]);
    assert_ne!(cyc.replacement_for(Some(&src), &l1), Some(l1.as_str()));
    assert_ne!(cyc.replacement_for(Some(&src), &l2), Some(l2.as_str()));

    // Engine attach-layer deduplicates across full history so [L1, L2, L1] does not re-append L1.
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("h3-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "h3-kb")?;
    let a1 = attach_layer_content(&eng, &src, "ocr v1\n", None)?;
    let a2 = attach_layer_content(&eng, &src, "ocr v2\n", None)?;
    let a3 = attach_layer_content(&eng, &src, "ocr v1\n", None)?;
    assert_eq!(a1.layer_hash, a3.layer_hash);
    assert!(a3.superseded_layers.is_empty());
    assert_ne!(a1.layer_hash, a2.layer_hash);
    let manifest_raw = std::fs::read_to_string(kb_dir.join(".kb/artifacts/manifest.jsonl"))?;
    assert_eq!(parse_artifact_manifest_jsonl(&manifest_raw)?.len(), 2);
    Ok(())
}

#[test]
fn medium4_staleness_delta_respects_source_hash_and_active_verifications() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("m4-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "m4-kb")?;

    for id in [
        "c-src-a",
        "c-src-b",
        "c-wrong",
        "c-resolved",
        "c-superseded",
    ] {
        create_claim(&eng, id, id, "Claim statement text. ^b1")?;
    }

    let src_a = format!("sha256:{}", "a".repeat(64));
    let src_b = format!("sha256:{}", "b".repeat(64));
    let l1_a = attach_layer_content(&eng, &src_a, "shared ocr text\n", None)?;
    let l1_hash = l1_a.layer_hash.ok_or("missing l1")?;
    let _l1_b = attach_layer_content(&eng, &src_b, "shared ocr text\n", None)?;
    let l_newer =
        attach_layer_content(&eng, &format!("sha256:{}", "c".repeat(64)), "other\n", None)?
            .layer_hash
            .ok_or("missing l_newer")?;

    append_verif(&eng, "c-src-a", &src_a, &l1_hash, "verified", false)?;
    append_verif(&eng, "c-src-b", &src_b, &l1_hash, "verified", false)?;
    append_verif(&eng, "c-wrong", &src_a, &l1_hash, "wrong", false)?;
    append_verif(&eng, "c-resolved", &src_a, &l1_hash, "verified", true)?;
    append_verif(&eng, "c-superseded", &src_a, &l1_hash, "verified", false)?;
    append_verif(&eng, "c-superseded", &src_a, &l_newer, "verified", false)?;

    // Supersede (src_a, L1) -> ONLY c-src-a becomes newly stale!
    let l2_a = attach_layer_content(&eng, &src_a, "ocr v2 for A\n", Some(l1_hash.clone()))?;
    assert_eq!(l2_a.superseded_layers, vec![l1_hash.clone()]);
    assert_eq!(l2_a.stale_entries, vec!["c-src-a".to_owned()]);

    // Now supersede (src_b, L1) -> (src_b, L1) is newly superseded even though L1 was already in by_layer!
    let l2_b = attach_layer_content(&eng, &src_b, "ocr v2 for B\n", Some(l1_hash.clone()))?;
    assert_eq!(l2_b.superseded_layers, vec![l1_hash]);
    assert_eq!(l2_b.stale_entries, vec!["c-src-b".to_owned()]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn medium5_local_blob_rejects_intermediate_symlink_and_manifest_path() -> TestResult {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("m5-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "m5-kb")?;

    let note_dir = kb_dir.join("notes");
    std::fs::create_dir_all(&note_dir)?;
    let note_bytes = b"internal kb note text\n";
    let note_hex = sha256_bytes_hex(note_bytes);
    std::fs::write(note_dir.join("secret.md"), note_bytes)?;

    let blobs_dir = kb_dir.join(".kb/artifacts/blobs");
    std::fs::create_dir_all(&blobs_dir)?;
    symlink(kb_dir.join("notes"), blobs_dir.join("jump"))?;

    let manifest = kb_dir.join(".kb/artifacts/manifest.jsonl");
    let rec1 = format!(
        "{{\"record_kind\":\"raw\",\"source_hash\":\"sha256:{note_hex}\",\"size_bytes\":{},\"location\":{{\"mode\":\"local_blob\",\"rel_path\":\".kb/artifacts/blobs/jump/secret.md\"}},\"attached_at\":\"2026-04-01T00:00:00Z\",\"actor\":\"t\"}}\n",
        note_bytes.len()
    );
    std::fs::write(&manifest, &rec1)?;

    let slice_err = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: format!("sha256:{note_hex}"),
            layer_hash: None,
            locator: "line:1".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(slice_err.code, ErrorCode::OutsideKbRoot);

    let Outcome::ArtifactVerify(v1) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(v1.issues[0].kind, ArtifactVerifyIssueKind::UnsafePath);

    // Refuses .kb/artifacts/manifest.jsonl as a LocalBlob path.
    let m_hash = format!("sha256:{}", "9".repeat(64));
    let rec2 = format!(
        "{{\"record_kind\":\"raw\",\"source_hash\":\"{m_hash}\",\"size_bytes\":1,\"location\":{{\"mode\":\"local_blob\",\"rel_path\":\".kb/artifacts/manifest.jsonl\"}},\"attached_at\":\"2026-04-01T00:00:00Z\",\"actor\":\"t\"}}\n"
    );
    std::fs::write(&manifest, rec2)?;
    let err_man = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: m_hash,
            layer_hash: None,
            locator: "line:1".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(err_man.code, ErrorCode::OutsideKbRoot);
    Ok(())
}

#[test]
fn medium6_slice_verifies_live_sha256_enforces_size_cap_and_normalizes_digests() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("m6-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "m6-kb")?;

    let src_file = tmp.path().join("doc.txt");
    std::fs::write(&src_file, "alpha\nbeta\ngamma\n")?;
    let Outcome::ArtifactAttach(att) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(src_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    let hex = att.source_hash.trim_start_matches("sha256:").to_owned();
    let blob_path = kb_dir
        .join(".kb/artifacts/blobs")
        .join(&hex[..2])
        .join(&hex);

    // Tamper blob bytes -> slice MUST fail closed with ValidationFailed!
    std::fs::write(&blob_path, "alpha\nTAMPERED\ngamma\n")?;
    let err_tamper = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: att.source_hash.clone(),
            layer_hash: None,
            locator: "line:2".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(err_tamper.code, ErrorCode::ValidationFailed);

    // Restore valid blob and rewrite manifest hash in uppercase -> slice normalizes and succeeds!
    std::fs::write(&blob_path, "alpha\nbeta\ngamma\n")?;
    let manifest_path = kb_dir.join(".kb/artifacts/manifest.jsonl");
    let upper_manifest = std::fs::read_to_string(&manifest_path)?.replace(
        &att.source_hash,
        &format!("SHA256:{}", hex.to_ascii_uppercase()),
    );
    std::fs::write(&manifest_path, upper_manifest)?;
    let Outcome::ArtifactSlice(ok_upper) =
        eng.execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: att.source_hash,
            layer_hash: None,
            locator: "line:2".to_owned(),
        }))?
    else {
        return Err("expected ArtifactSlice".into());
    };
    assert_eq!(ok_upper.content, "beta");

    // Large blob exceeding 2 MiB slice cap fails cleanly on full-range slice but passes on line:1.
    let big_file = tmp.path().join("big.txt");
    let big_line = format!("{}\n", "x".repeat(4096));
    let big_content = big_line.repeat(600); // ~2.46 MiB
    std::fs::write(&big_file, &big_content)?;
    let Outcome::ArtifactAttach(big_att) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(big_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    let cap_err = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: big_att.source_hash.clone(),
            layer_hash: None,
            locator: "lines:1-600".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(cap_err.code, ErrorCode::InvalidArgument);

    let Outcome::ArtifactSlice(line1) =
        eng.execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: big_att.source_hash,
            layer_hash: None,
            locator: "line:1".to_owned(),
        }))?
    else {
        return Err("expected ArtifactSlice".into());
    };
    assert_eq!(line1.total_lines, 600);
    assert_eq!(line1.content.len(), 4096);
    Ok(())
}
