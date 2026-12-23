---
id: conformance-suite-as-a-versioned-standard
title: Publish the conformance suite as a versioned standard that any KB engine implementation can run
type: backlog_item
summary: "Make tests/conformance a versioned, implementation-neutral suite with a runner contract, levels, and a change process, so a second engine can test against it and claim 'conforms to vX'."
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

# The conformance suite as a versioned standard

## Why

A spec with one implementation and no conformance suite is worth little. FeS2 already has vectors (`tests/conformance/meta/{parse,convert,filename,inline,rebuild}`, plus `tests/conformance/pyrite/` synced from Pyrite), and the 2026-12-22 interop run drove the same L0/L0+ vectors through a FeS2 adapter and a Pyrite adapter (87,667 of 87,667 meta values on both). The suite is close to being the outside standard; it is not yet packaged or governed as one.

FeS2 owns this standard. Other implementations (Pyrite's Python engine first) run it for everything they do not label experimental, and propose changes to it here.

## What is asked

1. **Versioned and implementation-neutral.** The suite carries a version (`conformance vX.Y`), lives where an outside implementation can consume it without building FeS2 (a directory with its own README and manifest, or a separate repo/package), and its vectors are data (inputs, expected outputs, expected refusals), not Rust tests.
2. **Levels.** Named, cumulative levels (for example L0 read/ids/frontmatter, L0+ meta format, L1 query, …) so an implementation can claim "conforms to vX at L0+".
3. **A runner contract.** How an implementation is driven: the adapter interface (process + JSON over stdio, or a CLI shape), what it receives, what it must return, how a skip or an unsupported level is reported. FeS2's own adapter is the first runner.
4. **A change process.** How a vector is proposed (by FeS2 or by another implementation), what makes it accepted, how a behaviour change bumps the version, and how known gaps are recorded (`known-gaps/` per implementation, never by editing a vector).
5. **Experimental is out of scope.** Anything an implementation labels experimental is not tested by the suite until it is proposed and accepted here.

## Acceptance

- [ ] `tests/conformance` (or its successor) has a README stating the version, levels, runner contract and change process.
- [ ] A manifest lists every vector with its level.
- [ ] FeS2's CI runs the suite through the documented runner contract, not only through internal tests.
- [ ] One outside implementation can be pointed at the suite with an adapter and get a per-level pass/fail report. (Pyrite will wire this when it expects a real chance of passing; this item does not depend on Pyrite.)
