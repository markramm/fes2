//! `sync_kb_embeddings` stores each entry as soon as it is embedded, so a run that stops partway
//! keeps the finished entries and leaves no entry partly embedded.
#![cfg(feature = "semantic")]
#![allow(clippy::unwrap_used)]

use fes2_index::{
    find_unembedded_kbs, sync_kb_embeddings, Embedder, HashEmbedder, KbDiskSource, SqliteIndex,
};
use fes2_model::{render_init_kb_yaml, ErrorCode, FesError, InitTemplate, KbSchema};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use tempfile::TempDir;

const FAIL_MARKER: &str = "stop-embedding-here";

/// Hash embedder that fails on a passage containing `fail_on` and records every passage it embeds.
struct StoppingEmbedder {
    inner: HashEmbedder,
    fail_on: Option<&'static str>,
    embedded: Mutex<Vec<String>>,
}

impl StoppingEmbedder {
    fn new(fail_on: Option<&'static str>) -> Self {
        Self {
            inner: HashEmbedder::default(),
            fail_on,
            embedded: Mutex::new(Vec::new()),
        }
    }
}

impl Embedder for StoppingEmbedder {
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }

    fn dim(&self) -> usize {
        self.inner.dim()
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
        if let Some(marker) = self.fail_on {
            if texts.iter().any(|t| t.contains(marker)) {
                return Err(FesError::new(ErrorCode::IndexError, "embedder stopped"));
            }
        }
        let mut seen = self.embedded.lock().unwrap();
        seen.extend(texts.iter().map(|t| (*t).to_owned()));
        self.inner.embed_passages(texts)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, FesError> {
        self.inner.embed_query(text)
    }
}

fn write_note(root: &Path, id: &str, body: &str) {
    let markdown = create_entry_markdown(&NewEntrySpec {
        id,
        title: &format!("Title {id}"),
        entry_type: "note",
        summary: None,
        tags: &[],
        fields: &BTreeMap::new(),
        body,
    });
    std::fs::write(root.join(format!("{id}.md")), markdown).unwrap();
}

fn chunk_counts(idx: &SqliteIndex) -> BTreeMap<String, i64> {
    let conn = idx.connection();
    let mut stmt = conn
        .prepare("SELECT id, COUNT(*) FROM idx_vec_chunk GROUP BY id")
        .unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows
}

#[test]
fn a_stopped_embedding_run_keeps_finished_entries_and_resumes_with_the_rest() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("alpha", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml).unwrap();
    let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
    let long_body = "Conduit bond disclosure paragraph. ".repeat(80);
    for i in 1..=5 {
        // The third note fails on its last passage, after its earlier ones could have been stored.
        let tail = if i == 3 { FAIL_MARKER } else { "end" };
        write_note(root, &format!("n-{i}"), &format!("{long_body}{tail}\n"));
    }
    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })
    .unwrap();
    let kbs = ["alpha".to_owned()];

    let stopping = StoppingEmbedder::new(Some(FAIL_MARKER));
    let err = sync_kb_embeddings(&mut idx, &kbs, &stopping).unwrap_err();
    assert_eq!(err.message, "embedder stopped");
    let after_stop = chunk_counts(&idx);
    assert!(
        !after_stop.is_empty(),
        "entries embedded before the stop must be stored"
    );
    assert!(!after_stop.contains_key("n-3"), "n-3 is partly embedded");
    let stored = after_stop.len();

    let resumed = StoppingEmbedder::new(None);
    let stats = sync_kb_embeddings(&mut idx, &kbs, &resumed).unwrap();
    assert_eq!(stats.entries_embedded, 5 - stored);
    let kept: i64 = after_stop.values().sum();
    assert_eq!(stats.chunks_skipped, usize::try_from(kept).unwrap());
    let embedded = resumed.embedded.lock().unwrap();
    assert_eq!(embedded.len(), stats.chunks_embedded);
    for id in after_stop.keys() {
        let title = format!("Title {id}\n");
        assert!(
            !embedded.iter().any(|t| t.contains(&title)),
            "{id} was embedded twice"
        );
    }

    let complete = chunk_counts(&idx);
    assert_eq!(complete.len(), 5);
    let distinct: BTreeSet<i64> = complete.values().copied().collect();
    assert_eq!(distinct.len(), 1, "same-length notes differ: {complete:?}");
    assert!(distinct.iter().all(|n| *n > 1), "notes must be multi-chunk");
    assert!(find_unembedded_kbs(&idx, &kbs, stopping.model_id())
        .unwrap()
        .is_empty());
}
