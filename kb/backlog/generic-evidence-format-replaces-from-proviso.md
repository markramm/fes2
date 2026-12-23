---
id: generic-evidence-format-replaces-from-proviso
title: One documented evidence format for meta verify; Proviso emits it, the engine stops parsing Proviso's envelope
type: backlog_item
summary: "fes meta verify --from-proviso parses Proviso's envelope inside the engine. Define one generic evidence JSON format (source, hash, excerpt, offsets, anchors) that any capture tool emits; Proviso emits it; the engine accepts only that."
effort: M
kind: refactor
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0008
tags:
  - evidence
  - interop
  - proviso
---

# One evidence format for `meta verify`

Decided by the maintainer, 2026-12-23 (from the 12-23 conductor/newsroom and ecosystem reviews).

## Why
The engine parses Proviso's own envelope (`--from-proviso`). That couples the engine to one tool's format, and any other capture tool needs its own flag.

## What
1. A documented evidence format (JSON Schema committed in the repo): source identity, content hash and algorithm, excerpt, offsets, anchor kind, capture time.
2. `fes meta verify --evidence -` accepts it; `--from-proviso` becomes an alias that warns for one release, then goes.
3. Proviso emits the generic format (a change in Proviso).
4. Conformance vectors for the format.

## Related
- The 12-23 ecosystem review: staleness today watches the claim text, not the code (editing the source left a verification `fresh`); source-side staleness is a separate spike.
- Pyrite's ledger uses `sha256:` value hashes (Pyrite ADR-0055) while the engine writes `blake3:` for body/block/heading/quote anchors: one algorithm must be chosen before this format is fixed.

## Acceptance
- [ ] The schema is committed and documented; `meta verify` validates input against it.
- [ ] A non-Proviso producer (a five-line script) can feed `meta verify`.
- [ ] Proviso's output passes unchanged through the generic path.
