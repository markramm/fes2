use chrono::Utc;
use fes2_index::semantic_embed::RetryableLazy;
use fes2_index::{canonical_index_dump, compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, ArtifactLayerKind, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactStorageLocation, EntryId, EpistemicState, ErrorCode, FesError, InitTemplate, KbSchema,
    MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, ReadScope,
};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, create_entry_markdown, encode_meta_jsonl_line,
    parse_entry, NewEntrySpec,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn append_meta(
    root: &Path,
    eid: &str,
    rec_id: &str,
    vhash: String,
    data: BTreeMap<String, serde_json::Value>,
) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let parsed_id = EntryId::parse_lenient(eid)?;
    let rec = MetaRecord {
        id: rec_id.to_owned(),
        ts: Utc::now(),
        author: "auditor".to_owned(),
        kind: MetaKind::Verification,
        target: "block:^b1".to_owned(),
        quote: None,
        value_hash: Some(vhash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://gov.example/doc".to_owned()),
        scope: None,
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: "Verified.".to_owned(),
    };
    let line = encode_meta_jsonl_line(&rec)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(meta_dir.join(parsed_id.encoded_meta_filename()))?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

fn make_manifest_layer_line(
    src_hex: &str,
    layer_hex: &str,
    supersedes_hex: Option<&str>,
) -> Result<String, serde_json::Error> {
    let rec = ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Layer,
        source_hash: format!("sha256:{src_hex}"),
        layer_hash: Some(format!("sha256:{layer_hex}")),
        layer_kind: Some(ArtifactLayerKind::OcrText),
        processor: Some("tesseract".to_owned()),
        verbatim_text_layer: Some(false),
        source_ref: None,
        capture_id: None,
        supersedes_layer_hash: supersedes_hex.map(|h| format!("sha256:{h}")),
        size_bytes: 42,
        location: ArtifactStorageLocation::LocalBlob {
            rel_path: format!(".kb/artifacts/blobs/{}/{layer_hex}", &layer_hex[..2]),
        },
        attached_at: Utc::now(),
        actor: "test".to_owned(),
        data: BTreeMap::new(),
    };
    serde_json::to_string(&rec)
}

fn populate_artifact_entries(
    root: &Path,
    all_ids: &[String],
    (s1, l1_v1): (&str, &str),
    (s2, l2_v1): (&str, &str),
) -> TestResult {
    for (idx_e, id) in all_ids.iter().enumerate() {
        let rel = format!("item-{idx_e:02}.md");
        let md = create_entry_markdown(&NewEntrySpec {
            id,
            title: id,
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &BTreeMap::new(),
            body: &format!("Claim text for {id}. ^b1"),
        });
        std::fs::write(root.join(rel), &md)?;
        let parsed = parse_entry(&md)?;
        let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::parse("block:^b1")?, None)?;
        let mut data = BTreeMap::new();
        if id.starts_with("art-s1-") {
            data.insert("source_hash".to_owned(), json!(format!("sha256:{s1}")));
            data.insert("layer_hash".to_owned(), json!(format!("sha256:{l1_v1}")));
        } else if id == "art-s2-only" {
            data.insert("source_hash".to_owned(), json!(format!("sha256:{s2}")));
            data.insert("layer_hash".to_owned(), json!(format!("sha256:{l2_v1}")));
        }
        append_meta(root, id, &format!("v-{idx_e}"), vhash, data)?;
    }
    Ok(())
}

#[test]
fn wave_d_scaling_targeted_artifact_manifest_sync_and_rebuild_parity() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("art", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let (s1, l1_v1, l1_v2) = ("1".repeat(64), "a".repeat(64), "b".repeat(64));
    let (s2, l2_v1) = ("2".repeat(64), "c".repeat(64));

    let art_dir = root.join(".kb").join("artifacts");
    std::fs::create_dir_all(&art_dir)?;
    let manifest_path = art_dir.join("manifest.jsonl");
    let init_manifest = format!(
        "{}\n{}\n",
        make_manifest_layer_line(&s1, &l1_v1, None)?,
        make_manifest_layer_line(&s2, &l2_v1, None)?,
    );
    std::fs::write(&manifest_path, &init_manifest)?;

    let mut all_ids = vec![
        "art-s1-a".to_owned(),
        "art-s1-b".to_owned(),
        "art-s2-only".to_owned(),
        "deep/nested/hashed-id-entry".to_owned(),
    ];
    for i in 0..14usize {
        all_ids.push(format!("plain-{i:02}"));
    }
    populate_artifact_entries(root, &all_ids, (&s1, &l1_v1), (&s2, &l2_v1))?;

    let src = KbDiskSource {
        kb_name: "art",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    let cold_stats = idx.sync_kb(&src)?;
    assert_eq!(cold_stats.files_indexed, all_ids.len());

    let before_tx = idx.write_tx_count();
    assert_eq!(idx.sync_kb(&src)?.files_indexed, 0);
    assert_eq!(idx.write_tx_count(), before_tx);

    // Append OCR layer l1_v2 superseding l1_v1 on s1: ONLY art-s1-a and art-s1-b are marked dirty!
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&manifest_path)?;
        writeln!(
            f,
            "{}",
            make_manifest_layer_line(&s1, &l1_v2, Some(&l1_v1))?
        )?;
    }
    let delta_stats = idx.sync_kb(&src)?;
    assert_eq!(
        delta_stats.changed_ids,
        vec!["art-s1-a".to_owned(), "art-s1-b".to_owned()]
    );
    assert_eq!(delta_stats.files_indexed, 2);

    let scope = ReadScope::from_kbs(["art"]);
    assert_eq!(
        compute_epistemic_summary(&idx, "art", "art-s1-a", &scope)?.state,
        EpistemicState::Stale
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "art", "art-s2-only", &scope)?.state,
        EpistemicState::Verified
    );

    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&src)?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);

    // Rewriting manifest back to initial lines heals art-s1-a and art-s1-b and matches fresh rebuild.
    std::fs::write(&manifest_path, &init_manifest)?;
    let heal_stats = idx.sync_kb(&src)?;
    assert_eq!(
        heal_stats.changed_ids,
        vec!["art-s1-a".to_owned(), "art-s1-b".to_owned()]
    );
    let mut fresh_healed = SqliteIndex::open_in_memory()?;
    fresh_healed.sync_kb(&src)?;
    assert_eq!(
        canonical_index_dump(&idx)?,
        canonical_index_dump(&fresh_healed)?
    );
    Ok(())
}

#[test]
fn wave_d_scaling_retryable_lazy_recovers_after_transient_failures() -> TestResult {
    let cell: RetryableLazy<usize> = RetryableLazy::new();
    let attempts = AtomicUsize::new(0);
    assert!(!cell.is_initialized());

    for expected_attempt in 1..=2 {
        let res = cell.with_mut(
            || {
                let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                Err(FesError::new(
                    ErrorCode::IoError,
                    format!("transient model load failure #{n}"),
                ))
            },
            "poisoned",
            |v| Ok(*v),
        );
        assert!(res.is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), expected_attempt);
        assert!(!cell.is_initialized());
    }

    let val = cell.with_mut(
        || {
            let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(n * 100)
        },
        "poisoned",
        |v| {
            *v += 1;
            Ok(*v)
        },
    )?;
    assert_eq!(val, 301);
    assert!(cell.is_initialized());
    assert_eq!(attempts.load(Ordering::SeqCst), 3);

    let val2 = cell.with_mut(
        || Err(FesError::new(ErrorCode::IndexError, "must not re-init")),
        "poisoned",
        |v| {
            *v += 1;
            Ok(*v)
        },
    )?;
    assert_eq!(val2, 302);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    Ok(())
}

#[test]
fn wave_d_scaling_unchanged_meta_md_edit_deleted_meta_and_long_hashed_id() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("meta-edge", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let long_id = format!("long-claim-{}", "x".repeat(195));
    let parsed_long = EntryId::parse_lenient(&long_id)?;
    assert!(EntryId::is_hashed_meta_filename(
        &parsed_long.encoded_meta_filename()
    ));

    for (rel, id) in [("short.md", "short-claim"), ("long.md", long_id.as_str())] {
        let md = create_entry_markdown(&NewEntrySpec {
            id,
            title: "Original Title",
            entry_type: "claim",
            summary: None,
            tags: &[],
            fields: &BTreeMap::new(),
            body: "Stable verified block. ^b1",
        });
        std::fs::write(root.join(rel), &md)?;
        let parsed = parse_entry(&md)?;
        let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::parse("block:^b1")?, None)?;
        append_meta(root, id, "v-init", vhash, BTreeMap::new())?;
    }

    let src = KbDiskSource {
        kb_name: "meta-edge",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let scope = ReadScope::from_kbs(["meta-edge"]);
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", "short-claim", &scope)?.state,
        EpistemicState::Verified
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", &long_id, &scope)?.state,
        EpistemicState::Verified
    );

    // 1. Modify `.md` title while `.kb/meta/` is untouched: verification MUST remain `Verified`!
    for rel in ["short.md", "long.md"] {
        let raw = std::fs::read_to_string(root.join(rel))?;
        let patched = apply_patch_ops(
            &raw,
            &[PatchOp::Set {
                field: "title".to_owned(),
                value: json!("Updated Title Without Meta Touch"),
            }],
        )?;
        std::fs::write(root.join(rel), patched.content)?;
    }
    let st_edit = idx.sync_kb(&src)?;
    assert_eq!(st_edit.files_indexed, 2);
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", "short-claim", &scope)?.state,
        EpistemicState::Verified
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", &long_id, &scope)?.state,
        EpistemicState::Verified
    );

    // 2. Delete `.kb/meta/short-claim.jsonl` while `short.md` is untouched: purges meta & resets to `Unverified`.
    std::fs::remove_file(root.join(".kb").join("meta").join("short-claim.jsonl"))?;
    idx.sync_kb(&src)?;
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", "short-claim", &scope)?.state,
        EpistemicState::Unverified
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "meta-edge", &long_id, &scope)?.state,
        EpistemicState::Verified
    );

    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&src)?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);
    Ok(())
}
