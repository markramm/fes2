---
id: inline-marks-the-records-it-writes-back
title: fes meta inline must mark the records it writes back
type: backlog_item
kind: bug
priority: high
rank: 0
status: proposed
---

# fes meta inline must mark the records it writes back

## Problem

`fes meta inline` writes values back to the file but never marks their records as inlined, so later commands treat those records as still in force. Four results, each reproduced in the cold review of PR #61:

1. **Wrong value restored.** Migrate `a: 0.9`, inline, change it to `0.5`, migrate, inline, change it back to `0.9`, migrate, inline. The file ends with `a: 0.5`, because the third migrate matches the first record and appends nothing.
2. **Hidden stale records.** `--with-meta-fields` does not report a mapping sub-key record as stale when the file holds that sub-key. PR #61 does this so that inlined records do not show as stale. ADR-0055 3.2 wants every mismatch reported unless the record is superseded or inlined.
3. **Stranded sub-keys.** Migrate `{model, a, b}`, stop declaring `b`, inline, then declare `b` again. Its record is stale and inline cannot restore it.
4. **Deleted mappings return.** With an old `{}`-hash record, inline, delete the mapping by hand and inline again. It comes back.

## Fix

- Append the `work_log` / `verdict: "inlined"` marker from ADR-0055 3.2 rule 2. Both readers already honour it.
- Restate records whose values were not all written back, with `supersedes` (rule 4).
- Have `fes migrate` match only records still in force, and give a repeated value a distinct id.
- Then report every hash mismatch again.

## Acceptance criteria

- [ ] Each of the four cases above has a test and gives the right result.
- [ ] Running inline twice changes nothing the second time and reports nothing stale.
- [ ] Migrate, inline, migrate returns every value.
