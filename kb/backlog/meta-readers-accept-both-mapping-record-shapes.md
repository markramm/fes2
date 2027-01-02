---
id: meta-readers-accept-both-mapping-record-shapes
title: Read a mapping sub-key record the same way in kb_meta and --with-meta-fields
type: backlog_item
kind: bug
priority: medium
rank: 2
status: done
---

# Read a mapping sub-key record the same way in kb_meta and --with-meta-fields

## Problem

`rebuild_meta_fields` and `kb_meta` each read only one of the two shapes a mapping sub-key record can take.

- `fes migrate` writes `source_key: "provenance.agent_confidence"`. `--with-meta-fields` returns the value, but `kb_meta` lists the record as `history` and the sub-key as `unknown`.
- Pyrite writes `source_key: "provenance"` with `data.agent_confidence`. `kb_meta` returns the value, but `--with-meta-fields` omits it and `fes meta inline` restores nothing, with no warning.

Found in the cold review of PR #61. It is older than that PR.

## Fix

Use one matcher for both readers that accepts both shapes, and have `fes migrate` write the Pyrite shape.

## Acceptance Criteria

- [x] A record of either shape gives the same value through `--with-meta-fields`, `kb_meta` and `fes meta inline`.
- [x] `fes migrate` writes the shared shape, and ledgers already written in the old shape still read.
- [x] One test runs both shapes through both readers.

Left to its own ticket: a later record with an explicit null clears the value in `kb_meta` only, for either shape. See [[a-cleared-check-comes-back-in-meta-fields]].
