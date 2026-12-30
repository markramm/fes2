---
id: change-an-entry-id-and-the-links-to-it
title: "Change an entry's id and the links to it"
type: backlog_item
summary: No operation renames an id; setting the field breaks every link to it.
effort: M
kind: feature
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# Change an entry's id and the links to it

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. There is no operation to change an entry's id. `fes patch --set id=new` changes the file and leaves every link to the old id broken. PR #91 (open) refuses it, which is safer, but then there is no way at all. A host such as Pyrite has a rename.

## Proposal

A rename that changes `id:`, rewrites links, and takes the ledger along ([[move-carries-the-meta-ledger-to-the-new-id]]). For the maintainer: an option on `move`, or its own command.

## Acceptance Criteria

- After the rename, body links in every form `move` rewrites, and frontmatter references, which `move` leaves alone, point to the new id, and the ledger is found under it.
- An id that is taken, or that an unreadable file may hold, is refused or warned about as `create` does.
- It needs an expected hash, and has a preview.
