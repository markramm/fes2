#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use serde_json::Value;
use std::path::Path;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cache: &TestCache, cwd: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = cache
        .fes_command(env!("CARGO_BIN_EXE_fes"), cwd)
        .env("XDG_CONFIG_HOME", cache.state_path())
        .arg("--format")
        .arg("json")
        .args(args)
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
fn strict_fields_patch_refusal_and_lint_error_on_format1() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let strict_dir = tmp.path().join("f1-strict-patch");
    std::fs::create_dir_all(&strict_dir)?;
    std::fs::write(
        strict_dir.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: f1-strict-patch\n",
            "strict_fields: true\n",
            "types:\n",
            "  strict_note:\n",
            "    fields: {}\n",
        ),
    )?;
    std::fs::write(
        strict_dir.join("strict-disk.md"),
        "---\nid: strict-disk\ntitle: Strict On Disk\ntype: strict_note\nrogue_disk: 123\n---\n\nBody.\n",
    )?;

    let (ps, ps_val, _) = run_fes(
        &cache,
        &strict_dir,
        &["patch", "strict-disk", "--set", "another_rogue=456"],
    )?;
    assert_eq!(
        ps, 1,
        "strict_note patch introducing undeclared field must fail"
    );
    assert_eq!(ps_val["error"]["code"], "VALIDATION_FAILED");

    let (ls, ls_val, _) = run_fes(&cache, &strict_dir, &["lint"])?;
    assert_eq!(ls, 1, "lint with error_count > 0 exits 1");
    assert!(
        ls_val["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "strict-disk"
                && f["rule"] == "schema_validation"
                && f["severity"] == "error"),
        "strict_fields: true must emit error in lint: {ls_val}"
    );
    Ok(())
}

#[test]
fn format1_links_lint_broken_cross_kb_malformed_and_schemaless_in_library_toml() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let ws = tmp.path().join("ws-mixed");
    let f1_kb = ws.join("f1");
    let sl_kb = ws.join("schemaless");
    std::fs::create_dir_all(&f1_kb)?;
    std::fs::create_dir_all(&sl_kb)?;

    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"mixed-lib\"\n[kbs]\nf1 = \"f1\"\nschemaless = \"schemaless\"\n",
    )?;
    std::fs::write(
        f1_kb.join("kb.yaml"),
        "version: 1\nmeta_format_version: 0\nname: f1\ntypes:\n  note:\n    fields: {}\n",
    )?;
    std::fs::write(
        f1_kb.join("a.md"),
        concat!(
            "---\n",
            "id: a\n",
            "title: Entry A\n",
            "type: note\n",
            "links:\n",
            "  - target: sl-doc\n",
            "    relation: supports\n",
            "  - target: totally-missing\n",
            "    relation: depends_on\n",
            "  - relation: orphan_without_target\n",
            "---\n\n# Entry A\n",
        ),
    )?;
    std::fs::write(
        sl_kb.join("sl-doc.md"),
        "---\nid: sl-doc\ntitle: Schemaless Doc\n---\n\n# Schemaless Doc\n",
    )?;

    let (oc, o_val, oe) = run_fes(&cache, &ws, &["orient"])?;
    assert_eq!(oc, 0, "orient failed: {oe}");
    assert_eq!(o_val["kbs"].as_array().unwrap().len(), 2);

    let (sc, s_val, se) = run_fes(&cache, &ws, &["schema"])?;
    assert_eq!(sc, 0, "schema failed: {se}");
    assert_eq!(s_val["kbs"].as_array().unwrap().len(), 2);

    let (lc, l_val, le) = run_fes(&cache, &ws, &["lint"])?;
    assert_eq!(lc, 1, "lint with broken links exits 1: {le}");
    let findings = l_val["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| f["rule"] == "broken_link"
            && f["classification"] == "unqualified_cross_kb"
            && f["target_kb"] == "schemaless"),
        "expected unqualified_cross_kb for Format-1 links: {findings:?}"
    );
    assert!(
        findings.iter().any(|f| f["rule"] == "broken_link"
            && f["classification"] == "missing"
            && f["message"]
                .as_str()
                .unwrap_or("")
                .contains("totally-missing")),
        "expected missing broken_link: {findings:?}"
    );
    assert!(
        findings.iter().any(|f| f["rule"] == "schema_validation"
            && f["severity"] == "warning"
            && f["message"].as_str().unwrap_or("").contains("links[2]")),
        "expected malformed links[2] warning: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "unsupported_meta_format" && f["severity"] == "warning"),
        "expected unsupported_meta_format warning for version 0: {findings:?}"
    );

    let cfg_path = tmp.path().join("fes2-config.toml");
    let add_out = cache
        .fes_command(env!("CARGO_BIN_EXE_fes"), &ws)
        .env("FES2_CONFIG", &cfg_path)
        .args([
            "--format",
            "json",
            "kb",
            "add",
            "sl-reg",
            sl_kb.to_str().unwrap(),
        ])
        .output()?;
    assert_eq!(
        add_out.status.code(),
        Some(0),
        "kb add schemaless failed: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    Ok(())
}

#[test]
fn format1_defaults_permissive_for_undeclared_fields_and_warns_in_lint() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let f1_dir = tmp.path().join("f1-default");
    std::fs::create_dir_all(&f1_dir)?;
    std::fs::write(
        f1_dir.join("kb.yaml"),
        "schema_version: 2\nname: f1-default\ntypes:\n  note:\n    fields:\n      status: { type: select, options: [open, done], default: open }\n",
    )?;
    let (c1, _, e1) = run_fes(
        &cache,
        &f1_dir,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n1",
            "--title",
            "Permissive Note",
            "-f",
            "custom_extra=hello",
        ],
    )?;
    assert_eq!(c1, 0, "Format-1 create failed: {e1}");

    let (p1, _, pe1) = run_fes(
        &cache,
        &f1_dir,
        &[
            "patch",
            "n1",
            "--set",
            r#"extra_map={"k":"v"}"#,
            "--set",
            "extra_list=[\"x\",\"y\"]",
        ],
    )?;
    assert_eq!(p1, 0, "Format-1 patch failed: {pe1}");

    let (g1, g_val1, _) = run_fes(&cache, &f1_dir, &["get", "n1"])?;
    assert_eq!(g1, 0);
    assert_eq!(g_val1["fields"]["custom_extra"], "hello");
    assert_eq!(g_val1["fields"]["extra_map"]["k"], "v");
    assert_eq!(
        g_val1["fields"]["extra_list"],
        serde_json::json!(["x", "y"])
    );

    let (l1, l_val1, _) = run_fes(&cache, &f1_dir, &["lint"])?;
    assert_eq!(l1, 0);
    assert_eq!(l_val1["error_count"], 0, "expected 0 errors: {l_val1}");
    assert!(
        l_val1["findings"].as_array().unwrap().iter().any(|f| {
            f["rule"] == "schema_validation"
                && f["severity"] == "warning"
                && f["message"].as_str().unwrap_or("").contains("custom_extra")
        }),
        "expected undeclared field warning: {l_val1}"
    );
    Ok(())
}

#[test]
fn strict_fields_and_allow_undeclared_fields_overrides_on_f1_and_v2() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let strict_dir = tmp.path().join("f1-strict");
    std::fs::create_dir_all(&strict_dir)?;
    std::fs::write(
        strict_dir.join("kb.yaml"),
        concat!(
            "version: 1\n",
            "name: f1-strict\n",
            "strict_fields: true\n",
            "types:\n",
            "  strict_note:\n",
            "    fields: {}\n",
            "  loose_note:\n",
            "    allow_undeclared_fields: true\n",
            "    fields: {}\n",
        ),
    )?;
    let (sc1, sc_val1, _) = run_fes(
        &cache,
        &strict_dir,
        &[
            "create",
            "-t",
            "strict_note",
            "--id",
            "s1",
            "--title",
            "Strict Note",
            "-f",
            "rogue=1",
        ],
    )?;
    assert_eq!(sc1, 1, "strict_note must reject undeclared field");
    assert_eq!(sc_val1["error"]["code"], "VALIDATION_FAILED");

    let (lc1, _, le1) = run_fes(
        &cache,
        &strict_dir,
        &[
            "create",
            "-t",
            "loose_note",
            "--id",
            "l1",
            "--title",
            "Loose Note",
            "-f",
            "rogue=1",
        ],
    )?;
    assert_eq!(lc1, 0, "loose_note override failed: {le1}");

    let v2_loose = tmp.path().join("v2-loose");
    std::fs::create_dir_all(&v2_loose)?;
    std::fs::write(
        v2_loose.join("kb.yaml"),
        "version: 2\nname: v2-loose\nallow_undeclared_fields: true\ntypes:\n  note:\n    fields: {}\n",
    )?;
    let (v2c, _, v2e) = run_fes(
        &cache,
        &v2_loose,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "v2n1",
            "--title",
            "V2 Loose",
            "-f",
            "extra_v2=ok",
        ],
    )?;
    assert_eq!(v2c, 0, "v2 allow_undeclared_fields failed: {v2e}");
    let (v2l, v2l_val, _) = run_fes(&cache, &v2_loose, &["lint"])?;
    assert_eq!(v2l, 0);
    assert_eq!(v2l_val["error_count"], 0);
    assert!(v2l_val["warning_count"].as_u64().unwrap_or(0) >= 1);
    Ok(())
}
