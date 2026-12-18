---
id: m3-mcp-complete-loop-rich-text-and-action-validation
title: "M3.x: Complete MCP agent loop, rich compact content text, typed meta verification schema, and strict per-action validation"
type: backlog_item
summary: "Render full compact projections in MCP content[0].text, close missing MCP workflow ops (commit/schema/stale-diff/sync), promote kb_meta_append verification fields to typed schema properties, enforce per-action reject_unknown, and unify bundled agent SKILL.md targets."
effort: M
kind: feature
milestone: M3
priority: high
rank: 2
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0004
tags:
  - m3
  - mcp
  - agent-ux
  - skills
  - wave-b
---

# M3.x: Complete MCP agent loop, rich compact `content[0].text`, typed meta schema, and per-action validation

## Goal

Make MCP a first-class, self-sufficient agent loop rather than a leaky subset that forces agents back to bash:

1. **Rich compact `content[0].text` (`mcp.rs`, `mcp_summary.rs`):** Render complete, token-compact Text/Markdown projections in `content[0].text` (full `kb_get` body + projected fields + hashes, full `kb_section` content + `value_hash`, full budgeted `kb_orient` brief, all `kb_query` hits up to `limit` with hashes + snippets) instead of truncating `kb_get` to 100 chars and `kb_orient` to 6 lines.
2. **Close missing agent-loop ops:** Expose schema inspection (with `entry_type` filter & `orient_profile_details`), `stale_diff` / `stale_only`, `sync`, and path-scoped `commit` cleanly over MCP (respecting `AuthMode`/host-admin boundaries and hiding `kb_feedback` / host-admin tools when `AuthMode::Token` disallows them). *(Maintainer call: keep strict 15-tool cap via sub-actions on existing tools vs. bumping the static cap.)*
3. **Typed schemas & accurate annotations:**
   - Promote `source_tier`, `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`, and `from_proviso` to explicit typed properties on `kb_meta_append` instead of burying them inside untyped `data: object`.
   - Fix `kb_orient` `readOnlyHint` annotation when not claiming (or cleanly separate read-only orientation from claiming).
   - Enforce per-action `reject_unknown` validation on polymorphic `queue_inspect` and `queue_act` so wrong-action parameters fail fast instead of being silently dropped.
   - Normalize `kb` vs `kbs` and review-verdict naming consistency where backwards-compatible.
4. **Unify bundled agent `SKILL.md` (`setup_skill.rs`):** Merge the richer Pi skill guidance (exit-code table, non-TTY auto-JSON rule, `--outline` -> `section` -> `--replace-block`, disjoint CAS hashes, `fes lint --summary --json`) into the shared skill template across `claude`, `codex`, `cursor`, `antigravity`, and `pi`, and update `docs/agent-integrations.md`.

## Acceptance Criteria

- MCP hosts reading only `content[0].text` receive complete compact bodies, sections, query hits, and budgeted orient briefs without truncation surprises.
- An MCP agent can complete `orient -> get/section -> patch -> meta verify/stale-diff -> commit` without dropping to bash.
- Wrong-action arguments on `queue_inspect` and `queue_act` fail with `INVALID_ARGUMENT`.
- `kb_meta_append` exposes typed verification properties in `tools/list`.
- All 5 `fes skill install --target` outputs include the unified agent workflow contract.
