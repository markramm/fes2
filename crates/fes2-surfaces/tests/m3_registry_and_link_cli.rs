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
        .env("FES2_NO_DAEMON", "1")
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

fn init_notes_kb(cwd: &Path, cache: &Path, dir: &Path, name: &str) {
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];
    let (c, _, e) = run_fes(
        cwd,
        &envs,
        &[
            "init",
            dir.to_str().unwrap(),
            "--name",
            name,
            "--template",
            "notes",
        ],
    );
    assert_eq!(c, 0, "stderr: {e}");
}

#[test]
fn cli_kb_add_replace_guard_and_comment_preservation() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    init_notes_kb(tmp.path(), &cache, &kb_a, "alpha");
    init_notes_kb(tmp.path(), &cache, &kb_b, "beta");

    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "# Operator header\ndefault_library = \"work\"\n\n[libraries.work]\nalpha = {{ path = \"{}\", retention_ttl_days = 14 }} # inline\n",
            kb_a.display()
        ),
    )
    .unwrap();
    let envs = [
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];

    // Overwrite existing name without --force -> CONFLICT
    let (c_conf, _, e_conf) = run_fes(
        tmp.path(),
        &envs,
        &["kb", "add", "alpha", kb_b.to_str().unwrap(), "--json"],
    );
    assert_eq!(c_conf, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&e_conf).unwrap()["error"]["code"],
        "CONFLICT"
    );

    // --replace alias works and preserves inline table + comments
    let (c_rep, out_rep, e_rep) = run_fes(
        tmp.path(),
        &envs,
        &[
            "kb",
            "add",
            "alpha",
            kb_b.to_str().unwrap(),
            "--replace",
            "--json",
        ],
    );
    assert_eq!(c_rep, 0, "stderr: {e_rep}");
    assert_eq!(
        serde_json::from_str::<Value>(&out_rep).unwrap()["action"],
        "updated"
    );

    // Duplicate canonical path alias under another name -> CONFLICT
    let (c_dup, _, e_dup) = run_fes(
        tmp.path(),
        &envs,
        &["kb", "add", "dup-name", kb_b.to_str().unwrap(), "--json"],
    );
    assert_eq!(c_dup, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&e_dup).unwrap()["error"]["code"],
        "CONFLICT"
    );

    let cfg_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_raw.contains("# Operator header"), "{cfg_raw}");
    assert!(cfg_raw.contains("# inline"), "{cfg_raw}");
    assert!(cfg_raw.contains("retention_ttl_days = 14"), "{cfg_raw}");
    assert!(!cfg_raw.contains("[libraries.work.alpha]"), "{cfg_raw}");
}

#[test]
fn cli_library_list_and_untrust_preserve_comments_and_sanitize() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let kb_a = tmp.path().join("kb-a");
    init_notes_kb(tmp.path(), &cache, &kb_a, "alpha");

    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "# Header comment\ndefault_library = \"work\"\n\n[libraries.work]\nalpha = \"{}\"\n",
            kb_a.display()
        ),
    )
    .unwrap();
    let envs = [
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let manifest = ws.join(".fes2-library.toml");
    std::fs::write(&manifest, "library = \"ws-lib\"\n[kbs]\n").unwrap();

    assert_eq!(run_fes(&ws, &envs, &["library", "trust", "--json"]).0, 0);

    let (cl_j, list_json_raw, el_j) = run_fes(&ws, &envs, &["library", "list", "--json"]);
    assert_eq!(cl_j, 0, "stderr: {el_j}");
    let list_json: Value = serde_json::from_str(&list_json_raw).unwrap();
    assert_eq!(list_json["default_library"], "work");
    assert_eq!(list_json["libraries"].as_array().unwrap().len(), 1);
    assert_eq!(
        list_json["trusted_library_files"].as_array().unwrap().len(),
        1
    );

    let (cl_t, list_txt, _) = run_fes(&ws, &envs, &["--format", "text", "library", "list"]);
    assert_eq!(cl_t, 0);
    assert!(list_txt.contains("work [default]"), "{list_txt}");
    assert!(list_txt.contains("ws-lib"), "{list_txt}");

    let (cl_m, list_md, _) = run_fes(&ws, &envs, &["--format", "markdown", "library", "list"]);
    assert_eq!(cl_m, 0);
    assert!(list_md.contains("## Registered Libraries"), "{list_md}");
    assert!(list_md.contains("### Trusted Library Files"), "{list_md}");

    let (cu, untrust_out, eu) = run_fes(
        tmp.path(),
        &envs,
        &["library", "untrust", manifest.to_str().unwrap(), "--json"],
    );
    assert_eq!(cu, 0, "stderr: {eu}");
    let untrust_json: Value = serde_json::from_str(&untrust_out).unwrap();
    assert_eq!(untrust_json["removed_count"], 1);
    assert_eq!(untrust_json["library"], "ws-lib");

    let cfg_raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_raw.contains("# Header comment"), "{cfg_raw}");

    // Relative FES2_CONFIG honors `-C <dir>` for `fes library list`
    let rel_envs = [
        ("FES2_CONFIG", "config.toml"),
        ("FES2_CACHE_DIR", cache.to_str().unwrap()),
    ];
    let (cr, rel_out, re) = run_fes(tmp.path(), &rel_envs, &["library", "list", "--json"]);
    assert_eq!(cr, 0, "stderr: {re}");
    let rel_val: Value = serde_json::from_str(&rel_out).unwrap();
    assert_eq!(rel_val["default_library"], "work");
    assert_eq!(rel_val["libraries"].as_array().unwrap().len(), 1);
}

fn seed_software_kb(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let cache = tmp.path().join("cache");
    let kb_dir = tmp.path().join("proj");
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];
    assert_eq!(
        run_fes(
            tmp.path(),
            &envs,
            &[
                "init",
                kb_dir.to_str().unwrap(),
                "--name",
                "proj",
                "--template",
                "software"
            ]
        )
        .0,
        0
    );
    let creates: &[&[&str]] = &[
        &[
            "create",
            "-t",
            "adr",
            "--title",
            "Use TOML Edit",
            "-f",
            "date=2025-05-01",
            "--tag",
            "arch",
            "--tag",
            "rust",
        ],
        &[
            "create",
            "-t",
            "note",
            "--id",
            "note-1",
            "--title",
            "Plain Note",
            "--tag",
            "arch",
        ],
        &[
            "create",
            "-t",
            "validation",
            "--id",
            "val-1",
            "--title",
            "Val One",
            "-f",
            "category=style",
            "-f",
            "check_command=cargo fmt --check",
            "-f",
            "pass_criteria=exit 0",
        ],
    ];
    for args in creates {
        assert_eq!(run_fes(&kb_dir, &envs, args).0, 0, "failed: {args:?}");
    }
    (kb_dir, cache)
}

#[test]
fn cli_link_validation_date_validation_and_tags_json_omits_hits() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = seed_software_kb(&tmp);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    // Bogus calendar date rejected on CLI create
    assert_eq!(
        run_fes(
            &kb_dir,
            &envs,
            &[
                "create",
                "-t",
                "adr",
                "--title",
                "Bad Date",
                "-f",
                "date=2025-02-30",
                "--json"
            ]
        )
        .0,
        1
    );

    // Universal non-link field `tags` rejected cleanly by `fes link`
    let (ltag_c, _, ltag_e) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-1", "tags", "note-1", "--json"],
    );
    assert_eq!(ltag_c, 2);
    assert_eq!(
        serde_json::from_str::<Value>(&ltag_e).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );

    // Link rejects wrong target_types (`note-1` is not `component | adr`), passes with `--force`
    let (lt_c, _, lt_e) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-1", "validates", "note-1", "--json"],
    );
    assert_eq!(lt_c, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&lt_e).unwrap()["error"]["code"],
        "VALIDATION_FAILED"
    );

    let (lf_c, lf_out, lf_e) = run_fes(
        &kb_dir,
        &envs,
        &["link", "val-1", "validates", "note-1", "--force", "--json"],
    );
    assert_eq!(lf_c, 0, "stderr: {lf_e}");
    assert_eq!(
        serde_json::from_str::<Value>(&lf_out).unwrap()["changed"],
        true
    );

    // `fes tags --format json` omits "hits" completely (zero dummy single hit)
    let (tc, tags_raw, te) = run_fes(&kb_dir, &envs, &["tags", "--format", "json"]);
    assert_eq!(tc, 0, "stderr: {te}");
    let tags_val: Value = serde_json::from_str(&tags_raw).unwrap();
    assert!(
        tags_val.get("hits").is_none(),
        "tags JSON must omit hits: {tags_raw}"
    );
    assert_eq!(tags_val["total"], 3);
    assert!(tags_val["facets"]["tags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["value"] == "arch" && b["count"] == 2));

    // `fes tags --format yaml` also omits hits
    let (tyc, tags_yaml, _) = run_fes(&kb_dir, &envs, &["tags", "--format", "yaml"]);
    assert_eq!(tyc, 0);
    assert!(!tags_yaml.contains("\nhits:"), "{tags_yaml}");

    // `fes query --group-by type --facets-only --json` keeps `"hits": []`
    let (qc, q_raw, qe) = run_fes(
        &kb_dir,
        &envs,
        &["query", "--group-by", "type", "--facets-only", "--json"],
    );
    assert_eq!(qc, 0, "stderr: {qe}");
    let q_val: Value = serde_json::from_str(&q_raw).unwrap();
    assert_eq!(q_val["hits"].as_array().map(Vec::len), Some(0));
}
