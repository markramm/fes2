---
id: change-feed-detects-outside-renames
title: Change feed reports a rename made outside FeS2 as one move
type: backlog_item
summary: Match removed and new paths by content hash in one sync and log fs.moved.
effort: S
kind: feature
priority: low
rank: 0
status: proposed
touches:
  - fes2-index
tags:
  - changes
---

# Change feed reports a rename made outside FeS2 as one move

## Problem

A rename made outside FeS2 (`git mv`, Finder, an editor) appears in `fes changes` as `fs.removed` for the old path and `fs.changed` for the new one. An app showing "while you were away" sees a deletion and a new note instead of a move.

## Proposal

When one sync finds a removed path and a new path whose content hash matches, log one `fs.moved` record with `path` and `from_path`. Settle first: whether `fs.moved` is a new op name or `fs.changed` gains `from_path`, and whether a near match (frontmatter changed in the same edit) counts.

## Acceptance Criteria

- The decision above, recorded here, before code.
- Test: rename a file by hand; `fes changes` shows one move with both paths.
