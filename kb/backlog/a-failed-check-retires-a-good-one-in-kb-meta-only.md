---
id: a-failed-check-retires-a-good-one-in-kb-meta-only
title: A failed check retires the good one it supersedes in kb_meta only
type: backlog_item
summary: "The readers disagree about a passed check that a failed or unsourced one supersedes."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-model
  - fes2-protocols
tags:
  - meta
---

# A failed check retires the good one it supersedes in kb_meta only

## Problem

A passed check of `field:prov` is followed by a second record for the same field whose `supersedes` names it. The second has verdict `unconfirmed`, or verdict `verified` with no source. The file did not change.

- `fes meta list` shows the first as `verified` and fresh, and the entry's epistemic state is `verified`.
- `kb_meta` (`fes get --with-meta-fields`) puts the first in `history`.

Seen in the review of PR #107 and reproduced with a ledger written by hand.

## Cause

`rebuild_kb_meta` and `live_meta_records` (`crates/fes2-model/src/meta/kb_meta.rs`) retire every record that a later `supersedes` names. `retires_superseded_record` (`crates/fes2-protocols/src/project/verification.rs`) does so only when the later record is resolved, only carries moved values, or is itself a check that counts.

## Decision needed (maintainer)

`docs/meta-format.md` says that a record named by a later active record's `supersedes` is history, with no exception. So `kb_meta` follows the shared format and the epistemic state does not. Either:

1. The epistemic state, `fes meta list` and the index follow the format. A failed check that supersedes a good one then ends it, and the entry is no longer `verified`.
2. The format gets an exception for a record that is not a passed check. Pyrite must then agree.

See also [[verification-state-query-ignores-replaced-checks]], which asks for one place that works out which checks are replaced.

## Acceptance Criteria

- [ ] The choice is recorded, and `docs/meta-format.md` states it.
- [ ] A test with both second records above shows `kb_meta`, `fes meta list`, the epistemic state, `fes lint` and `verification.state` agreeing.
