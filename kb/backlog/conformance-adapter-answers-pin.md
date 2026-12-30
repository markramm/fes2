---
id: conformance-adapter-answers-pin
title: "The conformance adapter answers `pin`, so FeS2 can be graded at L0+"
type: backlog_item
summary: "`scripts/conformance-adapter.py` has `list`, `read` and `declarations` but no `pin`, so all three L0+ pin cases fail with a usage error."
effort: S
kind: feature
priority: medium
rank: 12
status: accepted
touches:
  - fes2-surfaces
tags:
  - conformance
  - interop
milestone: M5
---

# The conformance adapter answers `pin`, so FeS2 can be graded at L0+

## Problem

Level L0+ of Pyrite's suite checks that a tool can write the id it reads for each entry into the file, changing nothing else. The FeS2 adapter exits 2 on `pin` with a usage message, so `defaults/pin/adapter`, `hand-written/pin/adapter` and `typed/pin/adapter` fail and no byte check runs.

This is the suite's only write level today, so it is also the first outside check of FeS2's byte-preserving writes.

## Scope

1. Add `pin <kb-dir>` to `scripts/conformance-adapter.py`, following "`pin` (L0+)" in Pyrite's `conformance/ADAPTER.md`: the quoting rule, line endings, the refusal reasons, and no numeric suffix on a collision.
2. Write through `fes` where it can express the edit. `fes patch --set id=…` may refuse to change an id, and `scripts/fes2-legacy-tools.py pin-ids` already does something close. Say in the PR which route you took and why; if the adapter has to write the bytes itself, say so plainly, because the level then grades the adapter and not the engine.
3. Do not add a public `fes` command for this without the maintainer's decision.

## Acceptance Criteria

- `python3 conformance/run.py --adapter <fes2 adapter> --level L0+`, from a Pyrite `dev` checkout, runs every pin case with no usage error.
- Each pin case passes, or its cause is written down with a linked ticket.
- The adapter still never writes to the KB named in `list`, `read` or `declarations`.
- `scripts/tests` covers the new command, including one refusal.

## Result

The adapter pins through `fes patch <path> --set id=<id> --expect-hash <hash>`, so the level grades the engine. It does not correct what `fes` writes. At L0+ every pin case runs. `defaults` and `typed` pass; `hand-written` passes both refusals, `crlf-note.md` and `no-title.md`, and fails eight cases from four causes:

| Cause | Cases under `hand-written/pin/` |
|---|---|
| [[patch-set-reads-an-id-or-title-of-digits-as-a-number]] | `2026.md:line`, `2026.md:value`, `files`, `reads` |
| [[pinned-ids-are-spelled-as-the-shared-format-says]] | `notes/untitled-idea.md:line` and `:value`, then `2026.md` too |
| [[a-new-key-goes-below-comments-at-the-end-of-frontmatter]] | `Mixed-Case.md:line` and `:value` |
| [[the-write-lock-is-kept-outside-the-kb]] | `files` |
