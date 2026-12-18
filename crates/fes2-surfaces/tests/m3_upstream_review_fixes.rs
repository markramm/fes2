#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use fes2_engine::sha256::sha256_bytes_hex;
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes_fmt(
    cache: &TestCache,
    cwd: &Path,
    format: &str,
    extra_env: &[(&str, &str)],
    args: &[&str],
    stdin_payload: Option<&str>,
) -> TestResult<(i32, String, String)> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env("FES2_CACHE_DIR", cache.path())
        .env("FES2_STATE_DIR", cache.state_path())
        .env("FES2_NO_DAEMON", "1")
        .env("XDG_CONFIG_HOME", cache.state_path())
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_TRUSTED_LIBRARY_FILES")
        .env_remove("PROVISO_UNSET_TEST_ARCHIVE")
        .arg("-C")
        .arg(cwd)
        .arg("--format")
        .arg(format)
        .args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    if let Some(payload) = stdin_payload {
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(payload.as_bytes())?;
        }
    }
    let out = child.wait_with_output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn parse_json(stdout: &str, stderr: &str) -> Value {
    serde_json::from_str::<Value>(stdout)
        .or_else(|_| serde_json::from_str::<Value>(stderr))
        .unwrap_or(Value::Null)
}

#[test]
fn timeline_bare_positional_relative_duration_covers_since_to_now() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("tl-kb");
    let (c0, _, e0) = run_fes_fmt(
        &cache,
        tmp.path(),
        "json",
        &[],
        &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");

    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    std::fs::write(
        kb_dir.join("recent.md"),
        format!("---\nid: recent\ntitle: Recent\ntype: note\ndate: \"{today}\"\n---\nBody.\n"),
    )?;
    std::fs::write(
        kb_dir.join("old.md"),
        "---\nid: old\ntitle: Old\ntype: note\ndate: \"2020-01-01\"\n---\nBody.\n",
    )?;

    let (c1, out1, err1) = run_fes_fmt(&cache, &kb_dir, "json", &[], &["timeline", "7d"], None)?;
    assert_eq!(c1, 0, "timeline 7d failed: {out1} {err1}");
    let v1 = parse_json(&out1, &err1);
    let ids: Vec<&str> = v1["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["recent"]);
    Ok(())
}

struct ReviewProvisoFx {
    ws: std::path::PathBuf,
    kb_dir: std::path::PathBuf,
    raw_h: String,
    t1_h: String,
    ocr_h: String,
    ext2_h: String,
}

fn setup_review_proviso_fx(tmp: &TempDir, cache: &TestCache) -> TestResult<ReviewProvisoFx> {
    let ws = tmp.path().join("ws");
    let kb_dir = ws.join("cases");
    let archive_dir = ws.join("store");
    std::fs::create_dir_all(&archive_dir)?;

    let (c0, _, e0) = run_fes_fmt(
        cache,
        tmp.path(),
        "json",
        &[],
        &["init", kb_dir.to_str().unwrap(), "--template", "research"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");
    std::fs::write(
        ws.join(".fes2-library.toml"),
        concat!(
            "library = \"rev-lib\"\n",
            "[kbs]\ncases = \"cases\"\n",
            "[archives.proviso]\npath = \"store\"\nkind = \"proviso_manifest\"\n",
        ),
    )?;

    let (raw, t1, ocr, ext2) = (b"RAW-BYTES", b"TEXT-ONE", b"OCR-ONE", b"EXT-TWO");
    let (raw_h, t1_h, ocr_h, ext2_h) = (
        sha256_bytes_hex(raw),
        sha256_bytes_hex(t1),
        sha256_bytes_hex(ocr),
        sha256_bytes_hex(ext2),
    );
    for (name, bytes) in [
        ("raw.pdf", raw.as_slice()),
        ("t1.txt", t1.as_slice()),
        ("ocr.txt", ocr.as_slice()),
        ("ext2.txt", ext2.as_slice()),
    ] {
        std::fs::write(archive_dir.join(name), bytes)?;
    }
    std::fs::write(
        archive_dir.join("MANIFEST-proviso.txt"),
        format!(
            "#timestamp\tstored_name\tsha256\tbytes\tmethod\turl\n\
             2026-12-18T00:00:00Z\traw.pdf\t{raw_h}\t{}\tpdf\thttps://example.gov/raw.pdf\n\
             2026-12-18T00:00:01Z\tt1.txt\t{t1_h}\t{}\tpdf:text\thttps://example.gov/raw.pdf\n\
             2026-12-18T00:00:02Z\tocr.txt\t{ocr_h}\t{}\tpdf:text\thttps://example.gov/raw.pdf\n\
             2026-12-18T00:00:03Z\text2.txt\t{ext2_h}\t{}\tpdf:text\thttps://example.gov/raw.pdf\n",
            raw.len(),
            t1.len(),
            ocr.len(),
            ext2.len()
        ),
    )?;
    Ok(ReviewProvisoFx {
        ws,
        kb_dir,
        raw_h,
        t1_h,
        ocr_h,
        ext2_h,
    })
}

#[test]
fn proviso_layers_do_not_bleed_vtl_and_reject_self_supersede_without_orphan_blob() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();
    let fx = setup_review_proviso_fx(&tmp, &cache)?;
    let (ws, kb_dir) = (&fx.ws, &fx.kb_dir);
    let (raw_h, t1_h, ocr_h, ext2_h) = (&fx.raw_h, &fx.t1_h, &fx.ocr_h, &fx.ext2_h);

    // 1. archived.text vtl=false must NOT bleed onto explicit extracted_text or ocr_text in layers[].
    let p_bleed = format!(
        r#"{{"raw_sha256":"{raw_h}","archived":{{"text":{{"sha256":"{t1_h}","verbatim_text_layer":false}}}},"layers":[{{"kind":"extracted_text","sha256":"{ext2_h}"}},{{"kind":"ocr_text","sha256":"{ocr_h}"}}]}}"#
    );
    let (cb, outb, errb) = run_fes_fmt(
        &cache,
        ws,
        "json",
        &[],
        &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
        Some(&p_bleed),
    )?;
    assert_eq!(cb, 0, "ingest failed: {outb} {errb}");
    let vb = parse_json(&outb, &errb);
    let recs = vb["records"].as_array().unwrap();
    let r_ext2 = recs
        .iter()
        .find(|r| r["layer_hash"] == format!("sha256:{ext2_h}"))
        .unwrap();
    assert_eq!(r_ext2["layer_kind"], "extracted_text");
    assert!(r_ext2.get("verbatim_text_layer").is_none());

    // 2. Payload-level provenance vtl=true must NOT tag explicit ocr_text as verbatim_text_layer=true.
    let p_ocr = format!(
        r#"{{"raw_sha256":"{raw_h}","provenance":{{"verbatim_text_layer":true}},"layers":[{{"kind":"ocr_text","sha256":"{ocr_h}"}}]}}"#
    );
    let (co, outo, erro) = run_fes_fmt(
        &cache,
        ws,
        "json",
        &[],
        &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
        Some(&p_ocr),
    )?;
    assert_eq!(co, 0, "ocr ingest failed: {outo} {erro}");
    let vo = parse_json(&outo, &erro);
    let r_ocr = vo["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["layer_hash"] == format!("sha256:{ocr_h}"))
        .unwrap();
    assert_eq!(r_ocr["layer_kind"], "ocr_text");
    assert!(r_ocr.get("verbatim_text_layer").is_none());

    // 3. Raw-only zero-copy Proviso ingest text output surfaces attach-layer guidance note.
    let p_raw_only = format!(r#"{{"raw_sha256":"{raw_h}"}}"#);
    let (cr, outr, errr) = run_fes_fmt(
        &cache,
        ws,
        "text",
        &[],
        &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
        Some(&p_raw_only),
    )?;
    assert_eq!(cr, 0, "raw-only ingest failed: {outr} {errr}");
    assert!(
        outr.contains("no text layer attached")
            && outr.contains(&format!("fes artifact attach-layer sha256:{raw_h}")),
        "expected attach-layer note in text output:\n{outr}"
    );

    // 4. Self-superseding inline text must fail BEFORE writing any local blob.
    let inline = "Self supersede inline text\n";
    let inline_hex = sha256_bytes_hex(inline.as_bytes());
    let p_self = format!(r#"{{"raw_sha256":"{raw_h}","text":"Self supersede inline text\n"}}"#);
    let (cs, outs, errs) = run_fes_fmt(
        &cache,
        ws,
        "json",
        &[],
        &[
            "artifact",
            "ingest",
            "--from-proviso",
            "-",
            "-k",
            "cases",
            "--supersedes-layer",
            &inline_hex,
        ],
        Some(&p_self),
    )?;
    assert_ne!(cs, 0);
    assert_eq!(
        parse_json(&outs, &errs)["error"]["code"],
        "INVALID_ARGUMENT"
    );
    assert!(
        !kb_dir.join(".kb/artifacts/blobs").exists(),
        "self-supersede must not leave an orphan local blob"
    );
    Ok(())
}

#[test]
fn unset_env_archive_and_single_quote_trust_hint_escape_cleanly() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TestCache::new();

    // 1. Unset env var on the only configured archive root surfaces the missing env var name.
    let ws_env = tmp.path().join("env-ws");
    let kb_env = ws_env.join("cases");
    let (c0, _, e0) = run_fes_fmt(
        &cache,
        tmp.path(),
        "json",
        &[],
        &["init", kb_env.to_str().unwrap(), "--template", "research"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");
    let toml_env = ws_env.join(".fes2-library.toml");
    std::fs::write(
        &toml_env,
        concat!(
            "library = \"env-lib\"\n",
            "[kbs]\ncases = \"cases\"\n",
            "[archives.proviso]\npath = \"$PROVISO_UNSET_TEST_ARCHIVE\"\nkind = \"proviso_manifest\"\n",
        ),
    )?;
    let canon_env = std::fs::canonicalize(&toml_env)?
        .to_string_lossy()
        .into_owned();
    let payload = format!(r#"{{"raw_sha256":"{}"}}"#, "a".repeat(64));
    let (cu, outu, erru) = run_fes_fmt(
        &cache,
        &ws_env,
        "json",
        &[("FES2_TRUSTED_LIBRARY_FILES", &canon_env)],
        &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
        Some(&payload),
    )?;
    assert_ne!(cu, 0);
    let vu = parse_json(&outu, &erru);
    assert!(
        vu["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("PROVISO_UNSET_TEST_ARCHIVE"),
        "expected unset env var name in error: {vu}"
    );

    // 2. Single quotes in manifest path are POSIX-escaped in LIBRARY_TRUST_VIOLATION suggestion.
    let ext_kb = tmp.path().join("ext-kb");
    let (ce, _, ee) = run_fes_fmt(
        &cache,
        tmp.path(),
        "json",
        &[],
        &["init", ext_kb.to_str().unwrap(), "--template", "notes"],
        None,
    )?;
    assert_eq!(ce, 0, "init ext failed: {ee}");
    let quoted_ws = tmp.path().join("user's ws");
    std::fs::create_dir_all(&quoted_ws)?;
    std::fs::write(
        quoted_ws.join(".fes2-library.toml"),
        "library = \"q-lib\"\n[kbs]\next = \"../ext-kb\"\n",
    )?;
    let (cq, outq, errq) = run_fes_fmt(&cache, &quoted_ws, "json", &[], &["health"], None)?;
    assert_ne!(cq, 0);
    let vq = parse_json(&outq, &errq);
    assert_eq!(vq["error"]["code"], "LIBRARY_TRUST_VIOLATION");
    let sug = vq["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        sug.contains("user'\\''s ws"),
        "expected POSIX single-quote escaping in suggestion: {sug}"
    );
    Ok(())
}
