---
id: json-envelope-shape-consistency-and-docs
title: "Document JSON envelope field names across read commands"
type: backlog_item
summary: "Sibling CLI commands use inconsistent top-level keys (`hits` vs `items` vs `edges` vs `sections` map) and item keys (`entry_type` vs `type`, `disk_status`/`effective_status` vs `status`)."
effort: S
kind: docs
priority: medium
rank: 60
status: accepted
touches:
  - fes2-surfaces
tags:
  - json
  - cli
  - dx
  - hallway-friction
milestone: M4
---

# Document JSON envelope field names

## Problem

During a real multi-KB session, agents piping CLI `--json` output hit repeated silent `None`/empty mismatches across sibling read commands:

- `fes query --json` and `fes timeline --json`: top-level `hits`, item key `entry_type` (no `type`).
- `fes queue ready --json`: top-level `items`, item keys `entry_type`, `disk_status`, `effective_status` (no `type` or `status`).
- `fes orient <profile> [<id>] --json`: top-level `focal_entry` + `sections` as a **dict** keyed by section name (not an array).
- `fes neighbors <id> --json`: top-level flat `edges` array with `direction: "outgoing" | "incoming"` (not separate `incoming`/`outgoing` keys).

Because scripts commonly default missing keys (e.g., `d.get('results', [])` or `x.get('type')`), shape drift turns into silent empty results or `AttributeError`s during agent sessions.

## Scope

1. Add a concise reference table of `--json` top-level and item keys in a built-in guide (or `fes guide json-shapes` / `fes help`).
2. Keep today's names. Renaming is a separate decision for the maintainer.
3. Ensure `fes query`/`fes queue` help output names the primary collection key when helpful.

## Acceptance Criteria

- Exact JSON envelope shapes for `query`, `timeline`, `queue ready`, `orient`, and `neighbors` are documented in a built-in `fes guide` topic or `--help`.
- No field is renamed.
