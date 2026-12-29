---
id: write-needs-a-kb-name-when-one-is-unreadable
title: "A write without `--kb` is ambiguous even when the other KB cannot be read"
type: backlog_item
summary: "With two KBs and one unreadable, a write goes to the readable one without asking."
effort: S
kind: bug
priority: high
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - hardening
  - trust
---

# A write without `--kb` is ambiguous even when the other KB cannot be read

## Problem

Found while fixing `refuse-a-directory-that-does-not-exist`. In a library that lists KBs `alpha` and `beta`, `fes create` without `--kb` is refused as ambiguous. When `beta` cannot be read, the same command writes into `alpha`, even as `fes -C beta create`. A passing permission problem changes where a write lands.

## Proposal

The default KB for a write is chosen from every KB the library lists, not only the readable ones. If that leaves more than one, refuse, name the unreadable KB, and suggest `--kb`. Reads keep today's behaviour, where unreadable KBs are reported.

## Acceptance Criteria

- Test: two KBs, one unreadable: `create` without `--kb` is refused and writes nothing; with `--kb alpha` it works; `-C beta create` never writes to `alpha`.
- A library with a single KB is unchanged.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
