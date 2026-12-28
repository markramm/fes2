#![allow(clippy::unwrap_used)]

use crate::common::isolated_command;
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .current_dir(cwd)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .env("FES2_NO_DAEMON", "1")
        .env("FES2_CACHE_DIR", cache_dir)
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
fn lint_warns_on_unknown_protocol_slots_bad_multi_slot_and_invalid_values() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();

    fs::write(
        root.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: proto-lint\n",
            "types:\n",
            "  event:\n",
            "    protocols:\n",
            "      temporal: { point: date, start: start_d, end: end_d, bogus_slot: foo }\n",
            "      locatable: { lat: lat, lon: lon }\n",
            "      quantifiable: { ceiling: { value: amount } }\n",
            "      financial: [{ value: amount }]\n",
            "      identifiable: { schemes: { doi: doi }, bogus_id: 123 }\n",
            "      synthesizing: { source: refs }\n",
            "      verifiable: { bogus_v: true }\n",
            "    fields:\n",
            "      date: { type: text }\n",
            "      start_d: { type: text }\n",
            "      end_d: { type: text }\n",
            "      lat: { type: text }\n",
            "      lon: { type: text }\n",
            "      amount: { type: number }\n",
            "      doi: { type: text }\n",
            "      refs: { type: list }\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("ev-1.md"),
        "---\ntitle: Bad Event\ntype: event\ndate: not-a-date\nstart_d: 2026-12-30\nend_d: 2026-01-01\nlat: \"999\"\nlon: \"10\"\n---\nBody.\n",
    )
    .unwrap();
    fs::write(
        root.join("ev-year.md"),
        "---\ntitle: Numeric Year Event\ntype: event\ndate: 2024\n---\nBody.\n",
    )
    .unwrap();

    let (_code, stdout, stderr) = run_fes(&root, &cache_dir, &["lint", "--format", "json"]);
    assert!(!stdout.trim().is_empty(), "stderr: {stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let findings = report["findings"].as_array().unwrap();
    let has = |rule: &str, needle: &str| {
        findings
            .iter()
            .any(|f| f["rule"] == rule && f["message"].as_str().unwrap_or("").contains(needle))
    };

    assert!(has("unknown_protocol_slot", "bogus_slot"), "{findings:?}");
    assert!(has("unknown_protocol_slot", "ceiling"), "{findings:?}");
    assert!(has("unknown_protocol_slot", "bare list"), "{findings:?}");
    assert!(has("unknown_protocol_slot", "bogus_id"), "{findings:?}");
    assert!(has("unknown_protocol_slot", "source"), "{findings:?}");
    assert!(has("unknown_protocol_slot", "bogus_v"), "{findings:?}");
    assert!(has("invalid_temporal_value", "not-a-date"), "{findings:?}");
    assert!(
        has("invalid_temporal_value", "start after end"),
        "{findings:?}"
    );
    assert!(has("invalid_coord_value", "999"), "{findings:?}");
    assert!(
        !findings
            .iter()
            .any(|f| f["id"] == "ev-year" && f["rule"] == "invalid_temporal_value"),
        "numeric year 2024 must not trigger invalid_temporal_value: {findings:?}"
    );
}

#[test]
fn schema_orient_show_protocols_and_synthesizing_source_suggests_spoke() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();

    fs::write(
        root.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: proto-ux\n",
            "types:\n",
            "  event:\n",
            "    protocols:\n",
            "      temporal: { point: date }\n",
            "      synthesizing: { spokes: refs }\n",
            "    fields:\n",
            "      date: { type: date }\n",
            "      refs: { type: list }\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("ev-1.md"),
        "---\ntitle: Good Event\ntype: event\ndate: 2026-12-22\n---\nBody.\n",
    )
    .unwrap();

    // fes schema (JSON & text)
    let (sc, sjson, s_err) = run_fes(&root, &cache_dir, &["schema", "--format", "json"]);
    assert_eq!(sc, 0, "stderr: {s_err}");
    let sv: Value = serde_json::from_str(&sjson).unwrap();
    let bound = sv["kbs"][0]["types"]["event"]["protocols"]["bound"]
        .as_array()
        .unwrap();
    assert!(bound.iter().any(|v| v == "temporal"), "{bound:?}");
    assert!(bound.iter().any(|v| v == "synthesizing"), "{bound:?}");

    let (sct, stxt, _) = run_fes(&root, &cache_dir, &["schema", "--format", "text"]);
    assert_eq!(sct, 0);
    assert!(stxt.contains("protocols:"), "{stxt}");
    assert!(stxt.contains("temporal"), "{stxt}");

    // fes orient (text)
    let (oc, otxt, o_err) = run_fes(&root, &cache_dir, &["orient", "--format", "text"]);
    assert_eq!(oc, 0, "stderr: {o_err}");
    assert!(otxt.contains("protocols:"), "{otxt}");
    assert!(otxt.contains("synthesizing"), "{otxt}");

    // synthesizing.source -> did_you_mean spoke (--where and --group-by)
    let (qc, _qout, qerr) = run_fes(
        &root,
        &cache_dir,
        &["query", "--where", "synthesizing.source=ev-1", "--json"],
    );
    assert_ne!(qc, 0);
    assert!(qerr.contains("spoke"), "stderr: {qerr}");

    let (gc, _gout, gerr) = run_fes(
        &root,
        &cache_dir,
        &["query", "--group-by", "synthesizing.source", "--json"],
    );
    assert_ne!(gc, 0);
    assert!(gerr.contains("synthesizing.spoke"), "stderr: {gerr}");

    // --help docs
    let (hc, hout, _) = run_fes(&root, &cache_dir, &["query", "--help"]);
    assert_eq!(hc, 0);
    assert!(hout.contains("temporal.precision"), "{hout}");
    assert!(hout.contains("synthesizing.spoke"), "{hout}");

    let (sync_c, sync_out, _) = run_fes(&root, &cache_dir, &["sync", "--help"]);
    assert_eq!(sync_c, 0);
    assert!(
        sync_out.to_lowercase().contains("incremental"),
        "{sync_out}"
    );
}

#[test]
fn unknown_protocol_group_by_lists_every_supported_field() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("kb.yaml"), "version: 2\nname: demo\n").unwrap();
    let cache_dir = tmp.path().join("cache");
    let args = ["query", "--group-by", "locatable.nope", "--json"];
    let (code, _out, err) = run_fes(&root, &cache_dir, &args);
    assert_ne!(code, 0);
    for field in [
        "locatable.country",
        "quantifiable.kind",
        "temporal.precision",
        "synthesizing.spoke",
        "verifiable.source_tier",
    ] {
        assert!(err.contains(field), "{field} not in: {err}");
    }
}
