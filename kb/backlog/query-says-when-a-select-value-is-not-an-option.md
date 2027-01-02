---
id: query-says-when-a-select-value-is-not-an-option
title: A query says when a select value is not one of the options
type: backlog_item
summary: "A query for status=opne returns total=0 with exit 0, the same as a true empty result."
effort: S
kind: bug
priority: medium
rank: 25
status: accepted
touches:
  - fes2-engine
  - fes2-index
tags:
  - agent-ux
  - query
---

# A query says when a select value is not one of the options

## Problem

`fes query --where status=opne` answers `match=none total=0` with exit 0 when `status` is a `select` field and `opne` is not one of its options. It looks the same as a true empty result. `create` refuses the same typo and lists the options, and a typo in the field name is refused with `did you mean`.

[[query-errors-instead-of-silent-zero-on-unknown-targets]] (done) fixed this for unknown fields, relations, anchors and non-numbers. Option values were not in its list.

## Reproduction (main @ 58aca70, CLI)

```bash
fes init ./rep --template research && cd rep
fes create -t ticket --title "Call the archive"  # status: open
fes query --where status=opne                    # match=none total=0, exit 0
fes query --where status=in-progress             # the option is in_progress: total=0, exit 0
fes query --where 'status IN opne,open'          # total=1, no word about opne
fes query --where statuss=open                   # INVALID_ARGUMENT, did you mean 'status'?
```

## Decision

Mark, 2027-01-02: Warn and list the options. Do not refuse the query.

## Acceptance Criteria

- When no searched type that declares the field has the value as an option, the answer says so and lists the options, in text and JSON.
- A query can still find entries that hold an undeclared value, for example after a hand edit. That points to a warning rather than an error; the choice is open.
- Fields that are not `select` behave as before.
