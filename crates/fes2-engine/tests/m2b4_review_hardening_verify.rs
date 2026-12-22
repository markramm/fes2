use fes2_engine::sha256::sha256_bytes_hex;
use fes2_engine::Engine;
use fes2_index::{KbDiskSource, SqliteIndex};
#[cfg(unix)]
use fes2_model::GetRequest;
use fes2_model::{
    parse_artifact_manifest_jsonl, ArtifactAttachRequest, ArtifactIngestProvisoRequest,
    ArtifactVerifyIssueKind, ArtifactVerifyRequest, CreateRequest, ErrorCode, InitRequest,
    InitTemplate, KbSchema, MetaAppendRequest, MetaKind, Outcome, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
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

fn append_verif(eng: &Engine, id: &str, source_hash: &str, layer_hash: &str) -> TestResult {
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
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: "verified".to_owned(),
    }))?;
    Ok(())
}

#[test]
fn medium9_verify_reports_corrupt_meta_size_mismatch_and_record_invariants() -> TestResult {
    let _env = crate::env_lock();
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("m9-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "m9-kb")?;

    create_claim(&eng, "c1", "Claim 1", "Body text. ^b1")?;
    let src_file = tmp.path().join("doc.txt");
    std::fs::write(&src_file, "hello world\n")?;
    let Outcome::ArtifactAttach(att) =
        eng.execute(Request::ArtifactAttach(ArtifactAttachRequest {
            file: Some(src_file),
            ..ArtifactAttachRequest::default()
        }))?
    else {
        return Err("expected ArtifactAttach".into());
    };

    // 1. Corrupt .kb/meta/c1.jsonl is reported, not swallowed.
    let meta_dir = kb_dir.join(".kb/meta");
    std::fs::create_dir_all(&meta_dir)?;
    std::fs::write(meta_dir.join("c1.jsonl"), "{corrupt-json\n")?;
    let Outcome::ArtifactVerify(v_meta) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert!(v_meta.issues.iter().any(|i| {
        i.kind == ArtifactVerifyIssueKind::CorruptManifest && i.entry_id.as_deref() == Some("c1")
    }));
    std::fs::remove_file(meta_dir.join("c1.jsonl"))?;

    // 2. size_bytes mismatch on valid SHA-256 blob -> CorruptManifest.
    let manifest_path = kb_dir.join(".kb/artifacts/manifest.jsonl");
    let bad_size =
        std::fs::read_to_string(&manifest_path)?.replace("\"size_bytes\":12", "\"size_bytes\":999");
    std::fs::write(&manifest_path, bad_size)?;
    let Outcome::ArtifactVerify(v_size) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert!(v_size.issues.iter().any(|i| {
        i.kind == ArtifactVerifyIssueKind::CorruptManifest && i.message.contains("size_bytes")
    }));

    // 3. Layer record missing layer_hash and Raw record with layer_hash both rejected as CorruptManifest.
    let bad_layer = format!(
        "{{\"record_kind\":\"layer\",\"source_hash\":\"{}\",\"size_bytes\":1,\"location\":{{\"mode\":\"local_blob\",\"rel_path\":\".kb/artifacts/blobs/aa/bb\"}},\"attached_at\":\"2026-04-01T00:00:00Z\",\"actor\":\"t\"}}\n",
        att.source_hash
    );
    assert!(parse_artifact_manifest_jsonl(&bad_layer).is_err());
    let bad_raw = format!(
        "{{\"record_kind\":\"raw\",\"source_hash\":\"{}\",\"layer_hash\":\"{}\",\"size_bytes\":1,\"location\":{{\"mode\":\"local_blob\",\"rel_path\":\".kb/artifacts/blobs/aa/bb\"}},\"attached_at\":\"2026-04-01T00:00:00Z\",\"actor\":\"t\"}}\n",
        att.source_hash, att.source_hash
    );
    assert!(parse_artifact_manifest_jsonl(&bad_raw).is_err());
    std::fs::write(&manifest_path, bad_layer)?;
    let Outcome::ArtifactVerify(v_inv) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert_eq!(
        v_inv.issues[0].kind,
        ArtifactVerifyIssueKind::CorruptManifest
    );

    // 4. Unregistered meta hash with broken archive root reports ArchiveError (not swallowed).
    let broken_arch = kb_dir.join("broken-proviso");
    std::fs::create_dir_all(&broken_arch)?;
    let mut kb_yaml = std::fs::read_to_string(kb_dir.join("kb.yaml"))?;
    kb_yaml
        .push_str("\narchives:\n  broken:\n    path: broken-proviso\n    kind: proviso_manifest\n");
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;
    std::fs::remove_file(&manifest_path)?;
    append_verif(
        &eng,
        "c1",
        &format!("sha256:{}", "e".repeat(64)),
        &format!("sha256:{}", "f".repeat(64)),
    )?;
    let Outcome::ArtifactVerify(v_arch) =
        eng.execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))?
    else {
        return Err("expected ArtifactVerify".into());
    };
    assert!(v_arch
        .issues
        .iter()
        .any(|i| i.kind == ArtifactVerifyIssueKind::ArchiveError));
    Ok(())
}

#[test]
fn low10_manifest_containment_and_sync_warnings() -> TestResult {
    let _env = crate::env_lock();
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("l10-kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_research_kb(&kb_dir, &cache_dir, "l10-kb")?;
    create_claim(&eng, "c1", "Claim 1", "Body text. ^b1")?;

    // Corrupt manifest emits a sync warning in sync_kb.
    let art_dir = kb_dir.join(".kb/artifacts");
    std::fs::create_dir_all(&art_dir)?;
    std::fs::write(art_dir.join("manifest.jsonl"), "{not valid json\n")?;
    let schema_raw = std::fs::read_to_string(kb_dir.join("kb.yaml"))?;
    let schema = KbSchema::parse_yaml(&schema_raw)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    let sync_corrupt = idx.sync_kb(&KbDiskSource {
        kb_name: "l10-kb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &schema_raw,
    })?;
    assert!(sync_corrupt
        .warnings
        .iter()
        .any(|w| w.contains("corrupt artifact manifest")));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        append_verif(
            &eng,
            "c1",
            &format!("sha256:{}", "a".repeat(64)),
            &format!("sha256:{}", "b".repeat(64)),
        )?;
        let outside = tmp.path().join("outside-manifest.jsonl");
        std::fs::write(&outside, "")?;
        std::fs::remove_file(art_dir.join("manifest.jsonl"))?;
        symlink(&outside, art_dir.join("manifest.jsonl"))?;

        // Symlinked manifest propagates OutsideKbRoot in read_meta_with_status (via Get).
        let get_err = eng
            .execute(Request::Get(GetRequest {
                id: "c1".to_owned(),
                ..GetRequest::default()
            }))
            .unwrap_err();
        assert_eq!(get_err.code, ErrorCode::OutsideKbRoot);

        // Symlinked manifest emits a sync warning in sync_kb.
        let sync_sym = idx.sync_kb(&KbDiskSource {
            kb_name: "l10-kb",
            root_dir: &kb_dir,
            schema: &schema,
            schema_raw: &schema_raw,
        })?;
        assert!(sync_sym.warnings.iter().any(|w| w.contains("symlinked")));
    }
    Ok(())
}

#[test]
fn medium7_and_low11_atomic_manifest_and_proviso_guards() -> TestResult {
    let _env = crate::env_lock();
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    let ws = tmp.path().join("proviso-ws");
    let pkb = ws.join("pkb");
    let p_arch = ws.join("p-arch");
    std::fs::create_dir_all(&p_arch)?;
    init_research_kb(&pkb, &cache_dir, "pkb")?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"p-unset\"\n[kbs]\npkb = \"pkb\"\n[archives.unset]\npath = \"$FES2_DEFINITELY_UNSET_ARCHIVE_ENV\"\nkind = \"proviso_manifest\"\n",
    )?;
    let cfg_path = ws.join(".fes2-library.toml");
    std::env::set_var("FES2_TRUSTED_LIBRARY_FILES", &cfg_path);
    let eng_unset = Engine::new(&ws).with_cache_dir(&cache_dir);
    let unset_err = eng_unset
        .execute(Request::ArtifactIngestProviso(
            ArtifactIngestProvisoRequest {
                kb: Some("pkb".to_owned()),
                payload: json!({ "raw_sha256": "a".repeat(64) }),
                archive_root: None,
                processor: None,
                supersedes_layer_hash: None,
            },
        ))
        .unwrap_err();
    std::env::remove_var("FES2_TRUSTED_LIBRARY_FILES");
    assert_eq!(unset_err.code, ErrorCode::NotFound);

    // Self-superseding Proviso ingest -> InvalidArgument; valid multi-record ingest writes atomically with zero tmp leftovers.
    let raw_bytes = b"raw pdf bytes\n";
    let ext_bytes = b"extracted text bytes\n";
    let raw_hex = sha256_bytes_hex(raw_bytes);
    let ext_hex = sha256_bytes_hex(ext_bytes);
    std::fs::write(p_arch.join("r.pdf"), raw_bytes)?;
    std::fs::write(p_arch.join("e.txt"), ext_bytes)?;
    std::fs::write(
        p_arch.join("MANIFEST-proviso.txt"),
        format!(
            "#timestamp\tstored_name\tsha256\tbytes\tmethod\turl\n\
             2026-04-01T00:00:00Z\tr.pdf\t{raw_hex}\t{}\tpdf#cap=c1\thttps://example.org/r.pdf\n\
             2026-04-01T00:00:01Z\te.txt\t{ext_hex}\t{}\tpdf:extracted#cap=c1\thttps://example.org/r.pdf\n",
            raw_bytes.len(),
            ext_bytes.len()
        ),
    )?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"p-self\"\n[kbs]\npkb = \"pkb\"\n[archives.proviso]\npath = \"p-arch\"\nkind = \"proviso_manifest\"\n",
    )?;
    let eng_self = Engine::new(&ws).with_cache_dir(&cache_dir);
    let self_err = eng_self
        .execute(Request::ArtifactIngestProviso(
            ArtifactIngestProvisoRequest {
                kb: Some("pkb".to_owned()),
                payload: json!({ "raw_sha256": raw_hex.clone() }),
                archive_root: None,
                processor: None,
                supersedes_layer_hash: Some(format!("sha256:{ext_hex}")),
            },
        ))
        .unwrap_err();
    assert_eq!(self_err.code, ErrorCode::InvalidArgument);

    let Outcome::ArtifactAttach(ok_ing) = eng_self.execute(Request::ArtifactIngestProviso(
        ArtifactIngestProvisoRequest {
            kb: Some("pkb".to_owned()),
            payload: json!({ "raw_sha256": raw_hex }),
            archive_root: None,
            processor: None,
            supersedes_layer_hash: None,
        },
    ))?
    else {
        return Err("expected ArtifactAttach".into());
    };
    assert_eq!(ok_ing.records.len(), 2);
    let leftovers: Vec<_> = std::fs::read_dir(pkb.join(".kb/artifacts"))?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".fes2-tmp-"))
        .collect();
    assert!(leftovers.is_empty());
    Ok(())
}
