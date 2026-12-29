---
id: move-warning-undercounts-frontmatter-references
title: "The move warning counts two references in one field as one"
type: backlog_item
summary: "supports: [old, old.md] is reported as one broken reference, but lint finds two."
effort: S
kind: bug
priority: low
status: proposed
touches:
  - fes2-engine
tags:
  - move
  - links
---

# The move warning counts two references in one field as one

## Problem

`fes move` lists broken frontmatter references once for each file and field. With `supports: [old, old.md]` it says one reference, and lint reports two unresolved targets. Found in the cold review of PR #63.

## Acceptance Criteria

- The count matches the number of targets lint reports, and each target is shown as written.
