#![allow(clippy::unwrap_used)]

use fes2_model::{
    EntryProjection, EpistemicState, EpistemicSummary, FesError, InitOutcome, InitTemplate,
    MatchVerdict, Outcome, QueryOutcome,
};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::render::{render_error, render_outcome_with_view, RenderOptions, RenderView};
use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

fn fes2_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes2")
}

fn run_bin(
    bin: &str,
    cwd: &Path,
    cache_dir: &Path,
    args: &[&str],
) -> TestResult<(i32, String, String)> {
    let out = Command::new(bin)
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR")
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_ACTOR", "human-tester")
        .args(["-C", cwd.to_str().unwrap()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn seed_software_kb(tmp: &Path) -> TestResult<(PathBuf, PathBuf)> {
    let kb_dir = tmp.join("eng");
    let cache_dir = tmp.join("cache");
    let (c1, _, e1) = run_bin(
        fes_bin(),
        tmp,
        &cache_dir,
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "eng",
            "--template",
            "software",
        ],
    )?;
    assert_eq!(c1, 0, "init failed: {e1}");

    let (c2, _, e2) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "task-1",
            "--title",
            "Implement daily status",
            "--tag",
            "cli",
            "--tag",
            "human-ux",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-b",
            "Core verified claim paragraph. ^b1\n",
        ],
    )?;
    assert_eq!(c2, 0, "create task-1 failed: {e2}");

    let (c3, _, e3) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "note-alpha",
            "--title",
            "Alpha Architecture Note",
            "--tag",
            "architecture",
            "-b",
            "Notes on architecture.\n",
        ],
    )?;
    assert_eq!(c3, 0, "create note-alpha failed: {e3}");
    Ok((kb_dir, cache_dir))
}

#[test]
fn dynamic_completions_and_shell_scripts_cover_ids_kbs_types_tags_profiles() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir) = seed_software_kb(tmp.path())?;

    let (ic, iout, ierr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["__complete", "ids", "task"],
    )?;
    assert_eq!(ic, 0, "stderr={ierr}");
    assert!(iout.contains("task-1\tImplement daily status"), "{iout}");
    assert!(!iout.contains("note-alpha"), "{iout}");

    let (kc, kout, _) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["__complete", "kbs"])?;
    assert_eq!(kc, 0);
    assert!(kout.lines().any(|l| l.starts_with("eng")), "{kout}");

    let (tc, tout, _) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["__complete", "types", "back"],
    )?;
    assert_eq!(tc, 0);
    assert!(
        tout.lines().any(|l| l.starts_with("backlog_item")),
        "{tout}"
    );

    let (tagc, tagout, _) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["__complete", "tags", "hum"],
    )?;
    assert_eq!(tagc, 0);
    assert_eq!(tagout.trim(), "human-ux");

    let (pc, pout, _) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["__complete", "profiles"])?;
    assert_eq!(pc, 0);
    assert!(pout.lines().any(|l| l.starts_with("dev")), "{pout}");

    let empty_dir = tmp.path().join("no-kb-here");
    std::fs::create_dir_all(&empty_dir)?;
    let (nc, nout, nerr) = run_bin(fes_bin(), &empty_dir, &cache_dir, &["__complete", "ids"])?;
    assert_eq!(nc, 0, "stderr={nerr}");
    assert!(nout.trim().is_empty(), "{nout}");

    for (shell, needles) in [
        (
            "bash",
            &[
                "_fes2_dynamic",
                "__complete",
                "complete -F _fes2_completions fes2 fes",
            ][..],
        ),
        (
            "zsh",
            &[
                "_fes2_complete_dynamic",
                "__complete",
                "compdef _fes2 fes2 fes",
            ][..],
        ),
        (
            "fish",
            &[
                "__fes2_complete fes ids",
                "__fes2_complete fes2 ids",
                "__fes2_complete fes kbs",
                "__fes2_complete fes profiles",
            ][..],
        ),
    ] {
        let (sc, sout, serr) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["completions", shell])?;
        assert_eq!(sc, 0, "completions {shell} stderr={serr}");
        for needle in needles {
            assert!(
                sout.contains(needle),
                "completions {shell} missing '{needle}'"
            );
        }
    }
    Ok(())
}

#[test]
fn tty_rendering_no_debug_dumps_help_headings_and_non_tty_cas_refusal() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb_dir, cache_dir) = seed_software_kb(tmp.path())?;

    let (hc1, hout1, _) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["--help"])?;
    assert_eq!(hc1, 0);
    assert!(hout1.contains("Usage: fes"), "{hout1}");
    assert!(hout1.contains("Core:"), "{hout1}");
    assert!(hout1.contains("Workflows:"), "{hout1}");
    assert!(hout1.contains("Setup & Plumbing:"), "{hout1}");
    assert!(!hout1.contains("__complete"), "{hout1}");

    let (hc2, hout2, _) = run_bin(fes2_bin(), &kb_dir, &cache_dir, &["--help"])?;
    assert_eq!(hc2, 0);
    assert!(hout2.contains("Usage: fes2"), "{hout2}");

    let err_rendered = render_error(
        &FesError::new(fes2_model::ErrorCode::NotFound, "missing"),
        OutputFormat::Text,
    );
    assert_eq!(err_rendered, "error[NOT_FOUND]: missing");

    let init_text = render_outcome_with_view(
        &Outcome::Init(InitOutcome {
            library: "eng".into(),
            kb: "eng".into(),
            path: "/tmp/eng".into(),
            template: InitTemplate::Software,
            types: vec!["note".into()],
        }),
        OutputFormat::Text,
        RenderView::default(),
    );
    assert!(init_text.contains("template=software"), "{init_text}");
    assert!(!init_text.contains("template=Software"), "{init_text}");

    let query_text = render_outcome_with_view(
        &Outcome::Query(Box::new(QueryOutcome {
            library: "eng".into(),
            match_verdict: MatchVerdict::Strong,
            match_basis: Vec::new(),
            searched: vec!["eng".into()],
            not_searched: Vec::new(),
            total: 0,
            hits: Vec::new(),
            tag_matches: Vec::new(),
            identifier_matches: Vec::new(),
            facets: BTreeMap::new(),
            aggregations: BTreeMap::new(),
            unreadable_kbs: Vec::new(),
            filters_applied: Vec::new(),
            filters_dropped: Vec::new(),
            truncated_by: None,
            body_truncated_by_model: false,
        })),
        OutputFormat::Text,
        RenderView::default(),
    );
    assert!(query_text.contains("match=strong"), "{query_text}");

    let (mvc, _, mverr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &["move", "note-alpha", "moved-alpha.md"],
    )?;
    assert_eq!(
        mvc, 2,
        "non-TTY move without --expect-hash must fail: {mverr}"
    );

    let (delc, _, delerr) = run_bin(fes_bin(), &kb_dir, &cache_dir, &["delete", "note-alpha"])?;
    assert_eq!(
        delc, 2,
        "non-TTY delete without --expect-hash must fail: {delerr}"
    );
    assert!(kb_dir.join("note-alpha.md").exists() || kb_dir.join("notes/note-alpha.md").exists());

    let (qlc, qlout, qlerr) = run_bin(
        fes_bin(),
        &kb_dir,
        &cache_dir,
        &[
            "--format", "text", "queue", "claim", "task-1", "--worker", "bob", "--ttl", "1800",
        ],
    )?;
    assert_eq!(qlc, 0, "stderr={qlerr}");
    assert!(
        qlout.contains("expires in "),
        "expected relative lease expiry:\n{qlout}"
    );
    Ok(())
}

#[test]
fn tty_hides_hashes_unless_verbose_and_respects_color_toggle() {
    let sample_entry = Outcome::Entry(Box::new(EntryProjection {
        library: "eng".into(),
        entry_ref: "eng:note-alpha".into(),
        kb: "eng".into(),
        id: "note-alpha".into(),
        title: "Alpha Architecture Note".into(),
        entry_type: "note".into(),
        path: "notes/note-alpha.md".into(),
        content_hash: "blake3:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            .into(),
        frontmatter_hash: "blake3:fm".into(),
        body_hash: "blake3:body".into(),
        frontmatter_lines: (1, 5),
        body_lines: (6, 8),
        fields: BTreeMap::new(),
        meta_fields: None,
        kb_meta: None,
        meta_field_stale: Vec::new(),
        meta_field_orphaned: Vec::new(),
        omitted: Vec::new(),
        body: "Body prose.".into(),
        body_truncated: false,
        from_index: false,
        outline: None,
        epistemic: EpistemicSummary {
            state: EpistemicState::Stale,
            verified_anchors: 0,
            stale_anchors: 1,
            negative_sweeps: 0,
            open_challenges: 0,
            supported_by: Vec::new(),
            contradicted_by: Vec::new(),
            compromised_premises: Vec::new(),
        },
        meta_tail: Vec::new(),
        meta_tail_omitted: BTreeMap::new(),
        spans: Vec::new(),
        warnings: Vec::new(),
    }));

    let tty_plain = render_outcome_with_view(
        &sample_entry,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: Some(100),
            },
            color: false,
            verbose: false,
            ..RenderView::default()
        },
    );
    assert!(tty_plain.contains("Alpha Architecture Note"), "{tty_plain}");
    assert!(!tty_plain.contains("blake3:"), "{tty_plain}");
    assert!(!tty_plain.contains('\x1b'), "{tty_plain}");

    let tty_color = render_outcome_with_view(
        &sample_entry,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: Some(100),
            },
            color: true,
            verbose: false,
            ..RenderView::default()
        },
    );
    assert!(tty_color.contains("\x1b["), "{tty_color}");
    assert!(!tty_color.contains("blake3:"), "{tty_color}");

    let tty_verbose = render_outcome_with_view(
        &sample_entry,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: Some(100),
            },
            color: false,
            verbose: true,
            ..RenderView::default()
        },
    );
    assert!(tty_verbose.contains("hash: blake3:"), "{tty_verbose}");

    let non_tty =
        render_outcome_with_view(&sample_entry, OutputFormat::Text, RenderView::default());
    assert!(non_tty.contains("hash: blake3:"), "{non_tty}");
    assert!(!non_tty.contains('\x1b'), "{non_tty}");
}

#[test]
fn tty_color_mode_escapes_untrusted_controls_while_preserving_sgr_badges() {
    let poisoned = Outcome::Entry(Box::new(EntryProjection {
        library: "eng".into(),
        entry_ref: "eng:poison-1".into(),
        kb: "eng".into(),
        id: "poison-1".into(),
        title: "Title \x1b]0;pwned\x07 end".into(),
        entry_type: "note".into(),
        path: "notes/poison-1.md".into(),
        content_hash: "blake3:0".into(),
        frontmatter_hash: "blake3:0".into(),
        body_hash: "blake3:0".into(),
        frontmatter_lines: (1, 3),
        body_lines: (4, 5),
        fields: BTreeMap::new(),
        meta_fields: None,
        kb_meta: None,
        meta_field_stale: Vec::new(),
        meta_field_orphaned: Vec::new(),
        omitted: Vec::new(),
        body: "Body \x1b]0;pwned\x07 line.".into(),
        body_truncated: false,
        from_index: false,
        outline: None,
        epistemic: EpistemicSummary {
            state: EpistemicState::Stale,
            verified_anchors: 0,
            stale_anchors: 1,
            negative_sweeps: 0,
            open_challenges: 0,
            supported_by: Vec::new(),
            contradicted_by: Vec::new(),
            compromised_premises: Vec::new(),
        },
        meta_tail: Vec::new(),
        meta_tail_omitted: BTreeMap::new(),
        spans: Vec::new(),
        warnings: Vec::new(),
    }));
    let out = render_outcome_with_view(
        &poisoned,
        OutputFormat::Text,
        RenderView {
            terminal: RenderOptions {
                is_tty: true,
                columns: Some(100),
            },
            color: true,
            verbose: false,
            ..RenderView::default()
        },
    );
    assert!(
        out.contains("\x1b[1;33mSTALE\x1b[0m"),
        "missing SGR badge:\n{out}"
    );
    assert!(
        out.contains("\\x1b]0;pwned\\x07"),
        "untrusted OSC not escaped:\n{out}"
    );
    assert!(!out.contains("\x1b]0;pwned"), "raw OSC leaked:\n{out}");
    assert!(!out.contains('\x07'), "raw BEL leaked:\n{out}");
}
