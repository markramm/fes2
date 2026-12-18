use serde_json::Value;
use std::error::Error;
use std::process::Command;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn run_fes(
    args: &[&str],
    cache_dir: Option<&str>,
) -> Result<(i32, String, String), Box<dyn Error>> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes2"));
    cmd.args(args)
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("XDG_CONFIG_HOME");
    if let Some(cache) = cache_dir {
        cmd.env("FES2_CACHE_DIR", cache);
    }
    let out = cmd.output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[test]
fn cli_schema_help_and_subcommand_examples_cover_nested_schema_and_state_rules() -> TestResult {
    let (code, guide, err) = run_fes(&["help", "schema"], None)?;
    assert_eq!(code, 0, "stderr={err}");
    for needle in [
        "object.properties",
        "list.items",
        "state_requirements",
        "any_item_matches",
        "unique_while_open",
        "idx_edge",
        "-f 'obj=",
    ] {
        assert!(guide.contains(needle), "fes help schema missing '{needle}'");
    }

    for (subcmd, needle) in [
        ("schema", "state_requirements"),
        ("create", "schedule="),
        ("patch", "--append"),
    ] {
        let (hc, out, herr) = run_fes(&[subcmd, "--help"], None)?;
        assert_eq!(hc, 0, "{subcmd} --help stderr={herr}");
        assert!(out.contains("EXAMPLES:"), "{subcmd} --help:\n{out}");
        assert!(
            out.contains(needle),
            "{subcmd} --help missing '{needle}':\n{out}"
        );
    }
    Ok(())
}

const EDITORIAL_NESTED_SCHEMA: &str = r#"version: 2
name: editorial
relations:
  owner_ref.lead: { inverse: leads_pitch }
types:
  person:
    fields:
      role: { type: text }
  pitch:
    fields:
      owner_ref:
        type: object
        properties:
          lead: { type: ref, target_types: [person] }
      checks:
        type: list
        items:
          type: object
          properties:
            pass: { type: text, required: true }
            reviewer: { type: ref, target_types: [person] }
"#;

#[test]
fn cli_create_neighbors_and_broken_link_lint_work_end_to_end_on_nested_refs() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("editorial");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(kb_dir.join("kb.yaml"), EDITORIAL_NESTED_SCHEMA)?;

    let kb_s = kb_dir.to_string_lossy().into_owned();
    let cache_s = cache_dir.to_string_lossy().into_owned();

    let (c1, _, e1) = run_fes(
        &[
            "-C",
            &kb_s,
            "create",
            "-t",
            "person",
            "--id",
            "alice",
            "--title",
            "Alice",
            "-f",
            "role=editor",
        ],
        Some(&cache_s),
    )?;
    assert_eq!(c1, 0, "create person failed: {e1}");

    let (c2, _, e2) = run_fes(
        &[
            "-C",
            &kb_s,
            "create",
            "-t",
            "pitch",
            "--id",
            "pitch-1",
            "--title",
            "Pitch 1",
            "-f",
            r#"owner_ref={"lead":"alice"}"#,
            "-f",
            r#"checks=[{"pass":"fact_check","reviewer":"missing-bob"}]"#,
        ],
        Some(&cache_s),
    )?;
    assert_eq!(c2, 0, "create pitch failed: {e2}");

    let (nc, nout, nerr) = run_fes(
        &[
            "-C",
            &kb_s,
            "--json",
            "neighbors",
            "alice",
            "--direction",
            "in",
        ],
        Some(&cache_s),
    )?;
    assert_eq!(nc, 0, "neighbors failed: {nerr}");
    let nb: Value = serde_json::from_str(&nout)?;
    let edges = nb["edges"].as_array().ok_or("missing edges array")?;
    assert_eq!(edges.len(), 1, "edges={edges:?}");
    assert_eq!(edges[0]["relation"], "leads_pitch");
    assert_eq!(edges[0]["id"], "pitch-1");

    let (lc, lout, lerr) = run_fes(
        &["-C", &kb_s, "--json", "lint", "--rule", "broken_link"],
        Some(&cache_s),
    )?;
    assert_eq!(
        lc, 1,
        "expected lint exit code 1 with broken nested link: {lerr}"
    );
    let lint: Value = serde_json::from_str(&lout)?;
    assert_eq!(lint["error_count"], 1, "lint={lint}");
    let msg = lint["findings"][0]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("checks.reviewer") && msg.contains("missing-bob"),
        "{msg}"
    );
    Ok(())
}
