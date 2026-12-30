---
id: pinned-ids-are-spelled-as-the-shared-format-says
title: "Decide whether FeS2 spells a new id as the shared format's `pin` does"
type: backlog_item
summary: "The format single-quotes any id that is not a plain ASCII word; FeS2 writes `notes/untitled-idea` bare and quotes with double quotes."
effort: S
kind: spike
milestone: M5
priority: medium
rank: 0
status: proposed
touches:
  - fes2-patch
tags:
  - conformance
  - interop
---

# Decide whether FeS2 spells a new id as the shared format's `pin` does

## Problem

The shared format's `pin` allows a plain id only for `[A-Za-z][A-Za-z0-9._-]*` that is not a YAML 1.1 word, and single-quotes the rest: `id: 'notes/untitled-idea'`, `id: '2026'`. FeS2 writes `id: notes/untitled-idea`, and where it does quote, it uses double quotes ([[adr-0001]], safe scalar emission). Both spellings read as the same text; only the bytes differ.

Cases at L0+: `hand-written/pin/notes/untitled-idea.md:line` and `:value`. `hand-written/pin/2026.md` needs this too, after [[patch-set-reads-an-id-or-title-of-digits-as-a-number]]. See [[conformance-adapter-answers-pin]].

## Scope

The maintainer decides between:

1. FeS2 spells `id` this way when it writes one. This departs from the double quotes in ADR-0001 for one key.
2. FeS2 spells every string this way. This changes the bytes of all new values and amends ADR-0001.
3. Ask Pyrite to accept any spelling that reads as the same text. The suite's runner reads no YAML, so this is work there.

## Acceptance Criteria

- The choice is recorded, and the cases pass or are reported to Pyrite.
