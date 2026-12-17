---
id: proviso-manifest-archive-resolver-for-m2b4
title: "Resolve $PROVISO_ARCHIVE via MANIFEST-proviso.txt and #cap= capture triples in M2b-4"
type: backlog_item
summary: "Align M2b-4 and ADR-0008 §4 with Proviso's actual human-named flat archive + MANIFEST-proviso.txt (#cap=<id>) layout via a read-only external archive root resolver."
effort: S
kind: feature
milestone: M2
priority: high
rank: 3
status: accepted
subtask_of: m2b-4-layered-artifacts-and-proviso-ingest
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0008
  - adr-0009
tags:
  - m2b
  - artifacts
  - proviso
  - epistemics
---

# Resolve `$PROVISO_ARCHIVE` via `MANIFEST-proviso.txt` and `#cap=` capture triples in M2b-4

## Goal

Ensure M2b-4 (`[[m2b-4-layered-artifacts-and-proviso-ingest]]`) reads Proviso's real `$PROVISO_ARCHIVE` directory layout directly and read-only—without copying files or assuming `$PROVISO_ARCHIVE/<sha256>` paths.

## Context

`[[adr-0008]]` §4 currently assumes external archive roots (including `$PROVISO_ARCHIVE`) are addressed directly by `sha256:<hex>` path ("matching Proviso's archive layout so zero re-hashing or file duplication is needed"). In reality, Proviso stores immutable human-named files (`safe_name(filename)` or `<stem>.<sha12><ext>`) directly in `$PROVISO_ARCHIVE` and records `sha256 -> stored-name` in an append-only tab-separated `MANIFEST-proviso.txt` (with legacy `MANIFEST-evidence-search.txt` fallback), grouping raw + extracted text + screenshot layers via `#cap=<capture_id>` in the `method` column (see Proviso's `docs/evidence-contract.md` §5).

## Scope

- Support explicit external archive root kinds (`cas_sha256` for content-addressed roots and `proviso_manifest` for `$PROVISO_ARCHIVE`) in library / KB configuration (`fes2-model`, `fes2-engine`).
- Implement a read-only `proviso_manifest` resolver in `fes2-engine`:
  - Parse 6/7-column TSV `MANIFEST-proviso.txt` (falling back to `MANIFEST-evidence-search.txt` when absent), decoding `%09`/`%0A`/`%0D` in `method`/`url`.
  - Resolve `sha256:<hex>` to `<stored-name>` safely (reject `/`, `..`, `.`, leading `.`, and symlinks via `O_NOFOLLOW` / root canonicalization).
  - Index `#cap=<capture_id>` capture-triple rows (`<method>#cap=<id>`, `<method>:extracted#cap=<id>`, `<method>:screenshot#cap=<id>`) so `fes artifact ingest --from-proviso -` can register `(raw_sha256, layer_hash)` references directly against `$PROVISO_ARCHIVE` without duplicating blobs into `.kb/artifacts/`.
  - Wire `proviso_manifest` verification into `fes artifact verify` and `fes lint`.
- Update `[[adr-0008]]` §4 wording to reflect `proviso_manifest` resolution alongside `cas_sha256` roots.

## Acceptance Criteria

- `fes artifact verify` and `fes lint` resolve `source_hash` and `layer_hash` entries stored in a real `$PROVISO_ARCHIVE` (`MANIFEST-proviso.txt` and legacy `MANIFEST-evidence-search.txt`) and report missing files, hash tampering, or path-escaping manifest entries.
- `fes artifact ingest --from-proviso -` ingests a real `proviso extract --json` capture-triple payload (referencing `$PROVISO_ARCHIVE`) without copying raw files out of `$PROVISO_ARCHIVE`.
- All path-traversal and symlink-escape tests pass under `fes2-engine` and `fes2-surfaces`.
