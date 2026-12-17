#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_fes");
    let out = Command::new(bin)
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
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
fn cli_migrate_dry_run_and_out_json_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-kb");
    let out = tmp.path().join("migrated-kb");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: clean-kb\ntypes:\n  note:\n    meta_fields:\n      - sources[].verified\n    fields:\n      sources:\n        type: list\n",
    )
    .unwrap();
    std::fs::write(
        src.join("entry.md"),
        "---\nid: legacy-1\ntitle: Legacy One\ntype: note\nsources:\n  - title: Official Filing\n    url: https://www.sec.gov/filing/1\n    verified: true\n---\n\n# Legacy One\n\nBody text.\n",
    )
    .unwrap();

    let (dry_code, dry_out, dry_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(dry_code, 0, "stderr: {dry_err}");
    let dry_json: Value = serde_json::from_str(&dry_out).unwrap();
    assert_eq!(dry_json["dry_run"], true);
    assert_eq!(dry_json["entries_migrated"], 1);
    assert!(!out.exists());

    let (mig_code, mig_out, mig_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--name",
            "clean-kb",
            "--format",
            "json",
        ],
    );
    assert_eq!(mig_code, 0, "stderr: {mig_err}");
    let mig_json: Value = serde_json::from_str(&mig_out).unwrap();
    assert_eq!(mig_json["kbs_migrated"][0], "clean-kb");
    assert_eq!(mig_json["entries_migrated"], 1);
    assert_eq!(mig_json["meta_records_written"], 1);
    assert_eq!(mig_json["moved_fields"]["sources[].verified"], 1);

    let (get_code, get_out, get_err) = run_fes(
        &out,
        &["get", "legacy-1", "--with-meta-fields", "--format", "json"],
    );
    assert_eq!(get_code, 0, "stderr: {get_err}");
    let got: Value = serde_json::from_str(&get_out).unwrap();
    assert_eq!(got["meta_fields"]["sources"][0]["verified"], true);
    assert_eq!(got["epistemic"]["stale_anchors"], 0);
}

#[test]
fn cli_migrate_help_and_normalize_types_type_map_dry_run_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let (help_code, help_out, help_err) = run_fes(tmp.path(), &["migrate", "--help"]);
    assert_eq!(help_code, 0, "stderr: {help_err}");
    assert!(
        help_out.contains("--normalize-types"),
        "help missing --normalize-types: {help_out}"
    );
    assert!(
        help_out.contains("--type-map"),
        "help missing --type-map: {help_out}"
    );

    let src = tmp.path().join("legacy-cli");
    let out = tmp.path().join("migrated-cli");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::create_dir_all(src.join("datasets")).unwrap();

    std::fs::write(
        src.join("kb.yaml"),
        "name: cli-kb\nignore_globs:\n  - \"datasets/**\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("datasets/raw.md"),
        "---\nid: [broken\n---\nIgnored.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/n1.md"),
        "---\n# Header comment\nid: n1\ntitle: One\ntype: research_note\nz_key: last\na_key: first\n---\n\nBody 1.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/n2.md"),
        "---\nid: n2\ntitle: Two\ntype: legacy_memo\n---\n\nBody 2.\n",
    )
    .unwrap();
    let map_file = tmp.path().join("map.yaml");
    std::fs::write(&map_file, "legacy_memo: note\n").unwrap();

    let (dry_code, dry_out, dry_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "text",
        ],
    );
    assert_eq!(dry_code, 0, "stderr: {dry_err}");
    assert!(dry_out.contains("types_normalized=2"), "dry_out={dry_out}");
    assert!(
        dry_out.contains("-type: research_note") && dry_out.contains("+type: research-note"),
        "dry_out={dry_out}"
    );
    assert!(!out.exists());

    let (mig_code, mig_out, mig_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(mig_code, 0, "stderr: {mig_err}");
    let mig_json: Value = serde_json::from_str(&mig_out).unwrap();
    assert_eq!(mig_json["types_normalized"], 2);
    assert_eq!(mig_json["files_scanned"], 2);

    let (lint_code, lint_out, lint_err) = run_fes(&out, &["lint", "--format", "json"]);
    assert_eq!(lint_code, 0, "stderr: {lint_err}; out: {lint_out}");

    let (idem_code, idem_out, idem_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            out.to_str().unwrap(),
            "--in-place",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(idem_code, 0, "stderr: {idem_err}");
    let idem_json: Value = serde_json::from_str(&idem_out).unwrap();
    assert_eq!(idem_json["types_normalized"], 0);
    assert_eq!(idem_json["entries_migrated"], 0);
    assert!(idem_json.get("diffs").is_none());
}

fn write_pin_norm_cli_fixture(
    tmp: &Path,
    src: &Path,
) -> (std::path::PathBuf, Vec<u8>, &'static str) {
    std::fs::create_dir_all(src.join("notes")).unwrap();
    let map_file = tmp.join("pin-map.yaml");
    std::fs::write(&map_file, "legacy_memo: note\n").unwrap();

    let mut missing_id_bom = Vec::from(&[0xEF, 0xBB, 0xBF][..]);
    missing_id_bom.extend_from_slice(
        b"---\r\n# Keep header comment\r\ntitle: \"Pinned And Normalized\"\r\ntype: \"Research Note\" # inline note\r\nz_key: zeta\r\na_key: alpha\r\n---\r\n\r\nExact CRLF body.\r\n",
    );
    std::fs::write(src.join("notes/draft.md"), &missing_id_bom).unwrap();

    std::fs::write(
        src.join("notes/mapped.md"),
        "---\nid: m1\ntitle: Mapped\ntype: legacy_memo\n---\n\nBody m1.\n",
    )
    .unwrap();

    let canonical = "---\nid: c1\ntitle: Canonical\ntype: claim\n---\n\nCanonical body.\n";
    std::fs::write(src.join("notes/canon.md"), canonical).unwrap();
    (map_file, missing_id_bom, canonical)
}

fn assert_pin_norm_cli_idempotent(cwd: &Path, out: &Path, map_file: &Path) {
    let (idem_json_code, idem_json_out, idem_json_err) = run_fes(
        cwd,
        &[
            "migrate",
            out.to_str().unwrap(),
            "--in-place",
            "--force",
            "--pin-ids",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(idem_json_code, 0, "stderr: {idem_json_err}");
    let idem_json: Value = serde_json::from_str(&idem_json_out).unwrap();
    assert_eq!(idem_json["ids_pinned"], 0);
    assert_eq!(idem_json["ids_preserved"], 3);
    assert_eq!(idem_json["types_normalized"], 0);
    assert_eq!(idem_json["entries_migrated"], 0);
    assert!(idem_json.get("diffs").is_none());

    let (idem_txt_code, idem_txt_out, idem_txt_err) = run_fes(
        cwd,
        &[
            "migrate",
            out.to_str().unwrap(),
            "--in-place",
            "--force",
            "--pin-ids",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--format",
            "text",
        ],
    );
    assert_eq!(idem_txt_code, 0, "stderr: {idem_txt_err}");
    assert!(
        idem_txt_out.contains("ids_pinned=0 ids_preserved=3"),
        "{idem_txt_out}"
    );
    assert!(
        !idem_txt_out.contains("types_normalized="),
        "{idem_txt_out}"
    );
}

#[test]
fn cli_migrate_pin_ids_normalize_types_dry_run_json_text_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("pin-norm-src");
    let out = tmp.path().join("pin-norm-out");
    let (map_file, missing_id_bom, canonical) = write_pin_norm_cli_fixture(tmp.path(), &src);

    let (dry_json_code, dry_json_out, dry_json_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--pin-ids",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(dry_json_code, 0, "stderr: {dry_json_err}");
    let dry_json: Value = serde_json::from_str(&dry_json_out).unwrap();
    assert_eq!(dry_json["dry_run"], true);
    assert_eq!(dry_json["pin_ids"], true);
    assert_eq!(dry_json["ids_pinned"], 1);
    assert_eq!(dry_json["ids_preserved"], 2);
    assert_eq!(dry_json["types_normalized"], 2);
    assert_eq!(dry_json["entries_migrated"], 2);
    let diffs = dry_json["diffs"].as_array().unwrap();
    assert_eq!(diffs.len(), 2);
    assert!(diffs.iter().any(|d| {
        let s = d.as_str().unwrap();
        s.contains("+id: draft") && s.contains("+type: research-note # inline note")
    }));
    assert_eq!(
        std::fs::read(src.join("notes/draft.md")).unwrap(),
        missing_id_bom
    );

    let (dry_txt_code, dry_txt_out, dry_txt_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--pin-ids",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "text",
        ],
    );
    assert_eq!(dry_txt_code, 0, "stderr: {dry_txt_err}");
    assert!(dry_txt_out.contains("pin_ids=true"), "{dry_txt_out}");
    assert!(
        dry_txt_out.contains("ids_pinned=1 ids_preserved=2"),
        "{dry_txt_out}"
    );
    assert!(dry_txt_out.contains("types_normalized=2"), "{dry_txt_out}");
    assert!(
        dry_txt_out.contains("+type: research-note # inline note"),
        "{dry_txt_out}"
    );

    let (out_code, out_stdout, out_stderr) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--pin-ids",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(out_code, 0, "stderr: {out_stderr}");
    let out_json: Value = serde_json::from_str(&out_stdout).unwrap();
    assert_eq!(out_json["ids_pinned"], 1);
    assert_eq!(out_json["types_normalized"], 2);

    let draft_after = std::fs::read(out.join("notes/draft.md")).unwrap();
    assert!(draft_after.starts_with(&[0xEF, 0xBB, 0xBF]));
    let draft_str = std::str::from_utf8(&draft_after[3..]).unwrap();
    assert!(draft_str.contains("# Keep header comment\r\n"));
    assert!(draft_str.contains("id: draft\r\n"));
    assert!(draft_str.contains("type: research-note # inline note\r\n"));
    assert!(draft_str.ends_with("\r\n\r\nExact CRLF body.\r\n"));
    assert_eq!(
        std::fs::read_to_string(out.join("notes/canon.md")).unwrap(),
        canonical
    );

    assert_pin_norm_cli_idempotent(tmp.path(), &out, &map_file);
}

#[test]
fn cli_migrate_type_map_errors_and_type_map_only_output() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("a.md"),
        "---\nid: a1\ntitle: A1\ntype: legacy_memo\n---\n\nBody A.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("b.md"),
        "---\nid: b1\ntitle: B1\ntype: research_note\n---\n\nBody B.\n",
    )
    .unwrap();

    // Missing --type-map file -> exit 1 + NOT_FOUND
    let (miss_code, _, miss_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--type-map",
            tmp.path().join("missing.yaml").to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(miss_code, 1);
    let miss_json: Value = serde_json::from_str(&miss_err).unwrap();
    assert_eq!(miss_json["error"]["code"], "NOT_FOUND");

    // Malformed --type-map file -> exit 1 + VALIDATION_FAILED
    let bad_map = tmp.path().join("bad-map.yaml");
    std::fs::write(&bad_map, "legacy_memo: [unclosed\n").unwrap();
    let (bad_code, _, bad_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--type-map",
            bad_map.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(bad_code, 1);
    let bad_json: Value = serde_json::from_str(&bad_err).unwrap();
    assert_eq!(bad_json["error"]["code"], "VALIDATION_FAILED");

    // --type-map ONLY (without --normalize-types) maps legacy_memo -> note and preserves research_note
    let good_map = tmp.path().join("good-map.json");
    std::fs::write(&good_map, r#"{"legacy_memo": "note"}"#).unwrap();
    let (ok_code, ok_out, ok_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--type-map",
            good_map.to_str().unwrap(),
            "--format",
            "text",
        ],
    );
    assert_eq!(ok_code, 0, "stderr: {ok_err}");
    assert!(ok_out.contains("types_normalized=1"), "{ok_out}");
    let out_yaml = std::fs::read_to_string(out.join("kb.yaml")).unwrap();
    assert!(out_yaml.contains("research_note:"), "{out_yaml}");
    assert!(!out_yaml.contains("legacy_memo:"), "{out_yaml}");
}
