---
id: library-trust-onboarding-for-first-time-users
title: Library trust onboarding for first-time users (proposal)
type: backlog_item
effort: S
kind: feature
milestone: M5
priority: low
rank: 0
status: deferred
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - agent-ux
subtask_of: m4-editor-lsp-and-polish
---

# Library trust onboarding for first-time users (proposal)

## Decision (2026-12-22)

Options 2 and 3 are deferred to M5. Option 1, the guided refusal, has shipped and covers most of the friction.

## Problem

First-time setup of `.fes2-library.toml` is strict and has a lot of friction: a library file that references anything outside its directory (for example an external Proviso archive) is refused until the user runs `fes library trust <path>`, which edits `~/.config/fes2/config.toml`. The refusal is correct (design principle 9), but new users hit it before they know the trust model exists, and some suggestions point to the wrong file (see [[artifact-ingest-hint-suggests-kb-yaml-archive-roots-that-are-refused]]).

## Source

Reported by the companion-tool work as onboarding friction. This is a proposal, not a reproduced bug.

*(Status update: Option 1 guided refusal landed in Wave 7B `0a88b50`; Options 2–3 remain open.)*

## Options (maintainer's call; containment must not weaken)

1. **Guided first run:** when a refusal is the first for that file, print the exact `fes library trust` command plus one line on why trust exists.
2. **`fes library trust --check <path>`:** a dry run listing every outside path the file references, before trusting.
3. **`fes init` / `fes kb add` offer it:** when creating a library that declares external roots, ask (TTY) or print the trust step.

## Acceptance Criteria

- Decided option(s) recorded here; a hallway test with a new user reaches a working external archive root without reading docs.
