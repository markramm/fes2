#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

const LINK_KB_YAML: &str = r#"
version: 2
name: link-cas
types:
  note:
    default_path: "notes/{id}.md"
    fields:
      related:
        type: ref_list
"#;

fn run_fes_with_stdin(
    cwd: &Path,
    cache: &Path,
    args: &[&str],
    stdin_payload: Option<&str>,
) -> (i32, Value, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C")
        .arg(cwd)
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_NO_DAEMON", "1")
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_payload {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let parsed = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    (code, parsed, stderr)
}

fn setup_link_kb(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), LINK_KB_YAML).unwrap();
    let (c1, _, e1) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "create",
            "--id",
            "src-1",
            "--title",
            "Source",
            "--body",
            "Original body.",
        ],
        None,
    );
    assert_eq!(c1, 0, "create src-1 failed: {e1}");
    let (c2, _, e2) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "create",
            "--id",
            "dst-1",
            "--title",
            "Target",
            "--body",
            "Target body.",
        ],
        None,
    );
    assert_eq!(c2, 0, "create dst-1 failed: {e2}");
    (kb_dir, cache_dir)
}

fn setup_research_claim(tmp: &TempDir, claim_id: &str) -> (PathBuf, PathBuf) {
    let kb_dir = tmp.path().join("research-kb");
    let cache_dir = tmp.path().join("cache");
    let (c1, _, e1) = run_fes_with_stdin(
        tmp.path(),
        &cache_dir,
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--template",
            "research",
        ],
        None,
    );
    assert_eq!(c1, 0, "init failed: {e1}");
    let (c2, _, e2) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "create",
            "-t",
            "claim",
            "--id",
            claim_id,
            "--title",
            "Review Claim",
            "--body",
            "Claim text. ^b1",
        ],
        None,
    );
    assert_eq!(c2, 0, "create claim failed: {e2}");
    (kb_dir, cache_dir)
}

#[test]
fn cli_link_forwards_expect_frontmatter_and_body_hashes() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_link_kb(&tmp);
    let run_link = |extra: &[&str]| {
        let mut args = vec!["--json", "link", "src-1", "related", "dst-1"];
        args.extend_from_slice(extra);
        run_fes_with_stdin(&kb_dir, &cache_dir, &args, None)
    };

    let (cg, got, eg) = run_fes_with_stdin(&kb_dir, &cache_dir, &["--json", "get", "src-1"], None);
    assert_eq!(cg, 0, "get failed: {eg}");
    let fm_hash_1 = got["frontmatter_hash"].as_str().unwrap().to_owned();
    let body_hash_1 = got["body_hash"].as_str().unwrap().to_owned();

    // 1. Only --expect-body-hash on a frontmatter mutation -> INVALID_ARGUMENT (exit 2).
    let (c_only_body, v_only_body, _) = run_link(&["--expect-body-hash", &body_hash_1]);
    assert_eq!(c_only_body, 2);
    assert_eq!(v_only_body["error"]["code"], "INVALID_ARGUMENT");

    // 2. Stale --expect-frontmatter-hash -> CONFLICT (exit 1).
    let bogus = "blake3:0000000000000000000000000000000000000000000000000000000000000000";
    let (c_stale_fm, v_stale_fm, _) = run_link(&["--expect-frontmatter-hash", bogus]);
    assert_eq!(c_stale_fm, 1);
    assert_eq!(v_stale_fm["error"]["code"], "CONFLICT");

    // 3. Concurrent body edit: stale body + matching fm -> CONFLICT.
    let (c_body, v_body, e_body) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "patch",
            "src-1",
            "--expect-body-hash",
            &body_hash_1,
            "--replace-body",
            "-",
        ],
        Some("\nUpdated body concurrently.\n"),
    );
    assert_eq!(c_body, 0, "body patch failed: {e_body}");
    let body_hash_2 = v_body["body_hash"].as_str().unwrap().to_owned();
    assert_ne!(body_hash_2, body_hash_1);

    let (c_stale_both, v_stale_both, _) = run_link(&[
        "--expect-frontmatter-hash",
        &fm_hash_1,
        "--expect-body-hash",
        &body_hash_1,
    ]);
    assert_eq!(c_stale_both, 1);
    assert_eq!(v_stale_both["error"]["code"], "CONFLICT");

    // 4. Matching frontmatter hash succeeds despite the concurrent body edit.
    let (c_ok, v_ok, e_ok) = run_link(&["--expect-frontmatter-hash", &fm_hash_1]);
    assert_eq!(c_ok, 0, "link with matching fm hash failed: {e_ok}");
    assert_eq!(v_ok["changed"], true);
    assert_eq!(v_ok["changed_layers"], json!(["frontmatter"]));

    // 5. Both matching frontmatter and body hashes succeed.
    let fm_hash_2 = v_ok["frontmatter_hash"].as_str().unwrap().to_owned();
    let (c_both, v_both, e_both) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "link",
            "src-1",
            "related",
            "src-1",
            "--expect-frontmatter-hash",
            &fm_hash_2,
            "--expect-body-hash",
            &body_hash_2,
        ],
        None,
    );
    assert_eq!(
        c_both, 0,
        "link with matching fm+body hashes failed: {e_both}"
    );
    assert_eq!(v_both["changed"], true);
    assert_eq!(v_both["changed_layers"], json!(["frontmatter"]));
}

#[test]
fn cli_replace_body_on_eof_frontmatter_preserves_leading_newline_and_fm_hash() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_link_kb(&tmp);
    let eof_path = kb_dir.join("notes/eof-doc.md");
    std::fs::write(
        &eof_path,
        "---\nid: eof-doc\ntitle: EOF Doc\ntype: note\n---",
    )
    .unwrap();

    let (cg, got, eg) =
        run_fes_with_stdin(&kb_dir, &cache_dir, &["--json", "get", "eof-doc"], None);
    assert_eq!(cg, 0, "get eof-doc failed: {eg}");
    let fm_before = got["frontmatter_hash"].as_str().unwrap().to_owned();
    let body_before = got["body_hash"].as_str().unwrap().to_owned();

    let new_body = "\n# EOF Heading\n\nBody with leading blank line.\n";
    let (cp, patched, ep) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "patch",
            "eof-doc",
            "--expect-body-hash",
            &body_before,
            "--replace-body",
            "-",
        ],
        Some(new_body),
    );
    assert_eq!(cp, 0, "replace-body on eof-doc failed: {ep}");
    assert_eq!(patched["changed"], true);
    assert_eq!(patched["frontmatter_hash"], fm_before);
    assert_eq!(patched["changed_layers"], json!(["body"]));

    let (cg2, got2, _) =
        run_fes_with_stdin(&kb_dir, &cache_dir, &["--json", "get", "eof-doc"], None);
    assert_eq!(cg2, 0);
    assert_eq!(got2["body"], new_body);
}

#[test]
fn proviso_sweep_closes_investigate_and_extract_truth_functional_loopholes() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_research_claim(&tmp, "c-proviso");

    let rejected_payloads = [
        // Empty outcomes object/array or missing outcomes in investigate bundle
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{}}"#,
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":[]}"#,
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"investigated_sources":["pacer"]}"#,
        // Unrecognized child outcome ("Error" / "Timeout") with explicit or derived outcome
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{"a":{"outcome":"VerifiedAbsence","coverage":{"is_clean":true}},"b":{"outcome":"Error"}}}"#,
        r#"{"summary":{"is_complete":true},"outcomes":{"a":{"outcome":"VerifiedAbsence","coverage":{"is_clean":true}},"b":{"outcome":"Timeout"}}}"#,
        r#"{"summary":{"is_complete":true},"outcomes":{"a":{"outcome":"Hit"},"b":{"outcome":"Error"}}}"#,
        // Legacy unclean child omitting is_clean (empty queried or non-empty errored)
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{"a":{"outcome":"VerifiedAbsence","coverage":{"queried":["pacer"],"errored":["pacer"]}}}}"#,
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{"a":{"outcome":"VerifiedAbsence"}}}"#,
        // Child extract with verbatim_text_layer != true (false or missing without clean coverage)
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{"doc":{"outcome":"VerifiedAbsence","target":"https://example.gov/scan.pdf","provenance":{"verbatim_text_layer":false}}}}"#,
        r#"{"outcome":"VerifiedAbsence","summary":{"is_complete":true},"outcomes":{"doc":{"outcome":"VerifiedAbsence","target":"https://example.gov/scan.pdf","raw_sha256":"abc"}}}"#,
        // Top-level extract omitting verbatim_text_layer without explicit clean coverage
        r#"{"outcome":"VerifiedAbsence","target":"https://example.gov/doc.pdf","raw_sha256":"abc"}"#,
        r#"{"outcome":"VerifiedAbsence","target":"https://example.gov/doc.pdf","provenance":{}}"#,
        // Contradictory grep_matched == true on VerifiedAbsence
        r#"{"outcome":"VerifiedAbsence","target":"https://example.gov/doc.pdf","grep_matched":true,"provenance":{"verbatim_text_layer":true}}"#,
        r#"{"outcome":"VerifiedAbsence","grep_matched":true,"coverage":{"is_clean":true}}"#,
    ];

    for payload in rejected_payloads {
        let (code, val, _) = run_fes_with_stdin(
            &kb_dir,
            &cache_dir,
            &[
                "--json",
                "meta",
                "sweep",
                "c-proviso",
                "--from-proviso",
                "-",
            ],
            Some(payload),
        );
        assert_eq!(code, 1, "expected rejection for payload: {payload}");
        assert_eq!(
            val["error"]["code"], "VALIDATION_FAILED",
            "expected VALIDATION_FAILED for {payload}, got {val}"
        );
    }

    // Valid extract with explicit clean coverage when verbatim_text_layer is absent succeeds.
    let valid_extract_cov = r#"{
        "outcome": "VerifiedAbsence",
        "target": "https://example.gov/doc.pdf",
        "raw_sha256": "abc123",
        "coverage": {"is_clean": true, "queried": ["extract"], "rate_limited": [], "errored": []}
    }"#;
    let (c_cov, _, e_cov) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "meta",
            "sweep",
            "c-proviso",
            "--from-proviso",
            "-",
        ],
        Some(valid_extract_cov),
    );
    assert_eq!(
        c_cov, 0,
        "valid extract with clean coverage should pass: {e_cov}"
    );

    // Valid investigate bundle with clean search + clean verbatim extract child succeeds.
    let valid_inv = r#"{
        "summary": {"is_complete": true},
        "outcomes": {
            "pacer": {"outcome": "VerifiedAbsence", "coverage": {"is_clean": true}},
            "doc": {"outcome": "VerifiedAbsence", "target": "https://example.gov/doc.pdf", "provenance": {"verbatim_text_layer": true}}
        }
    }"#;
    let (c_inv, _, e_inv) = run_fes_with_stdin(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "meta",
            "sweep",
            "c-proviso",
            "--from-proviso",
            "-",
        ],
        Some(valid_inv),
    );
    assert_eq!(c_inv, 0, "valid investigate bundle should pass: {e_inv}");
}

#[test]
fn proviso_verify_rejects_out_of_range_cache_age_without_panicking() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_research_claim(&tmp, "c-age");

    for bad_age in ["1e20", "1e16", "1e13", "-5", "\"not-a-number\""] {
        let payload = format!(
            r#"{{
                "outcome": "Hit",
                "asked": [{{"source": "sec_edgar"}}],
                "results": [{{"url": "https://www.sec.gov/doc.htm"}}],
                "coverage": {{"is_clean": true, "queried": ["sec_edgar"], "cache_age_s": {bad_age}}}
            }}"#
        );
        let (code, val, stderr) = run_fes_with_stdin(
            &kb_dir,
            &cache_dir,
            &[
                "--json",
                "meta",
                "verify",
                "c-age",
                "--from-proviso",
                "-",
                "--source-tier",
                "1B",
            ],
            Some(&payload),
        );
        assert_eq!(
            code, 1,
            "cache_age_s={bad_age} must fail cleanly (not panic); stderr={stderr}"
        );
        assert_eq!(
            val["error"]["code"], "VALIDATION_FAILED",
            "cache_age_s={bad_age} must return VALIDATION_FAILED, got {val}"
        );
    }
}
