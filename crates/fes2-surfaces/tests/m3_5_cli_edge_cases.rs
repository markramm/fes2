#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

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

fn seed_timeline_kb(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let cache = tmp.path().join("cache");
    let kb_dir = tmp.path().join("tl-kb");
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];
    assert_eq!(
        run_fes(
            tmp.path(),
            &envs,
            &[
                "init",
                kb_dir.to_str().unwrap(),
                "--name",
                "tl",
                "--template",
                "software"
            ],
        )
        .0,
        0
    );

    let entries = [
        ("Leap Day | Pipe", "2024-02-29", "arch"),
        ("New Year", "2025-01-01", "arch"),
        ("Mid Year", "2025-06-15", "rust"),
        ("Year End", "2025-12-31", "rust"),
        ("Future Spring", "2026-03-01", "docs"),
    ];
    for (title, date, tag) in entries {
        let field_date = format!("date={date}");
        let (c, _, e) = run_fes(
            &kb_dir,
            &envs,
            &[
                "create",
                "-t",
                "adr",
                "--title",
                title,
                "-f",
                &field_date,
                "--tag",
                tag,
                "--body",
                "Timeline body.",
            ],
        );
        assert_eq!(c, 0, "create {title} failed: {e}");
    }
    let (c, _, e) = run_fes(
        &kb_dir,
        &envs,
        &[
            "create",
            "-t",
            "validation",
            "--id",
            "val-fmt",
            "--title",
            "Fmt | Check",
            "-f",
            "category=style",
            "-f",
            "check_command=cargo fmt --check",
            "-f",
            "pass_criteria=exit 0",
            "--body",
            "Check body.",
        ],
    );
    assert_eq!(c, 0, "create validation failed: {e}");
    (kb_dir, cache)
}

#[test]
fn cli_timeline_ordering_leap_bounds_open_ranges_and_errors() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_timeline_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    // Bare `timeline` returns all dated entries sorted `date:asc`
    let (c, all_raw, e) = run_fes(&kb_dir, &envs, &["timeline", "--json"]);
    assert_eq!(c, 0, "stderr: {e}");
    let all_json: Value = serde_json::from_str(&all_raw).unwrap();
    let all_dates: Vec<&str> = all_json["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["fields"]["date"].as_str().unwrap())
        .collect();
    assert_eq!(
        all_dates,
        vec![
            "2024-02-29",
            "2025-01-01",
            "2025-06-15",
            "2025-12-31",
            "2026-03-01"
        ]
    );

    // Leap-year YYYY-MM expansion (`2024-02` -> `2024-02-01..2024-02-29`)
    let (c, leap_raw, e) = run_fes(&kb_dir, &envs, &["timeline", "2024-02", "--json"]);
    assert_eq!(c, 0, "stderr: {e}");
    let leap_json: Value = serde_json::from_str(&leap_raw).unwrap();
    assert_eq!(leap_json["total"], 1);
    assert_eq!(leap_json["hits"][0]["fields"]["date"], "2024-02-29");

    // Descending sort inside bounded range
    let (c, desc_raw, e) = run_fes(
        &kb_dir,
        &envs,
        &[
            "timeline",
            "2025-01..2025-12",
            "--sort",
            "date:desc",
            "--json",
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
    let desc_val = serde_json::from_str::<Value>(&desc_raw).unwrap();
    let desc_dates: Vec<&str> = desc_val["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["fields"]["date"].as_str().unwrap())
        .collect();
    assert_eq!(desc_dates, vec!["2025-12-31", "2025-06-15", "2025-01-01"]);

    // Open upper bound `2026..` and open lower bound `..2025-01-01`
    let (c, up_raw, _) = run_fes(&kb_dir, &envs, &["timeline", "2026..", "--json"]);
    assert_eq!(c, 0);
    assert_eq!(serde_json::from_str::<Value>(&up_raw).unwrap()["total"], 1);

    let (c, lo_raw, _) = run_fes(&kb_dir, &envs, &["timeline", "..2025-01-01", "--json"]);
    assert_eq!(c, 0);
    assert_eq!(serde_json::from_str::<Value>(&lo_raw).unwrap()["total"], 2);

    // Invalid range & zero limit rejected with exit code 2
    assert_eq!(run_fes(&kb_dir, &envs, &["timeline", "..", "--json"]).0, 2);
    assert_eq!(
        run_fes(&kb_dir, &envs, &["timeline", "--limit", "0", "--json"]).0,
        2
    );
}

#[test]
fn cli_link_idempotency_dry_run_and_cas_conflict() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_timeline_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    let (dc, d_out, de) = run_fes(
        &kb_dir,
        &envs,
        &[
            "link",
            "val-fmt",
            "validates",
            "adr-0001",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(dc, 0, "stderr: {de}");
    let d_json: Value = serde_json::from_str(&d_out).unwrap();
    assert_eq!(d_json["dry_run"], true);
    assert_eq!(d_json["changed"], true);
    assert!(d_json["diff"].as_str().unwrap().contains("adr-0001"));

    let (c1, out1, e1) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-fmt", "validates", "adr-0001", "--json"],
    );
    assert_eq!(c1, 0, "stderr: {e1}");
    assert_eq!(
        serde_json::from_str::<Value>(&out1).unwrap()["changed"],
        true
    );

    let (c2, out2, e2) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-fmt", "validates", "adr-0001", "--json"],
    );
    assert_eq!(c2, 0, "stderr: {e2}");
    assert_eq!(
        serde_json::from_str::<Value>(&out2).unwrap()["changed"],
        false
    );

    let (_, got_raw, _) = run_fes(&kb_dir, &envs, &["get", "val-fmt", "--json"]);
    assert_eq!(
        serde_json::from_str::<Value>(&got_raw).unwrap()["fields"]["validates"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let (cc, _, ce) = run_fes(
        &kb_dir,
        &envs,
        &[
            "link",
            "val-fmt",
            "validates",
            "adr-0002",
            "--expect-hash",
            "blake3:deadbeef",
            "--json",
        ],
    );
    assert_eq!(cc, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&ce).unwrap()["error"]["code"],
        "CONFLICT"
    );
}

#[test]
fn cli_link_validation_errors_and_broken_target_lint() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_timeline_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    assert_eq!(
        run_fes(
            &kb_dir,
            &envs,
            &["link", "val-fmt", "", "adr-0001", "--json"]
        )
        .0,
        2
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &envs,
            &["link", "val-fmt", "validates", "", "--json"]
        )
        .0,
        2
    );
    let (uc, _, ue) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-fmt", "unknown_rel", "adr-0001", "--json"],
    );
    assert_eq!(uc, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&ue).unwrap()["error"]["code"],
        "VALIDATION_FAILED"
    );

    let (mc_refuse, _, me_refuse) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-fmt", "validates", "missing-adr", "--json"],
    );
    assert_eq!(mc_refuse, 1, "expected missing target refusal");
    assert_eq!(
        serde_json::from_str::<Value>(&me_refuse).unwrap()["error"]["code"],
        "NOT_FOUND"
    );

    let (mc, m_out, me) = run_fes(
        &kb_dir,
        &envs,
        &[
            "link",
            "val-fmt",
            "validates",
            "missing-adr",
            "--force",
            "--json",
        ],
    );
    assert_eq!(mc, 0, "stderr: {me}");
    assert_eq!(
        serde_json::from_str::<Value>(&m_out).unwrap()["changed"],
        true
    );

    let (lc, l_out, _) = run_fes(&kb_dir, &envs, &["lint", "--rule", "broken_link", "--json"]);
    assert_eq!(lc, 5);
    let l_json: Value = serde_json::from_str(&l_out).unwrap();
    assert!(l_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule"] == "broken_link"
            && f["message"].as_str().unwrap().contains("missing-adr")));
}

#[test]
fn cli_registry_markdown_and_defaults_preservation() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_timeline_kb(&tmp);
    let cfg_path = tmp.path().join("cfg").join("config.toml");
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"prod\"\n\n[defaults]\nformat = \"text\"\n\n[[extra_profiles]]\nname = \"ops\"\n\n[libraries.sibling]\nkeep = \"{}\"\n",
            kb_dir.display()
        ),
    )
    .unwrap();
    let envs = [
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];

    let (c, add_md, e) = run_fes(
        tmp.path(),
        &envs,
        &[
            "--format",
            "markdown",
            "kb",
            "add",
            "tl",
            kb_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
    assert!(add_md.contains("- **added** `prod:tl`"));

    let (c, disc_md, e) = run_fes(
        tmp.path(),
        &envs,
        &[
            "--format",
            "markdown",
            "kb",
            "discover",
            kb_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
    assert!(disc_md.contains("## Discovered Knowledge Bases (`prod`)"));
    assert!(disc_md.contains("| `tl` | existing |"));

    let ws_trust = tmp.path().join("ws-trust");
    std::fs::create_dir_all(&ws_trust).unwrap();
    std::fs::write(
        ws_trust.join(".fes2-library.toml"),
        "library = \"ws-trust\"\n[kbs]\n",
    )
    .unwrap();
    let (c, tr_md, _) = run_fes(
        &ws_trust,
        &envs,
        &["--format", "markdown", "library", "trust"],
    );
    assert_eq!(c, 0);
    assert!(tr_md.contains("- **trusted** library `ws-trust`"));
    let (c, tr_again, _) = run_fes(&ws_trust, &envs, &["library", "trust", "--json"]);
    assert_eq!(c, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&tr_again).unwrap()["already_trusted"],
        true
    );

    let cfg_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_raw.contains("[defaults]"), "{cfg_raw}");
    assert!(cfg_raw.contains("[[extra_profiles]]"), "{cfg_raw}");
    assert!(cfg_raw.contains("[libraries.sibling]"), "{cfg_raw}");
}

#[test]
fn cli_markdown_format_shapes_for_query_get_orient_schema_neighbors_lint() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_timeline_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    let (_, q_md, _) = run_fes(
        &kb_dir,
        &envs,
        &[
            "--format",
            "markdown",
            "query",
            "-t",
            "adr",
            "--fields",
            "date",
            "--group-by",
            "type",
        ],
    );
    assert!(q_md.contains("## Query Results (`local-tl`)"));
    assert!(q_md.contains("| Ref | Type | Date | Epistemic | Title | Path |"));
    assert!(q_md.contains("Leap Day \\| Pipe"));
    assert!(q_md.contains("### Facet: `type`"));

    let (_, q_nodate, _) = run_fes(
        &kb_dir,
        &envs,
        &["--format", "markdown", "query", "-t", "validation"],
    );
    assert!(q_nodate.contains("| Ref | Type | Epistemic | Title | Path |"));
    assert!(q_nodate.contains("Fmt \\| Check"));

    let (_, get_full, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "get", "adr-0001"]);
    assert!(get_full.contains("# Leap Day | Pipe (`tl:adr-0001`)"));
    assert!(get_full.contains("- Fields:"));

    let (_, get_nofields, _) = run_fes(
        &kb_dir,
        &envs,
        &["--format", "markdown", "get", "adr-0001", "--no-fields"],
    );
    assert!(!get_nofields.contains("- Fields:"));

    let (_, orient_md, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "orient"]);
    assert!(orient_md.contains("# Library: `local-tl`"));
    assert!(orient_md.contains("| KB | Entries | Types |"));

    let (_, schema_md, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "schema"]);
    assert!(schema_md.contains("# Schema (`local-tl`)"));
    assert!(schema_md.contains("| `validation` |"));
    assert!(schema_md.contains("| `convention` |"));

    let (_, health_md, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "health"]);
    assert!(health_md.contains("## Library Health: `local-tl`"));

    assert_eq!(
        run_fes(
            &kb_dir,
            &envs,
            &["link", "val-fmt", "validates", "adr-0001", "--json"]
        )
        .0,
        0
    );
    let (_, nb_md, _) = run_fes(
        &kb_dir,
        &envs,
        &["--format", "markdown", "neighbors", "val-fmt"],
    );
    assert!(nb_md.contains("## Neighbors: `tl:val-fmt` (1 edges)"));
    assert!(nb_md.contains("| Direction | Relation | Target | Epistemic | Hop |"));

    let (lint_c, lint_md, _) = run_fes(&kb_dir, &envs, &["--format", "markdown", "lint"]);
    assert_eq!(lint_c, 0);
    assert!(lint_md.contains("## Lint Report (`local-tl`)"));
    assert!(lint_md.contains("_No lint findings._"));
}

#[test]
fn cli_stage3_bare_config_timeline_validation_rfc3339_md_alias_and_discover_conflicts() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    let root = tmp.path().join("scan");
    let kb_conflict = root.join("conflict-a");
    let kb_ok = root.join("fresh-b");
    std::fs::create_dir_all(&root).unwrap();

    let envs = [
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
        ("FES2_CONFIG", "bare-config.toml"),
    ];
    for (dir, name) in [(&kb_a, "alpha"), (&kb_conflict, "alpha"), (&kb_ok, "beta")] {
        assert_eq!(
            run_fes(
                tmp.path(),
                &envs,
                &[
                    "init",
                    dir.to_str().unwrap(),
                    "--name",
                    name,
                    "--template",
                    "software"
                ]
            )
            .0,
            0
        );
    }

    // Bare relative FES2_CONFIG=bare-config.toml works cleanly from cwd.
    let mut add_cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    add_cmd
        .current_dir(tmp.path())
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_TRUSTED_LIBRARY_FILES")
        .env("FES2_CACHE_DIR", cache.to_str().unwrap())
        .env("FES2_CONFIG", "bare-config.toml")
        .args(["kb", "add", "alpha", kb_a.to_str().unwrap(), "--json"]);
    let add_out = add_cmd.output().unwrap();
    assert_eq!(
        add_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    assert!(tmp.path().join("bare-config.toml").is_file());

    let cfg_abs = tmp.path().join("bare-config.toml");
    let cfg_envs = [
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
        ("FES2_CONFIG", cfg_abs.to_str().unwrap()),
    ];

    // `fes kb discover` text and markdown report conflict counts.
    let (dc, d_txt, de) = run_fes(
        tmp.path(),
        &cfg_envs,
        &["kb", "discover", root.to_str().unwrap(), "--format", "text"],
    );
    assert_eq!(dc, 0, "stderr: {de}");
    assert!(d_txt.contains("conflicts=1"), "discover text:\n{d_txt}");

    // `--format md` alias works for `kb list`.
    let (lc, l_md, le) = run_fes(tmp.path(), &cfg_envs, &["--format", "md", "kb", "list"]);
    assert_eq!(lc, 0, "stderr: {le}");
    assert!(
        l_md.contains("## Registered Knowledge Bases"),
        "md:\n{l_md}"
    );

    // RFC3339 date on Dec 31 is included in `timeline 2025` / `timeline 2025-12`,
    // while malformed/inverted ranges fail with exit 2.
    let kb_envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];
    assert_eq!(
        run_fes(
            &kb_a,
            &kb_envs,
            &[
                "create",
                "-t",
                "adr",
                "--title",
                "Year End RFC3339",
                "-f",
                "date=2025-12-31T10:00:00Z"
            ]
        )
        .0,
        0
    );
    let (y_c, y_out, y_e) = run_fes(&kb_a, &kb_envs, &["timeline", "2025-12", "--json"]);
    assert_eq!(y_c, 0, "stderr: {y_e}");
    let y_v: Value = serde_json::from_str(&y_out).unwrap();
    assert_eq!(y_v["total"], 1, "expected RFC3339 entry in 2025-12: {y_v}");

    for bad in [
        "not-a-date",
        "2026-13",
        "2026-02-30",
        "2026-12-31..2026-01-01",
    ] {
        let (bc, _, be) = run_fes(&kb_a, &kb_envs, &["timeline", bad, "--json"]);
        assert_eq!(
            bc, 2,
            "expected exit 2 for bad timeline '{bad}', stderr: {be}"
        );
    }
}
