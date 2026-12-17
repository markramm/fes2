---
id: cutover-v1-id-and-type-name-compatibility
title: "Migration: keep Pyrite ids and type names (aliases), fail loudly on unknown types and ambiguous ids"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: critical
rank: 3
status: accepted
subtask_of: m3-migration-and-production-cutover
---

# Migration: keep Pyrite ids and type names (aliases), fail loudly on unknown types and ambiguous ids

## Why

The Dec 17 shadow trial found that v1 (Pyrite) and v2 (fes) disagree on identity, which breaks links and every script that matches on a type name during dual-running.

- 214 files get a different id. Where a file has no `id:` field, Pyrite slugifies the title and fes uses the filename stem. Some Pyrite-style ids are linked elsewhere (e.g. one research entry id is referenced from 6 files).
- `--normalize-types` renames types `timeline_event -> timeline-event` (7,803 entries) and `conductor_tick -> conductor-tick` (ops KB). Then `fes query -k ops -t conductor_tick` returns an **empty result with exit 0** (`match_verdict: none`) while 1,026 `conductor-tick` entries exist, and `fes create -t conductor_tick` fails `unknown entry type`. Downstream scripts and automation recipes using the old underscore spellings break silently.
- `fes kb import-v1 path/to/config.yaml --dry-run` fails `SCHEMA_MISMATCH types.actor.fields.role_description.type: unknown variant 'string'`.
- A reports KB has ~70 duplicate-id pairs, and `fes get reports:2026-10-14` silently returns one of the pair (e.g. the `_pr-triage` file) with exit 0.

## Scope

- **Ids may contain `/` (ADR-0042 decision 5) & id-less path-derived identity:** Allow `/` in entry ids (including newly created ids; `.kb/meta/` encodes `/` as `%2F`, and handle literal `%2f` / case-only filename collisions safely on case-insensitive filesystems). Id-less files take their **path-derived id** under ADR-0042 (KB-relative path without `.md`, not filename stem alone and not title slug); `fes migrate --pin-ids` pins ids explicitly and can optionally reproduce legacy title-slug ids when migrating pre-ADR-0042 KBs while reporting every file whose id would change.
- Type aliases in `kb.yaml` v2 (`aliases: [conductor_tick]`) so the old spelling resolves on query and create; `--normalize-types` stays strictly opt-in and never part of a default conversion. An unknown `-t` on `query` must error, never return empty with exit 0.
- `import-v1` accepts Pyrite's `string` (and other Format-1) field types.
- Ambiguous ids (Option A): `fes get <dup-id>` and write ops (`patch`/`delete`/`move`) return `AMBIGUOUS` (non-zero) listing all candidate paths (with path disambiguation), while indexing (`sync`/`query`) keeps deterministic lexicographically-first path and `lint` reports every duplicate loudly.

## Acceptance criteria

- Shadow re-migration of the five KBs reports 0 id changes vs Pyrite's `kb get` ids.
- `fes query -k ops -t conductor_tick` returns the 1,026 ticks; `fes query -t no-such-type` exits non-zero.
- `fes kb import-v1 path/to/config.yaml --dry-run` succeeds.
- `fes get` on a duplicated id exits non-zero with both paths.
