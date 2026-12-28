use chrono::Utc;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EntryId, ErrorCode, InitRequest, InitTemplate, MetaAppendRequest, MetaKind,
    MetaListRequest, MetaRecord, OrientRequest, Outcome, QueryRequest, Request, VerificationStatus,
};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry_lenient};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn make_source_hash_verif(id: &str, hash: &str, note: &str) -> MetaAppendRequest {
    MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "reviewer".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([("source_hash".into(), json!(hash))]),
        note: note.into(),
    }
}

fn init_claim_kb(tmp: &TempDir, name: &str) -> TestResult<(std::path::PathBuf, Engine)> {
    let kb_dir = tmp.path().join(name);
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some(name.into()),
        template: InitTemplate::Notes,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("c-nosrc".into()),
        title: "No Source Ref".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Alpha sentence.\n\nBeta sentence.\n".into(),
        dry_run: false,
    }))?;
    Ok((kb_dir, engine))
}

#[test]
fn entry_verifs_without_source_ref_auto_supersede_despite_different_notes() -> TestResult {
    let tmp = TempDir::new()?;
    let (_kb_dir, engine) = init_claim_kb(&tmp, "nosrc-kb")?;

    let Outcome::Meta(m1) = engine.execute(Request::MetaAppend(make_source_hash_verif(
        "c-nosrc",
        "sha256:1111111111111111",
        "First note text",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let id1 = m1.records[0].record.id.clone();
    assert_eq!(m1.epistemic.verified_anchors, 1);

    let Outcome::Meta(m2) = engine.execute(Request::MetaAppend(make_source_hash_verif(
        "c-nosrc",
        "sha256:2222222222222222",
        "Completely different second note",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let id2 = m2.records[1].record.id.clone();
    assert_eq!(
        m2.records[1].record.supersedes.as_deref(),
        Some(id1.as_str())
    );
    assert_eq!(
        m2.records[0].verification_status,
        Some(VerificationStatus::Superseded { superseded_by: id2 })
    );
    assert_eq!(
        m2.records[1].verification_status,
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(m2.epistemic.verified_anchors, 1);
    Ok(())
}

#[test]
fn migrated_and_quote_value_hash_verifs_align_meta_list_with_epistemic() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, engine) = init_claim_kb(&tmp, "align-kb")?;
    let entry_path = kb_dir.join("claims/c-nosrc.md");
    let raw_entry = std::fs::read_to_string(&entry_path)?;
    let parsed = parse_entry_lenient(&raw_entry, "c-nosrc")?;
    let entry_hash = compute_target_hash(&parsed, &fes2_model::MetaAnchorTarget::Entry, None)?;

    let make_raw = |rec_id: &str, author: &str, target: &str, vh: &str, note: &str| MetaRecord {
        id: rec_id.into(),
        ts: Utc::now(),
        author: author.into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        value_hash: Some(vh.into()),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://example.org/primary".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.into(),
    };
    let eid = EntryId::parse_lenient("c-nosrc")?;
    let meta_path = kb_dir.join(".kb/meta").join(eid.encoded_meta_filename());
    let mut lines = String::new();
    for rec in [
        make_raw(
            "m-mig-0001",
            "fes-migrate",
            "entry",
            &entry_hash,
            "Migrated fresh",
        ),
        make_raw(
            "m-mig-0002",
            "fes-migrate",
            "entry",
            "blake3:stalehash",
            "Migrated stale",
        ),
        make_raw("m-q-1", "alice", "quote", "blake3:qh1", "Quote hash 1 old"),
        make_raw("m-q-2", "bob", "quote", "blake3:qh1", "Quote hash 1 newer"),
        make_raw(
            "m-q-3",
            "carol",
            "quote",
            "blake3:qh2",
            "Quote hash 2 distinct",
        ),
    ] {
        lines.push_str(&encode_meta_jsonl_line(&rec)?);
    }
    std::fs::write(&meta_path, lines)?;
    engine.execute(Request::Sync {
        kb: None,
        embed: false,
    })?;

    let Outcome::Meta(mlist) = engine.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: "c-nosrc".into(),
        kind: Some(MetaKind::Verification),
        stale_only: false,
    }))?
    else {
        return Err("expected MetaList".into());
    };
    let fresh_cnt = mlist
        .records
        .iter()
        .filter(|r| r.verification_status == Some(VerificationStatus::Fresh))
        .count();
    let stale_cnt = mlist
        .records
        .iter()
        .filter(|r| {
            matches!(
                r.verification_status,
                Some(VerificationStatus::Stale { .. })
            )
        })
        .count();
    assert_eq!(fresh_cnt, 1, "only m-mig-0001 matches current entry hash");
    assert_eq!(
        stale_cnt, 3,
        "m-mig-0002 + active m-q-2 + active m-q-3 are stale"
    );
    assert_eq!(
        mlist.records[2].verification_status,
        Some(VerificationStatus::Superseded {
            superseded_by: "m-q-2".into()
        })
    );
    assert_eq!(mlist.epistemic.verified_anchors, fresh_cnt);
    assert_eq!(mlist.epistemic.stale_anchors, stale_cnt);
    Ok(())
}

#[test]
fn cold_copy_strips_commented_headings_and_handles_backticks_and_unclosed_comments() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("cold-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("ckb".into()),
        template: InitTemplate::Notes,
    }))?;

    let body = concat!(
        "<!--\n## Work Log\n-->\n\n",
        "Prose right after commented heading MUST survive.\n\n",
        "## Work Log <!-- internal -->\n\n",
        "- Secret log item that MUST be stripped.\n\n",
        "## Real Prose\n\n",
        "Inline code `<!-- literal -->` and `` `<!-- double -->` `` survive, <!-- real comment --> gone.\n\n",
        "Trailing text with <!-- unclosed comment starts here\n\n",
        "```markdown\n## Work Log\n<!-- inside fence -->\n```\n\n",
        "Final paragraph after unclosed comment MUST survive.\n",
    );
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "note".into(),
        id: Some("cold-edge".into()),
        title: "Cold Edge Cases".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: body.into(),
        dry_run: false,
    }))?;

    let Outcome::Orient(out) = engine.execute(Request::Orient(OrientRequest {
        id: Some("cold-edge".into()),
        cold_copy: true,
        ..OrientRequest::default()
    }))?
    else {
        return Err("expected Orient".into());
    };
    let fb = &out.focal_entry.ok_or("missing focal")?.body;

    assert!(
        fb.contains("Prose right after commented heading MUST survive."),
        "{fb}"
    );
    assert!(
        !fb.contains("Secret log item"),
        "commented Work Log heading leaked:\n{fb}"
    );
    assert!(
        !fb.contains("real comment"),
        "inline HTML comment leaked:\n{fb}"
    );
    assert!(
        fb.contains("`<!-- literal -->`"),
        "single backtick span stripped:\n{fb}"
    );
    assert!(
        fb.contains("`` `<!-- double -->` ``"),
        "double backtick span stripped:\n{fb}"
    );
    assert!(fb.contains("<!-- unclosed comment starts here"), "{fb}");
    assert!(
        fb.contains("<!-- inside fence -->"),
        "fence broken by unclosed comment:\n{fb}"
    );
    assert!(
        fb.contains("## Work Log"),
        "fenced Work Log heading stripped:\n{fb}"
    );
    assert!(
        fb.contains("Final paragraph after unclosed comment MUST survive."),
        "{fb}"
    );
    Ok(())
}

#[test]
fn orient_budget_evicts_oversized_soft_pinned_before_priority_meta_or_short_body() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("budget-kb");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: bkb
types:
  draft:
    state_machine:
      field: workflow_stage
      initial: drafting
      states: [drafting, review, done]
    fields:
      workflow_stage: { type: text }
      status: { type: text }
      huge_notes: { type: text }
      small_flag: { type: text }
orient_profiles:
  tight-review:
    budget_words: 80
    priority_kinds: [verification]
    sections:
      - name: focal
        source: entry
        id: "{id}"
        keep: [id, title, status, workflow_stage, small_flag, huge_notes]
        meta_tail: { verification: 3, comment: 3 }
"#,
    )?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let huge_blob = (0..90)
        .map(|i| format!("note{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "draft".into(),
        id: Some("d-budget".into()),
        title: "Budget Draft".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("workflow_stage".into(), json!("review")),
            ("status".into(), json!("active")),
            ("small_flag".into(), json!("ok")),
            ("huge_notes".into(), json!(huge_blob)),
        ]),
        body: "Short twenty word prose body that must remain completely intact when oversized soft pinned fields get evicted first cleanly.".into(),
        dry_run: false,
    }))?;
    engine.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "d-budget".into(),
        author: "checker".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        source_ref: Some("https://example.org/filing".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Priority verification must survive".into(),
    }))?;

    let Outcome::Orient(out) = engine.execute(Request::Orient(OrientRequest {
        profile: Some("tight-review".into()),
        id: Some("d-budget".into()),
        ..OrientRequest::default()
    }))?
    else {
        return Err("expected Orient".into());
    };
    let focal = out.focal_entry.ok_or("missing focal")?;

    assert!(
        !focal.fields.contains_key("huge_notes"),
        "oversized soft_pinned field should be evicted"
    );
    assert_eq!(focal.fields.get("workflow_stage"), Some(&json!("review")));
    assert_eq!(focal.fields.get("status"), Some(&json!("active")));
    assert_eq!(focal.fields.get("small_flag"), Some(&json!("ok")));
    assert!(!focal.body_truncated, "short body must not be truncated");
    assert_eq!(
        focal.meta_tail.len(),
        1,
        "priority verification must not be wiped"
    );
    assert_eq!(focal.meta_tail[0].record.kind, MetaKind::Verification);
    assert!(out.left_out.iter().any(|l| l.reason.contains("huge_notes")));

    // Low #2: whitespace-only group_by with limit: 0 is also rejected
    let bad_q = engine
        .execute(Request::Query(QueryRequest {
            limit: 0,
            facets_only: false,
            group_by: Some("   ".into()),
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(bad_q.code, ErrorCode::InvalidArgument);
    Ok(())
}
