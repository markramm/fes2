---
id: lint-hint-names-a-source-checkout-script
title: Lint hint for unqualified cross-KB links names a script binary users do not have
type: backlog_item
summary: "The hint points at scripts/fes2-legacy-tools.py, which exists only in a source checkout."
effort: XS
kind: bug
priority: low
rank: 17
status: accepted
touches:
  - fes2-engine
tags:
  - lint
  - doc-pass-leads
---

# Lint hint for unqualified cross-KB links names a script binary users do not have

## Problem

When `fes lint` finds an unqualified cross-KB wikilink, the hint in `crates/fes2-engine/src/lint/links.rs` tells the user to run `scripts/fes2-legacy-tools.py qualify-cross-kb-links . --dry-run` "from a FeS2 source checkout". Someone who installed the binary has no such script, and the tool name says "legacy".

## Wanted

The hint names only things a binary install can do. Either it stops at "qualify as `[[kb:id]]`", or `fes` gains a command that does the qualification and the hint names that.

## Decision

Maintainer, 2026-12-29: The hint stops at "qualify as `[[kb:id]]`". No new command.

## Acceptance Criteria

- No lint hint refers to a file under `scripts/`.
- The golden for this finding is updated in the same change.
