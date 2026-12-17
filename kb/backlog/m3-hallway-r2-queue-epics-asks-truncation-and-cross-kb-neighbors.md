---
id: m3-hallway-r2-queue-epics-asks-truncation-and-cross-kb-neighbors
title: "Hallway R2: queue ready leaf/epic exclusions, queue asks truncation hint, timeline --epistemic, and cross-KB neighbor hints"
type: backlog_item
kind: feature
status: accepted
milestone: M3
priority: medium
rank: 22
effort: M
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0005
tags:
  - m3
  - queue
  - neighbors
  - timeline
  - hallway-test
  - ux
---

# Hallway R2: `queue ready` leaf/epic exclusions, `queue asks` truncation hint, `timeline --epistemic`, and cross-KB neighbor hints

## Goal

Close the remaining queue-discovery, truncation-hint, and cross-KB graph UX friction uncovered during Round-2 shadow hallway testing across research, timeline, and triage KBs.

## Scope

1. **Leaf-task filtering & container/human exclusions in `fes queue ready`:**
   - Even after fixing future `retest_after` exclusions, Round-2 hallway testing on a migrated research KB still surfaced `14` container `epic-*` items (plus human-decision tasks with `human_step` / operator `assignee`) in the top `15` of `33` `fes queue ready` results because all tasks share `type: task`.
   - Add declarative `protocols.claimable` exclusion rules (`exclude_id_prefixes`, `exclude_fields`, `exclude_assignees`) populated or configurable in `kb.yaml`, plus an explicit CLI filter flag (`--exclude-prefix` / `--leaf-only` or `--exclude-epics`) on `fes queue ready` and `pull-next`.
2. **Truncation footer parity on `fes queue asks`:**
   - `fes queue asks` prints `[lib] asks: 131` and silently stops after `25` rows when `--limit` defaults to `25`, whereas `fes queue board` explicitly appends `... (+N more; pass --limit 0 for all)`. Add the matching truncation indicator to `fes queue asks`.
3. **Cross-KB neighbor resolution hint in `fes neighbors`:**
   - When multiple KBs are loaded in a library, incoming `wikilink_from` edges resolve across KBs (`<other-kb>:<id> [verified]`), while unqualified outgoing `[[wikilink]]` edges to a sibling KB render as `<current-kb>:<target> [missing]`. Show a sibling-KB hint (e.g., `[missing in <kb>; exists in <sibling-kb>]`) when an unqualified target uniquely resolves in another library KB.
4. **Filter parity on `fes timeline`:**
   - Support `--epistemic <STATE>` on `fes timeline` matching `fes query`.

## Acceptance Criteria

- `fes queue ready` excludes configured container/human-gated tasks (or accepts leaf filtering) without manual visual scanning past epics.
- `fes queue asks` emits `... (+N more; pass --limit 0 for all)` whenever `--limit` truncates results.
- `fes neighbors` distinguishes truly broken targets from unqualified cross-KB links present in another library KB.
- `fes timeline --epistemic verified` works cleanly with exit code `0`.
