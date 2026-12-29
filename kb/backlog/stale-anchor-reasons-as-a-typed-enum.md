---
id: stale-anchor-reasons-as-a-typed-enum
title: "Classify stale-anchor reasons with a typed enum, not message prefixes"
type: backlog_item
summary: anchor/diff.rs picks the stale reason by matching the start of a message string; rewording the message silently changes the classification.
effort: S
kind: refactor
priority: low
rank: 0
status: proposed
touches:
  - fes2-patch
tags:
  - anchors
  - doc-pass-leads
---

# Classify stale-anchor reasons with a typed enum, not message prefixes

## Problem

`crates/fes2-patch/src/anchor/diff.rs` decides why an anchor is stale by looking at how the status message begins: `starts_with("anchored artifact layer_hash ")` and `starts_with("ambiguous duplicate block id")`. The message text is written elsewhere. Rewording either message changes the classification without any compile error or failing type check.

## Wanted

The code that detects the condition returns a typed reason (an enum), and both the message and the classification are derived from it.

## Acceptance

- No classification in `anchor/diff.rs` depends on the text of a message.
- The messages users see are unchanged; existing goldens pass without edits.
- A test covers each reason.
