---
id: one-hash-type-in-meta-records
title: "`value_hash` in meta records is always sha256"
type: backlog_item
summary: "Body, block, heading and quote anchors are written with blake3; the shared format fixes sha256."
effort: M
kind: feature
priority: high
rank: 0
status: accepted
touches:
  - fes2-model
  - fes2-engine
tags:
  - meta
  - conformance
  - interop
---

# `value_hash` in meta records is always sha256

## Problem

FeS2 writes `sha256:` for field and item records and `blake3:` for body, block, heading and quote anchors (`docs/meta-format.md`, the `value_hash` row). Pyrite's ADR-0055 (3a) defines `value_hash` as `sha256:` only, so another tool cannot check a FeS2 passage anchor.

## Decision

Decided by the maintainer on 2026-12-29: one hash type in meta records. It is `sha256:`, because that is what the shared format already specifies.

## Acceptance Criteria

- Every new meta record with a `value_hash` writes `sha256:`, for every target kind. `docs/meta-format.md` says exactly which bytes are hashed for body, block, heading and quote anchors.
- Existing `blake3:` records are still read and checked with blake3: an unchanged passage stays current, a changed one is stale. Nothing rewrites them.
- The hashes used for optimistic concurrency (`content_hash`, `body_hash` and similar) and for caches are not meta records and do not change.
- Tests for each target kind, new and old; the conformance vectors still pass.
- `docs/api-versioning.md` rules are followed for the change in written output, with a changelog fragment.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
