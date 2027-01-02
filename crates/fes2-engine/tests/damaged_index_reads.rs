//! A read that meets a damaged index page answers from a rebuilt index, never with less.
//!
//! No test here knows which page holds which table. Each page is damaged in turn instead, so every
//! table and index a request reads is covered, among them the root page of `idx_entry`.
#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_index::SqliteIndex;
use fes2_model::Request;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const PAGE: usize = 4096;

const KB_YAML: &str = "version: 2
name: live
relations:
  parent: { inverse: child, topology: tree, parent: dst }
  blocked_by: { inverse: blocks }
types:
  note: {}
  task:
    protocols:
      claimable:
        state: status
        blocked_by: blocked_by
        dispatchable_states: [open]
        board: { gates: { ready: [no_unresolved_blockers] } }
    state_machine:
      field: status
      initial: open
      settled: [done]
      states: [open, done]
    fields:
      status: { type: select, options: [open, done] }
      kind: { type: text }
      blocked_by: { type: ref_list, target_types: [task], inverse: blocks }
      parent: { type: ref_list, target_types: [note], inverse: child }
orient_profiles:
  dev:
    budget_words: 500
    sections:
      - { name: up, source: refs, follow: [parent] }
";

const FILES: &[(&str, &str)] = &[
    (
        "hub.md",
        "id: hub\ntype: note\ntitle: Hub\ntags: [sea]\n---\n\nWalrus. See [[t-1]], [[Sub/Leaf]] and [[gone]].\n",
    ),
    (
        "sub/leaf.md",
        "id: leaf\ntype: note\ntitle: Leaf\nlinks:\n  - { target: hub, relation: supports }\n---\n\nWalrus and [the hub](../hub.md).\n",
    ),
    (
        "t-1.md",
        "id: t-1\ntype: task\ntitle: First\nstatus: open\nparent: [hub, leaf]\n---\n\nWalrus.\n",
    ),
    (
        "t-2.md",
        "id: t-2\ntype: task\ntitle: Second\nstatus: open\nkind: epic\nblocked_by: [t-1, hub]\n---\n\nCarpenter.\n",
    ),
    ("broken.md", "id: [\n---\n\nNot YAML.\n"),
    ("num.md", "id: 2024\ntype: note\ntitle: Number\n---\n\nOne.\n"),
    ("twin.md", "id: twin\ntype: note\ntitle: Twin\n---\n\nOne.\n"),
    ("twin-2.md", "id: twin\ntype: note\ntitle: Twin\n---\n\nTwo.\n"),
];

struct Fixture {
    tmp: TempDir,
    db: PathBuf,
    sound: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("kb");
        std::fs::create_dir_all(kb.join("sub")).unwrap();
        std::fs::create_dir_all(kb.join(".kb/meta")).unwrap();
        std::fs::write(kb.join("kb.yaml"), KB_YAML).unwrap();
        for (name, text) in FILES {
            std::fs::write(kb.join(name), format!("---\n{text}")).unwrap();
        }
        // One ledger with no entry, one named by the path of an entry with a numeric id, and one
        // that cannot be read.
        std::fs::write(kb.join(".kb/meta/lost.jsonl"), "").unwrap();
        std::fs::write(kb.join(".kb/meta/num.jsonl"), "").unwrap();
        std::fs::write(kb.join(".kb/meta/hub.jsonl"), "not json\n").unwrap();
        let mut fx = Self {
            tmp,
            db: PathBuf::new(),
            sound: Vec::new(),
        };
        // Files just written carry a hash that a later sync clears; wait until it can.
        fx.run(&json!({"op": "health"}));
        std::thread::sleep(std::time::Duration::from_millis(150));
        fx.db = fx
            .cache_files(|n| n.ends_with(".db") && n != "leases.db")
            .remove(0);
        SqliteIndex::open_without_leases(&fx.db)
            .unwrap()
            .checkpoint_wal();
        let wal = fx.db.with_extension("db-wal");
        assert_eq!(wal.metadata().map_or(0, |m| m.len()), 0, "pages in -wal");
        fx.sound = std::fs::read(&fx.db).unwrap();
        fx
    }

    fn cache_files(&self, pick: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        std::fs::read_dir(self.tmp.path().join("cache"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| pick(p.file_name().unwrap().to_str().unwrap()))
            .collect()
    }

    /// Puts the sound index back, with no lease held and page `page` zeroed (`None`: all of it sound).
    fn damage(&self, page: Option<usize>) {
        let name = self.db.file_name().unwrap().to_str().unwrap().to_owned();
        for old in self.cache_files(|n| n.starts_with(&name) || n.starts_with("leases.db")) {
            std::fs::remove_file(old).unwrap();
        }
        let mut bytes = self.sound.clone();
        if let Some(page) = page {
            bytes[page * PAGE..(page + 1) * PAGE].fill(0);
        }
        std::fs::write(&self.db, bytes).unwrap();
    }

    fn run(&self, request: &Value) -> Value {
        let parsed: Request = serde_json::from_value(request.clone()).unwrap();
        let cache: &Path = &self.tmp.path().join("cache");
        let outcome = Engine::new(self.tmp.path().join("kb"))
            .with_cache_dir(cache.to_path_buf())
            .execute(parsed);
        match outcome {
            Ok(found) => serde_json::to_value(found).unwrap(),
            Err(err) => json!({ "code": err.code, "message": err.to_string() }),
        }
    }

    fn assert_same_answer_whatever_page_is_damaged(&self, request: &Value) -> Value {
        self.damage(None);
        let expected = self.run(request);
        let pages = self.sound.len() / PAGE;
        let mut rebuilt = 0;
        let mut wrong = Vec::new();
        for page in 1..pages {
            self.damage(Some(page));
            let got = self.run(request);
            if got != expected {
                wrong.push(format!("page {}: {got}", page + 1));
            }
            rebuilt += self.cache_files(|n| n.contains(".damaged-")).len().min(1);
        }
        assert!(
            wrong.is_empty(),
            "{request}\nwrong with {} of {pages} pages damaged; sound: {expected}\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert!(rebuilt > 0, "{request} met no damaged page");
        expected
    }
}

#[test]
fn lint_reports_the_same_whatever_page_is_damaged() {
    let fx = Fixture::new();
    let sound =
        fx.assert_same_answer_whatever_page_is_damaged(&json!({"op": "lint", "params": {}}));
    let text = sound.to_string();
    for code in [
        "broken_link",
        "relation_topology",
        "duplicate_id",
        "corrupt_meta",
        "orphan_meta",
        "id is '2024'",
        "unclearable_blocker",
        "claimable_ready_gate",
    ] {
        assert!(text.contains(code), "the KB shows no {code}: {text}");
    }
}

#[test]
fn reads_answer_the_same_whatever_page_is_damaged() {
    let fx = Fixture::new();
    for request in [
        json!({"op": "query", "params": {"text": "Walrus"}}),
        json!({"op": "query", "params": {"where": ["parent=hub"], "include_fields": true}}),
        json!({"op": "neighbors", "params": {"id": "hub", "depth": 2}}),
        json!({"op": "orient", "params": {}}),
        json!({"op": "orient", "params": {"id": "hub"}}),
        json!({"op": "queue_ready", "params": {"leaf_only": true}}),
        json!({"op": "queue_check_ready", "params": {"id": "t-2"}}),
        json!({"op": "queue_oldest", "params": {}}),
        json!({"op": "queue_board", "params": {}}),
        json!({"op": "health"}),
    ] {
        let sound = fx.assert_same_answer_whatever_page_is_damaged(&request);
        assert!(sound.get("code").is_none(), "{request}: {sound}");
    }
    let hinted = json!({"op": "get", "params": {"id": "LEAF"}});
    let sound = fx.assert_same_answer_whatever_page_is_damaged(&hinted);
    assert_eq!(sound["code"], "NOT_FOUND", "{sound}");
}

/// The claim is made before the brief is read. A worker told that the pull failed would pull again,
/// and hold two items while knowing of one.
#[test]
fn a_pull_that_claimed_an_item_names_it_whatever_page_is_damaged() {
    let fx = Fixture::new();
    let pull = |worker: &str| {
        fx.run(&json!({"op": "queue_pull_next", "params": {
            "worker_id": worker, "orient_profile": "dev"
        }}))
    };
    let mut without_brief = 0;
    for page in 1..fx.sound.len() / PAGE {
        fx.damage(Some(page));
        let first = pull("w-1");
        if first.get("code").is_some() {
            assert_eq!(first["code"], "INDEX_ERROR", "page {}: {first}", page + 1);
            let second = pull("w-2");
            assert_eq!(second["item"]["id"], "t-1", "page {}: {second}", page + 1);
            continue;
        }
        assert_eq!(first["item"]["id"], "t-1", "page {}: {first}", page + 1);
        if first.get("orient").is_none() {
            without_brief += 1;
            let warnings = first["warnings"].to_string();
            assert!(warnings.contains("fes orient dev live:t-1"), "{first}");
        }
    }
    assert!(without_brief > 0, "no page kept the brief from being read");
}

#[test]
fn an_orient_that_claimed_an_item_can_be_run_again_whatever_page_is_damaged() {
    let fx = Fixture::new();
    let request = json!({"op": "orient", "params": {
        "profile": "dev", "id": "t-1", "claim_worker": "w-1"
    }});
    for page in 1..fx.sound.len() / PAGE {
        fx.damage(Some(page));
        let mut got = fx.run(&request);
        if got.get("code").is_some() {
            assert_eq!(got["code"], "INDEX_ERROR", "page {}: {got}", page + 1);
            got = fx.run(&request);
        }
        assert_eq!(got["lease"]["worker_id"], "w-1", "page {}: {got}", page + 1);
        assert_eq!(got["sections"]["up"].as_array().unwrap().len(), 2, "{got}");
    }
}
