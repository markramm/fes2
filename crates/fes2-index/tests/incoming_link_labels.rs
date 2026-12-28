#![allow(clippy::unwrap_used)]

use fes2_index::{traverse_neighbors, KbDiskSource, NeighborsQuery, SqliteIndex};
use fes2_model::{KbSchema, NeighborsRequest, ReadScope};
use std::collections::BTreeMap;
use std::fs;
use tempfile::TempDir;

#[test]
fn traverse_neighbors_labels_and_filters_undeclared_amends_and_amended_by() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    fs::create_dir_all(&kb_dir).unwrap();
    let yaml = concat!(
        "version: 2\nname: kb\ntypes:\n  adr:\n    fields:\n",
        "      amends: { type: ref_list, target_types: [adr] }\n",
        "      amended_by: { type: ref_list, target_types: [adr] }\n",
    );
    fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    fs::write(
        kb_dir.join("adr-1.md"),
        "---\nid: adr-1\ntitle: ADR 1\ntype: adr\n---\nBase.\n",
    )
    .unwrap();
    fs::write(
        kb_dir.join("adr-2.md"),
        "---\nid: adr-2\ntitle: ADR 2\ntype: adr\namends: [adr-1]\n---\nAmends 1.\n",
    )
    .unwrap();
    fs::write(
        kb_dir.join("adr-3.md"),
        "---\nid: adr-3\ntitle: ADR 3\ntype: adr\namended_by: [adr-1]\n---\nAmended by 1.\n",
    )
    .unwrap();

    let schema = KbSchema::parse_yaml(yaml).unwrap();
    let mut index = SqliteIndex::open_in_memory().unwrap();
    index
        .sync_kb(&KbDiskSource {
            kb_name: "kb",
            root_dir: &kb_dir,
            schema: &schema,
            schema_raw: yaml,
        })
        .unwrap();

    let schemas = BTreeMap::from([("kb", &schema)]);
    let scope = ReadScope::from_kbs(["kb".to_owned()]);
    let query = NeighborsQuery {
        root_kb: "kb",
        root_id: "adr-1",
        schemas: &schemas,
        scope: &scope,
        include_unmounted_external: false,
    };
    let req = NeighborsRequest {
        kb: Some("kb".to_owned()),
        id: "adr-1".to_owned(),
        direction: Some("in".to_owned()),
        depth: Some(1),
        relations: Vec::new(),
        limit: None,
    };
    let edges = traverse_neighbors(&index, &query, &req).unwrap();
    let rels: BTreeMap<String, String> = edges
        .iter()
        .map(|e| (e.id.clone(), e.relation.clone()))
        .collect();
    assert_eq!(rels.get("adr-2").map(String::as_str), Some("amended_by"));
    assert_eq!(rels.get("adr-3").map(String::as_str), Some("amends"));
    assert!(edges.iter().all(|e| !e.relation.ends_with("_by_from")));

    // Filtering works by both stored name (`amends`) and display label (`amended_by`).
    for filter in ["amends", "amended_by"] {
        let filtered = traverse_neighbors(
            &index,
            &query,
            &NeighborsRequest {
                relations: vec![filter.to_owned()],
                ..req.clone()
            },
        )
        .unwrap();
        assert!(!filtered.is_empty(), "filter={filter} returned no edges");
    }
}
