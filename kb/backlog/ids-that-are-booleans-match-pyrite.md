---
id: ids-that-are-booleans-match-pyrite
title: FeS2 and Pyrite give a boolean id the same text
type: backlog_item
summary: "id: true is the id true in FeS2 and 1 in Pyrite, so each looks for another ledger."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# FeS2 and Pyrite give a boolean id the same text

## Problem

For `id: true`, FeS2 uses the id `true` and the ledger `true.jsonl`. Pyrite uses `1` (`id_text` in `pyrite/models/core_types.py`) and `1.jsonl`. Records that one tool writes are not found by the other. Numbers such as `2024` agree.

ADR-0055 §4.1 says that a file has exactly the id it carries, but not how a boolean is spelled. Found while fixing [[ledger-of-an-entry-with-a-numeric-id]].

## Fix

Decide the spelling in the format contract, add a conformance case, and change the tool that differs. In FeS2 the rule is `EntryId::explicit_in` in `crates/fes2-model/src/id_field.rs`.

## Acceptance Criteria

- [ ] A conformance case fixes the id of a file with `id: true`, and both tools pass it.
