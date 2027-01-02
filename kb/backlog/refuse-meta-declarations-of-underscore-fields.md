---
id: refuse-meta-declarations-of-underscore-fields
title: Moving a declared field whose name starts with an underscore hides its value
type: backlog_item
summary: "`fes migrate` moves `_prov.a` out of the file, but every reader skips the record, so the value is not shown and inline does not restore it."
effort: S
kind: bug
priority: low
rank: 8
status: accepted
touches:
  - fes2-model
tags:
  - meta
---

# Moving a declared field whose name starts with an underscore hides its value

## Problem

Readers skip a record whose `data.source_key` starts with `_` as internal, but `meta_fields` accepts such a name. With `_prov.a` declared, `fes migrate` takes the value out of the file and writes a record. `--with-meta-fields` and `kb_meta` then do not show it, and `fes meta inline` does not restore it or warn. The value is left only in the ledger file.

Found in the cold review of `meta-readers-accept-both-mapping-record-shapes`. It is older than that change.

## Proposal

Refuse a `meta_fields` declaration of a field that starts with `_` or is named `v1_snapshot`, as never-meta fields are refused.

## Acceptance Criteria

- [ ] Such a declaration is refused with a message that names the field, and `fes migrate` leaves the value in the file.
- [ ] The change says how to get back a value that was already moved.
