---
id: verify-red-accepts-only-a-failed-assertion
title: verify-red accepts only a failed assertion as red
type: backlog_item
kind: bug
priority: medium
rank: 0
status: proposed
---

# verify-red accepts only a failed assertion as red

## Problem

Found in review of `verify-red-rebuilds-head-after-base`; both cases are older than that fix. `CONTRIBUTING.md` and `val-red-first-and-prepush-suite` say `scripts/verify-red` confirms that the test fails on an assertion on the base. It accepts any failed `cargo test`.

- **False OK:** the script copies only `crates/**/tests/*.rs` to the base. A new test that reads a new fixture file fails there because the file is missing, and the script records a red-green receipt although no behaviour changed.
- **Wrong refusal:** a new unit test inside `src/` does not exist on the base. No test runs, `cargo test` succeeds, and the script says the test "unexpectedly passed on base".

## Proposal

Read the base run's output. Require at least one test that ran and failed, and report "no test matched on the base" separately. Copy new fixture files too, or show the base's failure message so that the reader can judge it.

## Acceptance Criteria

- [ ] A test that fails on the base only because its fixture is missing there does not get a receipt, or the fixture is copied.
- [ ] A filter that matches no test on the base is reported as that.
- [ ] `CONTRIBUTING.md` and the standard say what the script checks.
