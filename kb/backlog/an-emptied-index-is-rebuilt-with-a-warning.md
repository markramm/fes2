---
id: an-emptied-index-is-rebuilt-with-a-warning
title: An index file emptied to zero bytes is rebuilt with a warning
type: backlog_item
summary: "The change log and embeddings are gone, and nothing says so."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# An index file emptied to zero bytes is rebuilt with a warning

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). SQLite takes a zero-byte file for a new database, so FeS2 fills it from the files and says nothing, though the change log and embeddings are gone. It was the same before that change.

## Wanted

The command that finds an existing index file with zero bytes warns, as for a damaged one. A first run, with no file, stays silent.

## Acceptance Criteria

- Test: empty the index file, then `fes query` answers and warns that the change log and embeddings are lost.
- Test: with no index file, there is no warning.
