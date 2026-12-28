//! Tests for the top-level argument parser: the command tree is valid, the output format resolves
//! from flags, `FES2_FORMAT` and the terminal, and `create` and `patch` accept their field flags.

use super::{Cli, OutputFormat};
use clap::{CommandFactory, Parser};

#[test]
fn clap_command_tree_is_valid_and_collision_free() {
    Cli::command().debug_assert();
}

#[test]
fn resolve_format_respects_tty_env_and_refuses_conflicts() {
    let bare = Cli::try_parse_from(["fes", "health"]).unwrap();
    assert_eq!(
        bare.resolve_format_with_env(true, None).unwrap(),
        OutputFormat::Text
    );
    assert_eq!(
        bare.resolve_format_with_env(false, None).unwrap(),
        OutputFormat::Json
    );
    assert_eq!(
        bare.resolve_format_with_env(false, Some("yaml")).unwrap(),
        OutputFormat::Yaml
    );

    let explicit_text = Cli::try_parse_from(["fes", "--format", "text", "health"]).unwrap();
    assert_eq!(
        explicit_text
            .resolve_format_with_env(false, Some("json"))
            .unwrap(),
        OutputFormat::Text
    );
    assert!(Cli::try_parse_from(["fes", "--json", "--jsonl", "health"])
        .unwrap()
        .resolve_format_with_env(true, None)
        .is_err());
    assert!(
        Cli::try_parse_from(["fes", "--format", "text", "--ids", "health"])
            .unwrap()
            .resolve_format_with_env(true, None)
            .is_err()
    );
    assert!(bare.resolve_format_with_env(true, Some("bogus")).is_err());

    let parsed_commit = Cli::try_parse_from(["fes", "commit", "a", "-m", "msg"]).unwrap();
    assert!(matches!(
        parsed_commit.command,
        super::Commands::Commit { .. }
    ));
    let md_fmt = Cli::try_parse_from(["fes", "--format", "markdown", "tags"]).unwrap();
    assert_eq!(
        md_fmt.resolve_format_with_env(true, None).unwrap(),
        OutputFormat::Markdown
    );
    assert!(matches!(md_fmt.command, super::Commands::Tags(_)));

    for cmd in [
        "fes kb list",
        "fes kb add mykb ./kb --library prod",
        "fes kb remove mykb",
        "fes kb discover .",
        "fes kb import-v1 ./config.yaml --library prod --dry-run --skip-missing",
        "fes library trust",
        "fes timeline 2026-01..2026-12",
        "fes link a supports b",
        "fes --no-daemon health",
    ] {
        assert!(
            Cli::try_parse_from(cmd.split_whitespace()).is_ok(),
            "cmd failed: {cmd}"
        );
    }
}

#[test]
fn patch_accepts_f_field_and_set_in_order() {
    let cli = Cli::try_parse_from([
        "fes", "patch", "my-entry", "-f", "a=1", "--set", "b=2", "--field", "c=3", "-f", "a=4",
    ])
    .unwrap();
    let super::Commands::Patch(args) = cli.command else {
        panic!("expected Patch command");
    };
    assert_eq!(args.sets, vec!["a=1", "b=2", "c=3", "a=4"]);
}

#[test]
fn create_accepts_set_alias_for_field() {
    let cli = Cli::try_parse_from(["fes", "create", "--title", "T", "-f", "a=1", "--set", "b=2"])
        .unwrap();
    let super::Commands::Create(args) = cli.command else {
        panic!("expected Create command");
    };
    assert_eq!(args.fields, vec!["a=1", "b=2"]);
}
