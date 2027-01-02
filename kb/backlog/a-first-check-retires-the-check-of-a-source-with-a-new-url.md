---
id: a-first-check-retires-the-check-of-a-source-with-a-new-url
title: A first check can retire the stale check of a source that changed its URL
type: backlog_item
effort: S
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - meta
---

# A first check can retire the stale check of a source that changed its URL

## Problem

1. Two sources share a URL. Check only the second, B, at `source_index: 1`.
2. Give B another URL. Its check is stale.
3. Check the first source, A, for the first time.

The new record is written with `supersedes` naming B's check, and the entry is `verified`, although B changed and was not checked again. The same happens when B gets a new URL and A moves to B's old position.

Found in the cold reviews of [[a-check-of-one-source-retires-the-check-of-another]]. `fes` did this before that change too. When A had a check of its own already, B's check now stays.

## Cause

Only one source has the old URL now, so B's record looks like an older check of A (`find_check_of_item`, `crates/fes2-engine/src/meta/supersede.rs`). A single source that was moved and edited leaves the same records, and there a second check must replace the first.

## Proposal

The record has to say that its key was shared when it was made. `fes` knows this when it writes the record, because it then requires `data.source_index`. It could store the number of items that had the key.

## Acceptance Criteria

- [ ] In both cases above B's check stays in force and the entry is stale.
- [ ] A second check of a source that never shared its URL still replaces the first after a move and an edit.
