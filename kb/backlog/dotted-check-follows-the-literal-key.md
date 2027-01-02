---
id: dotted-check-follows-the-literal-key
title: A dotted check can follow the wrong value when another field cannot be hashed
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 18
status: accepted
touches:
  - fes2-patch
tags:
  - meta
---

# A dotted check can follow the wrong value when another field cannot be hashed

## Problem

An entry can hold both a key literally named `prov.model` and a mapping `prov` with a key `model`. A check of `field:prov.model` is about the literal key. That changes when some other field has no canonical form, such as a timestamp without an offset: then the check is compared with the nested value.

1. Entry with `prov.model: m1` and `prov: {model: m9}`. Run `fes meta verify <id> --target field:prov.model ...`.
2. Change the literal key to `m2` and the nested one to `m1`, and add `loc: 2026-01-01T10:00:00`.
3. `fes meta list` says fresh and `kb_meta` says current, although the value changed. Without `loc` both say stale.

The reverse also happens: add only `loc` to the entry from step 1, and the unchanged check reads as stale.

This needs a rare entry, but the result is a wrong "verified". `fes meta list` did this before PR #86; `kb_meta` does it since that PR, because it now uses the same function. Found in the review of PR #86 and reproduced through the CLI.

## Proposal

In `resolve_strict_jcs_field_value` (`crates/fes2-patch/src/anchor/mod.rs`), the fallback for frontmatter that cannot be hashed as a whole looks only for the key before the first dot. Look for a key with the full name first, as the normal path does.

## Acceptance Criteria

- [ ] With `loc` present, the check is stale after the literal key changes, and fresh while it does not, in `fes meta list` and in `kb_meta`.
- [ ] A dotted check with no literal key of that name still resolves to the nested value when `loc` is present.
