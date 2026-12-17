use chrono::{Duration, Utc};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(
    cwd: &Path,
    args: &[&str],
    stdin_payload: Option<&str>,
) -> Result<(i32, Value, String), String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes2"));
    cmd.env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .arg("--format")
        .arg("json")
        .args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    if let Some(payload) = stdin_payload {
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(payload.as_bytes())
                .map_err(|e| format!("stdin write failed: {e}"))?;
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait failed: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let parsed = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, parsed, stderr))
}

fn run_fes_text(cwd: &Path, args: &[&str]) -> Result<(i32, String, String), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .map_err(|e| format!("exec failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

fn init_research_kb_with_claim(kb_dir: &Path, claim_id: &str) -> Result<(), String> {
    let parent = kb_dir
        .parent()
        .ok_or_else(|| "kb_dir missing parent".to_owned())?;
    let kb_str = kb_dir
        .to_str()
        .ok_or_else(|| "non-utf8 kb_dir".to_owned())?;
    let (c1, _, s1) = run_fes(parent, &["init", kb_str, "--template", "research"], None)?;
    if c1 != 0 {
        return Err(format!("init failed ({c1}): {s1}"));
    }
    let (c2, _, s2) = run_fes(
        kb_dir,
        &[
            "create",
            "-t",
            "claim",
            "--id",
            claim_id,
            "--title",
            "Test Claim",
            "--body",
            "Primary verifiable statement. ^b1",
        ],
        None,
    )?;
    if c2 != 0 {
        return Err(format!("create failed ({c2}): {s2}"));
    }
    Ok(())
}

#[test]
fn sweep_real_proviso_v1_and_legacy_v020_fallback() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("sweep-kb");
    init_research_kb_with_claim(&kb, "c-absence").unwrap();

    let v1_payload = r#"{
        "outcome": "VerifiedAbsence",
        "query": "raw query should never become scope",
        "searched": "PACER civil dockets 2020-2026",
        "asked": [{"source": "pacer", "query": "Acme Holdings"}],
        "probes": [{"source": "pacer", "status": "ok", "hits": 0}],
        "not_searched": ["sealed-dockets"],
        "caveats": ["post-2020 only"],
        "coverage": {
            "is_clean": true,
            "queried": ["pacer"],
            "responsive": ["pacer"],
            "rate_limited": [],
            "errored": [],
            "cache_age_s": 42
        }
    }"#;
    let (c_ok, v_ok, err_ok) = run_fes(
        &kb,
        &["meta", "sweep", "c-absence", "--from-proviso", "-"],
        Some(v1_payload),
    )
    .unwrap();
    assert_eq!(c_ok, 0, "v1 sweep failed: {err_ok}");
    assert_eq!(v_ok["epistemic"]["state"], "supported");
    let rec = &v_ok["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec["verdict"], "supports_absence");
    assert_eq!(rec["scope"], "pacer");
    assert!(rec["note"]
        .as_str()
        .unwrap()
        .contains("PACER civil dockets"));
    assert!(rec["note"].as_str().unwrap().contains("sealed-dockets"));
    assert_eq!(rec["data"]["searched"], "PACER civil dockets 2020-2026");
    assert_eq!(rec["data"]["probes"][0]["source"], "pacer");
    assert_eq!(rec["data"]["coverage"]["queried"][0], "pacer");
    assert_eq!(rec["data"]["coverage"]["responsive"][0], "pacer");
    assert_eq!(rec["data"]["coverage"]["cache_age_s"], 42);

    let legacy_clean = r#"{
        "outcome": "VerifiedAbsence",
        "query": "legacy-raw-query",
        "searched": "SEC EDGAR full-text 2021-2026",
        "probes": [{"source": "sec_edgar", "hits": 0}],
        "coverage": {
            "queried": ["sec_edgar"],
            "responsive": ["sec_edgar"],
            "rate_limited": [],
            "errored": []
        }
    }"#;
    let (c_leg, v_leg, err_leg) = run_fes(
        &kb,
        &["meta", "sweep", "c-absence", "--from-proviso", "-"],
        Some(legacy_clean),
    )
    .unwrap();
    assert_eq!(c_leg, 0, "legacy clean fallback failed: {err_leg}");
    let rec_leg = &v_leg["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec_leg["scope"], "sec_edgar");
    assert_eq!(rec_leg["verdict"], "supports_absence");
    assert_eq!(rec_leg["data"]["is_clean"], true);
    assert_eq!(rec_leg["data"]["coverage"]["is_clean"], true);

    for bad in [
        r#"{"outcome":"VerifiedAbsence","coverage":{"queried":[],"rate_limited":[],"errored":[]}}"#,
        r#"{"outcome":"VerifiedAbsence","coverage":{"queried":["sec_edgar"],"rate_limited":["sec_edgar"],"errored":[]}}"#,
        r#"{"outcome":"VerifiedAbsence","coverage":{"queried":["sec_edgar"],"rate_limited":[],"errored":["sec_edgar"]}}"#,
        r#"{"outcome":"VerifiedAbsence","coverage":{"is_clean":false,"queried":["sec_edgar"],"rate_limited":[],"errored":[]}}"#,
    ] {
        let (code, _, _) = run_fes(
            &kb,
            &["meta", "sweep", "c-absence", "--from-proviso", "-"],
            Some(bad),
        )
        .unwrap();
        assert_eq!(code, 1, "expected rejection for unclean payload: {bad}");
    }
}

#[test]
fn sweep_extract_absence_and_ocr_refusal() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("sweep-ext-kb");
    init_research_kb_with_claim(&kb, "c-ext").unwrap();

    let extract_absence = r#"{
        "outcome": "VerifiedAbsence",
        "target": "https://example.gov/filings/report-2026.pdf",
        "raw_sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "archived": {
            "raw": {"filename": "report-2026.ba7816bf8f01.pdf", "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
            "extracted": {"filename": "report-2026.ba7816bf8f01.txt", "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}
        },
        "provenance": {"verbatim_text_layer": true, "extractor": "pypdf"},
        "searched": "Full native PDF text layer grep for 'subsidiary'"
    }"#;
    let (c_ext, v_ext, e_ext) = run_fes(
        &kb,
        &["meta", "sweep", "c-ext", "--from-proviso", "-"],
        Some(extract_absence),
    )
    .unwrap();
    assert_eq!(c_ext, 0, "extract absence failed: {e_ext}");
    let rec = &v_ext["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec["verdict"], "supports_absence");
    assert_eq!(rec["scope"], "https://example.gov/filings/report-2026.pdf");
    assert_eq!(
        rec["data"]["raw_sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(rec["data"]["verbatim_text_layer"], true);
    assert!(rec["data"]["archived"]["extracted"]["sha256"].is_string());

    for bad_extract in [
        r#"{"outcome":"Hit","grep_matched":false,"target":"https://example.gov/scan.pdf","provenance":{"verbatim_text_layer":false}}"#,
        r#"{"outcome":"VerifiedAbsence","target":"https://example.gov/scan.pdf","provenance":{"verbatim_text_layer":false}}"#,
    ] {
        let (code, _, _) = run_fes(
            &kb,
            &["meta", "sweep", "c-ext", "--from-proviso", "-"],
            Some(bad_extract),
        )
        .unwrap();
        assert_eq!(code, 1, "expected OCR sweep refusal for: {bad_extract}");
    }
}

#[test]
fn sweep_investigate_bundles_and_operational_blockers() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("sweep-inv-kb");
    init_research_kb_with_claim(&kb, "c-inv").unwrap();

    let inv_complete = r#"{
        "outcome": "VerifiedAbsence",
        "investigated_sources": ["pacer", "sec_edgar"],
        "summary": {"is_complete": true, "total_hits": 0},
        "outcomes": {
            "pacer": {"outcome": "VerifiedAbsence", "coverage": {"is_clean": true}},
            "sec_edgar": {"outcome": "VerifiedAbsence", "coverage": {"is_clean": true}}
        }
    }"#;
    let (c_inv, v_inv, e_inv) = run_fes(
        &kb,
        &["meta", "sweep", "c-inv", "--from-proviso", "-"],
        Some(inv_complete),
    )
    .unwrap();
    assert_eq!(c_inv, 0, "complete investigate bundle failed: {e_inv}");
    let rec_inv = &v_inv["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec_inv["verdict"], "supports_absence");
    assert_eq!(rec_inv["scope"], "pacer, sec_edgar");

    let inv_incomplete = r#"{
        "outcome": "VerifiedAbsence",
        "investigated_sources": ["pacer", "sec_edgar"],
        "summary": {"is_complete": false},
        "outcomes": {
            "pacer": {"outcome": "VerifiedAbsence", "coverage": {"is_clean": true}},
            "sec_edgar": {"outcome": "RateLimited"}
        }
    }"#;
    let (c_inc, v_inc, s_inc) = run_fes(
        &kb,
        &["meta", "sweep", "c-inv", "--from-proviso", "-"],
        Some(inv_incomplete),
    )
    .unwrap();
    assert_eq!(c_inc, 1);
    let combined = format!("{v_inc}{s_inc}");
    assert!(
        combined.contains("work-log"),
        "expected work-log suggestion: {combined}"
    );

    for blocker in ["AccessBlocker", "RateLimited", "AwaitingHuman", "Held"] {
        let payload = format!(r#"{{"outcome":"{blocker}","scope":"pacer"}}"#);
        let (code, _, _) = run_fes(
            &kb,
            &["meta", "sweep", "c-inv", "--from-proviso", "-"],
            Some(&payload),
        )
        .unwrap();
        assert_eq!(code, 1, "blocker {blocker} must be refused");
    }
}

#[test]
fn verify_from_proviso_discovery_tier_guard() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("verify-tier-kb");
    init_research_kb_with_claim(&kb, "c-tier").unwrap();

    for disc in ["web", "news", "gdelt"] {
        let disc_hit = format!(
            r#"{{"outcome":"Hit","asked":[{{"source":"{disc}"}}],"results":[{{"url":"https://news.example/story"}}],"coverage":{{"is_clean":true,"queried":["{disc}"]}}}}"#
        );
        let (c_disc, _, s_disc) = run_fes(
            &kb,
            &["meta", "verify", "c-tier", "--from-proviso", "-"],
            Some(&disc_hit),
        )
        .unwrap();
        assert_eq!(c_disc, 1, "{disc} must not auto-promote");
        assert!(s_disc.contains("--source-tier"), "{s_disc}");

        let (c_t3, _, _) = run_fes(
            &kb,
            &[
                "meta",
                "verify",
                "c-tier",
                "--from-proviso",
                "-",
                "--source-tier",
                "3",
            ],
            Some(&disc_hit),
        )
        .unwrap();
        assert_eq!(c_t3, 1, "{disc} tier 3 must not promote to verified");
    }
}

#[test]
fn verify_from_proviso_search_hits() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("verify-search-kb");
    init_research_kb_with_claim(&kb, "c-ver").unwrap();

    let search_hit = r#"{
        "outcome": "Hit",
        "asked": [{"source": "sec_edgar", "query": "Acme Corp 10-K"}],
        "coverage": {
            "is_clean": true,
            "queried": ["sec_edgar"],
            "responsive": ["sec_edgar"],
            "cache_age_s": 86400
        },
        "results": [{
            "title": "Form 10-K",
            "url": "https://www.sec.gov/Archives/edgar/data/12345/0001.htm",
            "snippet": "Total revenue was $4.2M.",
            "meta": {"record_id": "edgar-00012345-25-000001"}
        }]
    }"#;

    let (c_no_tier, _, s_no_tier) = run_fes(
        &kb,
        &["meta", "verify", "c-ver", "--from-proviso", "-"],
        Some(search_hit),
    )
    .unwrap();
    assert_eq!(c_no_tier, 1, "missing --source-tier must fail");
    assert!(s_no_tier.contains("--source-tier"), "{s_no_tier}");

    let args_1b = [
        "meta",
        "verify",
        "c-ver",
        "--target",
        "^b1",
        "--from-proviso",
        "-",
        "--source-tier",
        "1B",
        "--note",
        "Confirmed via SEC EDGAR live hit",
    ];
    let (c_s, v_s, e_s) = run_fes(&kb, &args_1b, Some(search_hit)).unwrap();
    assert_eq!(c_s, 0, "search verify failed: {e_s}");
    assert_eq!(v_s["epistemic"]["state"], "verified");
    let rec_s = &v_s["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(
        rec_s["source_ref"],
        "https://www.sec.gov/Archives/edgar/data/12345/0001.htm"
    );
    assert_eq!(
        rec_s["data"]["proviso_record"],
        "proviso:record:edgar-00012345-25-000001"
    );
    assert_eq!(rec_s["data"]["source_tier"], "1B");
    let expected_yesterday = (Utc::now() - Duration::seconds(86400))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(rec_s["data"]["as_of"], expected_yesterday);

    let record_only_hit = r#"{"outcome":"Hit","asked":[{"source":"pacer"}],"results":[{"meta":{"record_id":"docket-42"}}],"coverage":{"is_clean":true,"queried":["pacer"],"cache_age_s":null}}"#;
    let (c_r, v_r, e_r) = run_fes(
        &kb,
        &[
            "meta",
            "verify",
            "c-ver",
            "--from-proviso",
            "-",
            "--source-tier",
            "1B",
        ],
        Some(record_only_hit),
    )
    .unwrap();
    assert_eq!(c_r, 0, "record-only verify failed: {e_r}");
    let rec_r = &v_r["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec_r["source_ref"], "proviso:record:docket-42");
}

#[test]
fn verify_from_proviso_extract_native_and_ocr_hits() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("verify-ext-kb");
    init_research_kb_with_claim(&kb, "c-ver-ext").unwrap();

    let extract_hit = r#"{
        "outcome": "Hit",
        "target": "https://example.gov/contract-2026.pdf",
        "raw_sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "grep_matched": true,
        "provenance": {"verbatim_text_layer": true, "extractor": "pypdf"},
        "archived": {
            "raw": {"sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
            "extracted": {"sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}
        },
        "matches": [
            {"page": 14, "offset": 2048, "text": "Total ceiling shall not exceed $4,250,000."}
        ],
        "coverage": {"is_clean": true, "queried": ["extract"], "cache_age_s": null}
    }"#;
    let (c_ex_no_tier, _, _) = run_fes(
        &kb,
        &["meta", "verify", "c-ver-ext", "--from-proviso", "-"],
        Some(extract_hit),
    )
    .unwrap();
    assert_eq!(
        c_ex_no_tier, 1,
        "arbitrary extract URL must not auto-promote to 1A"
    );

    let (c_ex, v_ex, e_ex) = run_fes(
        &kb,
        &[
            "meta",
            "verify",
            "c-ver-ext",
            "--from-proviso",
            "-",
            "--source-tier",
            "1A",
            "--note",
            "Verified directly against archived contract PDF",
        ],
        Some(extract_hit),
    )
    .unwrap();
    assert_eq!(c_ex, 0, "extract verify failed: {e_ex}");
    let rec_ex = &v_ex["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(
        rec_ex["source_ref"],
        "https://example.gov/contract-2026.pdf"
    );
    assert_eq!(
        rec_ex["data"]["source_hash"],
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        rec_ex["data"]["layer_hash"],
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(rec_ex["data"]["source_locator"], "page:14,offset:2048");
    assert_eq!(rec_ex["data"]["verbatim_text_layer"], true);

    let ocr_hit = r#"{
        "outcome": "Hit",
        "target": "https://example.gov/scanned-exhibit.pdf",
        "raw_sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "grep_matched": true,
        "provenance": {"verbatim_text_layer": false, "extractor": "tesseract"},
        "matches": [{"page": 3, "line": 12, "text": "Exhibit B signed"}]
    }"#;
    let (c_oh, v_oh, e_oh) = run_fes(
        &kb,
        &[
            "meta",
            "verify",
            "c-ver-ext",
            "--from-proviso",
            "-",
            "--source-tier",
            "1A",
        ],
        Some(ocr_hit),
    )
    .unwrap();
    assert_eq!(c_oh, 0, "OCR hit verify failed: {e_oh}");
    let rec_oh = &v_oh["records"].as_array().unwrap().last().unwrap()["record"];
    assert_eq!(rec_oh["data"]["verbatim_text_layer"], false);
    assert_eq!(rec_oh["data"]["source_locator"], "page:3,line:12");
}

#[test]
fn verify_from_proviso_refusals_and_pipefail_cli_help() {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("verify-ref-kb");
    init_research_kb_with_claim(&kb, "c-ref").unwrap();

    for payload in [
        r#"{"outcome":"VerifiedAbsence","coverage":{"is_clean":true}}"#,
        r#"{"outcome":"AccessBlocker"}"#,
        r#"{"outcome":"RateLimited"}"#,
        r#"{"outcome":"AwaitingHuman"}"#,
        r#"{"outcome":"Held"}"#,
        r#"{"outcome":"Hit","grep_matched":false,"target":"https://example.gov/scan.pdf","provenance":{"verbatim_text_layer":false}}"#,
    ] {
        let (code, _, _) = run_fes(
            &kb,
            &[
                "meta",
                "verify",
                "c-ref",
                "--from-proviso",
                "-",
                "--source-tier",
                "1A",
            ],
            Some(payload),
        )
        .unwrap();
        assert_eq!(code, 1, "expected verify refusal for: {payload}");
    }

    let (hc1, verify_help, _) = run_fes_text(&kb, &["meta", "verify", "--help"]).unwrap();
    assert_eq!(hc1, 0);
    assert!(verify_help.contains("pipefail") && verify_help.contains("--from-proviso"));
    let (hc2, sweep_help, _) = run_fes_text(&kb, &["meta", "sweep", "--help"]).unwrap();
    assert_eq!(hc2, 0);
    assert!(sweep_help.contains("pipefail") && sweep_help.contains("is_complete"));
}
