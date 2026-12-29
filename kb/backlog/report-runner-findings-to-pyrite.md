---
id: report-runner-findings-to-pyrite
title: Report to Pyrite what porting its conformance runner found
type: backlog_item
summary: "With GIT_DIR set, Pyrite's run.py commits its fixtures to that repository; and it compares meta lists with repeats counted where the format says as sets."
effort: S
kind: chore
milestone: M5
priority: medium
rank: 0
status: proposed
tags:
  - conformance
  - interop
---

# Report to Pyrite what porting its conformance runner found

## Problem

Porting `conformance/run.py` to Rust ([[conformance-runner-as-a-rust-library]]) turned up seven places where Pyrite's runner and its written format differ, where it can do harm, or where it gives a wrong verdict. Read and tried at Pyrite `4536cb2d`.

1. **It can commit to someone's repository.** `_copy_git` runs `git init`, `git add --all` and `git commit` with the caller's environment. When `GIT_DIR` is set, as git does for some hooks, all three act on that repository instead of the temporary copy. *Ran:* with `GIT_DIR` naming an empty repository, one run left fixture commits in it and still reported every case as passed. The user's own `core.hooksPath` and `init.templateDir` also apply to the copies.
2. **Lists in `meta` are compared with repeats counted.** `ADAPTER.md` and the README say the runner compares them "as sets". `compare_meta` compares sorted lists, so an id reported twice fails. The Rust library does what `run.py` does, so the verdicts agree.
3. **A field name with combining marks is "unparsable".** `_SEGMENT` uses Python's `\w`, which leaves out the vowel signs of Devanagari and other scripts, so a declaration `नाम` is refused, though the comment above it allows an identifier in any script. The Rust library accepts it. *Ran.*
4. **It can delete someone's ledgers.** For the `meta-deleted` pass, `_copy_fixture` keeps links and then removes `.kb/meta` from the copy. If a fixture's `.kb` is a link, the folder it leads to loses its `meta/`. No fixture does this today. *Ran* on a temporary folder.
5. **Bytes on stderr that are not UTF-8 stop the run.** `call_adapter` decodes both streams as strict UTF-8, so an adapter that answers correctly and also writes `caf\xe9` to stderr ends the run with `UnicodeDecodeError`. `run_pin` catches it, so there only the pin case fails. *Ran.*
6. **An extra member named `_adapter_error` changes the verdict, and can pass a wrong answer.** The runner marks a failed call with that key in the same object as the answer, so it takes a `list`, `read` or `declarations` answer that holds the key for a failed call (not in `rebuild/`). It then takes the value as the reason, and `null` means passed. *Ran* at L0: with `"x"` in every `read` answer, 55 correct cases fail. With `null`, and a wrong `id` and `type` in every fixture's `read` answers, one case fails; the Rust library fails 20. Any other extra member is ignored.
7. **A very long integer stops the run.** Python refuses to read an integer of more than 4,300 digits, and `call_adapter` catches only `JSONDecodeError`, so `ValueError` ends the run even when the integer is in an extra member. *Ran.*

## Scope

1. Report all seven to Pyrite. All but the second are bugs. The second needs a choice: change the code or the text.
2. Re-sync the mirror after a fix, and follow the choice on the second in `crates/fes2-conformance/src/compare.rs`.

## Acceptance Criteria

- All seven are reported, with links here.
- The two runners still give the same verdicts after the re-sync.
