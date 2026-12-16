use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, EpistemicState, InitRequest, InitTemplate, LintRequest, MetaAppendRequest,
    MetaKind, NeighborsRequest, Outcome, PatchOp, PatchRequest, Request, VerificationStatus,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_verif_req(id: &str, target: &str, quote: Option<&str>, note: &str) -> MetaAppendRequest {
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
        supersedes: None,
        data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
        note: note.into(),
    }
}

#[test]
fn reverifying_stale_anchor_supersedes_old_verification_and_clears_stale() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("ep-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("ep".into()),
        template: InitTemplate::Notes,
    }))?;

    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "claim".into(),
        id: Some("c1".into()),
        title: "Rate claim".into(),
        summary: Some("Initial summary".into()),
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("hypothesis"))]),
        body: "Rate is 4.25%. ^b1\n\nSecond anchor stays unchanged. ^b2\n".into(),
        dry_run: false,
    }))?;

    // Verify ^b1 and ^b2
    let Outcome::Meta(m1) = engine.execute(Request::MetaAppend(make_verif_req(
        "c1",
        "^b1",
        None,
        "First check b1",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let first_b1_id = m1.records[0].record.id.clone();

    engine.execute(Request::MetaAppend(make_verif_req(
        "c1",
        "^b2",
        None,
        "First check b2",
    )))?;

    // Patch ^b1 -> becomes Stale
    engine.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "c1".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::ReplaceBlock {
            block_id: "b1".into(),
            content: "Rate is 4.50%.".into(),
        }],
        dry_run: false,
    }))?;

    let Outcome::Entry(stale_get) = engine.execute(Request::Get(fes2_model::GetRequest {
        id: "c1".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    assert_eq!(stale_get.epistemic.state, EpistemicState::Stale);
    assert_eq!(stale_get.epistemic.stale_anchors, 1);
    assert_eq!(stale_get.epistemic.verified_anchors, 1);

    // Re-verify ^b1 -> must supersede first_b1_id and immediately clear stale -> verified
    let Outcome::Meta(m2) = engine.execute(Request::MetaAppend(make_verif_req(
        "c1",
        "^b1",
        None,
        "Re-verified after rate change",
    )))?
    else {
        return Err("expected Meta".into());
    };
    let latest_b1 = m2.records.last().ok_or("missing latest record")?;
    assert_eq!(
        latest_b1.record.supersedes.as_deref(),
        Some(first_b1_id.as_str())
    );
    assert_eq!(m2.epistemic.state, EpistemicState::Verified);
    assert_eq!(m2.epistemic.stale_anchors, 0);
    assert_eq!(m2.epistemic.verified_anchors, 2);

    // Dry-run patch on unrelated field must not resurrect superseded stale status
    let Outcome::Write(dry) = engine.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "c1".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::Set {
            field: "tags".into(),
            value: json!(["updated"]),
        }],
        dry_run: true,
    }))?
    else {
        return Err("expected Write".into());
    };
    assert_eq!(dry.epistemic_state, EpistemicState::Verified);

    // Superseded record should not carry Stale verification_status in meta list
    let stale_statuses = m2
        .records
        .iter()
        .filter(|r| {
            matches!(
                r.verification_status,
                Some(VerificationStatus::Stale { .. })
            )
        })
        .count();
    assert_eq!(stale_statuses, 0);
    Ok(())
}

#[test]
fn neighbors_supports_depth_direction_relations_limit_and_dedup() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("graph-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("g".into()),
        template: InitTemplate::Notes,
    }))?;

    // a --depends_on--> b --depends_on--> c
    // a has repeated [[b]] wikilinks and incoming supports from d
    for (id, fields, body) in [
        ("c", BTreeMap::new(), "Leaf C."),
        (
            "b",
            BTreeMap::from([("depends_on".into(), json!(["c"]))]),
            "Middle B.",
        ),
        (
            "a",
            BTreeMap::from([("depends_on".into(), json!(["b"]))]),
            "Root A mentions [[b]] and [[b]] again.",
        ),
        (
            "d",
            BTreeMap::from([("supports".into(), json!(["a"]))]),
            "Supporter D.",
        ),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some(id.into()),
            title: format!("Node {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: body.into(),
            dry_run: false,
        }))?;
    }

    // Default depth 1 deduplicates repeated [[b]]
    let Outcome::Neighbors(n1) = engine.execute(Request::Neighbors(NeighborsRequest {
        id: "a".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let b_wikilinks = n1
        .edges
        .iter()
        .filter(|e| e.id == "b" && e.relation == "wikilink")
        .count();
    assert_eq!(b_wikilinks, 1);
    assert_eq!(n1.edges.len(), 3); // out depends_on b, out wikilink b, in supported_by d

    // Direction "out" hides incoming d
    let Outcome::Neighbors(n_out) = engine.execute(Request::Neighbors(NeighborsRequest {
        id: "a".into(),
        direction: Some("out".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    assert!(n_out.edges.iter().all(|e| e.direction == "outgoing"));
    assert_eq!(n_out.edges.len(), 2);

    // Direction "in" shows only incoming d
    let Outcome::Neighbors(n_in) = engine.execute(Request::Neighbors(NeighborsRequest {
        id: "a".into(),
        direction: Some("in".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    assert!(n_in.edges.iter().all(|e| e.direction == "incoming"));
    assert_eq!(n_in.edges.len(), 1);
    assert_eq!(n_in.edges[0].id, "d");

    // Depth 2 + relations=["depends_on"] + direction="out" reaches c via b
    let Outcome::Neighbors(n_d2) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: None,
        id: "a".into(),
        depth: Some(2),
        direction: Some("out".into()),
        relations: vec!["depends_on".into()],
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let ids_d2: Vec<&str> = n_d2.edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids_d2, vec!["b", "c"]);

    // Limit caps returned edges
    let Outcome::Neighbors(n_lim) = engine.execute(Request::Neighbors(NeighborsRequest {
        id: "a".into(),
        depth: Some(2),
        limit: Some(1),
        ..Default::default()
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    assert_eq!(n_lim.edges.len(), 1);
    Ok(())
}

#[test]
fn neighbors_handles_cycles_and_incoming_multihop() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("cycle-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("cyc".into()),
        template: InitTemplate::Notes,
    }))?;

    for (id, deps) in [
        ("c", vec!["a"]),
        ("b", vec!["c"]),
        ("a", vec!["b"]),
        ("d", vec![]),
    ] {
        let mut fields = BTreeMap::new();
        if !deps.is_empty() {
            fields.insert("depends_on".into(), json!(deps));
        }
        engine.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "note".into(),
            id: Some(id.into()),
            title: format!("Node {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: format!("Body {id}."),
            dry_run: false,
        }))?;
    }

    let Outcome::Neighbors(n_cycle) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: None,
        id: "a".into(),
        depth: Some(5),
        direction: Some("out".into()),
        relations: vec!["depends_on".into()],
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let cycle_ids: Vec<&str> = n_cycle.edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(cycle_ids, vec!["b", "c"]);

    let Outcome::Neighbors(n_in_d2) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: None,
        id: "c".into(),
        depth: Some(2),
        direction: Some("in".into()),
        relations: vec!["depends_on".into()],
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let in_ids: Vec<&str> = n_in_d2.edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(in_ids, vec!["b", "a"]);
    Ok(())
}

#[test]
fn path_qualified_wikilinks_cross_kb_ref_list_and_text_relations() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let entities_dir = root.join("entities");
    let notes_dir = root.join("notes");
    std::fs::create_dir_all(entities_dir.join("people"))?;
    std::fs::create_dir_all(notes_dir.join("sub"))?;

    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\nentities = \"entities\"\nnotes = \"notes\"\n",
    )?;
    std::fs::write(
        entities_dir.join("kb.yaml"),
        "version: 2\nname: entities\ntypes:\n  person:\n    fields: {}\n  org:\n    fields: {}\n",
    )?;
    std::fs::write(
        notes_dir.join("kb.yaml"),
        concat!(
            "version: 2\nname: notes\n",
            "relations:\n",
            "  cites_entity: { inverse: cited_by }\n",
            "  related_text: { inverse: related_from }\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      cites_entity: { type: ref_list, target_types: [\"entities:person\", note], inverse: cited_by }\n",
            "      related_text: { type: text }\n",
        ),
    )?;

    std::fs::write(
        entities_dir.join("people/alice.md"),
        "---\nid: alice\ntitle: Alice\ntype: person\n---\nPerson.\n",
    )?;
    std::fs::write(
        entities_dir.join("acme.md"),
        "---\nid: acme\ntitle: Acme\ntype: org\n---\nOrg.\n",
    )?;
    std::fs::write(
        notes_dir.join("sub/target-note.md"),
        "---\nid: target-note\ntitle: Target\ntype: note\n---\nTarget body.\n",
    )?;
    std::fs::write(
        notes_dir.join("good-note.md"),
        "---\nid: good-note\ntitle: Good\ntype: note\ncites_entity: [\"entities:alice\"]\nrelated_text: \"This prose should not be a link\"\n---\nSee [[sub/target-note]] and [[entities:people/alice]].\n",
    )?;

    let engine = Engine::new(root).with_cache_dir(tmp.path().join("cache"));
    let Outcome::Lint(lint_good) = engine.execute(Request::Lint(LintRequest {
        kb: Some("notes".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(
        lint_good.error_count, 0,
        "unexpected lint findings: {:?}",
        lint_good.findings
    );

    // Ensure non-relation text field did not emit an edge
    let Outcome::Neighbors(good_nbrs) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: Some("notes".into()),
        id: "good-note".into(),
        direction: Some("out".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    assert!(!good_nbrs.edges.iter().any(|e| e.relation == "related_text"));
    assert!(good_nbrs
        .edges
        .iter()
        .any(|e| e.relation == "wikilink" && e.id == "target-note" && e.resolved));

    // Cross-KB ref_list pointing to wrong target_type (entities:org instead of entities:person) must fail schema_validation
    std::fs::write(
        notes_dir.join("bad-ref.md"),
        "---\nid: bad-ref\ntitle: Bad Ref\ntype: note\ncites_entity: [\"entities:acme\"]\n---\nBody.\n",
    )?;
    let Outcome::Lint(lint_bad) = engine.execute(Request::Lint(LintRequest {
        kb: Some("notes".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert!(
        lint_bad
            .findings
            .iter()
            .any(|f| f.id.as_deref() == Some("bad-ref") && f.rule == "schema_validation"),
        "expected schema_validation error on bad cross-KB target_type, got: {:?}",
        lint_bad.findings
    );
    Ok(())
}

#[test]
fn lint_supports_rules_min_severity_limit_and_permissive() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("lint-kb");
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    engine.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("lk".into()),
        template: InitTemplate::Notes,
    }))?;

    // Entry 1: undeclared v1 fields + status=verified (warning) + broken link (error)
    std::fs::write(
        kb_dir.join("v1-entry.md"),
        "---\nid: v1-entry\ntitle: V1\ntype: claim\nstatus: verified\nextra_v1_field: legacy\ndepends_on: [missing-dep]\n---\nBody.\n",
    )?;
    // Entry 2: broken link only
    std::fs::write(
        kb_dir.join("link-only.md"),
        "---\nid: link-only\ntitle: Link Only\ntype: note\ndepends_on: [missing-2]\n---\nBody.\n",
    )?;

    // Strict lint sees schema_validation + broken_link + status_epistemic_mismatch + compromised_premise
    let Outcome::Lint(strict) = engine.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert!(strict
        .findings
        .iter()
        .any(|f| f.rule == "schema_validation"));
    assert!(strict.findings.iter().any(|f| f.rule == "broken_link"));
    assert!(strict.warning_count > 0);

    // Permissive suppresses undeclared-field schema_validation noise
    let Outcome::Lint(perm) = engine.execute(Request::Lint(LintRequest {
        permissive: true,
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert!(!perm.findings.iter().any(|f| f.rule == "schema_validation"));
    assert!(perm.findings.iter().any(|f| f.rule == "broken_link"));

    // Permissive still catches invalid declared select options
    std::fs::write(
        kb_dir.join("bad-select.md"),
        "---\nid: bad-select\ntitle: Bad Select\ntype: claim\nstatus: bogus_status\nextra_v1: 1\n---\nBody.\n",
    )?;
    let Outcome::Lint(perm_bad) = engine.execute(Request::Lint(LintRequest {
        permissive: true,
        rules: vec!["schema_validation".into()],
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(perm_bad.findings.len(), 1);
    assert_eq!(perm_bad.findings[0].id.as_deref(), Some("bad-select"));
    assert!(!perm_bad.findings[0].message.contains("undeclared field"));
    std::fs::remove_file(kb_dir.join("bad-select.md"))?;

    // min_severity="error" hides warnings
    let Outcome::Lint(errors_only) = engine.execute(Request::Lint(LintRequest {
        min_severity: Some("error".into()),
        permissive: true,
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(errors_only.warning_count, 0);
    assert_eq!(errors_only.error_count, 2);
    assert_eq!(errors_only.findings.len(), 2);

    // rules filter + limit
    let Outcome::Lint(limited) = engine.execute(Request::Lint(LintRequest {
        rules: vec!["broken_link".into()],
        min_severity: Some("error".into()),
        limit: Some(1),
        permissive: true,
        ..Default::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(limited.findings.len(), 1);
    assert_eq!(limited.findings[0].rule, "broken_link");
    assert_eq!(limited.error_count, 2);
    Ok(())
}
