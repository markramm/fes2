---
id: opt-in-claims-and-meta-on-get-and-standalone-claims-call
title: "Make claims and meta opt-in on get, with a standalone claims call"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: medium
rank: 0
status: proposed
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tags:
  - agent-ux
---

# Make claims and meta opt-in on get, with a standalone claims call

## Problem

Large structured fields that are only sometimes useful bloat every default read. In timeline and research KBs the largest frontmatter field is `claims` (each item repeats `span`, `url`, `value`, `qualifier`). Measured across three production KBs, `claims` is the largest frontmatter field in each: 9.8 MB of 22 MB, 11.2 MB of 53 MB, and 3.1 MB of 9.6 MB.

`claims` and `sources` are deliberately never-meta (`docs/meta-format.md`), so `meta_fields` cannot move them, and moving only their split sub-keys made `get` output larger, not smaller: the per-claim verification records come back in `meta_tail`.

For one timeline entry with a 9 KB body, `fes get --json` returns 113 KB: `fields` 37 KB (`claims` 28.5 KB), `meta_tail` 42 KB, `body` 9 KB. `query` is already lean (snippets only; `--fields` opts in), so this is about `get`, `orient` and the MCP read tools.

## Proposal

Default reads return the entry itself (title, core fields, body); claims and meta are opt-in, either as options on `get` or as calls of their own.

1. **Opt-in includes on `get`.** `get` omits `claims` and `meta_tail` by default and says so (`omitted: [claims, meta_tail]` in JSON, one line in text). `get --include claims`, `--include meta` or `--include claims,meta` returns them. The same options exist on the MCP read tool.
2. **Standalone calls.** `fes meta list <id>` already returns an entry's meta records. Add the matching call for claims, for example `fes claims <id>` (with `--outcome`, `--read` and `--type` filters and the per-claim verification state joined in), plus an MCP tool. An agent that needs to fact-check one entry pulls its claims; everything else never sees them.
3. **Declared in `kb.yaml`, not hard-coded.** A per-field flag such as `types.<type>.fields.claims: {detail: true}` marks other heavy fields (`updates`, `sources`) as opt-in the same way. The field stays in the file, is indexed, and works in `--where`.
4. **Field projection on `get`.** `get --fields a,b` to match `query --fields`, instead of all-or-nothing `--no-fields`.

This keeps the never-meta rule (claim hashes stay stable) while fixing the actual cost, which is what each read returns by default.

## Open question for the maintainer

Should `detail` fields also be left out of `orient` budgets entirely, or counted and listed in `left_out`? And is omitting `claims` and `meta_tail` from default `get` a compatibility change that needs a warning release first?

## Acceptance

- Default `get` (CLI and MCP) omits `claims` and `meta_tail` and reports what it omitted.
- `get --include claims|meta` returns them; `get --fields` projects named fields in every output format.
- A standalone claims call returns an entry's claims with their verification state, filterable by outcome and type.
- `detail: true` in `kb.yaml` makes any field opt-in the same way.
- Docs: `docs/kb-yaml-reference.md`, `docs/json-contracts.md`.
## Later: filtering entries by their claims and meta (not in scope)

Claims and meta records are typed, so entries could be filtered by them, not only the claims within one entry (which the standalone call's filters already cover). Do not design general claim/meta query syntax yet. First ship the claims call, then use hallway feedback to see which entry-level questions agents keep answering by hand (`grep` over `.kb/meta/`, or pulling claims and filtering them in a script), and build in only those predicates. `query --has-meta=<kind>` and `graph.via.verifiable.state` are the existing starting points.

Candidate questions, most likely first:

- **Fact-check queue:** entries with any claim whose `read` is not `fetched`, or any primary-source claim not yet `checked`. Maps directly onto how research workers already pull work.
- **Staleness after edits:** entries whose verifications went `stale` because anchored text changed.
- **Editorial gates:** drafts with no fact-check pass since their last revision, or whose latest review verdict was "revise" (the `pass_log` search a hallway tester did by hand in `feedback/2026-12-17-m3-hallway-r2-editorial-triage.md`).
- **Coverage reporting:** the share of events in a date range resting only on secondary sources.

