#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const LEGACY_TEST_KB_YAML: &str = r#"
version: 2
name: patcher-cli
types:
  ticket:
    default_path: "tickets/{id}.md"
    fields:
      status:
        type: select
        options: [draft, ready, done]
        default: draft
      priority:
        type: select
        options: [low, medium, high]
        default: medium
      owner:
        type: text
        required: true
      meta_map:
        type: object
        properties: {}
      notes_meta:
        type: object
        properties:
          reviewer: { type: text, required: true }
    state_machine:
      field: status
      initial: draft
      states: [draft, ready, done]
      transitions:
        - { from: draft, to: [ready] }
        - { from: ready, to: [done] }
      state_requirements:
        ready:
          - path: notes_meta.reviewer
            non_empty: true
  note:
    default_path: "notes/{id}.md"
    fields: {}
"#;

fn run_fes(cwd: &Path, cache: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(cwd)
        .env("FES2_CACHE_DIR", cache)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_fes_json(cwd: &Path, cache: &Path, args: &[&str]) -> Value {
    let (code, stdout, stderr) = run_fes(cwd, cache, args);
    assert_eq!(code, 0, "args={args:?} stderr: {stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn setup_kb(tmp: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let kb_dir = tmp.path().join("patcher-cli");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("tickets")).unwrap();
    std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), LEGACY_TEST_KB_YAML).unwrap();
    (kb_dir, cache_dir)
}

const MULTI_CLI_NOTE: &str = concat!(
    "---\n",
    "id: multi-cli\n",
    "title: Multi-line CLI Blocks\n",
    "type: note\n",
    "---\n\n",
    "## Evidence\n",
    "Line one of wrapped paragraph\n",
    "Line two with $42M claim\n",
    "Line three closing. ^para-trail\n\n",
    "Standalone line alpha\n",
    "Standalone line beta.\n",
    "^para-stand\n",
);

#[test]
fn cli_section_and_get_report_multiline_block_line_ranges() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    std::fs::write(kb_dir.join("notes/multi-cli.md"), MULTI_CLI_NOTE).unwrap();

    let (code, stdout, stderr) = run_fes(
        &kb_dir,
        &cache_dir,
        &["section", "multi-cli", "^para-trail", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sec: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(sec["selector"], "block:^para-trail");
    assert_eq!(sec["start_line"], 8);
    assert_eq!(sec["end_line"], 10);
    assert_eq!(
        sec["content"],
        "Line one of wrapped paragraph\nLine two with $42M claim\nLine three closing. ^para-trail\n"
    );

    let (code_s, stdout_s, stderr_s) = run_fes(
        &kb_dir,
        &cache_dir,
        &["section", "multi-cli", "--block", "^para-stand", "--json"],
    );
    assert_eq!(code_s, 0, "stderr: {stderr_s}");
    let sec_s: Value = serde_json::from_str(&stdout_s).unwrap();
    assert_eq!(sec_s["selector"], "block:^para-stand");
    assert_eq!(sec_s["start_line"], 12);
    assert_eq!(sec_s["end_line"], 14);
    assert_eq!(
        sec_s["content"],
        "Standalone line alpha\nStandalone line beta.\n^para-stand\n"
    );

    let (g_code, g_out, g_err) = run_fes(&kb_dir, &cache_dir, &["get", "multi-cli", "--json"]);
    assert_eq!(g_code, 0, "stderr: {g_err}");
    let got: Value = serde_json::from_str(&g_out).unwrap();
    let spans = got["spans"].as_array().unwrap();
    let trail_span = spans
        .iter()
        .find(|s| s["selector"] == "^para-trail")
        .unwrap();
    assert_eq!(trail_span["start_line"], 8);
    assert_eq!(trail_span["end_line"], 10);
}

#[test]
fn cli_patch_replace_block_handles_multiline_and_dry_run() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    let note_path = kb_dir.join("notes/multi-cli.md");
    std::fs::write(&note_path, MULTI_CLI_NOTE).unwrap();

    let before = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["section", "multi-cli", "^para-trail", "--json"],
    );
    let old_hash = before["value_hash"].as_str().unwrap().to_owned();

    // `--dry-run --json` previews replacing the entire multi-line paragraph without mutating disk.
    let dr_json = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "multi-cli",
            "--replace-block",
            "^para-trail",
            "--content",
            "Single crisp replacement.",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(dr_json["dry_run"], true);
    assert_eq!(dr_json["changed"], true);
    let diff = dr_json["diff"].as_str().unwrap();
    assert!(diff.contains("-Line one of wrapped paragraph"), "{diff}");
    assert!(diff.contains("-Line two with $42M claim"), "{diff}");
    assert!(
        diff.contains("+Single crisp replacement. ^para-trail"),
        "{diff}"
    );
    assert_eq!(std::fs::read_to_string(&note_path).unwrap(), MULTI_CLI_NOTE);

    // Apply `--replace-block` on trailing and standalone multi-line blocks and re-verify via `fes section`.
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "multi-cli",
            "--replace-block",
            "^para-trail",
            "--content",
            "Single crisp replacement.",
            "--json",
        ],
    );
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "multi-cli",
            "--replace-block",
            "para-stand",
            "--content",
            "Replaced stand 1\nReplaced stand 2",
            "--json",
        ],
    );

    let after_sec = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["section", "multi-cli", "^para-trail", "--json"],
    );
    assert_eq!(
        (
            after_sec["start_line"].as_u64(),
            after_sec["end_line"].as_u64()
        ),
        (Some(8), Some(8))
    );
    assert_eq!(
        after_sec["content"],
        "Single crisp replacement. ^para-trail\n"
    );
    assert_ne!(after_sec["value_hash"].as_str().unwrap(), old_hash);

    let after_s = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["section", "multi-cli", "^para-stand", "--json"],
    );
    assert_eq!(
        (after_s["start_line"].as_u64(), after_s["end_line"].as_u64()),
        (Some(10), Some(12))
    );
    assert_eq!(
        after_s["content"],
        "Replaced stand 1\nReplaced stand 2\n^para-stand\n"
    );
}

#[test]
fn cli_patch_replace_block_preserves_crlf_line_endings() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    let crlf_path = kb_dir.join("notes/crlf-cli.md");
    std::fs::write(
        &crlf_path,
        "---\r\nid: crlf-cli\r\ntitle: CRLF CLI\r\ntype: note\r\n---\r\n\r\nLine A\r\nLine B ^crlf-1\r\n",
    )
    .unwrap();
    let (c_code, _, c_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "crlf-cli",
            "--replace-block",
            "^crlf-1",
            "--content",
            "New A\nNew B",
            "--json",
        ],
    );
    assert_eq!(c_code, 0, "stderr: {c_err}");
    let on_disk = std::fs::read_to_string(&crlf_path).unwrap();
    assert!(
        on_disk.contains("New A\r\nNew B ^crlf-1\r\n"),
        "{on_disk:?}"
    );
    assert!(!on_disk.contains("Line A"));
}

const LEGACY_CLI_TICKET: &str = concat!(
    "---\n",
    "id: t-cli-legacy\n",
    "title: Legacy CLI Ticket\n",
    "type: ticket\n",
    "status: draft\n",
    "priority: p0-legacy\n",
    "legacy_v1_author: alice\n",
    "tags: # keep tags comment\n",
    "    # inner 4-space comment: with colon\n",
    "    - imported # keep item comment\n",
    "# col0: before body\n",
    "---\n\n",
    "# Legacy CLI Ticket\n\n",
    "Old paragraph line 1\n",
    "Old paragraph line 2 ^blk-old\n",
);

#[test]
fn cli_patch_legacy_entry_preserves_comments_indent_and_special_map_keys() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    let ticket_path = kb_dir.join("tickets/t-cli-legacy.md");
    std::fs::write(&ticket_path, LEGACY_CLI_TICKET).unwrap();

    let (code, stdout, stderr) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "t-cli-legacy",
            "--append",
            "tags=triaged",
            "--replace-block",
            "^blk-old",
            "--content",
            "Clean replacement line 1\nClean replacement line 2",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).unwrap()["changed"],
        true
    );

    let disk_after = std::fs::read_to_string(&ticket_path).unwrap();
    assert!(disk_after.contains(concat!(
        "legacy_v1_author: alice\n",
        "tags: # keep tags comment\n",
        "    # inner 4-space comment: with colon\n",
        "    - imported # keep item comment\n",
        "    - triaged\n",
        "# col0: before body\n",
    )));
    assert!(disk_after.contains("Clean replacement line 1\nClean replacement line 2 ^blk-old\n"));
    assert!(!disk_after.contains("Old paragraph line 1"));

    // Setting an object field with tricky YAML keys round-trips cleanly via CLI.
    let (m_code, _, m_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "t-cli-legacy",
            "--set",
            r#"meta_map={"a:b":"v1","has # hash":"v2","true":"v3","0123":"v4"}"#,
            "--json",
        ],
    );
    assert_eq!(m_code, 0, "stderr: {m_err}");
    let (g_code, g_out, g_err) = run_fes(&kb_dir, &cache_dir, &["get", "t-cli-legacy", "--json"]);
    assert_eq!(g_code, 0, "stderr: {g_err}");
    let got: Value = serde_json::from_str(&g_out).unwrap();
    assert_eq!(got["fields"]["meta_map"]["a:b"], "v1");
    assert_eq!(got["fields"]["meta_map"]["has # hash"], "v2");
    assert_eq!(got["fields"]["meta_map"]["true"], "v3");
    assert_eq!(got["fields"]["meta_map"]["0123"], "v4");
}

#[test]
fn cli_patch_legacy_entry_allows_unset_and_rejects_new_violations_and_bad_transitions() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    let ticket_path = kb_dir.join("tickets/t-cli-legacy.md");
    std::fs::write(&ticket_path, LEGACY_CLI_TICKET).unwrap();

    // Unsetting a legacy undeclared field succeeds.
    let (u_code, _, u_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "t-cli-legacy",
            "--unset",
            "legacy_v1_author",
            "--json",
        ],
    );
    assert_eq!(u_code, 0, "stderr: {u_err}");
    assert!(!std::fs::read_to_string(&ticket_path)
        .unwrap()
        .contains("legacy_v1_author"));

    // Introducing a brand-new undeclared field is strictly rejected with VALIDATION_FAILED (exit 1).
    let (bad_code, bad_out, bad_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "t-cli-legacy",
            "--set",
            "rogue_field=nope",
            "--json",
        ],
    );
    assert_eq!(bad_code, 1, "stdout: {bad_out} stderr: {bad_err}");
    let err_json: Value = serde_json::from_str(&bad_err)
        .or_else(|_| serde_json::from_str(&bad_out))
        .unwrap();
    assert_eq!(err_json["error"]["code"], "VALIDATION_FAILED");

    // Forbidden state transition is strictly rejected with TRANSITION_DENIED (exit 1).
    let (tr_code, tr_out, tr_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["patch", "t-cli-legacy", "--set", "status=done", "--json"],
    );
    assert_eq!(tr_code, 1, "stdout: {tr_out} stderr: {tr_err}");
    let tr_json: Value = serde_json::from_str(&tr_err)
        .or_else(|_| serde_json::from_str(&tr_out))
        .unwrap();
    assert_eq!(tr_json["error"]["code"], "TRANSITION_DENIED");

    // `fes patch --help` documents `--set` and does not reference non-existent `-s` short flag.
    let (help_code, help_out, help_err) = run_fes(&kb_dir, &cache_dir, &["patch", "--help"]);
    assert_eq!(help_code, 0, "stderr: {help_err}");
    assert!(help_out.contains("--set k="), "help:\n{help_out}");
    assert!(!help_out.contains(" -s "), "help:\n{help_out}");
}
