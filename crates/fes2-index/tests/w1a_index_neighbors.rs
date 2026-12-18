use chrono::{Duration, Utc};
use fes2_index::{compute_epistemic_summary, KbDiskSource, NeighborsQuery, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, EntryId, EpistemicState, InitTemplate, KbSchema, MetaKind, MetaRecord,
    NeighborsRequest, ReadScope,
};
use fes2_patch::{create_entry_markdown, encode_meta_jsonl_line, NewEntrySpec};
use std::collections::BTreeMap;
use std::io::Write;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn index_supersedes_stale_verification_when_newer_verification_is_fresh() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("lab", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let md = create_entry_markdown(&NewEntrySpec {
        id: "c1",
        title: "Claim 1",
        entry_type: "claim",
        summary: None,
        tags: &[],
        fields: &BTreeMap::new(),
        body: "Updated content. ^b1",
    });
    std::fs::write(root.join("c1.md"), &md)?;

    let parsed = fes2_patch::parse_entry(&md)?;
    let fresh_hash = fes2_patch::compute_target_hash(
        &parsed,
        &fes2_model::MetaAnchorTarget::Block("b1".into()),
        None,
    )?;

    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let meta_path = meta_dir.join(EntryId::parse("c1")?.encoded_meta_filename());
    let mut f = std::fs::File::create(meta_path)?;
    let now = Utc::now();

    let old_stale = MetaRecord {
        id: "m-1".into(),
        ts: now - Duration::minutes(5),
        author: "bot".into(),
        kind: MetaKind::Verification,
        target: "block:^b1".into(),
        quote: None,
        value_hash: Some("blake3:0000old".into()),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("src1".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "old".into(),
    };
    let new_fresh = MetaRecord {
        id: "m-2".into(),
        ts: now,
        author: "bot".into(),
        kind: MetaKind::Verification,
        target: "block:^b1".into(),
        quote: None,
        value_hash: Some(fresh_hash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("src2".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: Some("m-1".into()),
        data: BTreeMap::new(),
        note: "new".into(),
    };
    f.write_all(encode_meta_jsonl_line(&old_stale)?.as_bytes())?;
    f.write_all(encode_meta_jsonl_line(&new_fresh)?.as_bytes())?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "lab",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;

    let ep = compute_epistemic_summary(&idx, "lab", "c1", &ReadScope::from_kbs(["lab"]))?;
    assert_eq!(ep.state, EpistemicState::Verified);
    assert_eq!(ep.stale_anchors, 0);
    assert_eq!(ep.verified_anchors, 1);
    Ok(())
}

#[test]
fn non_relation_text_field_not_indexed_as_edge_and_bfs_neighbors_dedups() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = concat!(
        "version: 2\n",
        "name: g\n",
        "relations:\n",
        "  depends_on: { inverse: depended_on_by }\n",
        "  note_rel: { inverse: note_rel_inv }\n",
        "types:\n",
        "  note:\n",
        "    fields:\n",
        "      depends_on: { type: ref_list, target_types: [note], inverse: depended_on_by }\n",
        "      note_rel: { type: text }\n",
    );
    std::fs::write(root.join("kb.yaml"), kb_yaml)?;
    let schema = KbSchema::parse_yaml(kb_yaml)?;

    std::fs::write(
        root.join("a.md"),
        "---\nid: a\ntitle: A\ntype: note\ndepends_on: [b]\nnote_rel: \"free text not a link\"\n---\n[[sub/b]] and [[sub/b]]\n",
    )?;
    std::fs::create_dir_all(root.join("sub"))?;
    std::fs::write(
        root.join("sub/b.md"),
        "---\nid: b\ntitle: B\ntype: note\ndepends_on: [c]\n---\nB body.\n",
    )?;
    std::fs::write(
        root.join("c.md"),
        "---\nid: c\ntitle: C\ntype: note\n---\nC body.\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "g",
        root_dir: root,
        schema: &schema,
        schema_raw: kb_yaml,
    })?;

    let scope = ReadScope::from_kbs(["g"]);
    let out = idx.outgoing_links_in_scope("g", "a", &scope)?;
    assert!(!out.iter().any(|(rel, _, _)| rel == "note_rel"));

    let schemas = BTreeMap::from([("g", &schema)]);
    let edges = fes2_index::traverse_neighbors(
        &idx,
        &NeighborsQuery {
            root_kb: "g",
            root_id: "a",
            schemas: &schemas,
            scope: &scope,
            include_unmounted_external: false,
        },
        &NeighborsRequest {
            id: "a".into(),
            depth: Some(2),
            direction: Some("out".into()),
            relations: vec!["depends_on".into()],
            limit: None,
            kb: None,
        },
    )?;
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[0].id, "b");
    assert_eq!(edges[1].id, "c");
    Ok(())
}
