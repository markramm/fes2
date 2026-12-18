#![allow(clippy::unwrap_used)]

mod common;

use common::TestCache;
use fes2_model::{EntryHit, EpistemicState, MatchVerdict, Outcome, QueryOutcome};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::render::{render_outcome_with_view, RenderOptions, RenderView};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const NESTED_LONG_ID: &str =
    "nested/dir/very-long-nested-kb-entry-identifier-that-must-never-be-ellipsis-truncated-001";

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes2")
}

fn run_fes_env(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    columns: Option<&str>,
    config: Option<&Path>,
) -> (i32, String, String) {
    let mut cmd = cache.fes_command(fes_bin(), cwd);
    cmd.env("FES2_ACTOR", "sanitize-edge-tester");
    match columns {
        Some(cols) => {
            cmd.env("COLUMNS", cols);
        }
        None => {
            cmd.env_remove("COLUMNS");
        }
    }
    if let Some(cfg) = config {
        cmd.env("FES2_CONFIG", cfg);
    }
    let out = cmd.args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn assert_no_raw_controls_or_separators(label: &str, text: &str, allow_tabs: bool) {
    for (idx, ch) in text.char_indices() {
        let forbidden = match ch {
            '\n' => false,
            '\t' => !allow_tabs,
            '\u{0000}'..='\u{001F}'
            | '\u{007F}'
            | '\u{0080}'..='\u{009F}'
            | '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}' => true,
            _ => false,
        };
        assert!(
            !forbidden,
            "{label}: leaked U+{:04X} at byte {idx} in:\n{text}",
            ch as u32
        );
    }
}

fn seed_edge_payload_kb(cache: &TestCache, kb_dir: &Path) {
    let (init_c, _, init_e) = run_fes_env(
        cache,
        kb_dir,
        &["init", ".", "--template", "software"],
        None,
        None,
    );
    assert_eq!(init_c, 0, "init failed: {init_e}");

    let kb_yaml_path = kb_dir.join("kb.yaml");
    let orig_yaml = std::fs::read_to_string(&kb_yaml_path).unwrap();
    let poisoned_desc =
        serde_json::to_string("Schema \x1b[31mDesc\x1b[0m\nfake-line\tcol\u{2028}\u{2029}\u{202E}")
            .unwrap();
    let updated_yaml = if orig_yaml.lines().any(|l| l.starts_with("description:")) {
        orig_yaml
            .lines()
            .map(|l| {
                if l.starts_with("description:") {
                    format!("description: {poisoned_desc}")
                } else {
                    l.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    } else {
        format!("{orig_yaml}\ndescription: {poisoned_desc}\n")
    };
    std::fs::write(&kb_yaml_path, updated_yaml).unwrap();

    let title = "Row1|pipe\r\nRow2\nRow3\tTab\u{2028}LS\u{2029}PS\x1b[31mRed\u{202E}Rlo";
    let tag = "t-\x1b[1m-\n-\t-\u{2028}-\u{2029}-\u{202E}-end";
    let (c, _, e) = run_fes_env(
        cache,
        kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "edge-1",
            "--title",
            title,
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
            "--tag",
            tag,
            "-b",
            "Body\u{2028}sep\u{2029}end.",
        ],
        None,
        None,
    );
    assert_eq!(c, 0, "create edge-1 failed: {e}");

    let note = "Meta note|pipe\r\nline2\tcol\u{2028}\u{2029}\x1b[31m\u{202E}";
    let (mc, _, me) = run_fes_env(
        cache,
        kb_dir,
        &[
            "meta", "log", "edge-1", "--kind", "work-log", "--note", note,
        ],
        None,
        None,
    );
    assert_eq!(mc, 0, "meta log failed: {me}");
}

#[test]
fn inline_newlines_pipes_tabs_and_unicode_separators_sanitized_across_text_md_ids_meta_schema() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("edge-kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let cache = TestCache::new();
    seed_edge_payload_kb(&cache, &kb_dir);

    // Query text: title must remain on a single line (embedded \r\n, \n, \t, U+2028, U+2029 escaped).
    let (qc, qtxt, qe) = run_fes_env(&cache, &kb_dir, &["--format", "text", "query"], None, None);
    assert_eq!(qc, 0, "query text failed: {qe}");
    assert_no_raw_controls_or_separators("query text", &qtxt, false);
    let hit_lines: Vec<&str> = qtxt.lines().filter(|l| l.contains("edge-1")).collect();
    assert_eq!(hit_lines.len(), 1, "title broke onto extra lines:\n{qtxt}");
    assert!(hit_lines[0].contains("\\r\\n"), "{qtxt}");
    assert!(hit_lines[0].contains("\\t"), "{qtxt}");
    assert!(hit_lines[0].contains("\\u{2028}"), "{qtxt}");
    assert!(hit_lines[0].contains("\\u{2029}"), "{qtxt}");

    // Query markdown: table row stays single-line with escaped pipe and normalized CRLF (no stray \r).
    let (qmc, qmd, qme) = run_fes_env(
        &cache,
        &kb_dir,
        &["--format", "markdown", "query"],
        None,
        None,
    );
    assert_eq!(qmc, 0, "query markdown failed: {qme}");
    assert_no_raw_controls_or_separators("query markdown", &qmd, false);
    let row = qmd.lines().find(|l| l.contains("edge-1")).unwrap();
    assert!(row.contains("Row1\\|pipe Row2 Row3\\tTab"), "md row: {row}");
    assert!(!row.contains("\\r"), "esc_cell leaked stray \\r: {row}");
    assert!(
        row.contains("\\u{2028}") && row.contains("\\u{2029}"),
        "{row}"
    );

    // Tags --format ids: zero raw ESC, BiDi, newlines, tabs, or U+2028/U+2029.
    let (ic, ids_out, ie) = run_fes_env(&cache, &kb_dir, &["--format", "ids", "tags"], None, None);
    assert_eq!(ic, 0, "tags ids failed: {ie}");
    assert_no_raw_controls_or_separators("tags ids", &ids_out, false);
    assert_eq!(
        ids_out.lines().count(),
        1,
        "tag broke lines in --ids:\n{ids_out}"
    );
    assert!(ids_out.contains("\\x1b[1m"), "{ids_out}");
    assert!(
        ids_out.contains("\\u{2028}") && ids_out.contains("\\u{2029}"),
        "{ids_out}"
    );

    // Meta list text & markdown.
    for fmt in ["text", "markdown"] {
        let (mc, mout, me) = run_fes_env(
            &cache,
            &kb_dir,
            &["--format", fmt, "meta", "list", "edge-1"],
            None,
            None,
        );
        assert_eq!(mc, 0, "meta list ({fmt}) failed: {me}");
        assert_no_raw_controls_or_separators(&format!("meta list ({fmt})"), &mout, false);
        assert!(
            mout.contains("\\u{2028}") && mout.contains("\\u{2029}"),
            "{mout}"
        );
    }

    // Schema text & markdown.
    for fmt in ["text", "markdown"] {
        let (sc, sout, se) = run_fes_env(&cache, &kb_dir, &["--format", fmt, "schema"], None, None);
        assert_eq!(sc, 0, "schema ({fmt}) failed: {se}");
        assert_no_raw_controls_or_separators(&format!("schema ({fmt})"), &sout, false);
    }
    let (_, stxt, _) = run_fes_env(&cache, &kb_dir, &["--format", "text", "schema"], None, None);
    assert!(
        stxt.contains("\\x1b[31mDesc\\x1b[0m\\nfake-line\\tcol"),
        "{stxt}"
    );
}

#[test]
fn registry_kb_discover_and_list_sanitize_text_markdown_and_ids() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let root = tmp.path().join("scan-root");
    let kb_dir = root.join("kb-\u{202E}dir");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let cache = TestCache::new();

    let (init_c, _, init_e) = run_fes_env(
        &cache,
        &kb_dir,
        &["init", ".", "--name", "reg-kb", "--template", "notes"],
        None,
        Some(&cfg_path),
    );
    assert_eq!(init_c, 0, "init failed: {init_e}");

    for fmt in ["text", "markdown", "ids"] {
        let (dc, dout, de) = run_fes_env(
            &cache,
            &root,
            &["--format", fmt, "kb", "discover", "."],
            None,
            Some(&cfg_path),
        );
        assert_eq!(dc, 0, "kb discover ({fmt}) failed: {de}");
        assert_no_raw_controls_or_separators(&format!("kb discover ({fmt})"), &dout, false);

        let (lc, lout, le) = run_fes_env(
            &cache,
            &root,
            &["--format", fmt, "kb", "list"],
            None,
            Some(&cfg_path),
        );
        assert_eq!(lc, 0, "kb list ({fmt}) failed: {le}");
        assert_no_raw_controls_or_separators(&format!("kb list ({fmt})"), &lout, false);
    }
}

#[test]
fn nested_slash_refs_and_mixed_arrays_stay_untruncated_in_wide_non_tty_and_invalid_columns() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("nest-kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let cache = TestCache::new();

    let (init_c, _, init_e) = run_fes_env(
        &cache,
        &kb_dir,
        &["init", ".", "--template", "software"],
        None,
        None,
    );
    assert_eq!(init_c, 0, "init failed: {init_e}");

    let (c1, _, e1) = run_fes_env(
        &cache,
        &kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            NESTED_LONG_ID,
            "--title",
            "Nested Target",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-b",
            "Target body.",
        ],
        None,
        None,
    );
    assert_eq!(c1, 0, "create nested target failed: {e1}");

    let full_nested_ref = format!("nest-kb:{NESTED_LONG_ID}");
    let touches_val = format!("touches=[\"short-label\",\"{full_nested_ref}\"]");
    let (c2, _, e2) = run_fes_env(
        &cache,
        &kb_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "nested/dir/child-002",
            "--title",
            "Nested Referrer",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            &touches_val,
            "-b",
            &format!("Ref [[{full_nested_ref}]]."),
        ],
        None,
        None,
    );
    assert_eq!(c2, 0, "create nested child failed: {e2}");

    // Empty and non-numeric COLUMNS must behave identically to unset COLUMNS (wide non-TTY).
    for cols in [None, Some(""), Some("abc")] {
        let (qc, qout, qe) = run_fes_env(
            &cache,
            &kb_dir,
            &["--format", "text", "query", "--fields", "touches"],
            cols,
            None,
        );
        assert_eq!(qc, 0, "query cols={cols:?} failed: {qe}");
        assert!(
            qout.contains(&full_nested_ref),
            "cols={cols:?} truncated nested ref in mixed array:\n{qout}"
        );
    }

    // Explicit valid COLUMNS=50 keeps compact truncation active.
    let (nc, nout, ne) = run_fes_env(
        &cache,
        &kb_dir,
        &["--format", "text", "query", "--fields", "touches"],
        Some("50"),
        None,
    );
    assert_eq!(nc, 0, "query cols=50 failed: {ne}");
    assert!(nout.contains("..."), "COLUMNS=50 should truncate:\n{nout}");
}

#[test]
fn tty_truncation_never_splits_escape_literals_mid_sequence() {
    let boundary_payload = format!("{}a\u{202E}tail", "x".repeat(78));
    let outcome = Outcome::Query(Box::new(QueryOutcome {
        library: "lib".to_owned(),
        match_verdict: MatchVerdict::Strong,
        match_basis: Vec::new(),
        total: 1,
        searched: vec!["kb".to_owned()],
        not_searched: Vec::new(),
        unreadable_kbs: Vec::new(),
        tag_matches: Vec::new(),
        identifier_matches: Vec::new(),
        hits: vec![EntryHit {
            kb: "kb".to_owned(),
            id: "e-1".to_owned(),
            entry_ref: "kb:e-1".to_owned(),
            path: "e-1.md".to_owned(),
            entry_type: "note".to_owned(),
            title: "Note".to_owned(),
            content_hash: "blake3:0".to_owned(),
            summary: None,
            epistemic_state: EpistemicState::Unverified,
            snippet: None,
            score: None,
            fields: BTreeMap::from([("note_field".to_owned(), json!(boundary_payload))]),
            meta_fields: None,
            body_truncated_by_model: false,
        }],
        facets: BTreeMap::new(),
        aggregations: BTreeMap::new(),
        filters_applied: Vec::new(),
        filters_dropped: Vec::new(),
        truncated_by: None,
        body_truncated_by_model: false,
    }));

    let rendered = render_outcome_with_view(
        &outcome,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: None,
            },
            ..RenderView::default()
        },
    );
    assert_no_raw_controls_or_separators("tty boundary", &rendered, false);
    assert!(
        rendered.contains("\\u{202e}..."),
        "escape literal was split mid-sequence:\n{rendered}"
    );
}
