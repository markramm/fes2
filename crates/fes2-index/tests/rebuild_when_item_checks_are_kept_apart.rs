//! `fes sync` recounts an index from when a check of one list item replaced that of another.

use fes2_index::{compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    compute_item_value_hash, render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, ReadScope,
};
use serde_json::{json, Value};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// An older index (`meta5`) counts only the newest check, though the other source was edited since
/// its own check. The files are unchanged.
#[test]
fn an_index_that_counted_one_check_for_all_sources_is_counted_again() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("items", InitTemplate::Research);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let (a, b) = ("https://example.org/a", "https://example.org/b");
    std::fs::write(
        root.join("c1.md"),
        format!(
            "---\nid: c1\ntype: claim\ntitle: C\nsources:\n  - title: Edited\n    url: {a}\n  - title: B\n    url: {b}\n---\nBody.\n"
        ),
    )?;
    let record = |id: &str, item: Value| -> Result<Value, Box<dyn std::error::Error>> {
        Ok(json!({
            "id": id, "ts": "2026-02-01T09:00:00Z", "author": "checker", "kind": "verification",
            "target": "field:sources", "note": "", "source_ref": item["url"], "verdict": "verified",
            "value_hash": compute_item_value_hash("sources", &item)?,
            "data": {"source_key": "sources", "item_id": item["url"]}
        }))
    };
    let of_a = record("m-1", json!({"title": "A", "url": a}))?;
    let of_b = record("m-2", json!({"title": "B", "url": b}))?;
    std::fs::create_dir_all(root.join(".kb/meta"))?;
    std::fs::write(root.join(".kb/meta/c1.jsonl"), format!("{of_a}\n{of_b}\n"))?;
    let src = KbDiskSource {
        kb_name: "items",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;
    idx.connection().execute(
        "UPDATE idx_entry SET verified_anchors = 1, stale_anchors = 0",
        [],
    )?;
    idx.connection().execute(
        "UPDATE idx_kb_state SET schema_hash = 'v6-fts3-meta5-links3-nested1-dc1-paths2:'
             || substr(schema_hash, instr(schema_hash, ':') + 1)",
        [],
    )?;
    idx.sync_kb(&src)?;
    let scope = ReadScope::from_kbs(["items"]);
    let got = compute_epistemic_summary(&idx, "items", "c1", &scope)?;
    assert_eq!((got.verified_anchors, got.stale_anchors), (1, 1));
    assert_eq!(got.state, EpistemicState::Stale);
    Ok(())
}
