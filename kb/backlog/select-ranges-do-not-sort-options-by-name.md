---
id: select-ranges-do-not-sort-options-by-name
title: A range on a select field does not compare option names alphabetically
type: backlog_item
summary: "priority>=high returns high, low and medium and leaves out critical, with no warning."
effort: S
kind: bug
priority: medium
rank: 24
status: accepted
touches:
  - fes2-index
  - fes2-engine
tags:
  - agent-ux
  - query
---

# A range on a select field does not compare option names alphabetically

## Problem

`>`, `>=`, `<` and `<=` on a `select` field compare the option names as text. For `priority` with options `[critical, high, medium, low]`, `priority>=high` returns high, low and medium, and leaves out critical. `priority>low` returns only medium. The answer looks normal, so an agent that picks work this way skips the most urgent items without knowing.

`queue_inspect` `ready` takes the same predicates and gives the same wrong list, although it sorts its own results by priority correctly.

`scalar_ord` in `crates/fes2-index/src/query/where_clause.rs` compares `val_text` when the bound is not a number.

[[query-says-when-a-select-value-is-not-an-option]] is about values that are not options. Here the value is valid.

## Reproduction (main @ 3e0c7a5, MCP over stdio)

In a new KB from `fes init --template software`, with four accepted `backlog_item` entries, one for each priority. `i-low` is blocked by `i-high`, so it is not ready:

```text
kb_query {"where":["priority>=high"]}                            -> i-high, i-low, i-medium
kb_query {"where":["priority>low"]}                              -> i-medium
queue_inspect {"action":"ready"}                                 -> i-critical, i-high, i-medium
queue_inspect {"action":"ready","where":["priority>=high"]}      -> i-high, i-medium
```

`fes query --where 'priority>=high' --ids` gives the same three entries as the first call.

## Decision

Mark, 2027-01-02: Refuse a range on a `select` field, with an error that lists the options and suggests `IN`.

## Acceptance Criteria

- A range on a `select` field no longer compares option names alphabetically without saying so. Either it is refused with an error that lists the options and suggests `IN`, or it follows a defined order. The choice is open: the schema does not say whether options are listed from highest to lowest.
- `kb_query`, `queue_inspect` `ready` and the CLI behave the same.
- Ranges on number and date fields, and on a `priority` declared as a number, give the same answers as now.
