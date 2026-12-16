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
