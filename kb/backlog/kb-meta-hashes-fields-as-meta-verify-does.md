---
id: kb-meta-hashes-fields-as-meta-verify-does
title: kb_meta must hash a field the way fes meta verify does
type: backlog_item
kind: bug
priority: medium
rank: 0
status: proposed
---

# kb_meta must hash a field the way fes meta verify does

## Problem

Two records that `fes meta verify` has just written, on an unchanged file, are fresh in `fes meta list` and stale in `kb_meta`:

1. **Dotted target.** `--target field:provenance.model`. `kb_meta` looks for a key literally named `provenance.model`.
2. **Timestamp with an offset.** `--target field:provenance`, where the mapping holds `at: 2026-01-01T10:00:00+02:00`. The likely cause is that only `fes meta verify` normalizes the time to UTC before hashing.

Both reproduced through the CLI, MCP and HTTP in the review of PR #61. They are older than that PR.

## Fix

Resolve and normalize the field in `process_entry_or_field_record` (`crates/fes2-model/src/meta/kb_meta.rs`) as `resolve_strict_jcs_field_value` (`crates/fes2-patch/src/anchor/mod.rs`) does. Check the mapping and list-item hashes in the same file for the timestamp case.

## Acceptance criteria

- [ ] Both records are `current` in `kb_meta` until the value changes, and `stale` after.
- [ ] Pyrite's hash vectors still pass.
