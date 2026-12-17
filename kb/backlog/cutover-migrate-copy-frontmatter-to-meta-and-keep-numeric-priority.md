---
id: cutover-migrate-copy-frontmatter-to-meta-and-keep-numeric-priority
title: "Migration: keep the move to meta, give readers a stable meta-field API, and keep numeric priority"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 0
status: accepted
subtask_of: m3-migration-and-production-cutover
---

# Migration: keep the move to meta, give readers a stable meta-field API, and keep numeric priority

## Why

The Dec 17 shadow trial compared all 24,646 real/shadow file pairs across five production v1 KBs. `fes migrate` moves structured frontmatter (sources, claims, verification, pass logs) into `.kb/meta/*.jsonl`. **That move is intended**: frontmatter carrying hundreds of lines of logs above the body is one of the main usability problems FeS2 fixes, and it is a problem in Pyrite too. The defect is not the move. It is that downstream readers still look in frontmatter, and they fail silently:

- Timeline KB: `sources` moved from 7,742 entries, `claims` 2,270, `verification` 1,996, `related_events` 780, `updates` 263. Static-site templates reading `sources` from frontmatter render nothing.
- Research KB: `last_verified` 1,609, `claims` 1,411, `sources` 1,300, `links` 681.
- Reports KB: `sources` 2,181, `related_events` 2,173, `claims` 1,447, `fact_check` 1,117.
- Editorial KB: `editorial_notes` 277, `revision_log` 233, `fact_check_log` 220, `publish_audit` 201, `proof_documents` 181, `manuscript_review` 124. A state-bucketing script returned `idle_backlog` 4 instead of 9, with no error. A downstream bridge now rebuilds these fields from meta and reproduces the v1 buckets exactly. It does this by reverse-engineering the record shape (`data.source_key`, `data.pass_index`, `raw_text`, a lifted `verdict`), which is fragile without a contract.

Migration also rewrites numeric `priority` (1-10) into a select label (`7 -> high`, 1,257 times in the research KB) with the number in `rank`. Afterwards `fes create -t task -f priority=5` fails `VALIDATION_FAILED invalid select option '5'`, and scripts that write 1-10 or filter `priority >= 7` break.

Revised Dec 17 (original scope was a copy-not-move default): the move stays. Readers adapt, and this ticket gives them a stable way to.

## Scope

- **Move only declared fields (Format 2 opt-in by `kb.yaml` declaration — inverted default):**
  - Moving fields out of frontmatter into `.kb/meta/*.jsonl` is driven strictly by the per-type `meta_fields: [...]` list declared in `kb.yaml` (never `id`, `type`, `title`, `tags`, `aliases`, or `links`). There is no "move everything with `--keep-frontmatter` as an escape hatch" default: a KB with no declaration opens as Format 1 in place (and a conversion with nothing declared moves nothing, leaving frontmatter byte-identical). `fes migrate` can propose a declaration from the corpus (e.g. log/history fields) and reports per KB and per field what moved.
  - Provide the **inverse (`inline` / export) command** that writes declared record fields back into entry frontmatter so "move, then inline" round-trips every entry to an equal parsed YAML value (both rollback and static-site export).
- **A stable reader API for moved fields**, so downstream code stops reverse-engineering records:
  - `fes get <id> --with-meta-fields` (and the same on RPC/MCP) returns the v1-shaped value of every moved/declared field, rebuilt from meta, under a clearly marked key (never mixed into the file's own `fields`). Order follows `pass_index`, scalars and mappings round-trip, and a lifted `verdict` is restored.
  - The same rebuild is available in bulk (`fes query --with-meta-fields`) for state scripts that scan a whole KB.
  - Record shape and rebuild rules are defined in the meta-format spec ([[meta-format-spec-and-conformance-vectors]]), not only in code.
- **Keep `priority` numeric** when the source KB uses numbers: preserve the value and type, or synthesize a numeric `priority` field (with `rank` optional), so `-f priority=5` validates and `priority >= 7` filters work.
- **Migration report:** per KB and field, how many values moved to meta, so each downstream reader can be checked off.

## Acceptance criteria

- A conversion with no fields declared in `kb.yaml` moves zero frontmatter fields and leaves untouched entry bytes identical; a conversion with declared fields moves only those fields and reports per-KB / per-field counts.
- Running convert then the inverse (`inline`) command round-trips a fixture containing `sources`, `claims`, a list pass log, a mapping pass log, a string pass log, and an entry with no declared fields to equal parsed YAML values.
- `fes get --with-meta-fields` on a migrated editorial entry returns `revision_log`, `fact_check_log`, `manuscript_review` and `publish_audit` equal (as parsed YAML) to the v1 frontmatter values, under a clearly marked key.
- The bulk form (`fes query --with-meta-fields`) lets a state-bucketing script give identical results on real vs migrated KBs without reading `.kb/meta` files directly.
- `fes create -t task -f priority=5` succeeds on a migrated numeric-priority KB, and `fes query` can filter `priority >= 7` (including `10 >= 7`).

## Scope addition: declare every field in use

Found while porting a workflow CLI to FeS2 (Dec 17), tested against a shadow ops KB with the real `fes`: the `kb.yaml` v2 that `fes migrate` synthesizes leaves out fields that production tools write, and fes refuses undeclared fields, so those writes fail after migration. Recording a sent event was refused with `sent_at / sent_to / response_due: undeclared field on type 'task'`.

Missing from the synthesized schemas:
- ops `task`: `sent_*`, `response_*`, `for_item`, `published_url`
- research and drafts `task`: `committed_*`, `sent_*`, `response_*`; drafts `task` also `human_step`
- drafts pieces: `cms_loaded_at`, `note_posted`, `reviewer_status`, `sent_*`

Many of these are written only occasionally (when an item is sent or published), so the current corpus is not a complete inventory of the fields in use.

Add to scope:
- `fes migrate` declares every frontmatter field found on any entry of a type, not only the common ones. Report the fields it declared from fewer than N entries so a person can review them.
- An opt-in per-type (or per-KB) `kb.yaml` setting that allows undeclared fields, treating them as text with a lint warning instead of a write refusal. This is for cutover, where external tools write fields the schema has not caught up with.

Acceptance: on a re-migrated shadow ops KB, recording sent/received/published field patches succeeds through the fes adapter.
