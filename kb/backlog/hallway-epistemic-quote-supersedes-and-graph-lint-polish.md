---
id: hallway-epistemic-quote-supersedes-and-graph-lint-polish
title: "Epistemic quote supersedes, multi-hop neighbor provenance, and lint rule validation"
type: backlog_item
summary: "Allow edited quote verifications to supersede prior stale quote records, expose hop/via provenance on multi-hop neighbors, and harden lint rule validation and multi-KB text formatting."
effort: S
kind: bug
milestone: M2
priority: high
rank: 1
status: accepted
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0005
  - adr-0008
tags:
  - hallway
  - epistemics
  - neighbors
  - lint
---

# Epistemic quote supersedes, multi-hop neighbor provenance, and lint rule validation

## Context

Identified in the post-merge zero-coaching hallway test (`local-hallway-feedback/2026-12-16-post-merge-migrate-epistemics.md`).

## Scope

1. **Edited `quote` anchor superseding (`meta verify`, `meta list`):**
   - Add explicit `--supersedes <META_ID>` support on `fes meta verify` (and MCP `kb_meta_append`) so re-verifying a `quote` anchor whose quoted text changed can retire the prior stale `quote` record and clear `epistemic_state=stale`.
   - Ensure `meta list` attaches `verification_status` accurately across multiple verification records for the same target rather than only the last record.
2. **Multi-hop `neighbors` provenance:**
   - Include `hop` (1-indexed) and `via` / source provenance on edges returned by `fes neighbors --depth >= 2` (in both JSON and text output) so hop-2+ edges are not conflated with direct hop-1 links.
3. **`lint` rule validation & output clarity:**
   - Validate `--rule <RULE>` values against known lint rule IDs (return `INVALID_ARGUMENT` with `did_you_mean` instead of silently exiting `0` with `0` findings) and list available rules in `fes lint --help`.
   - Include `<kb>:` prefix in `lint` text output across multi-KB libraries and add a `truncated: bool` field when `--limit` truncates `findings`.

## Acceptance Criteria

- Editing a `quote`-anchored sentence, re-verifying with the new `--quote` + `--supersedes <old-id>`, clears `stale_anchors` to `0` and transitions the entry out of `stale`.
- `neighbors --depth 2 --format json` includes `hop` and `via` on indirect edges.
- `lint --rule unknown_rule` fails with `INVALID_ARGUMENT` and valid-rule suggestions; `lint --limit N --format json` reports `truncated: true` when findings exceed `N`.
