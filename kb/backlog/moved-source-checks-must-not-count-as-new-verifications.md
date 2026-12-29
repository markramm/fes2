---
id: moved-source-checks-must-not-count-as-new-verifications
title: "Moving `sources[].verified` into `.kb/meta/` must not make an entry read as verified"
type: backlog_item
summary: "After a declared `sources[].verified` is moved out of the file, the entry's epistemic state changes from `unverified` to `verified`, even when the moved value is `false`. A move is not a check."
effort: S
kind: bug
priority: high
rank: 6
status: accepted
touches:
  - fes2-index
  - fes2-protocols
tags:
  - meta
  - epistemic
  - interop
milestone: M5
---

# Moving `sources[].verified` into `.kb/meta/` must not make an entry read as verified

## Problem

Moving a declared sub-key changes where a value is stored. It should not change what `fes` says about the entry. Seen on 30aca87 when a real KB moved `sources[].verified`: all 338 moved entries went from `unverified` to `verified`.

Reproduced on a small KB whose `event` type declares `sources[].verified` and `claims[].outcome`. State from `fes get <id> --json`, before and after `pyrite kb meta move`:

| Entry holds | Before | After |
|---|---|---|
| one source, `verified: true` | `unverified` | `verified` |
| one source, `verified: false` | `unverified` | **`verified`** |
| one claim, `outcome: verified` | `unverified` | `unverified` |

`fes migrate` gives the same result for the first row: its record has `verdict: "verified"` and the state becomes `verified`.

A reader who trusts the state then believes a check happened on the day of the move, signed by the conversion tool. For `verified: false` the state says the opposite of the file.

## Cause

`is_promoting_verification_with_kbs` (`crates/fes2-protocols/src/project/verification.rs`) reads a missing `verdict` as positive and needs only a `source_ref`. A record moved from `sources[]` has a `source_ref` and no verdict, and its `data.verified` is never read. `is_migrated_meta_record` knows only `fes-migrate` and `m-mig-` ids, and treats those as active rather than leaving them out.

## Scope

1. A record that only carries moved values (`fes migrate`, or `pyrite kb meta move`) does not add to `verified_anchors` or `stale_anchors`. Its values still rebuild into `meta_fields` and `kb_meta`.
2. A record with `data.verified: false` never counts as a passed check, whoever wrote it.
3. Recognise Pyrite's moved records. Today they are marked only by `author: "pyrite kb meta"` and the `note`. A shared marker is proposed for the format; use it when it lands, and keep recognising the records already written.
4. Check the other readers of `is_migrated_meta_record` (`claims.rs`, `meta/mod.rs`, `read/meta.rs`) for the same assumption.

If a file's own `verified: true` should count towards the state, that is a separate decision, and it must give the same answer before and after a move.

## Acceptance Criteria

- For each row above, plus a source with `verified_date` and `verified_by`, the state is the same before a move, after it, and after `meta inline`. Covered for both `fes migrate` and a ledger Pyrite wrote.
- A verification recorded with `fes meta verify` counts as it does today.
- The shared conformance suite still passes.
- `docs/meta-format.md` says that a moved record is not a check.
