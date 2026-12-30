---
id: patch-set-reads-an-id-or-title-of-digits-as-a-number
title: "`fes patch --set` takes an id or title of digits for a number and refuses it"
type: backlog_item
summary: "`--set title=2026` and `--set id=2026` fail with 'missing universal required field'; the CLI has no way to give the text."
effort: S
kind: bug
milestone: M5
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
tags:
  - conformance
  - interop
---

# `fes patch --set` takes an id or title of digits for a number and refuses it

## Problem

`fes patch note --set title=2026` fails:

```text
schema validation failed for type 'note': title: missing universal required field (expected: non-empty string)
```

So do `--set id=2026` and `--set id=true`. The CLI turns the value into a number or a boolean (`parse_kv_value` in `crates/fes2/src/cli/write_convert.rs`). `coerce_fields_for_type` in `crates/fes2-engine/src/validate/mod.rs` turns it back into text only for a field the type declares, and `id` and `title` are not declared. Quotes do not help: `--set 'id="2026"'` writes the quote marks into the id.

The suite shows it at L0+: `hand-written/2026.md` cannot be pinned through the CLI, so its `:line` and `:value` cases, `hand-written/pin/files` and `hand-written/pin/reads` fail. See [[conformance-adapter-answers-pin]].

## Scope

Treat `id`, `title`, `type` and `summary` as text whatever the type declares.

## Acceptance Criteria

- `--set title=2026`, `--set id=2026` and `--set title=true` write text that a YAML 1.1 and a YAML 1.2 reader both read as text.
- `hand-written/pin/reads` passes at L0+.
