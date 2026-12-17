---
id: cutover-migrate-copy-frontmatter-to-meta-and-keep-numeric-priority
title: "Migration: copy (not move) frontmatter fields to meta, and keep numeric priority"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 0
status: accepted
subtask_of: m3-migration-and-production-cutover
---

# Migration: copy (not move) frontmatter fields to meta, and keep numeric priority

## Why

The Dec 17 shadow trial compared all 24,646 real/shadow file pairs across five production v1 KBs. `fes migrate` *moves* structured frontmatter into `.kb/meta/*.jsonl`. Nothing is lost, but every downstream reader still looks in frontmatter, and the failure is silent:

- Timeline KB: `sources` removed from 7,742 entries, `claims` 2,270, `verification` 1,996, `related_events` 780, `updates` 263. Static site builders and templates reading `ev.get("sources")` from frontmatter break.
- Research KB: `last_verified` 1,609, `claims` 1,411, `sources` 1,300, `links` 681.
- Reports KB: `sources` 2,181, `related_events` 2,173, `claims` 1,447, `fact_check` 1,117 (validation scripts reading `fm.get("sources")`/`fm.get("claims")` break).
- Editorial/drafts KB: `editorial_notes` 277, `revision_log` 233, `fact_check_log` 220, `publish_audit` 201, `proof_documents` 181, `manuscript_review` 124. A state-bucketing script on the shadow returned `idle_backlog` 4 vs 9 on the real KB, with no error.

Migration also rewrites numeric `priority` (1-10) into a select label (`7 -> high`, 1,257 times in the research KB) with the number moved to `rank`. Afterwards `fes create -t task -f priority=5` fails `VALIDATION_FAILED invalid select option '5'`, and downstream scripts that write 1-10 or filter `priority >= 7` break.

## Scope

- Add a copy mode to `fes migrate` (default for v1 cutover, or a `--keep-frontmatter <fields>` / `--copy-meta` flag): write the meta ledger records **and** leave the original frontmatter fields byte-identical. Report per-field counts of what was copied vs moved.
- Keep `priority` numeric when the source KB uses numbers: preserve the original value and type, or support a numeric `priority` field in the synthesized `kb.yaml` (with `rank` optional), so `-f priority=5` validates.
- Document the trade-off and the later, opt-in step that moves fields once readers use `fes meta`.

## Acceptance criteria

- Re-running the shadow trial's field-diff over the five KBs shows zero removed non-empty frontmatter fields in copy mode, and `.kb/meta` still holds the records.
- Frontmatter-reading state-bucketing scripts give identical buckets on real vs shadow given the same task list.
- `fes create -t task -f priority=5` succeeds on a migrated numeric-priority KB, and `fes query` can filter `priority >= 7`.
- Red-first test on a fixture with `sources`, `claims` and a pass-log list.

## Scope addition: declare every field in use

Found while porting the desk CLI to FeS2 (Dec 17), tested against the shadow desk with the real `fes`: the `kb.yaml` v2 that `fes migrate` synthesizes leaves out fields that production tools write, and fes refuses undeclared fields, so those writes fail after migration. `desk sent` was refused with `sent_at / sent_to / response_due: undeclared field on type 'task'`.

Missing from the synthesized schemas:
- desk `task`: `sent_*`, `response_*`, `for_item`, `published_url`
- research and drafts `task`: `committed_*`, `sent_*`, `response_*`; drafts `task` also `human_step`
- drafts pieces: `substack_loaded_at`, `note_posted`, `amy_status`, `sent_*`

Many of these are written only occasionally (when an item is sent or published), so the current corpus is not a complete inventory of the fields in use.

Add to scope:
- `fes migrate` declares every frontmatter field found on any entry of a type, not only the common ones. Report the fields it declared from fewer than N entries so a person can review them.
- An opt-in per-type (or per-KB) `kb.yaml` setting that allows undeclared fields, treating them as text with a lint warning instead of a write refusal. This is for cutover, where external tools write fields the schema has not caught up with.

Acceptance: on a re-migrated shadow desk, `desk sent`, `desk received` and `desk published` succeed through the fes adapter (`~/pi-pyrite/desk/prototype/tests/test_fes_v2.py` covers the calls).
