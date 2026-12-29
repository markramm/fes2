---
id: conformance-runner-as-a-rust-library
title: "A Rust conformance library that grades any engine from outside"
type: backlog_item
summary: "Port Pyrite's Python conformance runner to a separate Rust library and small binary that share no code with FeS2, prove it gives the same verdict case by case, then run it in FeS2's CI."
effort: L
kind: feature
priority: high
rank: 14
status: accepted
subtask_of: conformance-suite-as-a-versioned-standard
tracks:
  - adr-0001
  - adr-0006
tags:
  - conformance
  - interop
  - testing
milestone: M5
---

# A Rust conformance library that grades any engine from outside

## Problem

The shared suite in Pyrite's `conformance/` can grade any tool, but only through `run.py` (1,277 lines of Python, standard library only). FeS2's CI does not run it. FeS2's Rust tests read the mirrored `hash`, `filename`, `parse` and `rebuild` vectors by calling FeS2's own functions, so CI never puts the shared suite's questions to the built program. The fixture KBs, the declarations check and the id-pin level are not run at all.

A Rust library gives FeS2 that check in `cargo test`, gives other Rust tools a crate to use, and is a second reading of the suite's own rules.

Baseline on 2026-12-29, Pyrite's suite at `06f7beff`, FeS2 at `223b051`, level L0+: 229 pass, 3 fail (the adapter has no `pin` yet), in about 4 seconds. The suite's own stub adapter passes all 247.

## Decisions

Maintainer, 2026-12-29:

1. **It lives here,** as a seventh workspace crate, `crates/fes2-conformance`, with no `fes2-*` dependency and nothing depending on it. ADR-0006 fixes six crates, so the first pull request also makes a short amendment to it. A separate repository would be more neutral, but adds a second CI and release while the suite still changes often. The crate starts with `publish = false`, so its name can still change.
2. **Pyrite's vectors and `run.py` stay the reference,** as Pyrite's proposed ADR-0061 says. The Rust library must match them. A difference is a bug in one of the two, and is settled from the written format, not by editing a vector.
3. **Start now,** not after FeS2 is announced as [[conformance-suite-as-a-versioned-standard]] first had it. This ticket covers only levels that already ship, so it does not wait for Pyrite's engine spike.

## Design

**The grader must not share code with what it grades.** If it used `fes2-model` to hash or to name a ledger, a FeS2 bug would pass its own test. It gets its own canonical JSON, ledger naming and hashing, written from the format.

**Three parts:**

| Part | Job |
|---|---|
| `Suite` | loads a `conformance/` directory named at run time: fixtures, expected answers, vectors, `meta-lists.json`, known gaps |
| `Adapter` (trait) | `list`, `read`, `declarations`, `pin`; each returns JSON or an adapter error. `CommandAdapter` runs a program as Pyrite's `ADAPTER.md` describes |
| `run(suite, adapter, options) -> Report` | one result per case: name, pass, gap or fail, and why. No printing and no process exit |

A thin binary, `fes2-conformance`, takes the same options as `run.py` and gives the same exit codes, with `--json` for the report. Existing adapters work unchanged. The trait lets a test supply a deliberately wrong engine without starting a process.

It parses no YAML, like `run.py`: expected answers are JSON, and reading YAML is the job of the tool being graded.

**Where a direct port goes wrong:**
- `1`, `1.0` and `true` are three different answers. Compare number kinds, not values.
- Do not turn on `serde_json`'s `arbitrary_precision`: Cargo would enable it for FeS2 too when both are built together, and change the program being graded.
- `filename/` needs Unicode case folding, which Rust's standard library does not have. `to_lowercase()` is not the same. FeS2 uses `to_uppercase().to_lowercase()`; use real case-folding data here, so the two can disagree.
- Floats follow ECMAScript's number format, which is not Rust's `{}`.
- An adapter call has 120 seconds. `std::process` has no timeout, and the pipes must be drained while waiting. A stopped adapter must not leave child processes behind.
- Each fixture is committed to a new git repository. Keep `run.py`'s fixed user name and no signing, and do not let the user's git hooks run.
- The CRLF fixtures need Pyrite's `.gitattributes` rules, or a Windows checkout changes the bytes being tested.

## Scope: three pull requests

Do [[shared-vectors-follow-pyrite-dev]] first if it is still open: it moves the pinned Pyrite commit, and both tickets change the sync script.

1. **The library at L0.** Suite loading, the vector checks, the read, declarations, defaults and `meta-deleted` cases, `rebuild/<vector>:meta`, known gaps, the binary. Extend `scripts/sync-pyrite-conformance.py` to mirror `fixtures/`, `expected/`, `known-gaps/`, the stub adapter and `run.py` at the same pinned commit.
2. **L0+ and the tests of the grader.** `pin`, and the port described under "Testing the grader".
3. **CI.** Grade the built `fes2` through `scripts/conformance-adapter.py` on every code change. This edits a workflow, so the maintainer merges it. L0 first; L0+ once [[conformance-adapter-answers-pin]] is done.

### Testing the grader

A grader that passes everything looks healthy. Pyrite's `tests/test_conformance_suite.py` already covers this: it changes one answer or one expected file and requires exactly the right case to fail. Port the tests that are about the runner. Leave those about Pyrite's adapter, its CI or its YAML reader.

Then compare the two runners directly on the same adapters: same case names, same verdicts, same exit code. Message wording may differ.

## Not in this ticket

- **New levels or vectors.** Writes (L2), broken-file reads, refusals and permissions are being designed in Pyrite (its issues #2580 to #2582, #2725 and #2621, and ADR-0061), and its engine spike is trying them now. [[conformance-candidates-from-both-suites]] lists what both test suites could contribute, so that work starts from evidence.
- Rewriting FeS2's adapter in Rust. It has to stay outside the library, because it knows FeS2.
- Removing `run.py`, or moving the suite out of Pyrite.
- A suite version number, search ranking, and speed.

## Acceptance Criteria

- `crates/fes2-conformance` has no `fes2-*` dependency, no other crate depends on it, and `scripts/check-code-health` enforces both.
- Given the same suite directory, the Rust binary and `run.py` report the same set of (case, verdict) and the same exit code at L0 and L0+, for the stub adapter, FeS2's adapter and at least five deliberately wrong adapters. A test runs this comparison wherever Python 3.11 or later is available, and CI must have it.
- Each wrong adapter fails the case it was built to fail, and no unrelated case. Between them they cover: a wrong number kind, a key read only from `.kb/meta/`, a listed non-entry, a wrong declaration answer, and a pin that changes another byte.
- A listed gap that passes, or names no case, fails the run. A gap line never excuses a case `run.py` says cannot be excused.
- An adapter that crashes, prints no JSON or runs out of time fails only the cases that needed its answer, and leaves no process running. The time limit can be shortened for tests.
- The library's documentation shows how to grade a tool that is not FeS2, using only the public API.
- Works on Linux, macOS and Windows, or the PR says what does not and why.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
