---
id: pulse-says-clear-when-a-kb-cannot-be-read
title: "`fes pulse` does not say CLEAR when a KB could not be read"
type: backlog_item
summary: pulse text prints CLEAR and exits 0 for a locked KB; only the JSON lists unreadable_kbs.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
tags:
  - hardening
  - trust
touches:
  - fes2-surfaces
---

# `fes pulse` does not say CLEAR when a KB could not be read

## Problem

Found in the review of [[a-locked-kb-is-not-an-absent-one]]. With `proj/kb` locked, `fes -C proj pulse --format text` prints `local-kb — CLEAR (kbs=0, entries=0)` and exits 0, with no warning. `crates/fes2/src/cli/pulse_render.rs` never uses `unreadable_kbs`, which the JSON output does list.

## Acceptance Criteria

- Test: the text, markdown and `--oneline` output of `pulse` names every unreadable KB, and does not say `CLEAR` when there is one.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
