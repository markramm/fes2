use fes2_engine::Engine;
use fes2_model::{
    BrokenLinkClassification, CreateRequest, EpistemicState, GetRequest, LintRequest,
    MetaAppendRequest, MetaKind, NeighborsRequest, Outcome, PatchOp, PatchRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const EDITORIAL_KB_YAML: &str = r#"version: 2
name: editorial
relations:
  owner_ref.lead: { inverse: leads_pitch }
  schedule.parent: { inverse: child_schedules, topology: tree, parent: dst }
  checks.prereq: { inverse: unlocks_check, topology: dag, epistemic_role: depends_on }
  audit.passes.approver: { inverse: approved_pitches }
types:
  person:
    default_path: "people/{id}.md"
    fields:
      role: { type: text }
  pitch:
    default_path: "pitches/{id}.md"
    fields:
      notes: { type: text }
      owner_ref:
        type: object
        properties:
          lead: { type: ref, target_types: [person] }
          reviewers: { type: ref_list, target_types: [person] }
      schedule:
        type: object
        properties:
          parent: { type: ref_list, target_types: [pitch] }
      checks:
        type: list
        items:
          type: object
          properties:
            pass: { type: text, required: true }
            reviewer: { type: ref, target_types: [person] }
            prereq: { type: ref_list, target_types: [pitch] }
            evidence: { type: ref_list, target_types: [person, "sources:doc"] }
      audit:
        type: object
        properties:
          passes:
            type: list
            items:
              type: object
              properties:
                approver: { type: ref, target_types: [person] }
                source_docs: { type: ref_list, target_types: ["sources:doc"] }
"#;

const SOURCES_KB_YAML: &str = r#"version: 2
name: sources
types:
  doc:
    default_path: "docs/{id}.md"
    fields:
      url: { type: text }
"#;

fn setup_workspace() -> TestResult<(TempDir, Engine)> {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let ed_dir = ws.join("editorial");
    let src_dir = ws.join("sources");
    std::fs::create_dir_all(ed_dir.join("people"))?;
    std::fs::create_dir_all(ed_dir.join("pitches"))?;
    std::fs::create_dir_all(src_dir.join("docs"))?;
    std::fs::write(ed_dir.join("kb.yaml"), EDITORIAL_KB_YAML)?;
    std::fs::write(src_dir.join("kb.yaml"), SOURCES_KB_YAML)?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"newsroom\"\n[kbs]\neditorial = \"editorial\"\nsources = \"sources\"\n",
    )?;
    let engine = Engine::new(&ws).with_cache_dir(tmp.path().join("cache"));

    create_entry(
        &engine,
        "editorial",
        "person",
        "alice",
        BTreeMap::from([("role".into(), json!("editor"))]),
    )?;
    create_entry(
        &engine,
        "editorial",
        "person",
        "bob",
        BTreeMap::from([("role".into(), json!("checker"))]),
    )?;
    create_entry(
        &engine,
        "sources",
        "doc",
        "doc-1",
        BTreeMap::from([("url".into(), json!("https://example.org/doc-1"))]),
    )?;
    Ok((tmp, engine))
}

fn create_entry(
    engine: &Engine,
    kb: &str,
    entry_type: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> TestResult {
    engine.execute(Request::Create(CreateRequest {
        kb: Some(kb.into()),
        entry_type: entry_type.into(),
        id: Some(id.into()),
        title: id.into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "Body.".into(),
        dry_run: false,
    }))?;
    Ok(())
}

#[test]
fn nested_refs_traverse_outgoing_and_incoming_neighbors_across_kbs() -> TestResult {
    let (_tmp, engine) = setup_workspace()?;

    create_entry(
        &engine,
        "editorial",
        "pitch",
        "pitch-good",
        BTreeMap::from([
            (
                "owner_ref".into(),
                json!({"lead": "alice", "reviewers": ["bob"]}),
            ),
            (
                "checks".into(),
                json!([{"pass": "fact_check", "reviewer": "bob", "evidence": ["alice", "sources:doc-1"]}]),
            ),
            (
                "audit".into(),
                json!({"passes": [{"approver": "alice", "source_docs": ["sources:doc-1"]}]}),
            ),
        ]),
    )?;

    let Outcome::Lint(clean) = engine.execute(Request::Lint(LintRequest {
        rules: vec!["broken_link".into(), "schema_validation".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(clean.error_count, 0, "findings: {:?}", clean.findings);

    let Outcome::Neighbors(out_nb) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: Some("editorial".into()),
        id: "pitch-good".into(),
        depth: Some(1),
        direction: Some("out".into()),
        relations: Vec::new(),
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let out_pairs: Vec<(&str, &str, &str)> = out_nb
        .edges
        .iter()
        .map(|e| (e.relation.as_str(), e.kb.as_str(), e.id.as_str()))
        .collect();
    assert!(out_pairs.contains(&("owner_ref.lead", "editorial", "alice")));
    assert!(out_pairs.contains(&("owner_ref.reviewers", "editorial", "bob")));
    assert!(out_pairs.contains(&("checks.reviewer", "editorial", "bob")));
    assert!(out_pairs.contains(&("checks.evidence", "sources", "doc-1")));
    assert!(out_pairs.contains(&("audit.passes.approver", "editorial", "alice")));
    assert!(out_pairs.contains(&("audit.passes.source_docs", "sources", "doc-1")));
    assert!(out_nb.edges.iter().all(|e| e.resolved));

    let Outcome::Neighbors(doc_in) = engine.execute(Request::Neighbors(NeighborsRequest {
        kb: Some("sources".into()),
        id: "doc-1".into(),
        depth: Some(1),
        direction: Some("in".into()),
        relations: Vec::new(),
        limit: None,
    }))?
    else {
        return Err("expected Neighbors".into());
    };
    let in_rels: Vec<&str> = doc_in.edges.iter().map(|e| e.relation.as_str()).collect();
    assert!(in_rels.contains(&"checks.evidence_from"), "{in_rels:?}");
    assert!(
        in_rels.contains(&"audit.passes.source_docs_from"),
        "{in_rels:?}"
    );
    Ok(())
}

#[test]
fn nested_refs_broken_link_lint_classifies_missing_and_unqualified_cross_kb() -> TestResult {
    let (_tmp, engine) = setup_workspace()?;

    create_entry(
        &engine,
        "editorial",
        "pitch",
        "pitch-broken",
        BTreeMap::from([
            ("notes".into(), json!("doc-1")),
            ("owner_ref".into(), json!({"lead": "ghost-person"})),
            (
                "checks".into(),
                json!([{"pass": "fact_check", "reviewer": "bob", "evidence": ["doc-1"]}]),
            ),
            (
                "audit".into(),
                json!({"passes": [{"approver": "alice", "source_docs": ["editorial:doc-1"]}]}),
            ),
        ]),
    )?;

    let Outcome::Lint(broken) = engine.execute(Request::Lint(LintRequest {
        kb: Some("editorial".into()),
        rules: vec!["broken_link".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(broken.error_count, 3, "findings: {:?}", broken.findings);

    let missing_lead = broken
        .findings
        .iter()
        .find(|f| f.message.contains("owner_ref.lead"))
        .ok_or("missing owner_ref.lead broken_link")?;
    assert_eq!(
        missing_lead.classification,
        Some(BrokenLinkClassification::Missing)
    );

    let unqual = broken
        .findings
        .iter()
        .find(|f| f.message.contains("checks.evidence"))
        .ok_or("missing checks.evidence broken_link")?;
    assert_eq!(
        unqual.classification,
        Some(BrokenLinkClassification::UnqualifiedCrossKb)
    );
    assert_eq!(unqual.target_kb.as_deref(), Some("sources"));
    assert!(unqual
        .hint
        .as_deref()
        .unwrap_or("")
        .contains("sources:doc-1"));

    let qual_missing = broken
        .findings
        .iter()
        .find(|f| f.message.contains("audit.passes.source_docs"))
        .ok_or("missing audit.passes.source_docs broken_link")?;
    assert_eq!(
        qual_missing.classification,
        Some(BrokenLinkClassification::Missing),
        "explicit editorial:doc-1 must stay Missing even though notes mentions bare doc-1"
    );
    Ok(())
}

fn seed_topology_graph(engine: &Engine) -> TestResult {
    create_entry(engine, "editorial", "pitch", "p-root", BTreeMap::new())?;
    create_entry(
        engine,
        "editorial",
        "pitch",
        "p-left",
        BTreeMap::from([
            ("schedule".into(), json!({"parent": ["p-root"]})),
            (
                "checks".into(),
                json!([{"pass": "a", "prereq": ["p-root"]}]),
            ),
        ]),
    )?;
    create_entry(
        engine,
        "editorial",
        "pitch",
        "p-right",
        BTreeMap::from([
            ("schedule".into(), json!({"parent": ["p-root"]})),
            (
                "checks".into(),
                json!([{"pass": "a", "prereq": ["p-root"]}]),
            ),
        ]),
    )?;
    create_entry(
        engine,
        "editorial",
        "pitch",
        "p-join",
        BTreeMap::from([
            ("schedule".into(), json!({"parent": ["p-left", "p-right"]})),
            (
                "checks".into(),
                json!([{"pass": "a", "prereq": ["p-left", "p-right"]}]),
            ),
        ]),
    )?;
    create_entry(
        engine,
        "editorial",
        "pitch",
        "p-cyc1",
        BTreeMap::from([
            (
                "checks".into(),
                json!([{"pass": "a", "prereq": ["p-cyc2"]}]),
            ),
            (
                "audit".into(),
                json!({"passes": [{"approver": "p-root", "source_docs": ["alice"]}]}),
            ),
        ]),
    )?;
    create_entry(
        engine,
        "editorial",
        "pitch",
        "p-cyc2",
        BTreeMap::from([(
            "checks".into(),
            json!([{"pass": "a", "prereq": ["p-cyc1"]}]),
        )]),
    )
}

#[test]
fn nested_refs_enforce_topology_target_types_and_update_on_patch() -> TestResult {
    let (_tmp, engine) = setup_workspace()?;
    seed_topology_graph(&engine)?;

    let Outcome::Lint(topo) = engine.execute(Request::Lint(LintRequest {
        kb: Some("editorial".into()),
        rules: vec!["relation_topology".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(topo.error_count, 3, "findings: {:?}", topo.findings);
    let flagged: Vec<(&str, &str)> = topo
        .findings
        .iter()
        .map(|f| (f.id.as_deref().unwrap_or(""), f.message.as_str()))
        .collect();
    assert!(flagged
        .iter()
        .any(|(id, m)| *id == "p-join" && m.contains("schedule.parent")));
    assert!(flagged
        .iter()
        .any(|(id, m)| *id == "p-cyc1" && m.contains("checks.prereq")));
    assert!(flagged
        .iter()
        .any(|(id, m)| *id == "p-cyc2" && m.contains("checks.prereq")));

    let Outcome::Lint(schema_lint) = engine.execute(Request::Lint(LintRequest {
        kb: Some("editorial".into()),
        rules: vec!["schema_validation".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    let schema_msgs: Vec<&str> = schema_lint
        .findings
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert!(schema_msgs
        .iter()
        .any(|m| m.contains("audit.passes[0].approver")));
    assert!(schema_msgs
        .iter()
        .any(|m| m.contains("audit.passes[0].source_docs")));

    engine.execute(Request::Patch(PatchRequest {
        kb: Some("editorial".into()),
        id: "p-join".into(),
        ops: vec![PatchOp::Set {
            field: "schedule".into(),
            value: json!({"parent": ["p-left"]}),
        }],
        ..Default::default()
    }))?;
    let Outcome::Lint(topo_after) = engine.execute(Request::Lint(LintRequest {
        kb: Some("editorial".into()),
        rules: vec!["relation_topology".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(topo_after.error_count, 2, "{:?}", topo_after.findings);
    assert!(!topo_after
        .findings
        .iter()
        .any(|f| f.id.as_deref() == Some("p-join")));
    Ok(())
}

#[test]
fn nested_depends_on_relation_propagates_compromised_epistemic_state() -> TestResult {
    let (_tmp, engine) = setup_workspace()?;

    create_entry(&engine, "editorial", "pitch", "p-premise", BTreeMap::new())?;
    create_entry(
        &engine,
        "editorial",
        "pitch",
        "p-dependent",
        BTreeMap::from([(
            "checks".into(),
            json!([{"pass": "fact_check", "prereq": ["p-premise"]}]),
        )]),
    )?;

    engine.execute(Request::MetaAppend(MetaAppendRequest {
        kb: Some("editorial".into()),
        id: "p-premise".into(),
        author: "reviewer".into(),
        kind: MetaKind::Challenge,
        target: "entry".into(),
        quote: None,
        source_ref: Some("https://example.org/correction".into()),
        scope: None,
        verdict: Some("wrong".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Underlying figure was retracted".into(),
    }))?;

    let Outcome::Entry(dep) = engine.execute(Request::Get(GetRequest {
        kb: Some("editorial".into()),
        id: "p-dependent".into(),
        ..Default::default()
    }))?
    else {
        return Err("expected Entry".into());
    };
    assert_eq!(dep.epistemic.state, EpistemicState::Compromised);
    assert!(
        dep.epistemic
            .compromised_premises
            .iter()
            .any(|p| p.kb == "editorial" && p.id == "p-premise"),
        "expected p-premise in compromised_premises: {:?}",
        dep.epistemic.compromised_premises
    );
    Ok(())
}
