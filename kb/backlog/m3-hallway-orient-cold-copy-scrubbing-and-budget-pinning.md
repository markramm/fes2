---
id: m3-hallway-orient-cold-copy-scrubbing-and-budget-pinning
title: "Hallway: scrub --cold-copy log appendices/HTML comments and pin orient workflow fields under budget"
type: backlog_item
kind: bug
status: proposed
milestone: M3
priority: high
rank: 19
effort: M
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m3
  - orient
  - hallway-test
  - ux
---

# Hallway: scrub `--cold-copy` log appendices/HTML comments and pin `orient` workflow fields under budget

## Goal

Make `fes orient --cold-copy` safe for blind manuscript/editorial review and ensure budgeted `orient` profiles preserve critical workflow metadata, `pass_log` tails, and neighbor context before truncating long prose bodies.

## Scope

1. **Blind-review `--cold-copy` scrubbing:**
   - M3 hallway testing on a migrated editorial KB confirmed that when a draft is short or rendered without a truncating profile, `fes orient --cold-copy` passes non-prose editorial appendix sections (`## Work Log`, `## Revision Log`, `## Fact-Check Log`, `## Open Items`, and optionally `## Sources`) and `<!-- ... -->` HTML editorial notes straight through in text mode.
   - In `--cold-copy --json`, `spans` (exposing headings like `#work-log`, `#revision-log`), `path`, `epistemic`, and `left_out` are still emitted.
   - Strip configured non-prose appendix sections (`cold_copy_strip_sections` in `kb.yaml` with sensible defaults for log/open-item sections) and HTML editorial comments in `--cold-copy` output, and redact structural metadata (`spans`, `path`, `epistemic`, `left_out`) in `--cold-copy --json`.
2. **Budget priority & profile completeness (`editorial-reviser`, `research-worker`):**
   - On a 21k-word editorial piece under a 3,500-word `editorial-reviser` budget, `fes orient` dropped 15 `keep` frontmatter workflow fields (`readiness`, `draft_status`, `fact_check_status`, `last_reviewed`, `word_count`) and omitted all `pass_log` entries before truncating the body, forcing follow-up `fes get` and `fes meta list` calls.
   - Reserve budget for focal `keep` workflow fields, `content_hash`, and bounded `meta_tail` ahead of prose-body truncation, state the active word budget in the truncation message (e.g., `[body truncated at 3500 words — increase --budget for full body]`), itemize `left_out` reasons concisely in text mode, and include a compact linked-neighbor / meta summary in `research-worker`.

## Acceptance Criteria

- `fes orient <profile> <id> --cold-copy` strips `## Work Log`, `## Revision Log`, `## Fact-Check Log`, `## Open Items`, and `<!-- ... -->` HTML comments regardless of draft length, and `--cold-copy --json` omits revealing `spans`/`path`/`epistemic`/`left_out` fields.
- `fes orient editorial-reviser <large-draft>` retains pinned workflow fields and `meta_tail` summary even when prose body exceeds `--budget`, and includes the word budget in truncation hints.
- `fes orient research-worker <task-id>` includes key task fields (`status`, `priority`, `parent`, `content_hash`) and a neighbor/meta summary in text output.
