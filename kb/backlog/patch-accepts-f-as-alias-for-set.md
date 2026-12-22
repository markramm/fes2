---
id: patch-accepts-f-as-alias-for-set
title: "Accept `-f key=value` on `fes patch` as an alias for `--set`"
type: backlog_item
summary: "`fes create` and Pyrite set fields with -f, but `fes patch` rejects it without mentioning --set."
effort: XS
kind: feature
priority: low
rank: 0
status: accepted
touches:
  - fes2-surfaces
tags:
  - cli
  - hallway-friction
milestone: M4
---

# `fes patch` accepts `-f key=value` as an alias for `--set`

## Decision (2026-12-22)

Accepted for M4. It does not block v0.1.0.

## Problem

`fes create` sets fields with `-f key=value`, and so does Pyrite's CLI. `fes patch` spells the same thing `--set` and rejects `-f` with a bare parser error:

```text
$ fes patch pyrite -f stage=beta --dry-run
INVALID_ARGUMENT: unexpected argument '-f' found
  tip: to pass '-f' as a value, use '-- -f'
```

Neither the tip nor the suggestion mentions `--set`, so the reader has to open `--help` to find the flag that does what they asked.

## Scope

- Accept `-f` / `--field key=value` on `fes patch` with exactly the meaning of `--set`, including repeated use and mixing with `--set`.
- Consider accepting `--set` on `fes create` too, so both commands take either spelling.
- Show the alias in `fes patch --help`.

## Acceptance Criteria

- `fes patch <id> -f k=v` and `fes patch <id> --set k=v` produce the same file bytes and the same JSON reply.
- Repeating `-f`, and mixing it with `--set`, applies every assignment in the order given.
- `-f` with no `=` gives the same error as `--set` with no `=`.
