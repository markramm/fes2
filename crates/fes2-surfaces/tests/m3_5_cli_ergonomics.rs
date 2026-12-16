#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

fn utc_today_ymd() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn run_fes(cwd: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_TRUSTED_LIBRARY_FILES")
        .arg("-C")
        .arg(cwd)
        .args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn cli_kb_registry_add_discover_list_remove_atomic() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb1 = tmp.path().join("workspace").join("kb-one");
    let kb2 = tmp.path().join("workspace").join("kb-two");
    let ext_kb = tmp.path().join("external-kb");
    for dir in [&kb1, &kb2, &ext_kb] {
        let (code, _, err) = run_fes(
            tmp.path(),
            &[],
            &["init", dir.to_str().unwrap(), "--template", "notes"],
        );
        assert_eq!(code, 0, "stderr: {err}");
    }

    let cfg_path = tmp.path().join("cfg").join("config.toml");
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"main\"\nbanner = \"keep\"\n\n[libraries.sibling]\nkeep_kb = \"{}\"\n",
            ext_kb.display()
        ),
    )
    .unwrap();
    let envs = [
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];

    let (c, out, e) = run_fes(
        tmp.path(),
        &envs,
        &["kb", "add", "ext", ext_kb.to_str().unwrap(), "--json"],
    );
    assert_eq!(c, 0, "stderr: {e}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["action"],
        "added"
    );

    let (c, out, e) = run_fes(
        tmp.path(),
        &envs,
        &[
            "kb",
            "discover",
            tmp.path().join("workspace").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["added_count"],
        2
    );

    let (c, md_out, e) = run_fes(tmp.path(), &envs, &["--format", "markdown", "kb", "list"]);
    assert_eq!(c, 0, "stderr: {e}");
    assert!(md_out.contains("| Library | KB |"));

    let (c, out, e) = run_fes(tmp.path(), &envs, &["kb", "remove", "ext", "--json"]);
    assert_eq!(c, 0, "stderr: {e}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["action"],
        "removed"
    );

    let cfg_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_raw.contains("banner = \"keep\""), "{cfg_raw}");
    assert!(cfg_raw.contains("[libraries.sibling]"), "{cfg_raw}");
}

#[test]
fn cli_library_trust_unlocks_escaping_paths_preserving_siblings() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let ext_kb = tmp.path().join("external-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &[],
            &["init", ext_kb.to_str().unwrap(), "--template", "notes"]
        )
        .0,
        0
    );

    let cfg_path = tmp.path().join("cfg").join("config.toml");
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"main\"\nbanner = \"keep\"\n\n[libraries.sibling]\nkeep_kb = \"{}\"\n",
            ext_kb.display()
        ),
    )
    .unwrap();
    let envs = [
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];

    let ws_trust = tmp.path().join("ws-trust");
    std::fs::create_dir_all(&ws_trust).unwrap();
    std::fs::write(
        ws_trust.join(".fes2-library.toml"),
        "library = \"ws-trust\"\n\n[kbs]\next = \"../external-kb\"\n",
    )
    .unwrap();

    let (fail_code, _, fail_err) = run_fes(&ws_trust, &envs, &["health", "--json"]);
    assert_ne!(fail_code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&fail_err).unwrap()["error"]["code"],
        "LIBRARY_TRUST_VIOLATION"
    );

    let (tr_code, tr_out, tr_err) = run_fes(&ws_trust, &envs, &["library", "trust", "--json"]);
    assert_eq!(tr_code, 0, "stderr: {tr_err}");
    assert_eq!(
        serde_json::from_str::<Value>(&tr_out).unwrap()["already_trusted"],
        false
    );

    let (ok_code, ok_out, ok_err) = run_fes(&ws_trust, &envs, &["health", "--json"]);
    assert_eq!(ok_code, 0, "stderr: {ok_err}");
    assert_eq!(
        serde_json::from_str::<Value>(&ok_out).unwrap()["library"],
        "ws-trust"
    );

    let cfg_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_raw.contains("banner = \"keep\""), "{cfg_raw}");
    assert!(cfg_raw.contains("keep_kb ="), "{cfg_raw}");
}

fn seed_software_kb(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let cache = tmp.path().join("cache");
    let kb_dir = tmp.path().join("proj-kb");
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];
    let (c, _, e) = run_fes(
        tmp.path(),
        &envs,
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "proj",
            "--template",
            "software",
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
    let cmds: &[&[&str]] = &[
        &[
            "create",
            "-t",
            "adr",
            "--title",
            "Adopt FeS2",
            "--tag",
            "arch",
            "--tag",
            "rust",
            "--body",
            "Decision details.",
        ],
        &[
            "create",
            "-t",
            "adr",
            "--title",
            "Historical Baseline",
            "-f",
            "date=2025-03-15",
            "--tag",
            "arch",
            "--body",
            "Older decision.",
        ],
        &[
            "create",
            "-t",
            "validation",
            "--id",
            "val-clippy",
            "--title",
            "Clippy clean",
            "-f",
            "category=style",
            "-f",
            "check_command=cargo clippy",
            "-f",
            "pass_criteria=exit 0",
            "--tag",
            "rust",
            "--body",
            "Rule body.",
        ],
        &[
            "create",
            "-t",
            "convention",
            "--id",
            "conv-docs",
            "--title",
            "Document public items",
            "-f",
            "category=docs",
            "--tag",
            "docs",
            "--body",
            "Convention body.",
        ],
    ];
    for args in cmds {
        let (code, _, err) = run_fes(&kb_dir, &envs, args);
        assert_eq!(code, 0, "cmd {args:?} failed: {err}");
    }
    (kb_dir, cache)
}

#[test]
fn cli_software_template_auto_date_link_and_lint() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_software_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    let (c, got_adr, e) = run_fes(&kb_dir, &envs, &["get", "adr-0001", "--json"]);
    assert_eq!(c, 0, "stderr: {e}");
    assert_eq!(
        serde_json::from_str::<Value>(&got_adr).unwrap()["fields"]["date"],
        utc_today_ymd()
    );

    let (lc, link_out, le) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-clippy", "validates", "adr-0001", "--json"],
    );
    assert_eq!(lc, 0, "stderr: {le}");
    assert_eq!(
        serde_json::from_str::<Value>(&link_out).unwrap()["changed"],
        true
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &envs,
            &["link", "conv-docs", "governs", "adr-0001", "--json"],
        )
        .0,
        0
    );

    let (nb_c, nb_out, nb_e) = run_fes(&kb_dir, &envs, &["neighbors", "adr-0001", "--json"]);
    assert_eq!(nb_c, 0, "stderr: {nb_e}");
    assert_eq!(
        serde_json::from_str::<Value>(&nb_out).unwrap()["edges"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let (lint_c, lint_out, lint_e) = run_fes(&kb_dir, &envs, &["lint", "--json"]);
    assert_eq!(lint_c, 0, "stderr: {lint_e}");
    let lint_json: Value = serde_json::from_str(&lint_out).unwrap();
    assert_eq!(lint_json["error_count"], 0);
    assert_eq!(lint_json["warning_count"], 0);
}

#[test]
fn cli_tags_timeline_sort_mtime_and_markdown_output() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_software_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    let (tc, tags_raw, te) = run_fes(&kb_dir, &envs, &["tags", "--json"]);
    assert_eq!(tc, 0, "stderr: {te}");
    let tags_json: Value = serde_json::from_str(&tags_raw).unwrap();
    let tag_buckets = tags_json["facets"]["tags"].as_array().unwrap();
    assert!(tag_buckets
        .iter()
        .any(|b| b["value"] == "arch" && b["count"] == 2));
    assert!(tag_buckets
        .iter()
        .any(|b| b["value"] == "rust" && b["count"] == 2));

    let (tc_md, tags_md, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "tags"]);
    assert_eq!(tc_md, 0);
    assert!(tags_md.contains("| Tag | Count |"));
    assert!(tags_md.contains("| arch | 2 |"));

    let (tl_c, tl_out, tl_e) = run_fes(&kb_dir, &envs, &["timeline", "2025-01..2025-12", "--json"]);
    assert_eq!(tl_c, 0, "stderr: {tl_e}");
    let tl_json: Value = serde_json::from_str(&tl_out).unwrap();
    assert_eq!(tl_json["total"], 1);
    assert_eq!(tl_json["hits"][0]["id"], "adr-0002");

    let (tl_md_c, tl_md, _) = run_fes(
        &kb_dir,
        &envs,
        &["--format", "markdown", "timeline", "2025"],
    );
    assert_eq!(tl_md_c, 0);
    assert!(tl_md.contains("| Ref | Type | Date |"));
    assert!(tl_md.contains("proj:adr-0002"));

    for (rel, offset_secs) in [
        ("standards/conv-docs.md", 100u64),
        ("standards/val-clippy.md", 500),
    ] {
        let f = std::fs::File::options()
            .write(true)
            .open(kb_dir.join(rel))
            .unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset_secs))
            .unwrap();
    }
    let (mc, m_out, me) = run_fes(
        &kb_dir,
        &envs,
        &[
            "query",
            "-t",
            "validation",
            "-t",
            "convention",
            "--sort",
            "-mtime",
            "--json",
        ],
    );
    assert_eq!(mc, 0, "stderr: {me}");
    let m_json: Value = serde_json::from_str(&m_out).unwrap();
    assert_eq!(m_json["hits"][0]["id"], "val-clippy");
    assert_eq!(m_json["hits"][1]["id"], "conv-docs");
}
