---
id: moved-sub-key-values-are-not-artifact-or-queue-data
title: A moved sub-key value must not be read as an artifact reference or a queue claim
type: backlog_item
summary: "`fes artifact verify` reports a missing artifact for a `provenance.source_hash` that Pyrite moved to the ledger."
effort: S
kind: bug
priority: low
rank: 22
status: accepted
touches:
  - fes2-engine
  - fes2-index
tags:
  - meta
---

# A moved sub-key value must not be read as an artifact reference or a queue claim

## Problem

Pyrite holds a mapping sub-key's value directly in a record's `data`: `{"source_key": "provenance", "source_hash": "sha256:..."}`. `fes artifact verify` reads `data.source_hash` and `data.layer_hash` of every record as a reference to an artifact. So it fails with `missing_file` for a value that only moved out of the entry file, and still fails after `fes meta inline`.

The queue code reads `data.durable_claim` and `data.transition` of any record in the same way. That was seen in the code, not reproduced.

Found in the cold review of `meta-readers-accept-both-mapping-record-shapes`. `fes migrate` avoids it by writing sub-keys with these names in the older dotted shape. Ledgers that Pyrite writes still have it.

## Proposal

Skip records whose `data` has a `source_key` in these readers. Then `fes migrate` can write every sub-key but `source_key` and `restore` in the shared shape.

## Acceptance Criteria

- [ ] `fes artifact verify` passes on a ledger where Pyrite moved `provenance.source_hash`.
- [ ] A moved `durable_claim` or `transition` sub-key does not change a lease or the queue history.
