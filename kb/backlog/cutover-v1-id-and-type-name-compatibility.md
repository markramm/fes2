---
id: cutover-v1-id-and-type-name-compatibility
title: "Migration: keep Pyrite ids and type names (aliases), fail loudly on unknown types and ambiguous ids"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 0
status: proposed
subtask_of: m3-migration-and-production-cutover
---

# Migration: keep Pyrite ids and type names (aliases), fail loudly on unknown types and ambiguous ids

## Why

The Dec 17 shadow trial found that v1 (Pyrite) and v2 (fes) disagree on identity, which breaks links and every script that matches on a type name during dual-running.

- 214 files get a different id. Where a file has no `id:` field, Pyrite slugifies the title and fes uses the filename stem. Some Pyrite-style ids are linked elsewhere (e.g. one cascade-research id is referenced from 6 files).
- `--normalize-types` renames types `timeline_event -> timeline-event` (7,803 entries) and `conductor_tick -> conductor-tick` (desk). Then `fes query -k desk -t conductor_tick` returns an **empty result with exit 0** (`match_verdict: none`) while 1,026 `conductor-tick` entries exist, and `fes create -t conductor_tick` fails `unknown entry type`. Scripts using the old spellings: `generate_content.py`, `generate_og_cards.py`, `attach.py`, `pages.py`, `pipeline_signals.py`, plus the tcp-skills desk recipes.
- `fes kb import-v1 ~/kb/config.yaml --dry-run` fails `SCHEMA_MISMATCH types.actor.fields.role_description.type: unknown variant 'string'`.
- daily-capture-reports has ~70 duplicate-id pairs, and `fes get daily-capture-reports:2026-10-14` silently returns one of the pair (the `_pr-triage` file) with exit 0.

## Scope

- `fes migrate --pin-ids` must reproduce Pyrite's id for files without `id:` (title slug, same algorithm) or pin the v1 id explicitly, so existing links keep resolving. Report every file whose id would change.
- Type aliases in `kb.yaml` v2 (`aliases: [conductor_tick]`) so the old spelling resolves on query and create; or make `--normalize-types` opt-in per type. An unknown `-t` on `query` must error, never return empty with exit 0.
- `import-v1` accepts Pyrite's `string` field type (map to text).
- Ambiguous ids: `fes get` returns `AMBIGUOUS` (non-zero) and lists candidates; lint already counts them.

## Acceptance criteria

- Shadow re-migration of the five KBs reports 0 id changes vs Pyrite's `kb get` ids.
- `fes query -k desk -t conductor_tick` returns the 1,026 ticks; `fes query -t no-such-type` exits non-zero.
- `fes kb import-v1 ~/kb/config.yaml --dry-run` succeeds.
- `fes get` on a duplicated id exits non-zero with both paths.
