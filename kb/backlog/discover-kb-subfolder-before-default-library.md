---
id: discover-kb-subfolder-before-default-library
title: "Find ./kb/kb.yaml before falling back to default_library"
type: backlog_item
effort: S
kind: bug
milestone: M4
priority: high
rank: 0
status: accepted
tags:
  - library
  - discovery
  - onboarding
---

# Find `./kb/kb.yaml` before falling back to `default_library`

## Problem

Library discovery (`crates/fes2-engine/src/library_discover.rs`) looks for `kb.yaml` only in the current directory and its ancestors (`find_ancestor_file`), never in a `kb/` subfolder. From a repository root that keeps its KB in `kb/` (as FeS2's own repo does), discovery falls through to the user config's `default_library` without saying so.

Seen in practice: `fes status --json` in a repo with `./kb/kb.yaml` and no `.fes2-library.toml` used the configured `default_library` (a 24,504-entry shadow library) and stalled for several seconds. The answer was about the wrong KB.

The Pi `fes2-worker` extension treats `kb/kb.yaml` as a FeS2 workspace, so the extension and the engine disagree about the same directory.

## Proposal

- After the ancestor `kb.yaml` and `.fes2-library.toml` checks and before `default_library`, use `./kb/kb.yaml` in the current directory when it exists.
- Whenever discovery does fall back to `default_library`, say so in `precedence_reason` and print a one-line hint on stderr naming the library (text output only; JSON stays clean).

## Acceptance Criteria

- From a directory containing `kb/kb.yaml` and no `.fes2-library.toml`, `fes status` resolves to that KB even when `default_library` is set.
- An explicit `FES2_LIBRARY`, an ancestor `kb.yaml` and an ancestor `.fes2-library.toml` still win, in today's order.
- A fallback to `default_library` is visible in `precedence_reason` and in a text-mode hint.
- Tests cover each case.
