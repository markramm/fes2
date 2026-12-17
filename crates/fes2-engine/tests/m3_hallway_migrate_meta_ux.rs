use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    MetaListRequest, MigrateRequest, MoveRequest, Outcome, QueryRequest, Request, SchemaRequest,
    VerificationStatus,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn make_verif(
    id: &str,
    target: &str,
    source_ref: Option<&str>,
    supersedes: Option<&str>,
    note: &str,
) -> MetaAppendRequest {
    MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "reviewer".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: supersedes.map(str::to_owned),
        data: BTreeMap::new(),
        note: note.into(),
    }
}

#[test]
fn query_facets_only_and_limit_zero_with_group_by_suppress_hits() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("facets-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("fkb".into()),
        template: InitTemplate::Notes,
    }))?;
    for (id, etype, title) in [
        ("n-1", "note", "Note one"),
        ("n-2", "note", "Note two"),
        ("c-1", "claim", "Claim one"),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: etype.into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Sample content.\n".into(),
            dry_run: false,
        }))?;
    }

    let Outcome::Query(q_facets) = engine.execute(Request::Query(QueryRequest {
        group_by: Some("type".into()),
        facets_only: true,
        limit: 25,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected Query".into());
    };
    assert_eq!(q_facets.total, 3);
    assert!(q_facets.hits.is_empty(), "facets_only should omit hits");
    let buckets = &q_facets.facets["type"];
    assert_eq!(buckets.len(), 2);

    let Outcome::Query(q_zero) = engine.execute(Request::Query(QueryRequest {
        group_by: Some("type".into()),
        limit: 0,
        ..QueryRequest::default()
    }))?
    else {
        return Err("expected Query".into());
    };
    assert_eq!(q_zero.total, 3);
    assert!(q_zero.hits.is_empty(), "limit=0 with group_by omits hits");
    assert_eq!(q_zero.facets["type"].len(), 2);

    // Low #2: direct Request::Query with limit: 0, facets_only: false, group_by: None fails
    let err_zero = engine
        .execute(Request::Query(QueryRequest {
            limit: 0,
            facets_only: false,
            group_by: None,
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err_zero.code, ErrorCode::InvalidArgument);
    Ok(())
}

#[test]
fn schema_filters_single_type_reports_not_found_and_annotates_protocols() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("schema-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("sw".into()),
        template: InitTemplate::Software,
    }))?;

    let Outcome::Schema(filtered) = engine.execute(Request::Schema(SchemaRequest {
        kb: Some("sw".into()),
        entry_type: Some("backlog_item".into()),
    }))?
    else {
        return Err("expected Schema".into());
    };
    assert_eq!(filtered.kbs.len(), 1);
    assert_eq!(filtered.kbs[0].types.len(), 1);
    let bitem = &filtered.kbs[0].types["backlog_item"];
    assert!(
        bitem
            .fields
            .get("status")
            .is_some_and(|s| s.contains("(protocol: claimable)")),
        "expected claimable protocol annotation on status: {:?}",
        bitem.fields
    );

    let err = engine
        .execute(Request::Schema(SchemaRequest {
            kb: Some("sw".into()),
            entry_type: Some("nonexistent_type".into()),
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(
        err.did_you_mean().iter().any(|t| t == "backlog_item"),
        "expected did_you_mean with declared types: {:?}",
        err.did_you_mean()
    );
    Ok(())
}

fn seed_migrated_multi_claim_kb(tmp: &TempDir) -> TestResult<Engine> {
    let v1_dir = tmp.path().join("v1-claims");
    let out_dir = tmp.path().join("v2-claims");
    std::fs::create_dir_all(v1_dir.join("claims"))?;
    std::fs::write(v1_dir.join("kb.yaml"), "name: research\n")?;
    std::fs::write(
        v1_dir.join("claims/multi-claim.md"),
        r#"---
id: multi-claim
title: Multi Claim Entry
type: claim
verification: source-verified
claims:
  - id: c1
    type: metric
    value: "First claim value"
    url: https://sec.gov/filing-1
    tier: 1A
    read: fetched
  - id: c2
    type: metric
    value: "Second distinct claim"
    url: https://sec.gov/filing-2
    tier: 1A
    read: fetched
  - id: c3
    type: metric
    value: "Third distinct claim"
    url: https://sec.gov/filing-3
    tier: 1B
    read: fetched
sources:
  - title: Annual Report 2024
    url: https://sec.gov/ar-2024
    tier: 1A
  - title: Quarterly Report Q1
    url: https://sec.gov/qr-q1
    tier: 1B
---

Body prose for multi-claim verification entry.
"#,
    )?;
    let mig_engine = Engine::new(tmp.path()).with_cache_dir(tmp.path().join("mig-cache"));
    let Outcome::Migrate(mig) = mig_engine.execute(Request::Migrate(MigrateRequest {
        source: v1_dir,
        out: Some(out_dir.clone()),
        legacy_v1_move: true,
        ..MigrateRequest::default()
    }))?
    else {
        return Err("expected Migrate".into());
    };
    assert_eq!(mig.entries_migrated, 1);
    Ok(Engine::new(&out_dir).with_cache_dir(tmp.path().join("v2-cache")))
}

fn append_verif(
    engine: &Engine,
    id: &str,
    source_ref: Option<&str>,
    supersedes: Option<&str>,
    note: &str,
) -> TestResult<fes2_model::MetaOutcome> {
    let Outcome::Meta(meta) = engine.execute(Request::MetaAppend(make_verif(
        id, "entry", source_ref, supersedes, note,
    )))?
    else {
        return Err("expected Meta".into());
    };
    Ok(meta)
}

fn count_fresh(meta: &fes2_model::MetaOutcome) -> usize {
    meta.records
        .iter()
        .filter(|r| r.verification_status == Some(VerificationStatus::Fresh))
        .count()
}

#[test]
fn migrated_entry_verifications_stay_fresh_and_respect_explicit_supersedes() -> TestResult {
    let tmp = TempDir::new()?;
    let engine = seed_migrated_multi_claim_kb(&tmp)?;
    let Outcome::Meta(mlist) = engine.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: "multi-claim".into(),
        kind: Some(MetaKind::Verification),
    }))?
    else {
        return Err("expected MetaList".into());
    };
    assert_eq!(mlist.records.len(), 5, "3 claims + 2 sources");
    assert_eq!(count_fresh(&mlist), 5);
    assert_eq!(mlist.epistemic.verified_anchors, 5);
    assert_eq!(mlist.epistemic.stale_anchors, 0);

    // Manual verify with different sources keeps migrated records untouched & distinct sources FRESH
    let after_a = append_verif(
        &engine,
        "multi-claim",
        Some("https://example.org/manual-a"),
        None,
        "Manual check A",
    )?;
    let manual_a = after_a.records.last().ok_or("missing a")?.record.clone();
    assert!(manual_a.supersedes.is_none());
    assert_eq!(after_a.epistemic.verified_anchors, 6);

    let after_b = append_verif(
        &engine,
        "multi-claim",
        Some("https://example.org/manual-b"),
        None,
        "Manual check B",
    )?;
    assert!(after_b
        .records
        .last()
        .ok_or("missing b")?
        .record
        .supersedes
        .is_none());
    assert_eq!(after_b.epistemic.verified_anchors, 7);

    // Re-verifying with the SAME source as manual_a DOES auto-supersede manual_a
    let after_a2 = append_verif(
        &engine,
        "multi-claim",
        Some("https://example.org/manual-a"),
        None,
        "Re-check source A",
    )?;
    let a2_sup = after_a2
        .records
        .last()
        .ok_or("missing a2")?
        .record
        .supersedes
        .as_deref();
    assert_eq!(a2_sup, Some(manual_a.id.as_str()));
    assert_eq!(count_fresh(&after_a2), 7);
    assert_eq!(after_a2.epistemic.verified_anchors, 7);

    // Explicit --supersedes on a migrated m-mig-* record supersedes ONLY that record
    let first_mig_id = mlist.records[0].record.id.clone();
    let after_exp = append_verif(
        &engine,
        "multi-claim",
        Some("https://sec.gov/filing-1-revised"),
        Some(&first_mig_id),
        "Explicitly supersedes first migrated claim",
    )?;
    let exp_new_id = after_exp
        .records
        .last()
        .ok_or("missing exp")?
        .record
        .id
        .clone();
    let old_mig = after_exp
        .records
        .iter()
        .find(|r| r.record.id == first_mig_id)
        .ok_or("missing first_mig_id")?;
    assert_eq!(
        old_mig.verification_status,
        Some(VerificationStatus::Superseded {
            superseded_by: exp_new_id
        })
    );
    assert_eq!(count_fresh(&after_exp), 7);
    assert_eq!(after_exp.epistemic.verified_anchors, 7);
    Ok(())
}

#[test]
fn move_dry_run_validates_without_touching_disk() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("move-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("mv".into()),
        template: InitTemplate::Software,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("n-move".into()),
        title: "Movable Note".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Body text.\n".into(),
        dry_run: false,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("n-taken".into()),
        title: "Existing Dest".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Occupied.\n".into(),
        dry_run: false,
    }))?;

    // Dry-run to a new nested directory must NOT create parent dirs or move the file
    let Outcome::Write(dry) = engine.execute(Request::Move(MoveRequest {
        kb: None,
        id: "n-move".into(),
        new_rel_path: "archive/nested/n-move.md".into(),
        expect_hash: None,
        dry_run: true,
        force: true,
    }))?
    else {
        return Err("expected Write".into());
    };
    assert!(dry.dry_run);
    assert!(dry.changed);
    assert_eq!(dry.path, "archive/nested/n-move.md");
    assert!(
        dry.diff
            .as_deref()
            .is_some_and(|d| d.contains("--- a/notes/n-move.md")
                && d.contains("+++ b/archive/nested/n-move.md")),
        "unexpected diff: {:?}",
        dry.diff
    );
    assert!(kb_dir.join("notes/n-move.md").is_file());
    assert!(!kb_dir.join("archive").exists());

    // Dry-run still catches destination collision and containment escape
    let dup = engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "n-move".into(),
            new_rel_path: "notes/n-taken.md".into(),
            expect_hash: None,
            dry_run: true,
            force: true,
        }))
        .unwrap_err();
    assert_eq!(dup.code, ErrorCode::DuplicateId);

    let esc = engine
        .execute(Request::Move(MoveRequest {
            kb: None,
            id: "n-move".into(),
            new_rel_path: "../escape.md".into(),
            expect_hash: None,
            dry_run: true,
            force: true,
        }))
        .unwrap_err();
    assert_eq!(esc.code, ErrorCode::InvalidArgument);

    // Real move still succeeds afterwards
    let Outcome::Write(real) = engine.execute(Request::Move(MoveRequest {
        kb: None,
        id: "n-move".into(),
        new_rel_path: "archive/nested/n-move.md".into(),
        expect_hash: None,
        dry_run: false,
        force: true,
    }))?
    else {
        return Err("expected Write".into());
    };
    assert!(!real.dry_run);
    assert!(!kb_dir.join("notes/n-move.md").exists());
    assert!(kb_dir.join("archive/nested/n-move.md").is_file());
    Ok(())
}

#[test]
fn migrate_review_7_and_10_prevalidates_coerced_meta_ids_and_warns_unsafe_paths() -> TestResult {
    let tmp = TempDir::new()?;
    let v1_dir = tmp.path().join("v1-review");
    let out_dir = tmp.path().join("v2-review");
    std::fs::create_dir_all(v1_dir.join("items"))?;

    // Review #10: unsafe default_path, subdirectory, and file_pattern in v1 kb.yaml
    std::fs::write(
        v1_dir.join("kb.yaml"),
        r#"name: review-kb
types:
  item:
    default_path: "../outside/{id}.md"
    subdirectory: "../../escape"
    file_pattern: "..\\bad.md"
"#,
    )?;

    // Valid item establishes `meta_box` as Object (because one item has an Object, another has a scalar)
    std::fs::write(
        v1_dir.join("items/good-item.md"),
        "---\nid: good-item\ntitle: Good Item\ntype: item\nmeta_box:\n  key: val\n---\n\nGood body.\n",
    )?;
    // Review #7: Entry with invalid EntryId (`bad:id/slash`) starts with NO meta_records,
    // then `coerce_mixed_scalars_for_schema` coerces scalar `meta_box: "plain"` into Object
    // and appends a displaced-value MetaRecord! Must be skipped BEFORE write_migrated_kbs, never crash!
    std::fs::write(
        v1_dir.join("items/bad-id.md"),
        "---\nid: \"bad:id/slash\"\ntitle: Bad ID Item\ntype: item\nmeta_box: \"plain\"\n---\n\nBad body.\n",
    )?;

    let engine = Engine::new(tmp.path()).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Migrate(mig) = engine.execute(Request::Migrate(MigrateRequest {
        source: v1_dir,
        out: Some(out_dir.clone()),
        legacy_v1_move: true,
        ..MigrateRequest::default()
    }))?
    else {
        return Err("expected Migrate".into());
    };

    // Review #7 assertions: migration succeeded without mid-write crash; bad entry skipped + warned
    assert_eq!(mig.entries_migrated, 1, "good-item should migrate cleanly");
    assert!(
        mig.skipped.iter().any(|s| s.contains("bad-id.md")),
        "expected bad-id.md in skipped: {:?}",
        mig.skipped
    );
    assert!(
        mig.warnings
            .iter()
            .any(|w| w.contains("bad-id.md") && w.contains("cannot encode meta ledger")),
        "expected meta ledger encoding warning: {:?}",
        mig.warnings
    );
    assert!(out_dir.join("items/good-item.md").is_file());
    assert!(
        out_dir.join("items/bad-id.md").is_file(),
        "skipped file should be preserved untouched in --out"
    );

    // Review #10 assertions: all three unsafe path overrides emitted warnings and fell back to `{id}.md`
    for expected in [
        "rejected unsafe default_path",
        "rejected unsafe subdirectory",
        "rejected unsafe file_pattern",
    ] {
        assert!(
            mig.warnings.iter().any(|w| w.contains(expected)),
            "missing warning '{expected}' in {:?}",
            mig.warnings
        );
    }
    let kb_yaml = std::fs::read_to_string(out_dir.join("kb.yaml"))?;
    assert!(
        kb_yaml.contains("default_path: '{id}.md'")
            || kb_yaml.contains("default_path: \"{id}.md\""),
        "expected safe fallback default_path in kb.yaml:\n{kb_yaml}"
    );
    let _ = json!({}); // keep serde_json import clean if needed
    Ok(())
}
