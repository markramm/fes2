#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> TestResult {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".gitattributes" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(name);
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .args(["-C", cwd.to_str().unwrap(), "--format", "json"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[test]
fn corpus_bom_crlf_yaml11_preserves_bytes_comments_and_scalars_across_patch() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("bom-crlf-yaml11");
    let cache = tmp.path().join("cache");
    let fixture = workspace_root().join("tests/fixtures/user-kbs/bom-crlf-yaml11");
    copy_dir_recursive(&fixture, &kb_dir)?;

    let entry_path = kb_dir.join("tricky-entry.md");
    let before_bytes = std::fs::read(&entry_path)?;
    assert!(
        before_bytes.starts_with(b"\xEF\xBB\xBF"),
        "fixture must start with UTF-8 BOM"
    );
    assert!(
        before_bytes.windows(2).any(|w| w == b"\r\n"),
        "fixture must use CRLF line endings"
    );

    // sync -> query -> get -> lint
    let (sc, s_val, se) = run_fes(&kb_dir, &cache, &["sync"])?;
    assert_eq!(sc, 0, "sync failed: {se}");
    assert!(s_val["files_indexed"].as_u64().unwrap_or(0) >= 1);

    let (qc, q_val, qe) = run_fes(&kb_dir, &cache, &["query", "CRLF"])?;
    assert_eq!(qc, 0, "query failed: {qe}");
    assert_eq!(q_val["total"], 1);
    assert_eq!(q_val["hits"][0]["id"], "tricky-entry");

    let (gc, g_val, ge) = run_fes(&kb_dir, &cache, &["get", "tricky-entry"])?;
    assert_eq!(gc, 0, "get failed: {ge}");
    assert_eq!(g_val["fields"]["flag_yes"], "yes");
    assert_eq!(g_val["fields"]["flag_no"], "no");
    assert_eq!(g_val["fields"]["flag_on"], "on");
    assert_eq!(g_val["fields"]["flag_off"], "off");
    assert_eq!(g_val["fields"]["code_str"], "0123");
    assert_eq!(g_val["fields"]["version_str"], "1.0");
    let hash = g_val["content_hash"].as_str().unwrap().to_owned();

    // Patch status & set a YAML 1.1 scalar value while preserving comments, BOM, CRLF, and fenced ---
    let (pc, p_val, pe) = run_fes(
        &kb_dir,
        &cache,
        &[
            "patch",
            "tricky-entry",
            "--expect-hash",
            &hash,
            "--set",
            "status=reviewed",
            "--set",
            "flag_on=on",
            "--append",
            "tags=patched",
        ],
    )?;
    assert_eq!(pc, 0, "patch failed: {pe}");
    assert_eq!(p_val["changed"], true);

    let after_bytes = std::fs::read(&entry_path)?;
    assert!(
        after_bytes.starts_with(b"\xEF\xBB\xBF"),
        "UTF-8 BOM must be preserved after patch"
    );
    let after_text = std::str::from_utf8(&after_bytes[3..])?;
    assert!(
        after_text.contains("\r\n"),
        "CRLF line endings must be preserved after patch"
    );
    assert!(
        !after_text.replace("\r\n", "").contains('\n'),
        "patch must not introduce bare LF into a CRLF file"
    );
    assert!(after_text.contains("# Author comment preserved across patches"));
    assert!(after_text.contains("# keep yes comment"));
    assert!(after_text.contains("# leading zero code"));
    assert!(after_text.contains("```yaml\r\n---\r\nsample: yes\r\n---\r\n```"));

    // Verify scalars remain strings (not booleans or numbers) on re-read
    let (gc2, g_val2, ge2) = run_fes(&kb_dir, &cache, &["get", "tricky-entry"])?;
    assert_eq!(gc2, 0, "second get failed: {ge2}");
    assert_eq!(g_val2["fields"]["flag_yes"], "yes");
    assert_eq!(g_val2["fields"]["flag_no"], "no");
    assert_eq!(g_val2["fields"]["flag_on"], "on");
    assert_eq!(g_val2["fields"]["flag_off"], "off");
    assert_eq!(g_val2["fields"]["code_str"], "0123");
    assert_eq!(g_val2["fields"]["version_str"], "1.0");
    assert_eq!(g_val2["fields"]["status"], "reviewed");

    let (lc, l_val, le) = run_fes(&kb_dir, &cache, &["lint"])?;
    assert_eq!(lc, 0, "lint failed: {le}");
    assert_eq!(l_val["error_count"], 0);
    Ok(())
}

#[test]
fn corpus_idless_hand_authored_supports_sync_query_patch_lint_and_pin_ids() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("idless-hand-authored");
    let cache = tmp.path().join("cache");
    let fixture = workspace_root().join("tests/fixtures/user-kbs/idless-hand-authored");
    copy_dir_recursive(&fixture, &kb_dir)?;

    let (sc, _, se) = run_fes(&kb_dir, &cache, &["sync"])?;
    assert_eq!(sc, 0, "sync failed: {se}");

    let (qc, q_val, qe) = run_fes(&kb_dir, &cache, &["query", "Nested YAML metadata"])?;
    assert_eq!(qc, 0, "query failed: {qe}");
    assert_eq!(q_val["total"], 1);
    assert_eq!(q_val["hits"][0]["id"], "notes/field-guide");

    let (gc, g_val, ge) = run_fes(&kb_dir, &cache, &["get", "notes/field-guide"])?;
    assert_eq!(gc, 0, "get failed: {ge}");
    assert_eq!(g_val["fields"]["metadata"]["owner"], "ops-team");
    assert_eq!(g_val["fields"]["metadata"]["review"]["tier"], "standard");
    assert_eq!(g_val["fields"]["metadata"]["review"]["approved"], true);

    // Patch section & field while keeping nested metadata and inline comments untouched
    let (pc, p_val, pe) = run_fes(
        &kb_dir,
        &cache,
        &[
            "patch",
            "notes/field-guide",
            "--set",
            "category=field-ops",
            "--replace-block",
            "obs1",
            "--content",
            "- Updated block preserves nested metadata.",
        ],
    )?;
    assert_eq!(pc, 0, "patch failed: {pe}");
    assert_eq!(p_val["changed"], true);

    let patched_raw = std::fs::read_to_string(kb_dir.join("notes/field-guide.md"))?;
    assert!(patched_raw.contains("# Hand-authored note without explicit id"));
    assert!(patched_raw.contains("# keep inline comment"));
    assert!(patched_raw.contains("tier: standard"));
    assert!(patched_raw.contains("^obs1"));

    // Standalone legacy helper `scripts/fes2-legacy-tools.py pin-ids` inserts explicit id: while preserving comments & nested metadata
    let pinned_out = tmp.path().join("idless-pinned");
    let script = workspace_root().join("scripts/fes2-legacy-tools.py");
    let pin_out = Command::new("python3")
        .arg(&script)
        .args([
            "pin-ids",
            kb_dir.to_str().unwrap(),
            "--out",
            pinned_out.to_str().unwrap(),
            "--json",
        ])
        .output()?;
    assert_eq!(
        pin_out.status.code(),
        Some(0),
        "fes2-legacy-tools.py pin-ids failed: {}",
        String::from_utf8_lossy(&pin_out.stderr)
    );
    let pin_val: Value = serde_json::from_slice(&pin_out.stdout)?;
    assert_eq!(pin_val["ids_pinned"], 2);
    let pinned_raw = std::fs::read_to_string(pinned_out.join("notes/field-guide.md"))?;
    assert!(pinned_raw.contains("id: field-guide"));
    assert!(pinned_raw.contains("# Hand-authored note without explicit id"));

    let (lc, l_val, le) = run_fes(&pinned_out, &cache, &["lint"])?;
    assert_eq!(lc, 0, "lint on pinned KB failed: {le}");
    assert_eq!(l_val["error_count"], 0);
    Ok(())
}

#[test]
fn corpus_legacy_v1_schema_migrates_logs_and_passes_full_lifecycle() -> TestResult {
    let tmp = TempDir::new()?;
    let src_dir = tmp.path().join("legacy-v1-schema");
    let out_dir = tmp.path().join("migrated-v2");
    let cache = tmp.path().join("cache");
    let fixture = workspace_root().join("tests/fixtures/user-kbs/legacy-v1-schema");
    copy_dir_recursive(&fixture, &src_dir)?;

    // Declare meta_fields on version: 1 kb.yaml per ADR-0055 move-only-declared contract
    std::fs::write(
        src_dir.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: legacy-v1-schema\ntypes:\n  note:\n    meta_fields:\n      - work_log\n      - revision_log\n      - verification\n    fields:\n      status:\n        type: text\n",
    )?;

    // Dry-run migrate first
    let (dc, d_val, de) = run_fes(
        tmp.path(),
        &cache,
        &["migrate", src_dir.to_str().unwrap(), "--dry-run"],
    )?;
    assert_eq!(dc, 0, "migrate dry-run failed: {de}");
    assert_eq!(d_val["dry_run"], true);
    assert_eq!(d_val["entries_migrated"], 1);

    // Materialize migrated KB
    let (mc, m_val, me) = run_fes(
        tmp.path(),
        &cache,
        &[
            "migrate",
            src_dir.to_str().unwrap(),
            "--out",
            out_dir.to_str().unwrap(),
        ],
    )?;
    assert_eq!(mc, 0, "migrate failed: {me}");
    assert_eq!(m_val["entries_migrated"], 1);
    assert!(
        m_val["meta_records_written"].as_u64().unwrap_or(0) >= 2,
        "expected work_log + revision_log migrated into .kb/meta/: {m_val}"
    );
    assert_eq!(m_val["moved_fields"]["work_log"], 1);
    assert_eq!(m_val["moved_fields"]["revision_log"], 1);

    // Exercise sync, query, get, meta list, patch, lint on migrated KB
    let (sc, _, se) = run_fes(&out_dir, &cache, &["sync"])?;
    assert_eq!(sc, 0, "sync failed: {se}");

    let (qc, q_val, qe) = run_fes(&out_dir, &cache, &["query", "frontmatter logs"])?;
    assert_eq!(qc, 0, "query failed: {qe}");
    assert_eq!(q_val["total"], 1);
    assert_eq!(q_val["hits"][0]["id"], "legacy-claim-01");

    let (gc, g_val, ge) = run_fes(
        &out_dir,
        &cache,
        &["get", "legacy-claim-01", "--with-meta-fields"],
    )?;
    assert_eq!(gc, 0, "get failed: {ge}");
    assert!(g_val["fields"].get("work_log").is_none());
    assert!(g_val["fields"].get("revision_log").is_none());
    assert!(g_val["meta_fields"].get("work_log").is_some());
    assert!(g_val["meta_fields"].get("revision_log").is_some());

    let (mlc, ml_val, mle) = run_fes(&out_dir, &cache, &["meta", "list", "legacy-claim-01"])?;
    assert_eq!(mlc, 0, "meta list failed: {mle}");
    let kinds: Vec<&str> = ml_val["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["record"]["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"verification"), "kinds: {kinds:?}");
    assert!(kinds.contains(&"work_log"), "kinds: {kinds:?}");
    assert!(kinds.contains(&"pass_log"), "kinds: {kinds:?}");

    let (pc, p_val, pe) = run_fes(
        &out_dir,
        &cache,
        &["patch", "legacy-claim-01", "--append", "tags=migrated-ok"],
    )?;
    assert_eq!(pc, 0, "patch on migrated KB failed: {pe}");
    assert_eq!(p_val["changed"], true);

    let migrated_raw = std::fs::read_to_string(out_dir.join("entries/legacy-claim.md"))?;
    assert!(migrated_raw.contains("# Legacy entry with embedded frontmatter logs"));

    let (lc, l_val, le) = run_fes(&out_dir, &cache, &["lint"])?;
    assert_eq!(lc, 0, "lint on migrated KB failed: {le}");
    assert_eq!(l_val["error_count"], 0);
    Ok(())
}
