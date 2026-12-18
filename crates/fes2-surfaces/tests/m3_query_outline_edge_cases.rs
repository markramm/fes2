#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct EdgeFixture {
    _tmp: TempDir,
    root: PathBuf,
    cache_dir: PathBuf,
}

impl EdgeFixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let root = tmp.path().to_path_buf();
        let cache_dir = root.join(".test-cache");
        for kb in ["alpha", "beta"] {
            std::fs::create_dir_all(root.join(kb))?;
        }
        std::fs::write(
            root.join(".fes2-library.toml"),
            "library = \"edge-lib\"\n[kbs]\nalpha = { path = \"alpha\" }\nbeta = { path = \"beta\" }\n",
        )?;
        let alpha_yaml = "schema_version: 2\nkb: alpha\ntypes:\n  note:\n    fields:\n      tags: { type: list }\n  conductor-tick:\n    aliases: [conductor_tick]\n    fields:\n      tags: { type: list }\n";
        let beta_yaml =
            "schema_version: 2\nkb: beta\ntypes:\n  note:\n    fields:\n      tags: { type: list }\n";
        std::fs::write(root.join("alpha/kb.yaml"), alpha_yaml)?;
        std::fs::write(root.join("beta/kb.yaml"), beta_yaml)?;

        // 1. Entry with backtick & tilde fenced code blocks containing fake headings & fake block IDs, plus CRLF.
        let fenced_crlf = concat!(
            "---\r\n",
            "id: fenced-crlf\r\n",
            "title: Fenced CRLF Doc\r\n",
            "type: note\r\n",
            "---\r\n",
            "# Real Heading\r\n",
            "\r\n",
            "```markdown\r\n",
            "# Fake Backtick Heading\r\n",
            "Fake line. ^fake-bt\r\n",
            "```\r\n",
            "\r\n",
            "Real paragraph. ^real-blk\r\n",
            "\r\n",
            "~~~\r\n",
            "## Fake Tilde Heading\r\n",
            "^fake-tilde\r\n",
            "~~~\r\n",
            "\r\n",
            "## Real Second\r\n",
            "\r\n",
            "Closing prose.\r\n",
        );
        std::fs::write(root.join("alpha/fenced-crlf.md"), fenced_crlf)?;

        // 2. Entry with completely empty body.
        std::fs::write(
            root.join("alpha/empty-body.md"),
            "---\nid: empty-body\ntitle: Empty Body Note\ntype: note\n---\n",
        )?;

        // 3. Long entry (for unembedded hybrid false-positive truncation check & meta_kinds batch tests).
        let long_prose = "Cobalt thermal measurement repeated steadily. ".repeat(25);
        std::fs::write(
            root.join("alpha/long-unemb.md"),
            format!("---\nid: long-unemb\ntitle: Long Unembedded\ntype: note\n---\n{long_prose}\n"),
        )?;
        std::fs::write(
            root.join("beta/beta-1.md"),
            "---\nid: beta-1\ntitle: Beta Cobalt Note\ntype: note\n---\nCobalt measurement in beta.\n",
        )?;

        Ok(Self {
            _tmp: tmp,
            root,
            cache_dir,
        })
    }

    fn run_cli(
        &self,
        args: &[&str],
        stdin_data: Option<&str>,
        env: &[(&str, &str)],
    ) -> TestResult<(i32, String, String)> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
        cmd.env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .args(["-C", self.root.to_str().unwrap()])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn()?;
        if let Some(input) = stdin_data {
            child
                .stdin
                .as_mut()
                .ok_or("missing stdin")?
                .write_all(input.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    fn run_json(&self, args: &[&str], env: &[(&str, &str)]) -> TestResult<(i32, Value, String)> {
        let mut full = vec!["--format", "json"];
        full.extend_from_slice(args);
        let (code, stdout, stderr) = self.run_cli(&full, None, env)?;
        let val = serde_json::from_str::<Value>(&stdout)
            .or_else(|_| serde_json::from_str::<Value>(&stderr))
            .unwrap_or(Value::Null);
        Ok((code, val, stderr))
    }
}

#[test]
fn outline_ignores_fenced_code_handles_crlf_empty_body_and_matches_from_index_bytes() -> TestResult
{
    let fx = EdgeFixture::new()?;

    // 1. Fenced CRLF document: live vs --from-index parity + exact section span match
    let (c_live, live, e_live) = fx.run_json(&["get", "alpha:fenced-crlf", "--outline"], &[])?;
    assert_eq!(c_live, 0, "live outline failed: {e_live}");
    let (c_idx, idx, e_idx) = fx.run_json(
        &["get", "alpha:fenced-crlf", "--outline", "--from-index"],
        &[],
    )?;
    assert_eq!(c_idx, 0, "from-index outline failed: {e_idx}");

    let headings = live["outline"]["headings"].as_array().unwrap();
    let blocks = live["outline"]["block_anchors"].as_array().unwrap();
    let h_texts: Vec<&str> = headings.iter().filter_map(|h| h["text"].as_str()).collect();
    let b_ids: Vec<&str> = blocks
        .iter()
        .filter_map(|b| b["block_id"].as_str())
        .collect();
    assert_eq!(h_texts, vec!["Real Heading", "Real Second"]);
    assert_eq!(b_ids, vec!["real-blk"]);
    assert_eq!(
        live["outline"]["total_bytes"], idx["outline"]["total_bytes"],
        "live vs from-index total_bytes mismatch: live={live} idx={idx}"
    );
    assert_eq!(live["outline"]["headings"], idx["outline"]["headings"]);
    assert_eq!(
        live["outline"]["block_anchors"],
        idx["outline"]["block_anchors"]
    );

    for h in headings {
        let anchor = h["anchor"].as_str().unwrap();
        let (sc, sval, serr) =
            fx.run_json(&["section", "alpha:fenced-crlf", "--heading", anchor], &[])?;
        assert_eq!(sc, 0, "section heading {anchor}: {serr}");
        assert_eq!(
            (&sval["start_line"], &sval["end_line"]),
            (&h["start_line"], &h["end_line"])
        );
    }
    let (sc, sval, serr) = fx.run_json(
        &["section", "alpha:fenced-crlf", "--block", "real-blk"],
        &[],
    )?;
    assert_eq!(sc, 0, "section block: {serr}");
    assert_eq!(
        (&sval["start_line"], &sval["end_line"]),
        (&blocks[0]["start_line"], &blocks[0]["end_line"])
    );

    // 2. Empty body: 0 bytes, 0 headings, 0 block anchors, exact live == --from-index parity
    let (ec1, elive, _) = fx.run_json(&["get", "alpha:empty-body", "--outline"], &[])?;
    let (ec2, eidx, _) = fx.run_json(
        &["get", "alpha:empty-body", "--outline", "--from-index"],
        &[],
    )?;
    assert_eq!((ec1, ec2), (0, 0));
    assert_eq!(elive["outline"]["total_bytes"], 0);
    assert_eq!(eidx["outline"]["total_bytes"], 0);
    assert_eq!(elive["outline"]["headings"], json!([]));
    assert_eq!(elive["outline"]["block_anchors"], json!([]));
    assert_eq!(elive["outline"], eidx["outline"]);
    Ok(())
}

#[test]
fn excluding_all_kbs_with_valid_type_returns_zero_hits_and_reports_kb_overlap() -> TestResult {
    let fx = EdgeFixture::new()?;

    // Exclude ALL authorized KBs while passing valid `-t note` and `--exclude-type conductor_tick`
    let (code, val, err) = fx.run_json(
        &[
            "query",
            "-t",
            "note",
            "--exclude-type",
            "conductor_tick",
            "--exclude-kb",
            "alpha,beta",
        ],
        &[],
    )?;
    assert_eq!(code, 0, "expected 0 hits, not INVALID_ARGUMENT: {err}");
    assert_eq!(val["total"], 0);
    assert_eq!(val["searched"], json!([]));
    assert!(
        val.get("filters_dropped").is_none(),
        "declared exclude_type must not be marked unknown when all KBs excluded: {val}"
    );

    // Overlapping `-k alpha --exclude-kb alpha` explicitly reports kb=alpha (excluded by exclude_kb)
    let (c2, v2, e2) = fx.run_json(&["query", "-k", "alpha", "--exclude-kb", "alpha"], &[])?;
    assert_eq!(c2, 0, "overlap query failed: {e2}");
    assert_eq!(v2["total"], 0);
    let dropped: Vec<&str> = v2["filters_dropped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        dropped.contains(&"kb=alpha (excluded by exclude_kb)"),
        "expected overlap drop note: {dropped:?}"
    );

    // Unembedded hybrid query on a long entry must NOT falsely set body_truncated_by_model=true
    #[cfg(feature = "semantic")]
    {
        let (hc, hval, herr) = fx.run_json(
            &["query", "cobalt", "--mode", "hybrid", "-k", "alpha"],
            &[("FES2_EMBEDDER", "hash")],
        )?;
        assert_eq!(hc, 0, "unembedded hybrid failed: {herr}");
        assert_eq!(hval["total"], 1);
        assert!(
            hval.get("body_truncated_by_model").is_none(),
            "degraded lexical fallback must not flag body_truncated_by_model: {hval}"
        );
        assert!(
            hval["hits"][0].get("body_truncated_by_model").is_none(),
            "degraded hit must not flag body_truncated_by_model: {hval}"
        );
    }
    Ok(())
}

#[test]
fn batch_handles_mid_batch_error_in_json_and_ids_and_merges_has_meta_overrides() -> TestResult {
    let fx = EdgeFixture::new()?;

    // Attach a verification meta record to alpha:long-unemb and a work-log to beta:beta-1
    let (mc1, _, me1) = fx.run_cli(
        &[
            "meta",
            "verify",
            "alpha:long-unemb",
            "--source",
            "https://example.org/ref",
            "--source-tier",
            "1A",
            "--note",
            "verified",
        ],
        None,
        &[],
    )?;
    assert_eq!(mc1, 0, "meta verify failed: {me1}");
    let (mc2, _, me2) = fx.run_cli(
        &["meta", "log", "beta:beta-1", "--note", "work logged"],
        None,
        &[],
    )?;
    assert_eq!(mc2, 0, "meta log failed: {me2}");

    // 1. CLI default `--has-meta=verification` overridden by JSON lines:
    //    line 1: plain text inherits `--has-meta=verification` -> only alpha:long-unemb
    //    line 2: `{"text":"cobalt","has_meta":false}` clears inherited meta_kinds -> both alpha & beta
    //    line 3: `{"text":"cobalt","meta_kinds":[]}` clears inherited has_meta -> both alpha & beta
    //    line 4: `{"text":"cobalt","meta_kinds":["work_log"]}` switches to work_log -> only beta:beta-1
    let meta_batch = concat!(
        "cobalt\n",
        "{\"text\":\"cobalt\",\"has_meta\":false}\n",
        "{\"text\":\"cobalt\",\"meta_kinds\":[]}\n",
        "{\"text\":\"cobalt\",\"meta_kinds\":[\"work_log\"]}\n",
    );
    let (bc, bout, berr) = fx.run_cli(
        &[
            "--format",
            "json",
            "query",
            "--batch",
            "--has-meta=verification",
        ],
        Some(meta_batch),
        &[],
    )?;
    assert_eq!(bc, 0, "meta batch failed: {berr}");
    let parsed: Value = serde_json::from_str(&bout)?;
    let res = parsed["results"].as_array().unwrap();
    assert_eq!(res[0]["result"]["total"], 1);
    assert_eq!(res[0]["result"]["hits"][0]["entry_ref"], "alpha:long-unemb");
    assert_eq!(res[1]["result"]["total"], 2);
    assert_eq!(res[2]["result"]["total"], 2);
    assert_eq!(res[3]["result"]["total"], 1);
    assert_eq!(res[3]["result"]["hits"][0]["entry_ref"], "beta:beta-1");

    // 2. Mid-batch item error: valid query, unknown entry_type query, valid query
    let err_batch = "cobalt\n{\"entry_type\":\"no-such-type\"}\nbeta\n";
    let (ec_json, eout_json, _) = fx.run_cli(
        &["--format", "json", "query", "--batch"],
        Some(err_batch),
        &[],
    )?;
    assert_eq!(ec_json, 2, "mid-batch invalid type should return exit 2");
    let ej: Value = serde_json::from_str(&eout_json)?;
    assert_eq!(ej["results"][0]["ok"], true);
    assert_eq!(ej["results"][1]["ok"], false);
    assert_eq!(ej["results"][1]["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(ej["results"][2]["ok"], true);

    // Same mid-batch failure under `--format ids` emits valid IDs on stdout AND sanitized error on stderr
    let (ec_ids, ids_out, ids_err) = fx.run_cli(
        &["--format", "ids", "query", "--batch"],
        Some(err_batch),
        &[],
    )?;
    assert_eq!(ec_ids, 2);
    assert!(ids_out.contains("alpha:long-unemb") && ids_out.contains("beta:beta-1"));
    assert!(
        ids_err.contains("batch query [2]") && ids_err.contains("no-such-type"),
        "expected mid-batch error on stderr for --format ids: {ids_err}"
    );
    Ok(())
}
