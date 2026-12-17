use clap::Parser;
use fes2_model::{MigrateOutcome, Outcome, Request, WhereClause, WhereOperator};
use fes2_surfaces::cli_args::Cli;
use fes2_surfaces::cli_convert::into_engine_request;
use fes2_surfaces::render::render_outcome;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, String, String), String> {
    let cache = TempDir::new().map_err(|e| format!("tempdir failed: {e}"))?;
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_CACHE_DIR", cache.path())
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[test]
fn cli_wave0_flags_where_operators_migrate_and_skill_help() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("w0-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"]
        )
        .unwrap()
        .0,
        0
    );

    let q_cli = Cli::try_parse_from([
        "fes",
        "query",
        "-t",
        "claim",
        "-t",
        "note",
        "--tag",
        "a",
        "--tag",
        "b",
        "--include-fields",
        "--fields",
        "status,priority",
        "--fields",
        "owner",
        "--sort",
        "-updated",
        "--since",
        "2026-01-01",
        "--until",
        "2026-12-31",
        "--where",
        "score>=10",
        "--where",
        "score<=99",
        "--where",
        "status!=closed",
        "--where",
        "rank>1",
        "--where",
        "rank<5",
        "--where",
        "kind IN a,b",
        "--where",
        "owner=alice",
    ])
    .unwrap();
    let Request::Query(q_req) = into_engine_request(q_cli.command, &kb_dir).unwrap() else {
        panic!("expected Query");
    };
    assert_eq!(q_req.entry_types, vec!["claim", "note"]);
    assert_eq!(q_req.tags, vec!["a", "b"]);
    assert!(q_req.include_fields);
    assert_eq!(q_req.fields, vec!["status", "priority", "owner"]);
    assert_eq!(q_req.sort.as_deref(), Some("-updated"));
    assert_eq!(q_req.since.as_deref(), Some("2026-01-01"));
    assert_eq!(q_req.until.as_deref(), Some("2026-12-31"));
    assert_eq!(
        q_req.where_clauses,
        vec![
            WhereClause::new("score", WhereOperator::Gte, "10"),
            WhereClause::new("score", WhereOperator::Lte, "99"),
            WhereClause::new("status", WhereOperator::Ne, "closed"),
            WhereClause::new("rank", WhereOperator::Gt, "1"),
            WhereClause::new("rank", WhereOperator::Lt, "5"),
            WhereClause::new("kind", WhereOperator::In, "a,b"),
            WhereClause::new("owner", WhereOperator::Eq, "alice"),
        ]
    );
    let bad_q = Cli::try_parse_from(["fes", "query", "--where", "no_operator"]).unwrap();
    assert!(into_engine_request(bad_q.command, &kb_dir).is_err());
}

#[test]
fn cli_lint_and_neighbors_flags() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("ln-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"]
        )
        .unwrap()
        .0,
        0
    );

    let l_cli = Cli::try_parse_from([
        "fes",
        "lint",
        "--rule",
        "schema",
        "--rule",
        "links",
        "--severity",
        "error",
        "--limit",
        "10",
        "--permissive",
    ])
    .unwrap();
    let Request::Lint(l_req) = into_engine_request(l_cli.command, &kb_dir).unwrap() else {
        panic!("expected Lint");
    };
    assert_eq!(l_req.rules, vec!["schema", "links"]);
    assert_eq!(l_req.min_severity.as_deref(), Some("error"));
    assert_eq!(l_req.limit, Some(10));
    assert!(l_req.permissive);

    let n_cli = Cli::try_parse_from([
        "fes",
        "neighbors",
        "c-hyp",
        "--depth",
        "2",
        "--direction",
        "out",
        "--relation",
        "depends_on",
        "--limit",
        "5",
    ])
    .unwrap();
    let Request::Neighbors(n_req) = into_engine_request(n_cli.command, &kb_dir).unwrap() else {
        panic!("expected Neighbors");
    };
    assert_eq!(n_req.depth, Some(2));
    assert_eq!(n_req.direction.as_deref(), Some("out"));
    assert_eq!(n_req.relations, vec!["depends_on"]);
    assert_eq!(n_req.limit, Some(5));
}

#[test]
fn cli_migrate_proviso_help_and_skill_tips() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("mig-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"]
        )
        .unwrap()
        .0,
        0
    );

    let m_cli = Cli::try_parse_from([
        "fes",
        "migrate",
        "./old-kb",
        "--out",
        "./new-kb",
        "--dry-run",
        "--force",
        "--max-entries",
        "50",
        "--name",
        "migrated-kb",
    ])
    .unwrap();
    let Request::Migrate(m_req) = into_engine_request(m_cli.command, &kb_dir).unwrap() else {
        panic!("expected Migrate");
    };
    assert_eq!(m_req.max_entries, Some(50));
    assert_eq!(m_req.kb_name.as_deref(), Some("migrated-kb"));
    assert!(m_req.dry_run && m_req.force);

    let mig_rendered = render_outcome(
        &Outcome::Migrate(MigrateOutcome {
            source: "./old".into(),
            output_dir: Some("./new".into()),
            dry_run: true,
            entries_migrated: 12,
            meta_records_written: 4,
            ..MigrateOutcome::default()
        }),
        fes2_surfaces::cli_args::OutputFormat::Text,
    );
    assert!(mig_rendered.contains("12") && mig_rendered.contains("./new"));

    let (_, sweep_help, _) = run_fes(&kb_dir, &["meta", "sweep", "--help"]).unwrap();
    assert!(
        sweep_help.contains("VerifiedAbsence")
            && sweep_help.contains("Hit")
            && sweep_help.contains("is_clean")
    );

    let (sk_code, _, _) = run_fes(&kb_dir, &["skill", "install", "--target", "claude"]).unwrap();
    assert_eq!(sk_code, 0);
    let skill_md = std::fs::read_to_string(kb_dir.join(".claude/skills/fes2/SKILL.md")).unwrap();
    for kw in [
        "orient_profiles",
        "budget_words",
        "claimable",
        "state_machine",
    ] {
        assert!(skill_md.contains(kw), "SKILL.md missing '{kw}'");
    }
}
