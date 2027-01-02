---
id: text-on-pipes-json-on-request-and-bounded-first-look-output
title: Plain text on a pipe, JSON on request (flag or env), and bounded first-look output
type: backlog_item
summary: "Agents pipe to grep/head/tail; auto-JSON on a pipe breaks that. Default to text even when piped, JSON via --json or an env var harness integrations set once; bound orient/queue output by default with a 'more' hint."
effort: M
kind: feature
priority: high
rank: 5
status: accepted
touches:
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - agent-ergonomics
  - cli
  - output
---

# Plain text on a pipe, JSON on request, bounded first-look output

Decided by the maintainer, 2026-12-23 (from the 12-23 engine review).

## Why
- `fes get x | grep '^#'` returns nothing: output switches to JSON when stdout is not a terminal (hallway `feedback/2026-12-17-m3-hallway-r2-editorial-triage.md`, item 2). Coding agents pipe to `grep`, `head` and `tail` constantly.
- First-look output is unbounded: bare `orient` was 111 KB over four KBs and `queue board` 207 KB with settled lanes first (hallway triage-staging report, frictions 2 and 5).

## What
1. Default output is the same text on a pipe as on a terminal.
2. JSON when asked: `--json` (or `--format json`), or an environment variable (for example `FES2_FORMAT=json`) that a harness integration (Pi, Claude Code, agy, Codex) sets once. Errors stay JSON on stderr when JSON was asked for.
3. `orient`, `queue board` and other first-look commands are bounded by default (counts plus the top items), with a one-line hint naming the flag that shows more.
4. A public default change: say so in the changelog, and keep the old behaviour reachable by flag or env for one release.

## Acceptance Criteria
- [ ] `fes get x | grep '^#'` prints the headings.
- [ ] With the env var set, every command's stdout parses as JSON; without it, none switches format because of a pipe.
- [ ] `orient` on the four-KB hallway setup is under a stated size (for example 8 KB) by default and names the flag for the rest.
- [ ] A hallway run by a coding agent in a code repo confirms the pipe behaviour.
