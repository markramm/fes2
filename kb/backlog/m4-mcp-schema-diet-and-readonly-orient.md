---
id: m4-mcp-schema-diet-and-readonly-orient
title: "M4: MCP schema diet, readOnlyHint on kb_orient, outline dedupe, and surface-aware error hints"
type: backlog_item
summary: "Decouple claim_worker from kb_orient so it becomes readOnlyHint=true, cut tools/list JSON Schema payload well below 20 KB by removing alias bloat and separating commit/sync from queue_act, omit duplicate spans on outline=true, drop raw 71-char hashes from kb_query text, and replace brittle clean_cli_flags string rewrites with structured surface-aware hints."
effort: M
kind: feature
milestone: M4
priority: high
rank: 26
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m4
  - mcp
  - agent-ux
  - neon-review
---

# M4: MCP schema diet, `readOnlyHint` on `kb_orient`, outline dedupe, and surface-aware error hints

## Goal

Fix the five highest-leverage agent-UX friction points identified by the Neon agent-UX cold review of the MCP surface:

1. **Make `kb_orient` truly read-only (`readOnlyHint: true`):** Decouple the mutating `claim_worker` / `durable` lease side-effect from `kb_orient` (routing claims exclusively through `queue_act(action='claim')`, or offering an explicit opt-in without contaminating `kb_orient`'s read-only annotation) so MCP hosts auto-approve `kb_orient` without prompting the user for write confirmation on every session start.
2. **Put `tools/list` on a strict schema diet (target `< 18 KB`, down from ~35.7 KB):** Remove singular/plural duplicate parameter aliases (`id`/`ids`, `kb`/`kbs`, `tag`/`tags`) from the advertised JSON Schemas, tighten verbose prose descriptions, and untangle `commit` and `sync` from `queue_act` (while keeping the 15-tool ceiling invariant in ADR-0003).
3. **Eliminate token waste on `kb_get(outline=true)` and `kb_query`:**
   - Omit the redundant top-level `spans` array when `outline=true` already returns structured `outline[]` headings.
   - Omit raw 71-character `sha256:...` content hashes from `kb_query` compact text rows (keep them in `structuredContent` and `kb_get` where CAS writes actually need them).
4. **Replace brittle `clean_cli_flags` regex/string scrubbing with surface-aware error suggestions:** Let `FesError` carry a neutral or structured recovery hint (or surface formatter) so CLI, MCP, and HTTP never leak each other's flag names (`--worker`, `--max-lines`, `fes queue release`, etc.) when new engine errors are added.

## Acceptance Criteria

- `kb_orient` declares `readOnlyHint: true` in `tools/list` and never mutates KB files or WAL leases.
- Total serialized `tools/list` JSON response drops by at least 40% while preserving typed parameter validation and the 15-tool static cap.
- `kb_get(outline=true)` does not duplicate heading spans, and `kb_query` MCP text lines omit raw 71-char hashes.
- A contract test exercises every engine `ErrorCode` through MCP and asserts zero CLI flags (`--*`, `fes `, `fes2 `) appear in returned MCP error text.
