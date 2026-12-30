---
id: fes-batch-takes-requests-as-json
title: fes batch takes requests as JSON
type: backlog_item
summary: "Batch lines are command arguments, so value types are guessed and some text cannot be written."
effort: S
kind: feature
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# fes batch takes requests as JSON

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. A `fes batch` line is a list of command arguments, so every value is text and FeS2 guesses its type. The text `1.10` cannot be written to a text field: it is read as a number and refused, and `code="1.10"` writes the quote marks. [[patch-set-reads-an-id-or-title-of-digits-as-a-number]] is the same problem for `id` and `title`. Some requests cannot be written as arguments at all, such as a ledger record with `data`.

## Proposal

Let a line also be a request object, `{"op": "patch", "params": {...}}`, the same as over HTTP. Programs then keep their types without running a daemon.

## Acceptance Criteria

- Test: a batch with both kinds of line runs in order, and the text `1.10` is written as text.
- An unknown field in `params` is refused, as over HTTP.
- Operations that only the CLI may do stay limited as they are now.
