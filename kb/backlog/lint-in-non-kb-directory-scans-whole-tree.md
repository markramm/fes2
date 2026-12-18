---
id: lint-in-non-kb-directory-scans-whole-tree
title: fes lint in a non-KB directory scans the whole tree (about 15 s) instead of refusing fast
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
  - agent-ux
---

# fes lint in a non-KB directory scans the whole tree (about 15 s) instead of refusing fast

## Problem

`fes lint` run in a directory that is not a KB takes about 15 s on a large tree (reported on macOS). Companion tools work around it by checking ancestors for a KB root first, in under 50 ms.

## Suspected mechanism (not timed here)

Not timed here (see the last paragraph). Reading `resolve_discovery_plan` in `crates/fes2-engine/src/library_discover.rs`, with no `kb.yaml` or `.fes2-library.toml` at or above the directory, discovery has two fallbacks that can each make lint slow:

1. **The default library.** If the user config sets `default_library` (the documented operator setup), `resolve_default_library_plan` resolves it, and `fes lint` in an unrelated directory lints every KB in that library, with nothing saying it did. On a workstation with large KBs this alone could take about 15 s. This is the most likely cause.
2. **Schema-less detection, then an unbounded lint.** `dir_contains_kb_markdown_files` is bounded (depth 4, 500 entries), but once it finds a single Markdown file that is not a standard repo doc, the directory becomes a schema-less KB and lint then walks the whole tree with no bound.

Walking up also has no ceiling: any `kb.yaml` in an ancestor wins. In this cloud container a stray `/kb.yaml` made `fes lint` in an unrelated empty directory resolve KB `default` at `/` (it stopped at once on a `/proc` permission error and exited 0), which is also why timing could not be measured here.

## Acceptance

- When a read verb resolves its scope through the default library or schema-less detection rather than a `kb.yaml` the user is in, it says so in one line (library name or directory, and why).
- Lint in a directory with no KB markers either refuses quickly with a clear error naming what it looked for, or bounds the schema-less scan and reports that it did.
- A KB found by walking up to a filesystem root or the home directory is reported, not silently scanned; consider a walk-up ceiling (`FES2_CEILING_DIRS`, as Git does).
- A test times lint on a large non-KB tree, with and without a default library configured.

## Source

Reported by the companion-tool work (Lodestone pre-flight); mechanism inferred from code and a partial reproduction here.
