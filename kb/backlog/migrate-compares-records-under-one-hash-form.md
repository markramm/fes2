---
id: migrate-compares-records-under-one-hash-form
title: fes migrate does not see that two records under different hash forms are about one item
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-model
tags:
  - meta
---

# fes migrate does not see that two records under different hash forms are about one item

## Problem

An item that holds a plain timestamp with an offset has two hashes: one with the time in UTC, one with the time as written. Readers accept either. `same_record_item`, which `fes migrate` uses to find a later record of the same item, needs equal hashes. So it can reuse an older record behind a later one, and the value in the file is replaced by the later record's.

1. Take a source with `id: s1`, a plain `at: 2026-01-01T10:00:00+02:00`, `verified: true` and `verified_by: ann`. Run `fes migrate . --in-place --force`.
2. Append a record that names the source only by `source_ref`, holds the hash of the time as written, and has `verified: false`. A check made while the time was in quotes looks like this.
3. Put `verified: true` and `verified_by: ann` back in the file, with the time plain. Migrate again.

`meta_fields` gives `true` before the second migrate and `false` after it. Without a timestamp it stays `true`.

The review of the merge that joined [[moved-values-beside-a-timestamp-cannot-be-restored]] and [[meta-fields-reads-two-sources-that-share-a-url]] found it. It came in with the second of these.

## Proposal

Let `fes migrate` compare records by the item they are about in the file, under either hash, as the readers do. Check `migrate/copies.rs` too: it also compares single hashes. That was read, not run.

## Acceptance Criteria

- [ ] After the steps above, every reader gives `verified: true` and `verified_by: ann`.
- [ ] The same holds with the two hash forms swapped, as it does today, and for `--out` into a directory used before.
