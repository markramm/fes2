---
id: lint-does-not-call-a-numeric-id-missing
title: Lint does not call a numeric id missing
type: backlog_item
summary: "Lint reports a file with id: 2024 as having no id."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# Lint does not call a numeric id missing

## Problem

A file with `id: 2024` has the id `2024`, but `fes lint` reports the error `id: missing universal required field (expected: non-empty string)`. The id is there; only its YAML type is a number.

`crates/fes2-engine/src/validate/mod.rs` and `validate/patch.rs` test the universal fields with `as_str`. Found while fixing [[ledger-of-an-entry-with-a-numeric-id]].

## Fix

Accept a number, or say that the id is a number and suggest quotes.

## Acceptance Criteria

- [ ] Lint of a file with `id: 2024` does not say that the id is missing.
