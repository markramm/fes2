//! Builds the root `--help` screen: subcommands grouped under Core, Workflows, and Setup &
//! Plumbing, with the program shown under the name it was started as (`fes` or `fes2`).

use crate::cli::args::Cli;
use clap::{Command, CommandFactory};
use std::fmt::Write as _;

const CORE_COMMANDS: &[&str] = &[
    "status",
    "pulse",
    "changes",
    "orient",
    "query",
    "get",
    "edit",
    "create",
    "patch",
    "move",
    "delete",
    "section",
    "neighbors",
    "link",
    "tags",
    "timeline",
    "claims",
    "schema",
    "lint",
];

const WORKFLOW_COMMANDS: &[&str] = &["queue", "meta", "artifact", "commit", "sync", "batch"];

const SETUP_COMMANDS: &[&str] = &[
    "init",
    "adopt",
    "demo",
    "kb",
    "library",
    "health",
    "cache",
    "migrate",
    "serve",
    "mcp",
    "mcp-setup",
    "skill",
    "completions",
    "guide",
    "version",
    "feedback",
];

/// Builds the root Clap command configured with invoked binary name (`fes` or `fes2`)
/// and grouped help headings (**Core**, **Workflows**, **Setup & Plumbing**).
pub fn build_cli_command(bin_name: &'static str) -> Command {
    let mut cmd = Cli::command().bin_name(bin_name).name(bin_name);
    let grouped = format_grouped_subcommands(&cmd);
    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{grouped}\nGlobal Options:\n{{options}}\n{{after-help}}"
    );
    cmd = cmd.help_template(template);
    cmd
}

fn format_grouped_subcommands(root: &Command) -> String {
    let visible: Vec<&Command> = root
        .get_subcommands()
        .filter(|sc| !sc.is_hide_set())
        .collect();

    let mut width = "help".len();
    for sc in &visible {
        width = width.max(sc.get_name().len());
    }
    let col_width = width + 2;

    let mut out = String::new();
    append_group(&mut out, "Core", CORE_COMMANDS, &visible, col_width);
    append_group(
        &mut out,
        "Workflows",
        WORKFLOW_COMMANDS,
        &visible,
        col_width,
    );
    append_group(
        &mut out,
        "Setup & Plumbing",
        SETUP_COMMANDS,
        &visible,
        col_width,
    );
    let _ = writeln!(
        out,
        "  {:<col_width$}Print this message, subcommand help, or a built-in topic guide",
        "help"
    );

    // Fallback safety: if a new visible subcommand is added without categorization, still list it.
    let uncategorized: Vec<&Command> = visible
        .iter()
        .copied()
        .filter(|sc| {
            let n = sc.get_name();
            !CORE_COMMANDS.contains(&n)
                && !WORKFLOW_COMMANDS.contains(&n)
                && !SETUP_COMMANDS.contains(&n)
        })
        .collect();
    if !uncategorized.is_empty() {
        let _ = writeln!(out, "\nOther:");
        for sc in uncategorized {
            write_subcommand_row(&mut out, sc, col_width);
        }
    }
    out
}

fn append_group(
    out: &mut String,
    heading: &str,
    names: &[&str],
    visible: &[&Command],
    col_width: usize,
) {
    if !out.is_empty() {
        out.push('\n');
    }
    let _ = writeln!(out, "{heading}:");
    for wanted in names {
        if let Some(sc) = visible.iter().copied().find(|c| c.get_name() == *wanted) {
            write_subcommand_row(out, sc, col_width);
        }
    }
}

fn write_subcommand_row(out: &mut String, sc: &Command, col_width: usize) {
    let name = sc.get_name();
    let about = sc.get_about().map(ToString::to_string).unwrap_or_default();
    let first_line = about.lines().next().unwrap_or("");
    let aliases: Vec<&str> = sc.get_visible_aliases().collect();
    if aliases.is_empty() {
        let _ = writeln!(out, "  {name:<col_width$}{first_line}");
    } else {
        let _ = writeln!(
            out,
            "  {name:<col_width$}{first_line} [aliases: {}]",
            aliases.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{build_cli_command, CORE_COMMANDS, SETUP_COMMANDS, WORKFLOW_COMMANDS};
    use crate::cli::args::Cli;
    use clap::CommandFactory;

    #[test]
    fn every_visible_subcommand_is_categorized_and_hidden_complete_is_omitted() {
        let raw = Cli::command();
        for sc in raw.get_subcommands() {
            let name = sc.get_name();
            if sc.is_hide_set() {
                assert_eq!(name, "__complete");
                continue;
            }
            assert!(
                CORE_COMMANDS.contains(&name)
                    || WORKFLOW_COMMANDS.contains(&name)
                    || SETUP_COMMANDS.contains(&name),
                "visible subcommand '{name}' is missing from root --help headings"
            );
        }

        let mut cmd = build_cli_command("fes");
        let help = cmd.render_long_help().to_string();
        assert!(help.contains("Usage: fes"), "{help}");
        assert!(help.contains("Core:"), "{help}");
        assert!(help.contains("Workflows:"), "{help}");
        assert!(help.contains("Setup & Plumbing:"), "{help}");
        assert!(help.contains("Global Options:"), "{help}");
        assert_eq!(help.matches("Global Options:").count(), 1, "{help}");
        assert!(!help.contains("\nCommands:\n"), "{help}");
        assert!(help.contains("status"), "{help}");
        assert!(help.contains("edit"), "{help}");
        assert!(!help.contains("__complete"), "{help}");
        assert!(help.contains("libraries-and-trust"), "{help}");
    }
}
