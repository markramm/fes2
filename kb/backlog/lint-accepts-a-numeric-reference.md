---
id: lint-accepts-a-numeric-reference
title: Lint accepts a numeric reference to an entry
type: backlog_item
summary: "Lint reports parent: 2024 as not a string, though the entry 2024 exists."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# Lint accepts a numeric reference to an entry

## Problem

An entry with `id: 2024` has the id `2024`, so another file can name it with `parent: 2024`. When `parent` is a declared `ref` field, `fes lint` reports the error `parent: expected string`. `fes query` resolves the link.

Found by a review of [[ledger-of-an-entry-with-a-numeric-id]]. [[lint-does-not-call-a-numeric-id-missing]] is the same question for `id:` itself.

## Fix

Accept a number in a `ref` or `ref_list` field, or say that the value is a number and suggest quotes. Use the same answer for both tickets.

## Acceptance Criteria

- [ ] Lint of `parent: 2024`, where the entry `2024` exists, gives no error, or one that says to quote the value.
