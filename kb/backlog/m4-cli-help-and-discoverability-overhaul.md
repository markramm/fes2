---
id: m4-cli-help-and-discoverability-overhaul
title: "M4: CLI --help examples, topic guides, shell completions, and error hints"
type: backlog_item
summary: "Upgrade CLI discoverability across every subcommand with copy-pasteable --help examples, topic reference guides, shell completions, and actionable error hints."
effort: S
kind: feature
milestone: M4
priority: high
rank: 6
status: proposed
touches:
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m4
  - cli
  - dx
  - help
subtask_of: m4-api-ui-readiness-and-public-launch
---

# M4: CLI `--help` examples, topic guides, shell completions, and error hints

## Goal

Make `fes2` self-explanatory from the terminal alone—eliminating guesswork on `kb.yaml` syntax, `orient_profiles`, query filters, queue workflows, and library trust without having to read source code.

## Scope

- **Copy-Pasteable Subcommand Examples:** Add concise, tested `EXAMPLES` blocks (`after_long_help`) across core and advanced commands (`init`, `create`, `query`, `orient`, `queue`, `kb`, `library`, `migrate`, `serve`, `mcp-setup`).
- **Built-in Topic Guides (`fes help <topic>`):** Ship concise built-in reference pages for `schema` (`kb.yaml` fields, protocols, `orient_profiles`), `query-syntax` (`--where`, `--sort`, `--group-by`, `--path`), `epistemics`, `queues`, and `libraries-and-trust`.
- **Shell Completions (`fes completions <shell>`):** Generate completions for `bash`, `zsh`, and `fish` (and optional dynamic completion hooks for flags/values where supported).
- **Config-Aware Error Hints:** Respect `$FES2_CONFIG` and active working paths in error `hint` strings and include direct next-step remediation commands.

## Acceptance Criteria

- Zero-coaching hallway testing shows first-time users can discover `orient_profiles` options, query predicates, queue state transitions, and library trust resolution solely via `fes --help` / `fes help <topic>` / error hints.
- Shell completion generation exits `0` for `bash`, `zsh`, and `fish`, and CLI `--help` snapshots pass automated tests.
