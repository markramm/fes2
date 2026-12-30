---
id: delete-names-the-entries-that-link-to-it
title: fes delete names the entries that link to the deleted one
type: backlog_item
summary: Delete succeeds without a word about inbound links; the next lint fails on entries the user did not touch.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - agent-ux
  - links
---

# fes delete names the entries that link to the deleted one

## Problem

`fes delete` does not say that other entries link to the entry it removes. The success line has the same form as the line for `create` and `patch`, ends in `changed=true`, and never says "deleted". `--dry-run` shows the removed text but not the links. The JSON result has no `warnings`. The user finds out at the next `lint`, which now fails, and a memo that rested on the entry becomes `compromised`.

`fes move` already warns about references it leaves broken, so `delete` is the odd one out.

## Reproduction (main @ 58aca70, CLI)

```bash
fes init ./rep --template research && cd rep
fes create -t claim --title "Peak was 4.2 m"
fes create -t synthesis --title "Memo" -f depends_on=peak-was-4-2-m --body 'See [[peak-was-4-2-m]].'
fes lint                                    # errors=0
fes delete peak-was-4-2-m --dry-run --force # no mention of memo
fes delete peak-was-4-2-m --force           # exit 0, no mention of memo
fes lint                                    # exit 5: 2 broken_link errors and 1 compromised_premise warning, all on memo
```

## Acceptance Criteria

- `delete` and `delete --dry-run` name the entries that link to the deleted one, in text and in `warnings` in JSON.
- The delete still goes ahead: this is a warning, not a refusal.
- The text output says that the entry was deleted.
- A linking entry in a KB the caller may not read is not named.
