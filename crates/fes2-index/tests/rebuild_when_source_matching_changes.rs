//! `fes sync` rebuilds an index that an earlier rule for matching a record to its source filled.

use fes2_index::{compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    compute_item_value_hash, render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, ReadScope,
};
use serde_json::json;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// An index built when a record of a source was matched by its URL alone counts a check of the
/// second of two sources with one URL as stale (`meta2` to `meta4`). Its files are unchanged too.
#[test]
fn an_index_built_when_sources_were_matched_by_url_alone_is_counted_again() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("urls", InitTemplate::Research);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let url = "https://example.org/a";
    std::fs::write(
        root.join("c1.md"),
        format!(
            "---\nid: c1\ntype: claim\ntitle: C\nsources:\n  - title: A\n    url: {url}\n  - title: B\n    url: {url}\n---\nBody.\n"
        ),
    )?;
    let hash = compute_item_value_hash("sources", &json!({"title": "B", "url": url}))?;
    let record = json!({
        "id": "m-1", "ts": "2026-02-01T09:00:00Z", "author": "checker", "kind": "verification",
        "target": "field:sources", "note": "", "source_ref": url, "verdict": "verified",
        "value_hash": hash,
        "data": {"source_key": "sources", "item_id": url, "source_index": 1}
    });
    std::fs::create_dir_all(root.join(".kb/meta"))?;
    std::fs::write(root.join(".kb/meta/c1.jsonl"), format!("{record}\n"))?;
    let src = KbDiskSource {
        kb_name: "urls",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;
    let scope = ReadScope::from_kbs(["urls"]);
    for old in ["meta2", "meta3", "meta4"] {
        idx.connection().execute(
            "UPDATE idx_entry SET verified_anchors = 0, stale_anchors = 1",
            [],
        )?;
        idx.connection().execute(
            "UPDATE idx_kb_state SET schema_hash = 'v6-fts3-' || ?1 || '-links3-nested1-dc1-paths2:'
                 || substr(schema_hash, instr(schema_hash, ':') + 1)",
            [old],
        )?;
        idx.sync_kb(&src)?;
        let got = compute_epistemic_summary(&idx, "urls", "c1", &scope)?;
        assert_eq!((got.verified_anchors, got.stale_anchors), (1, 0), "{old}");
        assert_eq!(got.state, EpistemicState::Verified, "{old}");
    }
    Ok(())
}
