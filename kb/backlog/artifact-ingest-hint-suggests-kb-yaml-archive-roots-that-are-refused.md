---
id: artifact-ingest-hint-suggests-kb-yaml-archive-roots-that-are-refused
title: Artifact ingest hint suggests kb.yaml archive roots that kb.yaml always refuses
type: backlog_item
effort: XS
kind: bug
milestone: M3
priority: high
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - agent-ux
---

# Artifact ingest hint suggests kb.yaml archive roots that kb.yaml always refuses

## Problem

When zero-copy Proviso ingest finds no archive roots, its suggestion tells the user to declare one in "a trusted `.fes2-library.toml` or `kb.yaml`", using the example path `"$PROVISO_ARCHIVE"` (`crates/fes2-engine/src/ops_artifact_proviso.rs:254`). Following it in `kb.yaml` fails: any `kb.yaml` archive root outside the KB, including an env-expanded one, is refused with `LIBRARY_TRUST_VIOLATION`, and `kb.yaml` cannot be trusted. The suggested fix is one the tool always rejects.

## Reproduction (main @ 3369a86)

```bash
fes init kb --template research && cd kb
printf '\narchives:\n  proviso:\n    path: "$PROVISO_ARCHIVE"\n    kind: proviso_manifest\n' >> kb.yaml
PROVISO_ARCHIVE=/abs/path/to/archive fes lint --summary
# error[LibraryTrustViolation]: kb.yaml archive root 'proviso' ('$PROVISO_ARCHIVE') points outside KB root '...'
#   hint: Declare external archive roots in a trusted .fes2-library.toml or keep archive paths inside the KB.
```

The second hint is right; the first one is not.

## Source

Reported by the companion-tool work (Assay rewrites this hint for its users); reproduced here.

## Acceptance

- The ingest suggestion names only `.fes2-library.toml` for external roots, includes the `fes library trust <path>` step, and mentions `kb.yaml` only for roots inside the KB.
- A test pins that following the suggestion verbatim succeeds.
