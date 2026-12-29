---
id: conformance-runner-remaining-differences
title: Settle the small differences left between the two conformance runners
type: backlog_item
summary: "Eight inputs no suite uses today get a different verdict from fes2-conformance and Pyrite's run.py, and an interrupted run is slow to end."
effort: S
kind: chore
milestone: M5
priority: low
rank: 0
status: proposed
tags:
  - conformance
---

# Settle the small differences left between the two conformance runners

## Problem

[[conformance-runner-as-a-rust-library]] says a difference between `fes2-conformance` and Pyrite's `run.py` is a bug in one of them. The two agree on every adapter and suite the ticket names. A cold review of the port found these inputs, which no suite or adapter uses today, where they do not. Each was run by the reviewer on macOS.

| Input | `run.py` | `fes2-conformance` | In |
|---|---|---|---|
| `pin` leaves a folder it may not read (mode 000) | passes | `<fixture>/pin/adapter` fails | `workspace.rs` |
| A pin golden is a symbolic link | passes | `<fixture>/pin/manifest` fails | `pin.rs` |
| An entry in `read.json` has `"type": null` | grades it | exits 2 | `suite.rs` |
| A `filename/` vector's id ends in `--h`, 32 hex digits and a newline | takes the tail for a hash | does not | `ledger.rs` |
| An answer is nested 400 deep | reads it | no answer | `json_read.rs` |
| A correct answer comes with bytes on stderr that are not UTF-8 | stops with `UnicodeDecodeError`; if only `pin` does it, `<fixture>/pin/adapter` fails | passes | `command.rs` |
| A `list`, `read` or `declarations` answer has an extra member `_adapter_error` | fails the cases that rest on it, except in `rebuild/`; if the value is `null`, passes most of them, right or wrong | ignores it | `fixture.rs` |
| An extra member holds an integer of more than 4,300 digits | stops with `ValueError`, exit 1 | passes | `json_read.rs` |

The last three came from the review of PR #82 and were run again at L0 and L0+ on macOS. They look like faults in `run.py`: it fails correct answers, and with a `null` `_adapter_error` it passes wrong ones. The crate's README lists them.

Also, after Ctrl-C the program still prepares the copies that are left, which took up to 4.3 seconds, and a second Ctrl-C ends it at once but leaves the temporary folder.

## Scope

1. For each row, decide from the written format which runner is right. Fix this one, or report it to Pyrite with [[report-runner-findings-to-pyrite]].
2. After an interruption, prepare no more copies.

## Acceptance Criteria

- Each row has a test in `crates/fes2-conformance/tests/parity.rs`, or a line in the crate's README saying why the two differ.
- One Ctrl-C ends the program within a second when the adapter is asleep, and leaves nothing behind.
