---
id: a-locked-kb-below-a-locked-folder-keeps-its-library
title: "A locked kb/ is matched to its library, and an empty one is not refused"
type: backlog_item
summary: A kb symlink below a locked folder loses the library that lists it; an empty mode 444 kb/ is refused.
effort: S
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - hardening
  - trust
---

# A locked `kb/` is matched to its library, and an empty one is not refused

## Problem

Two rare cases left by [[a-locked-kb-is-not-an-absent-one]]. In neither is anything written to the wrong place.

- **KB below a locked folder.** `proj/kb` is a symlink to `priv/k`, the default library lists `priv/k` beside a readable `main`, and `priv` is locked. `fes -C proj` should use that library, as it does when `proj/kb` itself is locked. Instead it uses `local-kb`, so `query` finds nothing in `main` and `lint` exits 1. Before that change both worked. The path cannot be canonicalized, so `canonical_roots` and `names_only_itself` (`crates/fes2-engine/src/library/locked.rs`) match no listed KB.
- **Empty `kb/` in mode 444.** It can be listed and holds no notes, but `fes -C proj` reports it as unreadable instead of using the default library. `hides_notes` does not look at what the listing shows.

## Acceptance Criteria

- Test: in the first case `query`, `lint` and `library which` use the library that lists the KB. A library that also lists a KB around it is still not used.
- Test: an empty `kb/` in mode 444 does not stop `fes -C proj` from using the default library. One that holds a note or a folder still does.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
