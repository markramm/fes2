---
id: conformance-suite-as-a-versioned-standard
title: Own the KB format conformance suite as the outside standard, run it in CI, and extend it past reads
type: backlog_item
summary: "The neutral suite exists (pyrite conformance/: fixtures, expected readings, stdlib runner, ADAPTER.md, levels, known-gaps); FeS2 vendors part of it pinned at pyrite@18b9918. Decide where it lives and who owns it, run it in FeS2 CI through the runner, and extend coverage to writes, CLI/errors, claims and authz."
effort: L
kind: feature
priority: high
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
tags:
  - conformance
  - spec
  - interop
---

# The conformance suite as the outside standard

## What exists

The KB format conformance suite already exists in Pyrite's `conformance/` (Pyrite ADR-0055 decision 8): fixture KBs, expected readings as JSON, a stdlib-only runner (`run.py`) that imports nothing from Pyrite, an adapter interface (`ADAPTER.md`), cumulative levels (L0 reads, L0+ id pins; L1–L3 planned), per-tool `known-gaps/`, and the meta vectors (`meta/hash`, `filename`, `parse`, `rebuild`). FeS2 vendors the meta vectors under `tests/conformance/pyrite/`, pinned at `pyrite@18b9918` (`SOURCE.json`). The 2026-12-22 interop run drove L0/L0+ through both a FeS2 adapter and the Pyrite adapter.

## Direction (maintainer's idea, 2026-12-23; not decided)

Build the suite out in Pyrite now and nail it down there; shortly after FeS2 is announced, re-implement the runner in Rust as a separate, optional binary here. The vectors stay data shared by both.

## What is asked

1. **Ownership and home (maintainer's decision).** The direction is that FeS2 owns the outside standard and implementations run it. Decide whether the suite moves to FeS2 (or its own repository), with Pyrite vendoring it, or stays where it is with a declared owner; and how a vector change is proposed, accepted and versioned.
2. **Run it in FeS2 CI through the runner**, with FeS2's adapter, at the levels FeS2 claims. Today no FeS2 workflow runs the runner; only the vendored meta vectors are read by Rust tests.
3. **Version it.** A suite version and a per-implementation claim ("conforms to vX at L0+"), with the vendored copy's pin bumped deliberately.
4. **Extend coverage past reads**, as new levels: writes (today only Rust proptests define them), CLI verbs and the error shape, claims and leases, and authorization outcomes. Each new level is data plus expected results, never Rust tests.
5. **Experimental stays out** until proposed and accepted.

## Acceptance

- [ ] The ownership decision is recorded (an ADR here, and the matching note in Pyrite).
- [ ] FeS2 CI runs `run.py` through FeS2's adapter at L0 and L0+, and fails on a regression.
- [ ] The suite carries a version; FeS2 states the version and levels it conforms to.
- [ ] A write level and an error-shape level are specified (vectors may be few at first).
