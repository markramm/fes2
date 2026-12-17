---
id: cutover-migrate-copy-frontmatter-to-meta-and-keep-numeric-priority
title: "Migration: copy (not move) frontmatter fields to meta, and keep numeric priority"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 0
status: proposed
subtask_of: m3-migration-and-production-cutover
---

# Migration: copy (not move) frontmatter fields to meta, and keep numeric priority

## Why

The Dec 17 shadow trial compared all 24,646 real/shadow file pairs across five production v1 KBs. `fes migrate` *moves* structured frontmatter into `.kb/meta/*.jsonl`. Nothing is lost, but every downstream reader still looks in frontmatter, and the failure is silent:

- cascade-timeline: `sources` removed from 7,742 entries, `claims` 2,270, `verification` 1,996, `related_events` 780, `updates` 263. The public Hugo site (`event/single.html`, `taxonomy.html`, `schema.html`, `generate_content.py` `ev.get("sources")`) breaks.
- cascade-research: `last_verified` 1,609, `claims` 1,411, `sources` 1,300, `links` 681.
- daily-capture-reports: `sources` 2,181, `related_events` 2,173, `claims` 1,447, `fact_check` 1,117 (`check_sourcing.py` reads `fm.get("sources")`/`fm.get("claims")`).
- drafts: `editorial_notes` 277, `revision_log` 233, `fact_check_log` 220, `publish_audit` 201, `proof_documents` 181, `manuscript_review` 124. `drafts_state.py` on the shadow returned `idle_backlog` 4 vs 9 on the real KB, with no error.

Migration also rewrites numeric `priority` (1-10) into a select label (`7 -> high`, 1,257 times in cascade-research) with the number moved to `rank`. Afterwards `fes create -t task -f priority=5` fails `VALIDATION_FAILED invalid select option '5'`, and the newsroom scripts that write or filter on the number break (`instantiate.py` writes 1-10, `backlog.py` filters `>= 7`, `pipeline_signals.py`).

## Scope

- Add a copy mode to `fes migrate` (default for v1 cutover, or a `--keep-frontmatter <fields>` / `--copy-meta` flag): write the meta ledger records **and** leave the original frontmatter fields byte-identical. Report per-field counts of what was copied vs moved.
- Keep `priority` numeric when the source KB uses numbers: preserve the original value and type, or support a numeric `priority` field in the synthesized `kb.yaml` (with `rank` optional), so `-f priority=5` validates.
- Document the trade-off and the later, opt-in step that moves fields once readers use `fes meta`.

## Acceptance criteria

- Re-running the shadow trial's field-diff over the five KBs shows zero removed non-empty frontmatter fields in copy mode, and `.kb/meta` still holds the records.
- `drafts_state.py --json` gives identical buckets on real vs shadow given the same task list.
- `fes create -t task -f priority=5` succeeds on a migrated cascade-research, and `fes query` can filter `priority >= 7`.
- Red-first test on a fixture with `sources`, `claims` and a pass-log list.
