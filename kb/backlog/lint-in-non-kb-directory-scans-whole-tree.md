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

With no `kb.yaml` found, discovery falls back to treating the directory as a schema-less Format-1 KB (`crates/fes2-engine/src/library_schemaless.rs`), so lint walks the whole tree. Discovery also walks up: in this cloud container a stray `/kb.yaml` made `fes lint` in an unrelated empty directory resolve KB `default` at `/` and try to scan the filesystem (it stopped at once on a `/proc` permission error, reported as `unreadable=[default]` with exit 0). Because of that stray file the no-`kb.yaml` timing could not be measured here.

## Acceptance

- Lint (and other read verbs) in a directory with no KB markers either refuses quickly with a clear error naming what it looked for, or bounds the schema-less scan (`MAX_SCAN_DEPTH` / `MAX_SCAN_ENTRIES` already exist for detection) and says it did.
- A KB resolved by walking up to a filesystem root or home directory is reported, not silently scanned.
- A test times lint on a large non-KB tree.

## Source

Reported by the companion-tool work (Lodestone pre-flight); mechanism inferred from code and a partial reproduction here.
