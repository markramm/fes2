use fes2_index::{
    canonical_index_dump, find_relation_cycles, KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{ErrorCode, KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn graph_kb_yaml(name: &str) -> String {
    format!(
        r#"version: 2
name: {name}
relations:
  parent_org: {{ inverse: child_orgs, topology: tree, parent: dst }}
  subsidiary: {{ inverse: parent_entity, topology: tree, parent: src }}
  depends_on: {{ inverse: depended_on_by, topology: dag, epistemic_role: depends_on }}
  owner: {{ inverse: owned_by }}
  asset: {{ inverse: asset_of }}
types:
  entity:
    protocols:
      locatable: {{ country: country }}
    fields:
      parent_org: {{ type: ref, target_types: [entity, "secret:entity"], inverse: child_orgs }}
      subsidiary: {{ type: ref_list, target_types: [entity], inverse: parent_entity }}
      depends_on: {{ type: ref_list, target_types: [entity], inverse: depended_on_by }}
      country: {{ type: text }}
  ownership:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      connective:
        from: owner
        to: asset
        relation: owns
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      owner: {{ type: ref, target_types: [entity, "secret:entity"], inverse: owned_by }}
      asset: {{ type: ref, target_types: [entity, "secret:entity"], inverse: asset_of }}
"#
    )
}

fn setup_graph_fixture() -> Result<(TempDir, SqliteIndex), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("corp");
    let sec_dir = tmp.path().join("secret");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    std::fs::write(pub_dir.join("kb.yaml"), graph_kb_yaml("corp"))?;
    std::fs::write(sec_dir.join("kb.yaml"), graph_kb_yaml("secret"))?;

    write_corp_entries(&pub_dir)?;
    std::fs::write(
        sec_dir.join("vault.md"),
        "---\nid: vault\ntitle: Secret Vault\ntype: entity\nparent_org: holding\n---\n\nSecret node.\n",
    )?;
    std::fs::write(
        sec_dir.join("secret-bridge.md"),
        "---\nid: secret-bridge\ntitle: Secret Ownership\ntype: ownership\nowner: \"corp:holding\"\nasset: \"corp:isolated\"\nstart_date: \"2024-01-01\"\n---\n\nHidden bridge.\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let pub_y = graph_kb_yaml("corp");
    let sec_y = graph_kb_yaml("secret");
    idx.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y)?,
        schema_raw: &pub_y,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &KbSchema::parse_yaml(&sec_y)?,
        schema_raw: &sec_y,
    })?;
    Ok((tmp, idx))
}

fn write_corp_entries(pub_dir: &Path) -> TestResult {
    let entries = [
        ("holding.md", "---\nid: holding\ntitle: Holding Co\ntype: entity\nsubsidiary: [mid-co]\n---\n\nRoot. [[loop-a]]\n"),
        ("mid-co.md", "---\nid: mid-co\ntitle: Mid Co\ntype: entity\nparent_org: holding\nsubsidiary: [leaf-co]\n---\n\nMid.\n"),
        ("leaf-co.md", "---\nid: leaf-co\ntitle: Leaf Co\ntype: entity\nparent_org: mid-co\ndepends_on: [mid-co]\n---\n\nLeaf.\n"),
        ("loop-a.md", "---\nid: loop-a\ntitle: Loop A\ntype: entity\ndepends_on: [loop-b]\n---\n\nA.\n"),
        ("loop-b.md", "---\nid: loop-b\ntitle: Loop B\ntype: entity\ndepends_on: [loop-a]\n---\n\nB.\n"),
        ("isolated.md", "---\nid: isolated\ntitle: Isolated Co\ntype: entity\n---\n\nReached only via secret bridge.\n"),
        ("own-active.md", "---\nid: own-active\ntitle: Active Stake\ntype: ownership\nowner: holding\nasset: mid-co\nstart_date: \"2025-01-01\"\nend_date: \"2026-01-01\"\n---\n\nActive.\n"),
        ("own-old.md", "---\nid: own-old\ntitle: Old Stake\ntype: ownership\nowner: leaf-co\nasset: loop-a\nstart_date: \"2020-01-01\"\nend_date: \"2020-12-31\"\n---\n\nOld.\n"),
    ];
    for (file, content) in entries {
        std::fs::write(pub_dir.join(file), content)?;
    }
    Ok(())
}

fn query_ids(
    idx: &SqliteIndex,
    scope: &ReadScope,
    exprs: &[&str],
) -> Result<Vec<String>, fes2_model::FesError> {
    let clauses = exprs
        .iter()
        .map(|s| WhereClause::parse_expr(s))
        .collect::<Result<Vec<_>, _>>()?;
    let out: QueryOutcome = QueryPlanner::default().execute_query(
        idx,
        "lib",
        scope,
        &QueryRequest {
            where_clauses: clauses,
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    if !exprs.is_empty() {
        assert!(out.match_basis.contains(&"graph_traversal".to_owned()));
    }
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

#[test]
fn graph_traversals_parent_polarity_cycles_via_temporal_and_read_scope() -> TestResult {
    let (_tmp, idx) = setup_graph_fixture()?;
    let corp_scope = ReadScope::from_kbs(["corp"]);

    // parent: dst (`parent_org`) -> descendants walk dst->src
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &["graph.descendants_of(parent_org)=corp:holding"]
        )?,
        ["leaf-co", "mid-co"]
    );
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &["graph.ancestors_of(parent_org)=corp:leaf-co"]
        )?,
        ["holding", "mid-co"]
    );
    // parent: src (`subsidiary`) -> descendants walk src->dst
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &["graph.descendants_of(subsidiary)=corp:holding"]
        )?,
        ["leaf-co", "mid-co"]
    );
    // graph.max_depth=1 bounds traversal
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &[
                "graph.descendants_of(parent_org)=corp:holding",
                "graph.max_depth=1"
            ]
        )?,
        ["mid-co"]
    );

    // graph.reachable & graph.cycles (Tarjan SCC)
    assert_eq!(
        query_ids(&idx, &corp_scope, &["graph.reachable(owns)=corp:holding"])?,
        ["mid-co"]
    );
    // isolated is ONLY connected via secret:secret-bridge, so corp-only scope cannot traverse it!
    assert_eq!(
        query_ids(&idx, &corp_scope, &["graph.cycles(depends_on)=true"])?,
        ["loop-a", "loop-b"]
    );
    // Connective via temporal overlap filter includes own-active (2025) and excludes own-old (2020)
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &[
                "graph.reachable(owns)=corp:leaf-co",
                "graph.via.temporal.overlaps=2025-06"
            ]
        )?,
        Vec::<String>::new()
    );
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &[
                "graph.reachable(owns)=corp:holding",
                "graph.via.temporal.overlaps=2025-06"
            ]
        )?,
        ["mid-co"]
    );

    let full_scope = ReadScope::from_kbs(["corp", "secret"]);
    assert_eq!(
        query_ids(&idx, &full_scope, &["graph.reachable(owns)=corp:holding"])?,
        ["isolated", "mid-co"]
    );
    Ok(())
}

#[test]
fn idx_edge_deletion_rebuild_parity_and_scc_api() -> TestResult {
    let (tmp, mut idx) = setup_graph_fixture()?;
    let pub_dir = tmp.path().join("corp");
    let pub_y = graph_kb_yaml("corp");
    let sec_dir = tmp.path().join("secret");
    let sec_y = graph_kb_yaml("secret");

    // Deleting connective entry clears its via edges cleanly & matches fresh rebuild
    std::fs::remove_file(pub_dir.join("own-active.md"))?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y)?,
        schema_raw: &pub_y,
    })?;

    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y)?,
        schema_raw: &pub_y,
    })?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &KbSchema::parse_yaml(&sec_y)?,
        schema_raw: &sec_y,
    })?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);

    let corp_scope = ReadScope::from_kbs(["corp"]);
    let sccs = find_relation_cycles(&idx, &corp_scope, "depends_on")?;
    assert_eq!(sccs.len(), 1);
    assert_eq!(
        sccs[0],
        vec![
            ("corp".to_owned(), "loop-a".to_owned()),
            ("corp".to_owned(), "loop-b".to_owned()),
        ]
    );
    Ok(())
}

#[test]
fn cross_kb_connective_survives_src_purge_mixed_parent_and_stage3_rejections() -> TestResult {
    let (tmp, mut idx) = setup_graph_fixture()?;
    let pub_dir = tmp.path().join("corp");
    let sec_dir = tmp.path().join("secret");
    // Modify corp entry + change corp kb.yaml schema hash so purge_kb_derived_rows runs for `corp`
    std::fs::write(
        pub_dir.join("holding.md"),
        "---\nid: holding\ntitle: Holding Co Updated\ntype: entity\nsubsidiary: [mid-co]\n---\n\nRoot updated.\n",
    )?;
    let pub_y2 = format!("{}\n# bumped\n", graph_kb_yaml("corp"));
    std::fs::write(pub_dir.join("kb.yaml"), &pub_y2)?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y2)?,
        schema_raw: &pub_y2,
    })?;

    // secret:secret-bridge connective edge from corp:holding -> corp:isolated MUST survive corp purge!
    let full_scope = ReadScope::from_kbs(["corp", "secret"]);
    assert_eq!(
        query_ids(&idx, &full_scope, &["graph.reachable(owns)=corp:holding"])?,
        ["isolated", "mid-co"]
    );

    let sec_y = graph_kb_yaml("secret");
    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "corp",
        root_dir: &pub_dir,
        schema: &KbSchema::parse_yaml(&pub_y2)?,
        schema_raw: &pub_y2,
    })?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &KbSchema::parse_yaml(&sec_y)?,
        schema_raw: &sec_y,
    })?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);

    // Mixed `parent: dst` (`parent_org`) + `parent: src` (`subsidiary`) in one descendants_of call
    let corp_scope = ReadScope::from_kbs(["corp"]);
    assert_eq!(
        query_ids(
            &idx,
            &corp_scope,
            &["graph.descendants_of(parent_org, subsidiary)=corp:holding"]
        )?,
        ["leaf-co", "mid-co"]
    );

    // Stage 3 rejections: standalone max_depth, unknown graph.via.*, invalid via.verifiable.state
    for bad in [
        "graph.max_depth=2",
        "graph.via.bogus.field=1",
        "graph.via.verifiable.state=bogus",
    ] {
        let err = QueryPlanner::default()
            .execute_query(
                &idx,
                "lib",
                &corp_scope,
                &QueryRequest {
                    where_clauses: vec![WhereClause::parse_expr(bad)?],
                    ..QueryRequest::default()
                },
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad={bad}");
    }
    Ok(())
}
