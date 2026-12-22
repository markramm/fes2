---
id: orient-pack-cards-decision-rule-heading
title: "Match whole heading lines in orient pack_cards (## Decision Rule, ## Rules, tables)"
type: backlog_item
effort: S
kind: bug
milestone: M4
priority: medium
rank: 0
status: proposed
tags:
  - orient
  - seam
  - pack-cards
---

# Match whole heading lines in orient pack_cards

## Problem

`extract_action_line_from_markdown` in `crates/fes2-engine/src/ops_orient_pack_cards.rs` finds each guidance heading with a substring search (`body.find(heading)`) and takes the text after it (`&body[pos + heading.len()..]`). A longer heading that starts with a listed one leaves its tail behind, and `first_prose_line` returns that tail:

- `## Decision Rule` yields `"Rule"`. 15 of 25 Seam `decision_matrix` entries use this heading, so `fes orient` `pack_cards` shows `"Rule"` on 68% of Seam decision matrices.
- The same flaw applies to every heading in the list: `## Rules` yields `"s"`, `## Recommendations` yields `"s"`.
- `first_prose_line` does not skip Markdown table rows, so a table-first section yields `| col | col |`.

## Proposal

- Work line by line: an H2 line whose text starts with a listed word (so `## Decision Rule` counts as a Decision heading) selects the section, and extraction starts on the line after the heading, never mid-line.
- Skip table header, separator and body rows (`| ... |`) in `first_prose_line`.

## Acceptance Criteria

- `pack_cards` returns the rule sentence for `## Decision`, `## Decision Rule`, `## Rule`, `## Rules` and `## Recommendations`, never a heading tail such as `"Rule"` or `"s"`.
- A table-first section never yields a table row.
- Regression tests cover each case above.
