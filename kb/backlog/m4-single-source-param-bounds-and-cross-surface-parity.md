---
id: m4-single-source-param-bounds-and-cross-surface-parity
title: "M4: Single-source parameter bounds, strict MCP coercion, and cross-surface refusal parity matrix"
type: backlog_item
summary: "Unify numeric/enum/date argument validation specs across CLI, HTTP RPC, and MCP schemas, enforce strict MCP boolean/unknown-argument checks, and pin cross-surface error parity with a matrix test."
effort: M
kind: refactor
milestone: M4
priority: high
rank: 7
status: accepted
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0006
tags:
  - m4
  - contracts
  - mcp
  - cli
  - quality
---

# M4: Single-source parameter bounds, strict MCP coercion, and cross-surface refusal parity matrix

## Goal

Guarantee that CLI flags, HTTP `/api/v2/rpc` requests, and MCP tools enforce identical parameter bounds, enum checks, date formats, and structured error codes from a single shared definition.

## Scope

- **Single-source parameter bounds (`fes2-model`, `fes2-surfaces`):**
  - Define numeric bounds (`limit`, `offset`, `depth`, `budget_words`, `ttl_secs`), closed enum domains (`sort`, `mode`, `severity`, `kind`), and strict `YYYY-MM-DD` / RFC3339 date validators once and derive CLI validation, HTTP RPC validation, and MCP `inputSchema` constraints from them.
- **Strict input refusals & MCP coercion (`fes2-surfaces`):**
  - Refuse unknown enum values, malformed dates, whitespace-only titles, duplicate `-f` keys, conflicting body inputs (`--body` + `--body-file` + `--stdin`), and unknown MCP tool properties (`additionalProperties: false` with `did_you_mean` hints) with structured `InvalidInput` / exit `2` rather than returning silent empty results.
  - Refuse string `"false"`/`"true"` coercion surprises in MCP boolean parameters.
- **Cross-surface parity matrix (`fes2-surfaces/tests/`):**
  - Pin an automated parity matrix verifying identical error codes and refusal behavior across CLI, HTTP RPC, and MCP.

## Acceptance Criteria

- All three surfaces (CLI, HTTP RPC, MCP) enforce the same shared parameter bounds and return matching structured `FesError` codes on invalid inputs.
- MCP rejects unknown arguments cleanly and never coerces string `"false"` into `true`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
