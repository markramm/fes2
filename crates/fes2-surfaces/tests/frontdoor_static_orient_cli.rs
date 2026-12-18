#![allow(clippy::unwrap_used)]
//! CLI-level checks for parameterless `fes orient <profile>`.

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn fes(cwd: &Path, cache: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .current_dir(cwd)
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_NO_DAEMON", "1")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn orient_profile_without_id_works_for_static_profiles_and_errors_for_focal_ones() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(kb.join("docs")).unwrap();
    std::fs::write(
        kb.join("kb.yaml"),
        "version: 2\nname: primer-kb\ntypes:\n  note:\n    fields: {}\norient_profiles:\n  primer:\n    budget_words: 400\n    sections:\n      - name: charter\n        source: entry\n        id: charter\n      - name: rules\n        source: file\n        path: \"docs/rules.md#Rules\"\n  focal:\n    budget_words: 200\n    sections:\n      - name: self\n        source: entry\n        id: \"{id}\"\n",
    )
    .unwrap();
    std::fs::write(
        kb.join("docs/rules.md"),
        "# Docs\n\n## Rules\n\nRun lint first.\n",
    )
    .unwrap();
    let (c, _, e) = fes(
        &kb,
        &cache,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "charter",
            "--title",
            "Charter",
            "--body",
            "Ship small.",
        ],
    );
    assert_eq!(c, 0, "{e}");

    let (c, out, e) = fes(&kb, &cache, &["orient", "primer", "--json"]);
    assert_eq!(c, 0, "{e}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["profile"], "primer");
    assert!(
        v.get("focal_entry").is_none() || v["focal_entry"].is_null(),
        "{v}"
    );
    assert_eq!(v["sections"]["charter"][0]["id"], "charter");
    assert!(v["sections"]["rules"][0]["snippet"]
        .as_str()
        .unwrap()
        .contains("Run lint first."));

    let (c, text, e) = fes(&kb, &cache, &["orient", "primer", "--format", "text"]);
    assert_eq!(c, 0, "{e}");
    assert!(
        text.contains("--- charter (1) ---") && text.contains("Run lint first."),
        "{text}"
    );

    let (c, _, e) = fes(&kb, &cache, &["orient", "focal"]);
    assert_eq!(c, 2, "{e}");
    assert!(
        e.contains("INVALID_ARGUMENT") && e.contains("requires an entry ID"),
        "{e}"
    );
    let (c, out, e) = fes(&kb, &cache, &["orient", "focal", "charter", "--json"]);
    assert_eq!(c, 0, "{e}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["focal_entry"]["id"], "charter");
}
