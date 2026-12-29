//! `fes sync --embed` killed partway keeps what it finished; the next run embeds only the rest.
#![cfg(feature = "semantic")]
#![allow(clippy::unwrap_used)]

use crate::common::{isolated_command, Fes};
use serde_json::Value;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const NOTES: u64 = 150;

fn fes_json(kb: &Path, cache: &Path, args: &[&str]) -> Value {
    let (code, out, err) = Fes::at(kb, cache)
        .args(["--json"])
        .args(args)
        .env("FES2_EMBEDDER", "hash")
        .text();
    assert_eq!(code, 0, "fes {args:?} failed: {err} {out}");
    serde_json::from_str(&out).unwrap()
}

/// How many notes a semantic query reports as not yet embedded.
fn unembedded(kb: &Path, cache: &Path) -> u64 {
    let out = fes_json(kb, cache, &["query", "bond", "--mode", "semantic"]);
    out["not_searched"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(|s| {
            let (_, count) = s
                .strip_prefix("semantic_vectors:")?
                .strip_suffix(" unembedded)")?
                .split_once(" (")?;
            count.parse().ok()
        })
        .unwrap_or(0)
}

fn spawn_embedding(kb: &Path, cache: &Path) -> Child {
    isolated_command(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(kb)
        .args(["--json", "sync", "--embed"])
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_EMBEDDER", "hash")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_killed_sync_embed_resumes_with_only_the_missing_entries() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&kb).unwrap();
    let kb_arg = kb.to_str().unwrap();
    fes_json(&kb, &cache, &["init", kb_arg, "--template", "notes"]);
    let paragraph = "Tax-exempt municipal conduit bond financing disclosure memorandum. ";
    for i in 0..NOTES {
        let body = paragraph.repeat(300);
        std::fs::write(
            kb.join(format!("n-{i}.md")),
            format!("---\nid: n-{i}\ntype: note\ntitle: Note {i}\n---\n\n{body}\n"),
        )
        .unwrap();
    }
    fes_json(&kb, &cache, &["sync"]);
    let total = unembedded(&kb, &cache);
    assert!(total >= NOTES, "{total} entries indexed");

    let mut child = spawn_embedding(&kb, &cache);
    let deadline = Instant::now() + Duration::from_secs(120);
    while unembedded(&kb, &cache) == total {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the run ended without storing anything"
        );
        assert!(Instant::now() < deadline, "nothing stored after 120 s");
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let missing = unembedded(&kb, &cache);
    assert!(
        missing > 0 && missing < total,
        "expected a partly embedded KB, {missing} of {total} missing"
    );
    let resumed = fes_json(&kb, &cache, &["sync", "--embed"]);
    assert_eq!(resumed["entries_embedded"].as_u64(), Some(missing));
    assert_eq!(unembedded(&kb, &cache), 0);

    // A partly stored entry would have been skipped, leaving fewer passages than a clean run.
    let clean = fes_json(&kb, &tmp.path().join("clean-cache"), &["sync", "--embed"]);
    let count = |v: &Value, key: &str| v[key].as_u64().unwrap();
    assert_eq!(
        count(&resumed, "chunks_embedded") + count(&resumed, "chunks_skipped"),
        count(&clean, "chunks_embedded")
    );
}
