use fes2_engine::sha256::sha256_bytes_hex;
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactIngestProvisoRequest,
    ArtifactLayerKind, ArtifactSliceRequest, ArtifactVerifyIssueKind, ArtifactVerifyRequest,
    AuthMode, Capability, CreateRequest, EpistemicState, ErrorCode, GetRequest, InitRequest,
    InitTemplate, LintRequest, MetaAppendRequest, MetaKind, MetaListRequest, Outcome, Principal,
    Request, VerificationStatus,
};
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

fn create_claim(
    eng: &Engine,
    id: &str,
    title: &str,
    body: &str,
    depends_on: &[&str],
) -> TestResult {
    let mut fields = BTreeMap::new();
    if !depends_on.is_empty() {
        fields.insert(
            "depends_on".to_owned(),
            json!(depends_on
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()),
        );
    }
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".to_owned(),
        id: Some(id.to_owned()),
        title: title.to_owned(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.to_owned(),
        dry_run: false,
    }))?;
    Ok(())
}

#[test]
fn local_attach_attach_layer_slice_and_idempotency() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("art-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "art-kb")?;

    let raw_file = tmp.path().join("transfer.log");
    let raw_text = "line1 alpha\nline2 beta\nline3 gamma\nline4 delta\nline5 epsilon\n";
    std::fs::write(&raw_file, raw_text)?;
    let expected_raw_hash = format!("sha256:{}", sha256_bytes_hex(raw_text.as_bytes()));

    let Outcome::ArtifactAttach(a1) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(raw_file.clone()),
            source_ref: Some("https://records.example.org/transfer.log".to_owned()),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach outcome".into());
    };
    assert_eq!(a1.source_hash, expected_raw_hash);
    assert!(!a1.zero_copy);
    assert_eq!(a1.created_blobs, 1);

    // Re-attaching the identical file is idempotent and never overwrites.
    let Outcome::ArtifactAttach(a2) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(raw_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach outcome".into());
    };
    assert_eq!(a2.created_blobs, 0);
    assert_eq!(a2.source_hash, expected_raw_hash);

    // Slice raw log directly with line:N and lines:A-B.
    let Outcome::ArtifactSlice(s_single) =
        eng.execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: expected_raw_hash.clone(),
            layer_hash: None,
            locator: "line:2".to_owned(),
        }))?
    else {
        return Err("expected ArtifactSlice outcome".into());
    };
    assert_eq!(s_single.content, "line2 beta");
    assert_eq!(s_single.start_line, 2);
    assert_eq!(s_single.end_line, 2);
    assert_eq!(s_single.total_lines, 5);
    assert_eq!(
        s_single.slice_sha256,
        format!("sha256:{}", sha256_bytes_hex(b"line2 beta"))
    );

    let Outcome::ArtifactSlice(s_range) =
        eng.execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: expected_raw_hash.clone(),
            layer_hash: None,
            locator: "lines:2-4".to_owned(),
        }))?
    else {
        return Err("expected ArtifactSlice outcome".into());
    };
    assert_eq!(s_range.content, "line2 beta\nline3 gamma\nline4 delta");

    // Out-of-bounds and zero-based locators fail cleanly.
    let oob = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: expected_raw_hash.clone(),
            layer_hash: None,
            locator: "lines:4-9".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(oob.code, ErrorCode::InvalidArgument);

    let zero = eng
        .execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: None,
            hash: expected_raw_hash,
            layer_hash: None,
            locator: "line:0".to_owned(),
        }))
        .unwrap_err();
    assert_eq!(zero.code, ErrorCode::InvalidArgument);

    Ok(())
}

#[test]
fn zero_copy_proviso_archive_ingest_and_capture_triple() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("workspace");
    let kb_dir = ws.join("research");
    let archive_dir = ws.join("proviso-archive");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&archive_dir)?;

    init_research_kb(&kb_dir, &cache_dir, "research")?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        concat!(
            "library = \"proviso-lab\"\n",
            "[kbs]\n",
            "research = \"research\"\n",
            "[archives.proviso]\n",
            "path = \"proviso-archive\"\n",
            "kind = \"proviso_manifest\"\n",
        ),
    )?;

    let raw_bytes = b"%PDF-1.4\nprimary court order bytes\n";
    let ext_bytes = b"Page 1 Header\nOrder dated 2026-04-01\nAmount: $12,500\n";
    let shot_bytes = b"\x89PNG\r\n\x1a\nfake-screenshot-bytes";
    let raw_hex = sha256_bytes_hex(raw_bytes);
    let ext_hex = sha256_bytes_hex(ext_bytes);
    let shot_hex = sha256_bytes_hex(shot_bytes);

    std::fs::write(archive_dir.join("order.pdf"), raw_bytes)?;
    std::fs::write(archive_dir.join("order.txt"), ext_bytes)?;
    std::fs::write(archive_dir.join("order.png"), shot_bytes)?;
    let manifest_tsv = format!(
        "#timestamp\tstored_name\tsha256\tbytes\tmethod\turl\n\
         2026-04-01T12:00:00Z\torder.pdf\t{raw_hex}\t{}\tpdf#cap=cap-77\thttps://courts.example.gov/order.pdf\n\
         2026-04-01T12:00:01Z\torder.txt\t{ext_hex}\t{}\tpdf:extracted#cap=cap-77\thttps://courts.example.gov/order.pdf\n\
         2026-04-01T12:00:02Z\torder.png\t{shot_hex}\t{}\tpdf:screenshot#cap=cap-77\thttps://courts.example.gov/order.pdf\n",
        raw_bytes.len(),
        ext_bytes.len(),
        shot_bytes.len(),
    );
    std::fs::write(archive_dir.join("MANIFEST-proviso.txt"), manifest_tsv)?;

    let eng = Engine::new(&ws).with_cache_dir(&cache_dir);
    let payload = json!({
        "outcome": "Hit",
        "target": "https://courts.example.gov/order.pdf",
        "raw_sha256": raw_hex,
        "provenance": { "verbatim_text_layer": true, "extractor": "pypdf" }
    });
    let Outcome::ArtifactAttach(ingested) = eng.execute(Request::ArtifactIngestProviso(
        ArtifactIngestProvisoRequest {
            kb: Some("research".to_owned()),
            payload,
            archive_root: None,
            processor: None,
            supersedes_layer_hash: None,
        },
    ))?
    else {
        return Err("expected ArtifactAttach outcome".into());
    };
    assert!(ingested.zero_copy);
    assert_eq!(ingested.created_blobs, 0);
    assert_eq!(ingested.source_hash, format!("sha256:{raw_hex}"));
    assert_eq!(ingested.layer_hash, Some(format!("sha256:{ext_hex}")));
    // Auto-discovered full capture triple (raw + extracted + screenshot) with zero local blob duplication.
    assert_eq!(ingested.records.len(), 3);
    assert!(!kb_dir.join(".kb/artifacts/blobs").exists());

    // Slice directly from the zero-copy extracted layer in $PROVISO_ARCHIVE.
    let Outcome::ArtifactSlice(slice) =
        eng.execute(Request::ArtifactSlice(ArtifactSliceRequest {
            kb: Some("research".to_owned()),
            hash: format!("sha256:{ext_hex}"),
            layer_hash: None,
            locator: "lines:2-3".to_owned(),
        }))?
    else {
        return Err("expected ArtifactSlice outcome".into());
    };
    assert_eq!(slice.content, "Order dated 2026-04-01\nAmount: $12,500");
    assert_eq!(slice.verbatim_text_layer, Some(true));

    // Verify confirms all 3 zero-copy archive references cleanly.
    let Outcome::ArtifactVerify(ver) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest {
            kb: Some("research".to_owned()),
        }))?
    else {
        return Err("expected ArtifactVerify outcome".into());
    };
    assert_eq!(ver.checked_artifacts, 3);
    assert_eq!(ver.verified_count, 3);
    assert_eq!(ver.error_count, 0);
    Ok(())
}

fn attach_ocr_layer(
    eng: &Engine,
    source_hash: &str,
    file: &Path,
    processor: &str,
    supersedes: Option<String>,
) -> Result<fes2_model::ArtifactAttachOutcome, Box<dyn std::error::Error>> {
    let Outcome::ArtifactAttach(out) =
        eng.execute(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb: None,
            source_hash: source_hash.to_owned(),
            layer_kind: ArtifactLayerKind::OcrText,
            file: Some(file.to_path_buf()),
            content: None,
            archive_root: None,
            layer_hash: None,
            processor: Some(processor.to_owned()),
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

fn verify_primary_with_layer(
    eng: &Engine,
    source_hash: &str,
    layer_hash: &str,
    note: &str,
) -> TestResult {
    let mut data = BTreeMap::new();
    data.insert("source_tier".to_owned(), json!("1A"));
    data.insert("source_hash".to_owned(), json!(source_hash));
    data.insert("layer_hash".to_owned(), json!(layer_hash));
    data.insert("source_locator".to_owned(), json!("line:2"));
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "c-primary".to_owned(),
        author: "auditor".to_owned(),
        kind: MetaKind::Verification,
        target: "block:^b1".to_owned(),
        quote: None,
        source_ref: Some("https://records.example.gov/scan.tiff".to_owned()),
        scope: None,
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: note.to_owned(),
    }))?;
    Ok(())
}

fn entry_state(eng: &Engine, id: &str) -> Result<EpistemicState, Box<dyn std::error::Error>> {
    let Outcome::Entry(e) = eng.execute(Request::Get(GetRequest {
        id: id.to_owned(),
        ..GetRequest::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    Ok(e.epistemic.state)
}

#[test]
fn superseded_layer_hash_marks_verifications_stale_and_compromises_dependents() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("stale-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "stale-kb")?;

    create_claim(
        &eng,
        "c-primary",
        "Primary Filing Amount",
        "Order states amount is $12,500. ^b1",
        &[],
    )?;
    create_claim(
        &eng,
        "c-derived",
        "Derived Aggregate",
        "Depends on primary filing amount.",
        &["c-primary"],
    )?;

    let raw_file = tmp.path().join("scan.tiff");
    std::fs::write(&raw_file, b"II*\x00scanned-tiff-bytes")?;
    let Outcome::ArtifactAttach(raw_out) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(raw_file),
            source_ref: Some("https://records.example.gov/scan.tiff".to_owned()),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };

    let ocr_v1 = tmp.path().join("ocr-v1.txt");
    std::fs::write(&ocr_v1, "Page 1\nAmount: $12,500\n")?;
    let l1_out = attach_ocr_layer(&eng, &raw_out.source_hash, &ocr_v1, "tesseract-4", None)?;
    let l1_hash = l1_out.layer_hash.ok_or("missing l1 layer_hash")?;
    verify_primary_with_layer(
        &eng,
        &raw_out.source_hash,
        &l1_hash,
        "Verified from OCR v1 line 2",
    )?;

    assert_eq!(entry_state(&eng, "c-primary")?, EpistemicState::Verified);

    // Re-attach a newer OCR v2 layer for the same source_hash -> supersedes L1 automatically.
    let ocr_v2 = tmp.path().join("ocr-v2.txt");
    std::fs::write(&ocr_v2, "Page 1\nAmount: $12,800\n")?;
    let l2_out = attach_ocr_layer(
        &eng,
        &raw_out.source_hash,
        &ocr_v2,
        "tesseract-5",
        Some(l1_hash.clone()),
    )?;
    let l2_hash = l2_out.layer_hash.ok_or("missing l2 layer_hash")?;
    assert_eq!(l2_out.superseded_layers, vec![l1_hash.clone()]);
    assert_eq!(l2_out.stale_entries, vec!["c-primary".to_owned()]);

    // Entry epistemic state is now Stale, meta list flags the record Stale, dependent is Compromised, lint warns.
    let Outcome::Meta(meta) = eng.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: "c-primary".to_owned(),
        kind: Some(MetaKind::Verification),
        stale_only: false,
    }))?
    else {
        return Err("expected Meta".into());
    };
    assert_eq!(meta.epistemic.state, EpistemicState::Stale);
    assert_eq!(meta.epistemic.stale_anchors, 1);
    assert!(matches!(
        meta.records[0].verification_status,
        Some(VerificationStatus::Stale {
            ref recorded_hash,
            current_hash: Some(ref cur),
            ..
        }) if recorded_hash == &l1_hash && cur == &l2_hash
    ));

    assert_eq!(entry_state(&eng, "c-derived")?, EpistemicState::Compromised);

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert!(lint.findings.iter().any(|f| f.rule == "stale_verification"));
    assert!(lint
        .findings
        .iter()
        .any(|f| f.rule == "compromised_premise"));

    // Re-verifying against L2 restores Verified state and clears compromise.
    verify_primary_with_layer(
        &eng,
        &raw_out.source_hash,
        &l2_hash,
        "Re-verified against OCR v2",
    )?;
    assert_eq!(entry_state(&eng, "c-primary")?, EpistemicState::Verified);
    Ok(())
}

#[test]
fn verify_and_lint_detect_tampered_missing_and_escaping_artifacts() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("verify-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "verify-kb")?;

    let raw_file = tmp.path().join("doc.txt");
    std::fs::write(&raw_file, "authentic primary bytes\n")?;
    let Outcome::ArtifactAttach(att) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(raw_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    let hex = att.source_hash.trim_start_matches("sha256:");
    let blob_path = kb_dir.join(".kb/artifacts/blobs").join(&hex[..2]).join(hex);

    // Tamper local blob bytes.
    std::fs::write(&blob_path, "TAMPERED bytes\n")?;
    let Outcome::ArtifactVerify(ver_tamper) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(ver_tamper.error_count, 1);
    assert_eq!(
        ver_tamper.issues[0].kind,
        ArtifactVerifyIssueKind::HashMismatch
    );

    // `fes lint` surfaces the tampered blob under `artifact_integrity`.
    let Outcome::Lint(lint_tamper) = eng.execute(Request::Lint(LintRequest {
        rules: vec!["artifact_integrity".to_owned()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(lint_tamper.error_count, 1);
    assert_eq!(lint_tamper.findings[0].rule, "artifact_integrity");

    // Delete blob -> MissingFile.
    std::fs::remove_file(&blob_path)?;
    let Outcome::ArtifactVerify(ver_miss) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(
        ver_miss.issues[0].kind,
        ArtifactVerifyIssueKind::MissingFile
    );

    // Inject path-escaping LocalBlob into manifest -> UnsafePath.
    let escape_line = format!(
        "{{\"record_kind\":\"raw\",\"source_hash\":\"sha256:{}\",\"size_bytes\":1,\"location\":{{\"mode\":\"local_blob\",\"rel_path\":\".kb/artifacts/../../escape.txt\"}},\"attached_at\":\"2026-04-01T00:00:00Z\",\"actor\":\"test\"}}\n",
        "1".repeat(64)
    );
    std::fs::write(kb_dir.join(".kb/artifacts/manifest.jsonl"), escape_line)?;
    let Outcome::ArtifactVerify(ver_esc) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(ver_esc.issues[0].kind, ArtifactVerifyIssueKind::UnsafePath);
    Ok(())
}

struct ReadOnlyAuthorizer;
impl Authorizer for ReadOnlyAuthorizer {
    fn permits(&self, _principal: &Principal, _kb: &str, capability: Capability) -> bool {
        capability == Capability::Read
    }
}

#[test]
fn read_only_mount_authorizer_and_http_file_path_refuse_artifact_writes() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ro-ws");
    let kb_dir = ws.join("ro-kb");
    let cache_dir = tmp.path().join("cache");
    init_research_kb(&kb_dir, &cache_dir, "ro-kb")?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ro-lib\"\n[kbs]\nro-kb = { path = \"ro-kb\", read_only = true }\n",
    )?;
    let sample = tmp.path().join("a.txt");
    std::fs::write(&sample, "hello\n")?;

    let eng_ro = Engine::new(&ws).with_cache_dir(&cache_dir);
    let err_attach = eng_ro
        .execute(Request::ArtifactAttach(ArtifactAttachRequest {
            kb: Some("ro-kb".to_owned()),
            file: Some(sample.clone()),
            ..ArtifactAttachRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_attach.code, ErrorCode::PermissionDenied);

    let err_ingest = eng_ro
        .execute(Request::ArtifactIngestProviso(
            ArtifactIngestProvisoRequest {
                kb: Some("ro-kb".to_owned()),
                payload: json!({ "raw_sha256": "a".repeat(64) }),
                archive_root: None,
                processor: None,
                supersedes_layer_hash: None,
            },
        ))
        .unwrap_err();
    assert_eq!(err_ingest.code, ErrorCode::PermissionDenied);

    // Read-only verify still succeeds on read-only mount.
    let Outcome::ArtifactVerify(ver) =
        eng_ro.execute(Request::ArtifactVerify(ArtifactVerifyRequest {
            kb: Some("ro-kb".to_owned()),
        }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(ver.error_count, 0);

    // Authorizer denying Write refuses artifact writes even on writable KB.
    let eng_auth = Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .with_authorizer(Arc::new(ReadOnlyAuthorizer));
    let err_auth = eng_auth
        .execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(sample.clone()),
            ..ArtifactAttachRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_auth.code, ErrorCode::PermissionDenied);

    // Non-local Bearer principal cannot read arbitrary host file paths.
    let eng_rw = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let bearer = Principal {
        actor: "remote-agent".to_owned(),
        auth_mode: AuthMode::Token,
    };
    let err_host = eng_rw
        .execute_as(
            &bearer,
            Request::ArtifactAttach(ArtifactAttachRequest {
                file: Some(sample),
                ..ArtifactAttachRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err_host.code, ErrorCode::PermissionDenied);
    Ok(())
}
