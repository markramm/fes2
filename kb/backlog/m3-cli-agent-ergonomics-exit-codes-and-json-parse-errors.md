---
id: m3-cli-agent-ergonomics-exit-codes-and-json-parse-errors
title: "M3.x: Clean lint exit codes, JSON Clap parse errors, CLI flag aliases, repeatable list -f, and daemon batch routing"
type: backlog_item
summary: "Separate lint findings from domain-refusal exit code 1, emit canonical JSON FesError on Clap parse failures under --json/FES2_FORMAT=json, unify --actor/--note aliases, support --replace-body --content and repeatable -f list items, and route fes batch through the daemon."
effort: S
kind: feature
milestone: M3
priority: medium
rank: 3
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0003
tags:
  - m3
  - cli
  - agent-ux
  - wave-b
---

# M3.x: Clean `lint` exit codes, JSON Clap parse errors, CLI flag aliases, repeatable `-f`, and daemon batch routing

## Goal

Remove recurring first-try CLI traps for both coding agents and shell pipelines:

1. **Non-colliding `fes lint` exit code:** Stop colliding `lint.error_count > 0` with exit code `1` (`DomainRefusal`: `NOT_FOUND`, `CONFLICT`, `PERMISSION_DENIED`) — use a dedicated lint-findings exit code (or `--fail-on-error` semantics aligned with `docs/json-contracts.md`) so callers never need `|| true` to parse JSON lint reports.
2. **Canonical JSON errors on Clap parse failures (`lib.rs`):** When `--json` / `--format json` or `FES2_FORMAT=json` is active (or stdout is piped), emit Clap argument parse failures in the standard `FesError` JSON envelope (`INVALID_ARGUMENT`, exit `2`) instead of raw Clap stderr prose.
3. **First-try flag ergonomics:**
   - Unify actor aliases (`--actor` alongside `--worker`/`--author`/`--reviewer`, and alias `--worker` to `--claim` on `orient`) and rationale aliases (`--note` / `--reason`).
   - Accept `--to <state>` alongside positional `<to_status>` on `fes queue transition` and drop `require_equals = true` on `fes query --has-meta`.
   - Accept `--content <TEXT>` on `fes patch --replace-body` (matching `--replace-section` and `--replace-block`).
   - Support repeated `-f list_field=val` on `fes create` for declared `list`/`ref_list` fields, and accept relative durations (`15m`, `7d`) on `fes queue pulse --since`.
   - Include the active lease holder and exact `--worker <holder>` flag in `LEASE_HELD` suggestions.
4. **Route `fes batch` through the daemon socket (`daemon_client.rs`, `cli_query_batch.rs`)** when `FES2_DAEMON_SOCKET` is set, and avoid silent fallback to a mismatched local cache on explicit socket misconfiguration.

## Acceptance Criteria

- `fes query --bad-flag --json` emits valid `FesError` JSON (`INVALID_ARGUMENT`, exit `2`).
- `fes lint --json` exit status distinguishes lint findings cleanly from domain refusals.
- `--replace-body --content`, repeated `-f` on list fields, `--has-meta review`, `queue transition --to`, and `queue pulse --since 15m` all work cleanly with integration tests.
- `fes batch` routes through `FES2_DAEMON_SOCKET` when configured.
