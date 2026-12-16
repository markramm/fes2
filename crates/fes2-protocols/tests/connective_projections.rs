use fes2_model::KbSchema;
use fes2_patch::parse_entry;
use fes2_protocols::{project_entry_protocols, validate_schema_protocols, EdgeRow};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn projects_connective_from_to_and_endpoints_hyperedges() -> TestResult {
    let yaml = concat!(
        "version: 2\n",
        "name: ftm\n",
        "relations:\n",
        "  owner: { inverse: owned_by }\n",
        "  asset: { inverse: asset_of }\n",
        "  party: { inverse: party_in }\n",
        "types:\n",
        "  ownership:\n",
        "    protocols:\n",
        "      connective:\n",
        "        from: { field: owner, role: shareholder }\n",
        "        to: { field: asset, role: target_entity }\n",
        "        relation: owns\n",
        "        weight: stake_pct\n",
        "    fields:\n",
        "      owner: { type: ref, inverse: owned_by }\n",
        "      asset: { type: ref, inverse: asset_of }\n",
        "      stake_pct: { type: number }\n",
        "  membership:\n",
        "    protocols:\n",
        "      connective:\n",
        "        endpoints:\n",
        "          - { field: owner, role: director }\n",
        "          - { field: asset, role: company }\n",
        "        relation: directs\n",
        "        symmetric: true\n",
        "    fields:\n",
        "      owner: { type: ref_list, inverse: owned_by }\n",
        "      asset: { type: ref, inverse: asset_of }\n",
    );
    let schema = KbSchema::parse_yaml(yaml)?;
    validate_schema_protocols(&schema)?;

    let own_md = concat!(
        "---\n",
        "id: own-1\n",
        "title: Ownership 1\n",
        "type: ownership\n",
        "owner: \"corp:holding-co\"\n",
        "asset: \"sub-co\"\n",
        "stake_pct: 51.5\n",
        "---\n\nMajority stake.\n",
    );
    let parsed = parse_entry(own_md)?;
    let proj = project_entry_protocols("ftm", "own-1", schema.types.get("ownership"), &parsed, &[]);
    assert_eq!(
        proj.edges,
        vec![EdgeRow {
            src_kb: "corp".into(),
            src_id: "holding-co".into(),
            relation: "owns".into(),
            dst_kb: "ftm".into(),
            dst_id: "sub-co".into(),
            via_kb: Some("ftm".into()),
            via_id: Some("own-1".into()),
            src_role: Some("shareholder".into()),
            dst_role: Some("target_entity".into()),
            weight: Some(51.5),
            epistemic_role: None,
            source_kind: "connective".into(),
        }]
    );

    let mem_md = concat!(
        "---\n",
        "id: mem-1\n",
        "title: Directorship\n",
        "type: membership\n",
        "owner: [p-alice, p-bob]\n",
        "asset: org-1\n",
        "---\n\nBoard seats.\n",
    );
    let parsed_mem = parse_entry(mem_md)?;
    let proj_mem = project_entry_protocols(
        "ftm",
        "mem-1",
        schema.types.get("membership"),
        &parsed_mem,
        &[],
    );
    assert_eq!(proj_mem.edges.len(), 4);
    assert!(proj_mem.edges.iter().any(|e| e.src_id == "p-alice"
        && e.dst_id == "org-1"
        && e.src_role.as_deref() == Some("director")));
    assert!(proj_mem.edges.iter().any(|e| e.src_id == "org-1"
        && e.dst_id == "p-bob"
        && e.dst_role.as_deref() == Some("director")));
    Ok(())
}

fn edge_case_connective_schema_yaml() -> &'static str {
    concat!(
        "version: 2\n",
        "name: graph\n",
        "relations:\n",
        "  lhs: { inverse: lhs_of }\n",
        "  rhs: { inverse: rhs_of }\n",
        "types:\n",
        "  bad_binding:\n",
        "    protocols:\n",
        "      connective: true\n",
        "    fields: {}\n",
        "  missing_to:\n",
        "    protocols:\n",
        "      connective:\n",
        "        from: { field: lhs }\n",
        "    fields:\n",
        "      lhs: { type: ref, inverse: lhs_of }\n",
        "  blank_field:\n",
        "    protocols:\n",
        "      connective:\n",
        "        src: { field: \"   \" }\n",
        "        dst: rhs\n",
        "    fields:\n",
        "      rhs: { type: ref, inverse: rhs_of }\n",
        "  malformed_eps:\n",
        "    protocols:\n",
        "      connective:\n",
        "        endpoints:\n",
        "          - 42\n",
        "          - { field: \"\" }\n",
        "          - lhs\n",
        "    fields:\n",
        "      lhs: { type: ref, inverse: lhs_of }\n",
        "  alias_edge:\n",
        "    protocols:\n",
        "      connective:\n",
        "        src: lhs\n",
        "        dst: rhs\n",
        "        weight: score\n",
        "        epistemic_role: supports\n",
        "    fields:\n",
        "      lhs: { type: ref_list, inverse: lhs_of }\n",
        "      rhs: { type: ref_list, inverse: rhs_of }\n",
        "      score: { type: text }\n",
    )
}

#[test]
fn connective_handles_missing_malformed_endpoints_and_optional_metadata() -> TestResult {
    let schema = KbSchema::parse_yaml(edge_case_connective_schema_yaml())?;
    validate_schema_protocols(&schema)?;

    for (ty, body) in [
        (
            "bad_binding",
            "---\nid: e1\ntitle: E1\ntype: bad_binding\n---\n\nB.\n",
        ),
        (
            "missing_to",
            "---\nid: e2\ntitle: E2\ntype: missing_to\nlhs: n1\n---\n\nB.\n",
        ),
        (
            "blank_field",
            "---\nid: e3\ntitle: E3\ntype: blank_field\nrhs: n2\n---\n\nB.\n",
        ),
        (
            "malformed_eps",
            "---\nid: e4\ntitle: E4\ntype: malformed_eps\nlhs: n1\n---\n\nB.\n",
        ),
        (
            "alias_edge",
            "---\nid: e5\ntitle: E5\ntype: alias_edge\nlhs: n1\n---\n\nB.\n",
        ),
    ] {
        let parsed = parse_entry(body)?;
        let proj = project_entry_protocols("graph", "e", schema.types.get(ty), &parsed, &[]);
        assert!(
            proj.edges.is_empty(),
            "expected 0 edges for {ty}, got {:?}",
            proj.edges
        );
    }

    // src/dst aliases, duplicate refs deduplicated, non-numeric weight ignored, default relation=type
    let valid_md = concat!(
        "---\n",
        "id: e6\n",
        "title: E6\n",
        "type: alias_edge\n",
        "lhs: [n1, n1]\n",
        "rhs: [n2]\n",
        "score: not-a-number\n",
        "---\n\nB.\n",
    );
    let parsed_valid = parse_entry(valid_md)?;
    let proj_valid = project_entry_protocols(
        "graph",
        "e6",
        schema.types.get("alias_edge"),
        &parsed_valid,
        &[],
    );
    assert_eq!(proj_valid.edges.len(), 1);
    assert_eq!(proj_valid.edges[0].relation, "alias_edge");
    assert_eq!(proj_valid.edges[0].weight, None);
    assert_eq!(
        proj_valid.edges[0].epistemic_role.as_deref(),
        Some("supports")
    );
    assert_eq!(proj_valid.edges[0].src_id, "n1");
    assert_eq!(proj_valid.edges[0].dst_id, "n2");
    Ok(())
}
