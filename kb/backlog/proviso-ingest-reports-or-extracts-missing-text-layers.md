---
id: proviso-ingest-reports-or-extracts-missing-text-layers
title: Proviso ingest silently skips text layers for raw entries without .extracted.txt
type: backlog_item
effort: S
kind: bug
milestone: M3
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - proviso
---

# Proviso ingest silently skips text layers for raw entries without .extracted.txt

## Problem

`fes artifact ingest --from-proviso` attaches derived `--text` layers only when Proviso's capture triple wrote an `.extracted.txt` row. For raw manifest entries without one, ingest attaches the raw blob and silently skips the text layer, so claims cannot anchor to text and `artifact slice` has nothing to slice. Callers must notice and run `fes artifact attach-layer` themselves (Assay does).

## Source

Reported by the companion-tool work (Assay ↔ Proviso local-file ingest). Not reproduced here: this container has no Proviso archive. Follow-up to the done items [[m2b-4-layered-artifacts-and-proviso-ingest]] and [[proviso-manifest-archive-resolver-for-m2b4]].

## Acceptance

- Ingest reports, per raw entry, whether a text layer was attached, and which entries have none (never silent).
- Decide (maintainer): extract a text layer during ingest for text-like media types, or keep ingest zero-copy and only report the gap with the exact `attach-layer` command.
