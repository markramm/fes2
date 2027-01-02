---
id: a-cleared-check-comes-back-in-meta-fields
title: A cleared check comes back in meta_fields and inline
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 27
status: accepted
touches:
  - fes2-model
  - fes2-engine
tags:
  - meta
---

# A cleared check comes back in meta_fields and inline

## Problem

A source has a record with `verified: true` and then a later one, of the same content, with `verified: null`. The later record clears the check:

- `kb_meta` gives `null`.
- `meta_fields` gives `true`, because `rebuild_meta_fields` skips a null and leaves the older value in place.
- `fes meta inline` writes `verified: true` into the file.

Reproduced by hand on the branch of PR #88, for one of two sources with one `url`. The review of #88 saw the same on `main` for a source with its own URL. Sources that share a URL got no value at all before #88.

The review also reports a later-null fault for mapping sub-keys, open since #83. That was not tried here.

## Proposal

Let a later null replace an earlier value in `rebuild_meta_fields`, then leave the key out. `docs/meta-format.md` 5.2 says `meta_fields` omits null values, so the output shape need not change. Check what Pyrite's `inline` writes for this case first.

## Acceptance Criteria

- [ ] After a later null, `meta_fields` has no value for the sub-key and `fes meta inline` does not write the older one.
- [ ] The test that compares `meta_fields` with `kb_meta` has a vector with a later null.
