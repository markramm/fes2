//! Behavioral tests covering the four accepted CLI hints and guide items:
//! - `target-types-hint-for-cross-kb-types`
//! - `start-only-dates-hint-at-point`
//! - `json-envelope-shape-consistency-and-docs`
//! - `timeline-from-to-hint-and-include-fields-guide`

use crate::common::Fes;
use fes2_model::{ErrorCode, KbSchema};
use serde_json::Value;
use std::error::Error;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn unknown_unqualified_target_type_suggests_kb_colon_type_and_qualified_loads() -> TestResult {
    let bad_yaml = "\
version: 2
name: story
types:
  scene:
    fields:
      faction:
        type: ref
        target_types: [faction]
";
    let err =
        KbSchema::parse_yaml(bad_yaml).expect_err("unqualified unknown target_type must fail");
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    let suggestion = err.suggestion().unwrap_or("");
    assert!(
        suggestion.contains("<kb>:faction"),
        "expected <kb>:type hint in suggestion: {err:?}"
    );

    let ok_yaml = bad_yaml.replace(
        "target_types: [faction]",
        "target_types: [\"lore:faction\"]",
    );
    assert!(KbSchema::parse_yaml(&ok_yaml).is_ok());

    let half = bad_yaml.replace("target_types: [faction]", "target_types: [\"lore:\"]");
    let err = KbSchema::parse_yaml(&half).expect_err("empty type after `<kb>:` must fail");
    let suggestion = err.suggestion().unwrap_or("");
    assert!(
        suggestion.contains("<kb>:<type>") && !suggestion.contains("lore:lore"),
        "{err:?}"
    );
    Ok(())
}

#[test]
fn start_only_temporal_binding_stays_open_ended_while_point_matches_single_date() -> TestResult {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(
        kb.join("kb.yaml"),
        "\
version: 2
name: metrics
types:
  range_metric:
    protocols:
      temporal:
        start: start_date
    fields:
      start_date:
        type: date
  snapshot:
    protocols:
      temporal:
        point: taken_on
    fields:
      taken_on:
        type: date
",
    )?;
    std::fs::write(
        kb.join("open.md"),
        "---\nid: open-1\ntitle: Open Ended\ntype: range_metric\nstart_date: 2026-01-01\n---\nOpen.\n",
    )?;
    std::fs::write(
        kb.join("snap.md"),
        "---\nid: snap-1\ntitle: Snapshot\ntype: snapshot\ntaken_on: 2026-01-01\ndate: 2026-01-01\n---\nPoint.\n",
    )?;

    let (code, val, err) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args([
            "query",
            "--where",
            "temporal.overlaps=2051",
            "--include-fields",
            "--format",
            "json",
        ])
        .json();
    assert_eq!(code, 0, "stderr={err}");
    let hits = val["hits"].as_array().ok_or("hits")?;
    let ids: Vec<&str> = hits.iter().filter_map(|h| h["id"].as_str()).collect();
    assert_eq!(
        ids,
        vec!["open-1"],
        "start-only interval stays open-ended (matches 2051) while point does not: {val}"
    );
    assert_eq!(hits[0]["fields"]["start_date"], "2026-01-01");

    // `fes guide json-shapes`: query omits `fields` by default, timeline keeps only `date`.
    let (qc, query, qerr) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["query", "--type", "snapshot", "--format", "json"])
        .json();
    assert_eq!(qc, 0, "stderr={qerr}");
    assert_eq!(query["hits"][0]["id"], "snap-1");
    assert!(query["hits"][0].get("fields").is_none(), "{query}");
    let (tc, timeline, terr) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["timeline", "2026", "--type", "snapshot", "--format", "json"])
        .json();
    assert_eq!(tc, 0, "stderr={terr}");
    assert_eq!(
        timeline["hits"][0]["fields"],
        serde_json::json!({"date": "2026-01-01"}),
        "{timeline}"
    );
    Ok(())
}

#[test]
fn guides_document_cross_kb_target_types_temporal_point_json_shapes_and_include_fields(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");

    let (sc, schema_guide, serr) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["guide", "schema"])
        .text();
    assert_eq!(sc, 0, "{serr}");
    assert!(
        schema_guide.contains("lore:faction") && schema_guide.contains("<kb>:<type>"),
        "schema guide must show cross-KB target_types: {schema_guide}"
    );
    assert!(
        schema_guide.contains("point:") && schema_guide.contains("open-ended"),
        "schema guide must explain point: vs start:-only: {schema_guide}"
    );

    let (qc, query_guide, qerr) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["guide", "query-syntax"])
        .text();
    assert_eq!(qc, 0, "{qerr}");
    assert!(
        query_guide.contains("--include-fields") && query_guide.contains("--fields"),
        "query-syntax guide must document --include-fields and --fields: {query_guide}"
    );

    let (jc, json_guide, jerr) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["guide", "json-shapes"])
        .text();
    assert_eq!(jc, 0, "{jerr}");
    for needle in [
        "fes query --json",
        "fes timeline --json",
        "hits:",
        "entry_type",
        "fes queue ready --json",
        "items:",
        "disk_status",
        "effective_status",
        "fes orient",
        "focal_entry",
        "sections?:",
        "fes neighbors",
        "edges:",
        "direction",
    ] {
        assert!(
            json_guide.contains(needle),
            "json-shapes guide missing '{needle}': {json_guide}"
        );
    }
    Ok(())
}

#[test]
fn timeline_from_to_flags_suggest_range_and_since_until_not_format() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");

    // JSON mode
    let (code, _, stderr) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args([
            "timeline",
            "--from",
            "2045-01-01",
            "--to",
            "2065-12-31",
            "--json",
        ])
        .text();
    assert_eq!(code, 2);
    let parsed: Value = serde_json::from_str(stderr.trim())?;
    assert_eq!(parsed["error"]["code"], "INVALID_ARGUMENT");
    let sug = parsed["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        sug.contains("START..END") && sug.contains("--since") && sug.contains("--until"),
        "expected START..END and --since/--until hint: {parsed}"
    );
    assert!(
        !stderr.contains("--format"),
        "must not suggest --format for --from: {stderr}"
    );

    // Text mode with `--to`
    let (code2, _, stderr2) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["timeline", "--to", "2065-12-31", "--format", "text"])
        .text();
    assert_eq!(code2, 2);
    assert!(
        stderr2.contains("START..END") && stderr2.contains("--since"),
        "text error must point to START..END and --since/--until: {stderr2}"
    );
    Ok(())
}

#[test]
fn timeline_hint_covers_batch_and_blames_only_the_rejected_flag() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let (_, out, err) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .stdin(Some("[\"timeline\",\"--from\",\"2045\"]\n"))
        .args(["batch"])
        .text();
    assert!(
        out.contains("START..END") && !out.contains("--format"),
        "stdout={out} stderr={err}"
    );

    // Here `--to` is the value of `--sort`; clap rejects `--bogus`.
    let (code, _, stderr) = Fes::at(tmp.path(), &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["timeline", "--sort", "--to", "--bogus", "--json"])
        .text();
    assert_eq!(code, 2);
    assert!(
        stderr.contains("--bogus") && !stderr.contains("START..END"),
        "{stderr}"
    );
    Ok(())
}
