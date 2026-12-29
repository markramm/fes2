---
id: fes2-conformance
title: "fes2-conformance: grades any tool against the shared KB format suite"
type: component
summary: "A library and small program that ask a tool the shared conformance suite's questions from outside and give a verdict per case; it shares no code with FeS2."
implements:
  - adr-0006
kind: crate
owner: core
repo_path: crates/fes2-conformance
tags:
  - crate
  - conformance
---

# `fes2-conformance`

Runs a suite in the layout of Pyrite's `conformance/` against any tool, asks it the suite's questions and gives a verdict per case. Pyrite's `run.py` is the reference: on the same suite and adapter both must agree case by case, and `tests/parity.rs` checks that they do. See [[conformance-runner-as-a-rust-library]].

## What it promises

- It shares no code with FeS2, in either direction, and does not use `serde_json`. `scripts/check-code-health` enforces both. See the amendment to [[adr-0006]].
- It reads no YAML. Expected answers are JSON, and `kb.yaml` for a `rebuild/` vector is written as JSON.
- `1`, `1.0` and `true` are three different answers.
- A wrong answer, or none, is a failed case. An error means the run itself could not be done.
- When an adapter call fails or runs out of time, everything it started is stopped.
- The user's git hooks, templates and signing key do not reach the copies, nor does the repository of a git hook that started the run.

## Layout

- `adapter.rs`, `command.rs`, `process.rs`: the `Adapter` trait, the adapter that runs a program, and the time limit.
- `suite.rs`, `lists.rs`, `gaps.rs`: reading a suite, its lists and the known gaps.
- `vectors.rs`, `jcs.rs`, `ledger.rs`: the vectors that need no tool, checked with this crate's own reading of the format.
- `fixture.rs`, `pin.rs`, `rebuild.rs`: grading a tool on a fixture (L0), its id pins (L0+) and the `rebuild/` vectors.
- `compare.rs`, `report.rs`: comparing answers, and turning the results into verdicts.
- `json.rs`, `json_read.rs`: a JSON value that keeps number kinds.

## Where to start reading

1. `crates/fes2-conformance/README.md`: use from the command line and from Rust.
2. `crates/fes2-conformance/src/run.rs`: the order of a run.
3. `crates/fes2-conformance/tests/reads.rs`: what one wrong answer does.
