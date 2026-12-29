//! End-to-end engine verification that every newly written meta record `value_hash` uses `sha256:`
//! across all target kinds (`entry`, `field`, `block`, `heading`, `quote`), while historical
//! `blake3:` passage records remain verified read-only without rewriting existing ledgers and CAS
//! hashes (`content_hash`, `body_hash`, `frontmatter_hash`) stay `blake3:`.

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, GetRequest, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    MetaListRequest, MetaStaleDiffRequest, Outcome, PatchOp, PatchRequest, Request, SectionRequest,
    VerificationStatus,
};
use fes2_patch::compute_blake3_hex;
use std::collections::BTreeMap;
use std::error::Error;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn engine_writes_sha256_for_all_anchor_targets_and_keeps_cas_blake3() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = Engine::new(&kb).with_cache_dir(&cache);
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("notes".into()),
        template: InitTemplate::Notes,
    }))?;
    let Outcome::Write(created) = eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("river".into()),
        title: "River Survey".into(),
        summary: Some("Seven feet.".into()),
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "# Findings\n\nThe gauge read 7 feet. ^b1\n\nEnd note.\n".into(),
        dry_run: false,
    }))?
    else {
        return Err("expected Write".into());
    };
    assert!(created.content_hash.starts_with("blake3:"));
    assert!(created.body_hash.starts_with("blake3:"));
    assert!(created.frontmatter_hash.starts_with("blake3:"));

    let Outcome::Section(sec_blk) = eng.execute(Request::Section(SectionRequest {
        kb: None,
        id: "river".into(),
        block: Some("^b1".into()),
        heading: None,
    }))?
    else {
        return Err("expected Section".into());
    };
    assert!(sec_blk.content_hash.starts_with("blake3:"));
    assert!(
        sec_blk.value_hash.starts_with("sha256:"),
        "section block value_hash must be sha256:, got {}",
        sec_blk.value_hash
    );

    let Outcome::Section(sec_hdg) = eng.execute(Request::Section(SectionRequest {
        kb: None,
        id: "river".into(),
        block: None,
        heading: Some("#findings".into()),
    }))?
    else {
        return Err("expected Section".into());
    };
    assert!(sec_hdg.value_hash.starts_with("sha256:"));

    for (target, quote) in [
        ("entry", None),
        ("field:summary", None),
        ("block:^b1", None),
        ("heading:findings", None),
        ("quote", Some("gauge read 7 feet")),
    ] {
        let mut data = BTreeMap::new();
        data.insert("source_tier".into(), serde_json::json!("1A"));
        let Outcome::Meta(appended) = eng.execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "river".into(),
            kind: MetaKind::Verification,
            author: "auditor".into(),
            target: target.into(),
            quote: quote.map(str::to_owned),
            note: format!("checked {target}"),
            source_ref: Some("https://example.org/gauge".into()),
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data,
        }))?
        else {
            return Err("expected Meta".into());
        };
        let vh = appended
            .records
            .last()
            .and_then(|r| r.record.value_hash.as_deref())
            .ok_or("missing value_hash")?;
        assert!(
            vh.starts_with("sha256:") && vh.len() == "sha256:".len() + 64,
            "meta record for '{target}' must write sha256:, got '{vh}'"
        );
    }

    let ledger_raw = std::fs::read_to_string(kb.join(".kb/meta/river.jsonl"))?;
    assert!(
        !ledger_raw.contains("blake3:"),
        "newly written ledger must contain no blake3 hashes: {ledger_raw}"
    );
    Ok(())
}

#[test]
fn engine_verifies_historical_blake3_passage_records_readonly_without_rewriting() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = Engine::new(&kb).with_cache_dir(&cache);
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("notes".into()),
        template: InitTemplate::Notes,
    }))?;
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("legacy".into()),
        title: "Legacy".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "# Section\n\nOriginal claim text. ^p1\n".into(),
        dry_run: false,
    }))?;

    let meta_dir = kb.join(".kb/meta");
    std::fs::create_dir_all(&meta_dir)?;
    let ledger_path = meta_dir.join("legacy.jsonl");
    let b3_block = compute_blake3_hex(b"Original claim text.");
    let b3_heading = compute_blake3_hex(b"# Section Original claim text. ^p1");
    let b3_quote = compute_blake3_hex(b"Original claim");
    let seeded = format!(
        "{{\"id\":\"m-b\",\"ts\":\"2026-01-01T00:00:00Z\",\"author\":\"old\",\"kind\":\"verification\",\"target\":\"block:^p1\",\"value_hash\":\"{b3_block}\",\"source_ref\":\"https://example.org/r\",\"data\":{{\"source_tier\":\"1A\"}},\"note\":\"ok\"}}\n\
         {{\"id\":\"m-h\",\"ts\":\"2026-01-01T00:00:00Z\",\"author\":\"old\",\"kind\":\"verification\",\"target\":\"heading:section\",\"value_hash\":\"{b3_heading}\",\"source_ref\":\"https://example.org/r\",\"data\":{{\"source_tier\":\"1A\"}},\"note\":\"ok\"}}\n\
         {{\"id\":\"m-q\",\"ts\":\"2026-01-01T00:00:00Z\",\"author\":\"old\",\"kind\":\"verification\",\"target\":\"quote\",\"quote\":\"Original claim\",\"value_hash\":\"{b3_quote}\",\"source_ref\":\"https://example.org/r\",\"data\":{{\"source_tier\":\"1A\"}},\"note\":\"ok\"}}\n"
    );
    std::fs::write(&ledger_path, &seeded)?;

    // Unchanged entry: all three historical blake3 records evaluate as Fresh and ledger stays untouched.
    let Outcome::Meta(list_fresh) = eng.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: "legacy".into(),
        ..MetaListRequest::default()
    }))?
    else {
        return Err("expected Meta".into());
    };
    assert_eq!(list_fresh.records.len(), 3);
    assert!(list_fresh
        .records
        .iter()
        .all(|r| r.verification_status == Some(VerificationStatus::Fresh)));
    assert_eq!(std::fs::read_to_string(&ledger_path)?, seeded);

    // Edit the block -> all three historical blake3 records become Stale (still without rewriting ledger).
    let Outcome::Entry(got) = eng.execute(Request::Get(GetRequest {
        kb: None,
        id: "legacy".into(),
        ..GetRequest::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "legacy".into(),
        expect_hash: Some(got.content_hash),
        ops: vec![PatchOp::ReplaceBlock {
            block_id: "^p1".into(),
            content: "Changed claim text.".into(),
        }],
        ..PatchRequest::default()
    }))?;

    let Outcome::MetaStaleDiff(stale) =
        eng.execute(Request::MetaStaleDiff(MetaStaleDiffRequest {
            kb: None,
            id: "legacy".into(),
            record_id: None,
        }))?
    else {
        return Err("expected MetaStaleDiff".into());
    };
    assert_eq!(stale.stale_count, 3, "{stale:?}");
    for item in &stale.diffs {
        assert!(
            item.diff.prior_hash.starts_with("blake3:"),
            "legacy prior_hash should stay blake3: {item:?}"
        );
        if item.target != "quote" {
            assert!(
                item.diff
                    .current_hash
                    .as_deref()
                    .is_some_and(|h| h.starts_with("blake3:")),
                "legacy blake3 diff current_hash should stay blake3: {item:?}"
            );
        } else {
            assert_eq!(item.diff.reason, "anchor_removed");
        }
    }
    assert_eq!(std::fs::read_to_string(&ledger_path)?, seeded);
    Ok(())
}

#[test]
fn sha256_quote_verification_supersedes_legacy_blake3_quote() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let eng = Engine::new(&kb).with_cache_dir(&cache);
    eng.execute(Request::Init(InitRequest {
        dir: kb.clone(),
        name: Some("notes".into()),
        template: InitTemplate::Notes,
    }))?;
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("cross-alg".into()),
        title: "Cross Alg".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Original claim text.\n".into(),
        dry_run: false,
    }))?;

    let meta_dir = kb.join(".kb/meta");
    std::fs::create_dir_all(&meta_dir)?;
    let b3_quote = compute_blake3_hex(b"Original claim");
    std::fs::write(
        meta_dir.join("cross-alg.jsonl"),
        format!(
            "{{\"id\":\"m-q\",\"ts\":\"2026-01-01T00:00:00Z\",\"author\":\"old\",\"kind\":\"verification\",\"target\":\"quote\",\"quote\":\"Original claim\",\"value_hash\":\"{b3_quote}\",\"source_ref\":\"https://example.org/r\",\"data\":{{\"source_tier\":\"1A\"}},\"note\":\"ok\"}}\n"
        ),
    )?;

    let mut data = BTreeMap::new();
    data.insert("source_tier".into(), serde_json::json!("1A"));
    let Outcome::Meta(superseded) = eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "cross-alg".into(),
        kind: MetaKind::Verification,
        author: "auditor".into(),
        target: "quote".into(),
        quote: Some("Original  claim".into()),
        note: "re-verified as sha256".into(),
        source_ref: Some("https://example.org/r".into()),
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data,
    }))?
    else {
        return Err("expected Meta".into());
    };
    let latest_q = superseded.records.last().ok_or("latest")?;
    assert_eq!(latest_q.record.supersedes.as_deref(), Some("m-q"));
    assert!(latest_q
        .record
        .value_hash
        .as_deref()
        .is_some_and(|h| h.starts_with("sha256:")));
    Ok(())
}
