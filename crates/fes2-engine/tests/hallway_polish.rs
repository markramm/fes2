use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, ErrorCode, InitRequest, InitTemplate, LintRequest,
    MetaAppendRequest, MetaKind, MetaListRequest, MigrateRequest, NeighborsRequest, OrientRequest,
    Outcome, QueueBoardRequest, QueueClaimRequest, QueueReadyRequest, Request, SchemaRequest,
    VerificationStatus,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_verif(
    id: &str,
    target: &str,
    quote: Option<&str>,
    supersedes: Option<&str>,
    note: &str,
) -> MetaAppendRequest {
    MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "verifier".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: quote.map(str::to_owned),
        source_ref: Some("https://example.org/primary".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: supersedes.map(str::to_owned),
        data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
        note: note.into(),
    }
}

#[test]
fn quote_anchor_supersedes_clears_stale_and_meta_list_shows_all_statuses() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("quote-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Init(init_out) = engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("qk".into()),
        template: InitTemplate::Notes,
    }))?
    else {
        return Err("expected Init".into());
    };
    assert!(!init_out.path.contains("/./"));

    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("c-quote".into()),
        title: "Quote claim".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("hypothesis"))]),
        body: "Revenue reached $10M in Q1 2025.\n".into(),
        dry_run: false,
    }))?;

    let Outcome::Meta(m1) = engine.execute(Request::MetaAppend(make_verif(
        "c-quote",
        "quote",
        Some("Revenue reached $10M in Q1 2025."),
        None,
        "Verified Q1 quote",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let Outcome::Entry(before_entry) = engine.execute(Request::Get(fes2_model::GetRequest {
        id: "c-quote".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    let old_id = m1.records[0].record.id.clone();

    // Edit the quoted sentence directly on disk + sync -> marks quote verification Stale
    std::fs::write(
        kb_dir.join(&before_entry.path),
        "---\nid: c-quote\ntitle: Quote claim\ntype: claim\nstatus: hypothesis\n---\n\nRevenue reached $12M in Q1 2025.\n",
    )?;
    engine.execute(Request::Sync {
        kb: None,
        embed: false,
    })?;

    let Outcome::Entry(stale_entry) = engine.execute(Request::Get(fes2_model::GetRequest {
        id: "c-quote".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    assert_eq!(stale_entry.epistemic.state, EpistemicState::Stale);
    assert_eq!(stale_entry.epistemic.stale_anchors, 1);

    // Unknown --supersedes fails with NotFound
    let bad = engine
        .execute(Request::MetaAppend(make_verif(
            "c-quote",
            "quote",
            Some("Revenue reached $12M in Q1 2025."),
            Some("m-nonexistent-0"),
            "Bad supersede",
        )))
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::NotFound);

    // Re-verify with updated quote AND --supersedes old_id
    let Outcome::Meta(m2) = engine.execute(Request::MetaAppend(make_verif(
        "c-quote",
        "quote",
        Some("Revenue reached $12M in Q1 2025."),
        Some(&old_id),
        "Re-verified updated quote",
    )))?
    else {
        return Err("expected Meta".into());
    };
    assert_eq!(m2.epistemic.state, EpistemicState::Verified);
    assert_eq!(m2.epistemic.stale_anchors, 0);
    assert_eq!(m2.epistemic.verified_anchors, 1);
    let new_id = m2.records[1].record.id.clone();
    assert_eq!(
        m2.records[0].verification_status,
        Some(VerificationStatus::Superseded {
            superseded_by: new_id.clone()
        })
    );
    assert_eq!(
        m2.records[1].verification_status,
        Some(VerificationStatus::Fresh)
    );
    Ok(())
}

#[test]
fn meta_list_exposes_verification_status_on_multiple_entry_records() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("meta-multi-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("mm".into()),
        template: InitTemplate::Notes,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("c-multi".into()),
        title: "Multi verif".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("hypothesis"))]),
        body: "Body.\n".into(),
        dry_run: false,
    }))?;
    engine.execute(Request::MetaAppend(make_verif(
        "c-multi",
        "entry",
        None,
        None,
        "First entry check",
    )))?;
    let mut second_entry = make_verif("c-multi", "entry", None, None, "Second entry check");
    second_entry.verdict = Some("unconfirmed".into());
    engine.execute(Request::MetaAppend(second_entry))?;
    let Outcome::Meta(mlist) = engine.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: "c-multi".into(),
        kind: Some(MetaKind::Verification),
    }))?
    else {
        return Err("expected MetaList".into());
    };
    assert_eq!(mlist.records.len(), 2);
    assert_eq!(
        mlist.records[0].verification_status,
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(
        mlist.records[1].verification_status,
        Some(VerificationStatus::Fresh)
    );
    Ok(())
}

#[test]
fn neighbors_provenance_and_lint_rule_validation_and_truncated() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("nl-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("nl".into()),
        template: InitTemplate::Notes,
    }))?;

    for (id, deps) in [
        ("leaf", vec!["missing-1", "missing-2"]),
        ("mid", vec!["leaf"]),
        ("root", vec!["mid"]),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some(id.into()),
            title: id.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("depends_on".into(), json!(deps))]),
            body: "Body.".into(),
            dry_run: false,
        }))?;
    }

    let Outcome::Neighbors(nbrs) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: None,
        id: "root".into(),
        depth: Some(2),
        direction: Some("out".into()),
        relations: vec!["depends_on".into()],
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let e_mid = nbrs
        .edges
        .iter()
        .find(|e| e.id == "mid")
        .ok_or("missing mid")?;
    let e_leaf = nbrs
        .edges
        .iter()
        .find(|e| e.id == "leaf")
        .ok_or("missing leaf")?;
    assert_eq!(e_mid.hop, 1);
    assert_eq!(e_mid.via, None);
    assert_eq!(e_leaf.hop, 2);
    assert_eq!(e_leaf.via.as_deref(), Some("nl:mid"));

    // Invalid lint rule fails with INVALID_ARGUMENT + did_you_mean
    let err = engine
        .execute(Request::Lint(LintRequest {
            rules: vec!["nonexistent_rule".into()],
            ..Default::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(err.did_you_mean().iter().any(|r| r == "broken_link"));

    // Limit sets truncated = true when findings exceed limit
    let Outcome::Lint(lim_lint) = engine.execute(Request::Lint(LintRequest {
        rules: vec!["broken_link".into()],
        limit: Some(1),
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(lim_lint.error_count, 2);
    assert_eq!(lim_lint.findings.len(), 1);
    assert!(lim_lint.truncated);
    Ok(())
}

#[test]
fn queue_board_dedup_blockers_orient_newlines_and_schema_details() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sw-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("sw".into()),
        template: InitTemplate::Software,
    }))?;

    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".into(),
        id: Some("t-1".into()),
        title: "First task".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("kind".into(), json!("feature")),
        ]),
        body: "Line one paragraph.\n\n- Bullet A words here\n- Bullet B more words here\n".into(),
        dry_run: false,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".into(),
        id: Some("t-2".into()),
        title: "Blocked by depends_on".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("kind".into(), json!("feature")),
            ("depends_on".into(), json!(["t-1"])),
        ]),
        body: "Depends on t-1.".into(),
        dry_run: false,
    }))?;

    engine.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-1".into(),
        worker_id: "w-1".into(),
        run_id: None,
        ttl_secs: Some(600),
        durable: false,
    }))?;

    let Outcome::QueueBoard(board) =
        engine.execute(Request::QueueBoard(QueueBoardRequest::default()))?
    else {
        return Err("expected QueueBoard".into());
    };
    assert_eq!(board.ready_count, 0);
    assert!(!board.lanes.contains_key("in_progress"));
    assert_eq!(board.lanes["In Progress"].len(), 1);
    assert_eq!(board.lanes["In Progress"][0].id, "t-1");
    assert_eq!(board.lanes["Ready"].len(), 1);
    assert_eq!(board.lanes["Ready"][0].id, "t-2");
    assert_eq!(board.lanes["Ready"][0].depends_on, vec!["t-1"]);
    assert!(board.lanes["Ready"][0].blocked);

    let Outcome::QueueReady(ready) = engine.execute(Request::QueueReady(QueueReadyRequest {
        limit: 10,
        ..QueueReadyRequest::default()
    }))?
    else {
        return Err("expected QueueReady".into());
    };
    assert_eq!(ready.total_ready, 0);

    // Orient with budget preserves Markdown newlines
    let Outcome::Orient(or_out) = engine.execute(Request::Orient(OrientRequest {
        kb: None,
        profile: None,
        id: Some("t-1".into()),
        budget_words: Some(15),
        claim_worker: None,
        claim_ttl_secs: None,
        claim_durable: false,
        cold_copy: false,
        strip_sections: Vec::new(),
        from_index: false,
    }))?
    else {
        return Err("expected Orient".into());
    };
    let focal = or_out.focal_entry.ok_or("missing focal_entry")?;
    assert!(focal.body_truncated);
    assert!(
        focal.body.contains('\n'),
        "expected preserved newlines in truncated body: {:?}",
        focal.body
    );

    // Schema exposes state_machine transitions + orient_profile_details
    let Outcome::Schema(schema) = engine.execute(Request::Schema(SchemaRequest::default()))? else {
        return Err("expected Schema".into());
    };
    let b_type = &schema.kbs[0].types["backlog_item"];
    assert!(b_type
        .state_machine
        .as_ref()
        .is_some_and(|sm| !sm.transitions.is_empty()));
    assert!(!schema.kbs[0].orient_profile_details.is_empty());
    Ok(())
}

#[test]
fn migrate_coerces_mixed_scalars_for_inferred_text_fields() -> TestResult {
    let tmp = TempDir::new()?;
    let v1_dir = tmp.path().join("v1-mixed");
    let out_dir = tmp.path().join("v2-out");
    std::fs::create_dir_all(v1_dir.join("actors"))?;
    std::fs::write(
        v1_dir.join("kb.yaml"),
        "name: mixed-kb\ndescription: Mixed scalars\n",
    )?;
    std::fs::write(
        v1_dir.join("actors/a-int.md"),
        "---\nid: a-int\ntitle: Int Era\ntype: actor\nera: 2025\nanswers: Q1\nverification: source-verified\nsources:\n  - title: Primary Doc\n    url: https://sec.gov/doc1\n    tier: 1A\n---\n\nBody int.\n",
    )?;
    std::fs::write(
        v1_dir.join("actors/a-str.md"),
        "---\nid: a-str\ntitle: Str Era\ntype: actor\nera: 2025-q1\nanswers: [Q1, Q2]\n---\n\nBody str.\n",
    )?;

    let engine = Engine::new(tmp.path()).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Migrate(mig) = engine.execute(Request::Migrate(MigrateRequest {
        source: v1_dir,
        out: Some(out_dir.clone()),
        in_place: false,
        force: false,
        dry_run: false,
        max_entries: None,
        kb_name: None,
        pin_ids: false,
        legacy_v1_move: true,
        ..MigrateRequest::default()
    }))?
    else {
        return Err("expected Migrate".into());
    };
    assert_eq!(mig.entries_migrated, 2);

    let out_engine = Engine::new(&out_dir).with_cache_dir(tmp.path().join("cache2"));
    let Outcome::Lint(lint) = out_engine.execute(Request::Lint(LintRequest {
        rules: vec!["schema_validation".into()],
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(
        lint.error_count, 0,
        "unexpected schema_validation findings: {:?}",
        lint.findings
    );

    let Outcome::Entry(ent) = out_engine.execute(Request::Get(fes2_model::GetRequest {
        id: "a-int".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    assert_eq!(ent.fields.get("era"), Some(&json!("2025")));
    assert_eq!(ent.fields.get("answers"), Some(&json!(["Q1"])));
    assert_eq!(ent.epistemic.state, EpistemicState::Verified);
    Ok(())
}
