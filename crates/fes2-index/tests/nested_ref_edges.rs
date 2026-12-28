use fes2_index::{traverse_neighbors, KbDiskSource, NeighborsQuery, SqliteIndex};
use fes2_model::{KbSchema, NeighborsRequest, ReadScope};
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const NESTED_REF_SCHEMA: &str = r#"version: 2
name: desk
relations:
  depends_on: { inverse: depended_on_by, epistemic_role: depends_on, topology: dag }
  owner_ref.lead: { inverse: leads_pitch }
  checks.reviewer: { inverse: reviewed_pitches }
  audit.passes.approver: { inverse: approved_pitches, epistemic_role: depends_on }
types:
  person:
    fields:
      role: { type: text }
  pitch:
    fields:
      depends_on: { type: ref_list, target_types: [pitch], inverse: depended_on_by }
      owner_ref:
        type: object
        properties:
          lead: { type: ref, target_types: [person] }
          reviewers: { type: ref_list, target_types: [person] }
      checks:
        type: list
        items:
          type: object
          properties:
            pass: { type: text, required: true }
            reviewer: { type: ref, target_types: [person] }
            evidence: { type: ref_list, target_types: [person, "sources:doc"] }
      direct_refs:
        type: list
        items:
          type: ref
          target_types: [person]
      audit:
        type: object
        properties:
          passes:
            type: list
            items:
              type: object
              properties:
                approver: { type: ref, target_types: [person] }
                backing: { type: ref_list, target_types: ["sources:doc"] }
"#;

const SOURCES_SCHEMA: &str = r#"version: 2
name: sources
types:
  doc:
    fields:
      url: { type: text }
"#;

fn sync_two_kbs(
    desk_files: &[(&str, &str)],
    source_files: &[(&str, &str)],
) -> TestResult<(TempDir, SqliteIndex, KbSchema, KbSchema)> {
    let tmp = TempDir::new()?;
    let desk_dir = tmp.path().join("desk");
    let src_dir = tmp.path().join("sources");
    std::fs::create_dir_all(&desk_dir)?;
    std::fs::create_dir_all(&src_dir)?;
    std::fs::write(desk_dir.join("kb.yaml"), NESTED_REF_SCHEMA)?;
    std::fs::write(src_dir.join("kb.yaml"), SOURCES_SCHEMA)?;
    for (name, body) in desk_files {
        std::fs::write(desk_dir.join(name), body)?;
    }
    for (name, body) in source_files {
        std::fs::write(src_dir.join(name), body)?;
    }
    let desk_schema = KbSchema::parse_yaml(NESTED_REF_SCHEMA)?;
    let src_schema = KbSchema::parse_yaml(SOURCES_SCHEMA)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "desk",
        root_dir: &desk_dir,
        schema: &desk_schema,
        schema_raw: NESTED_REF_SCHEMA,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "sources",
        root_dir: &src_dir,
        schema: &src_schema,
        schema_raw: SOURCES_SCHEMA,
    })?;
    Ok((tmp, idx, desk_schema, src_schema))
}

fn sync_nested_fixture() -> TestResult<(TempDir, SqliteIndex, KbSchema, KbSchema)> {
    sync_two_kbs(
        &[
            (
                "alice.md",
                "---\nid: alice\ntitle: Alice\ntype: person\nrole: editor\n---\n\nAlice.\n",
            ),
            (
                "bob.md",
                "---\nid: bob\ntitle: Bob\ntype: person\nrole: checker\n---\n\nBob.\n",
            ),
            (
                "carol.md",
                "---\nid: carol\ntitle: Carol\ntype: person\nrole: lead\n---\n\nCarol.\n",
            ),
            (
                "p-base.md",
                "---\nid: p-base\ntitle: Base Pitch\ntype: pitch\n---\n\nBase.\n",
            ),
            (
                "p-main.md",
                concat!(
                    "---\n",
                    "id: p-main\n",
                    "title: Main Pitch\n",
                    "type: pitch\n",
                    "depends_on: [p-base]\n",
                    "owner_ref:\n",
                    "  lead: alice\n",
                    "  reviewers: [bob, carol, bob]\n",
                    "checks:\n",
                    "  - pass: fact_check\n",
                    "    reviewer: bob\n",
                    "    evidence: [alice, \"sources:doc-1\"]\n",
                    "  - pass: copy_edit\n",
                    "    reviewer: bob\n",
                    "    evidence: [\"sources:doc-1\", \"sources:doc-2\"]\n",
                    "direct_refs: [carol]\n",
                    "audit:\n",
                    "  passes:\n",
                    "    - approver: carol\n",
                    "      backing: [\"sources:doc-2\"]\n",
                    "---\n\nMain.\n"
                ),
            ),
        ],
        &[
            (
                "doc-1.md",
                "---\nid: doc-1\ntitle: Doc 1\ntype: doc\n---\n\nDoc 1.\n",
            ),
            (
                "doc-2.md",
                "---\nid: doc-2\ntitle: Doc 2\ntype: doc\n---\n\nDoc 2.\n",
            ),
        ],
    )
}

#[test]
fn indexes_nested_object_list_deep_and_cross_kb_refs_with_dedup_and_parity() -> TestResult {
    let (_tmp, idx, desk_schema, src_schema) = sync_nested_fixture()?;

    let scope = ReadScope::from_kbs(["desk", "sources"]);
    let out = idx.outgoing_links_in_scope("desk", "p-main", &scope)?;
    let expected: Vec<(String, String, String)> = vec![
        (
            "audit.passes.approver".into(),
            "desk".into(),
            "carol".into(),
        ),
        (
            "audit.passes.backing".into(),
            "sources".into(),
            "doc-2".into(),
        ),
        ("checks.evidence".into(), "desk".into(), "alice".into()),
        ("checks.evidence".into(), "sources".into(), "doc-1".into()),
        ("checks.evidence".into(), "sources".into(), "doc-2".into()),
        ("checks.reviewer".into(), "desk".into(), "bob".into()),
        ("depends_on".into(), "desk".into(), "p-base".into()),
        ("direct_refs".into(), "desk".into(), "carol".into()),
        ("owner_ref.lead".into(), "desk".into(), "alice".into()),
        ("owner_ref.reviewers".into(), "desk".into(), "bob".into()),
        ("owner_ref.reviewers".into(), "desk".into(), "carol".into()),
    ];
    assert_eq!(out, expected);

    let schemas = BTreeMap::from([("desk", &desk_schema), ("sources", &src_schema)]);
    let alice_in = traverse_neighbors(
        &idx,
        &NeighborsQuery {
            root_kb: "desk",
            root_id: "alice",
            schemas: &schemas,
            scope: &scope,
            include_unmounted_external: false,
        },
        &NeighborsRequest {
            kb: Some("desk".into()),
            id: "alice".into(),
            depth: Some(1),
            direction: Some("in".into()),
            relations: Vec::new(),
            limit: None,
        },
    )?;
    let alice_rels: Vec<&str> = alice_in.iter().map(|e| e.relation.as_str()).collect();
    assert!(alice_rels.contains(&"leads_pitch"), "got {alice_rels:?}");
    assert!(
        alice_rels.contains(&"checks.evidence_from"),
        "got {alice_rels:?}"
    );

    let doc1_in = traverse_neighbors(
        &idx,
        &NeighborsQuery {
            root_kb: "sources",
            root_id: "doc-1",
            schemas: &schemas,
            scope: &scope,
            include_unmounted_external: false,
        },
        &NeighborsRequest {
            kb: Some("sources".into()),
            id: "doc-1".into(),
            depth: Some(1),
            direction: Some("in".into()),
            relations: vec!["checks.evidence".into()],
            limit: None,
        },
    )?;
    assert_eq!(doc1_in.len(), 1);
    assert_eq!(doc1_in[0].kb, "desk");
    assert_eq!(doc1_in[0].id, "p-main");
    assert_eq!(doc1_in[0].direction, "incoming");
    assert_eq!(doc1_in[0].relation, "checks.evidence_from");
    Ok(())
}

#[test]
fn deeply_nested_ref_respects_depth_cap_without_stack_overflow() -> TestResult {
    let mut schema_yaml = String::from("version: 2\nname: deep\ntypes:\n  node:\n    fields:\n");
    let depth = 40usize;
    for level in 0..depth {
        let pad = "  ".repeat(level * 2 + 3);
        schema_yaml.push_str(&format!(
            "{pad}n{level}:\n{pad}  type: object\n{pad}  properties:\n"
        ));
    }
    let leaf_pad = "  ".repeat(depth * 2 + 3);
    schema_yaml.push_str(&format!(
        "{leaf_pad}target: {{ type: ref, target_types: [node] }}\n"
    ));

    let mut entry_md = String::from("---\nid: root\ntitle: Root\ntype: node\n");
    for level in 0..depth {
        let pad = "  ".repeat(level);
        entry_md.push_str(&format!("{pad}n{level}:\n"));
    }
    let val_pad = "  ".repeat(depth);
    entry_md.push_str(&format!("{val_pad}target: leaf\n---\n\nDeep body.\n"));

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("deep");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(kb_dir.join("kb.yaml"), &schema_yaml)?;
    std::fs::write(kb_dir.join("root.md"), &entry_md)?;
    std::fs::write(
        kb_dir.join("leaf.md"),
        "---\nid: leaf\ntitle: Leaf\ntype: node\n---\n\nLeaf.\n",
    )?;

    let schema = KbSchema::parse_yaml(&schema_yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "deep",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &schema_yaml,
    })?;

    let scope = ReadScope::from_kbs(["deep"]);
    let out = idx.outgoing_links_in_scope("deep", "root", &scope)?;
    assert!(
        out.is_empty(),
        "depth > MAX_NESTED_REF_DEPTH should stop cleanly without overflow: {out:?}"
    );
    Ok(())
}
