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

Porting `conformance/run.py` to Rust ([[conformance-runner-as-a-rust-library]]) turned up three places where Pyrite's runner and its written format differ, or where it can do harm. Read and tried at Pyrite `4536cb2d`.

1. **It can commit to someone's repository.** `_copy_git` runs `git init`, `git add --all` and `git commit` with the caller's environment. When `GIT_DIR` is set, as git does for some hooks, all three act on that repository instead of the temporary copy. *Ran:* with `GIT_DIR` naming an empty repository, one run left fixture commits in it and still reported every case as passed. The user's own `core.hooksPath` and `init.templateDir` also apply to the copies.
2. **Lists in `meta` are compared with repeats counted.** `ADAPTER.md` and the README say the runner compares them "as sets". `compare_meta` compares sorted lists, so an id reported twice fails. The Rust library does what `run.py` does, so the verdicts agree.
3. **A field name with combining marks is "unparsable".** `_SEGMENT` uses Python's `\w`, which leaves out the vowel signs of Devanagari and other scripts, so a declaration `नाम` is refused, though the comment above it allows an identifier in any script. The Rust library accepts it. *Ran.*

## Scope

1. Report all three to Pyrite. The first and third are bugs. The second needs a choice: change the code or the text.
2. Re-sync the mirror after a fix, and follow the choice on the second in `crates/fes2-conformance/src/compare.rs`.

## Acceptance Criteria

- All three are reported, with links here.
- The two runners still give the same verdicts after the re-sync.
