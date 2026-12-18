---
id: m4-human-daily-ux-status-edit-and-dynamic-completions
title: "M4: Human daily-driver CLI — fes status, fes edit, dynamic shell tab-completion, and TTY-first formatting"
type: backlog_item
summary: "Add fes status overview, fes edit <id> ($EDITOR with post-save sync & stale-verification alert), <5ms dynamic shell tab-completion (IDs/KBs/types/tags/profiles), NO_COLOR-aware TTY styling, relative lease expiry times, clean non-Debug rendering, and interactive TTY confirmations."
effort: M
kind: feature
milestone: M4
priority: high
rank: 4
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
tags:
  - m4
  - cli
  - human-ux
  - wave-c
---

# M4: Human daily-driver CLI — `fes status`, `fes edit`, dynamic shell tab-completion, and TTY-first formatting

## Goal

Make FeS2 genuinely pleasant for a human to use every day at the terminal without sacrificing machine-clean piped output:

1. **`fes status` (the `git status` of FeS2):** Single 10-line scannable overview combining active library resolution + why it was chosen (`library which`), KB entry counts, active leases (with ephemeral local-cache warning if a Git remote exists), stale verifications, and `lint --summary` error/warning counts with exact next-command hints.
2. **`fes edit <id>` (and `create --edit`):** Open the entry's `.md` file in `$VISUAL`/`$EDITOR`, run incremental sync + schema/state-rule validation on save, and immediately surface any newly `stale` verification anchors with a one-line `fes meta stale-diff <id>` prompt.
3. **Context-aware `<5ms` dynamic shell tab-completion (`cli_completions.rs`):** Add a fast hidden `fes __complete <kind>` callback leveraging the warm SQLite cache to tab-complete entry IDs (with titles), `-k` KB names, `-t` declared types, `--tag` values, and `orient` profile names across bash, zsh, and fish (`fes` + `fes2`), and reflect invoked `argv[0]` (`fes` vs `fes2`) in help/hints.
4. **Human-first TTY rendering (`render*.rs`, `render_sanitize.rs`):**
   - Replace Rust `Debug` strings (`error[{:?}]`, `match={:?}`, `template={:?}`) with canonical human labels, and format `lease.expires_at` as relative time (`expires in 28m (14:22Z)`) instead of raw Unix epochs.
   - Move 71-char `blake3:...` hashes and line spans behind `--verbose`/JSON on interactive TTYs, leading `get`/`orient` with clean titles, `NO_COLOR`-aware ANSI status/epistemic badges, and aligned tables.
   - Group `fes --help` into clear headings (**Core**, **Workflows**, **Setup & Plumbing**).
   - On interactive TTYs (`stdin && stdout` are terminals), allow `fes move` / `fes delete` to prompt `[y/N]` rather than forcing manual copy-paste of `--expect-hash`, while keeping strict mandatory CAS for all non-TTY/piped/MCP/HTTP callers.

## Acceptance Criteria

- `fes status` runs in `<50ms` on a warm cache and prints active library, KBs, leases, stale count, and lint summary (plus clean JSON when piped).
- `fes edit <id>` launches `$EDITOR`, syncs on exit, validates schema, and reports any newly staled verifications.
- `fes __complete` completes IDs, KBs, types, tags, and orient profiles and wires cleanly into bash/zsh/fish completion scripts.
- Zero raw Rust `{:?}` enum dumps or raw epoch integers appear in TTY human output; `NO_COLOR=1` disables ANSI escapes cleanly.
