---
id: m4-front-door-v010-wedge-and-demo-polish
title: "M4: Sharpen v0.1.0 coding-agent wedge, prebuilt releases, Homebrew bottle, lint Action, and demo polish"
type: backlog_item
summary: "Focus README.md on the 3-pillar coding-agent wedge with a plain-Markdown opening, add fes status and fes edit to fes demo, streamline fes serve --open local auth ergonomics, ship v0.1.0 prebuilt GitHub Release binaries + Homebrew formula + zero-config fes lint GitHub Action, and publish ADR-0005 benchmark proof."
effort: M
kind: feature
milestone: M4
priority: high
rank: 27
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m4
  - docs
  - release
  - human-ux
  - product-fit
  - neon-review
---

# M4: Sharpen `v0.1.0` coding-agent wedge, prebuilt releases, Homebrew bottle, lint Action, and demo polish

## Goal

Convert FeS2's strong engine into an unmistakable, zero-friction `v0.1.0` open-source adoption wedge (from the Neon human-UX and product-fit cold reviews):

1. **Sharpen `README.md` to the 3-pillar coding-agent wedge:** Lead with plain-Markdown familiarity ("a folder of Markdown files, plus three primitives coding agents actually miss: structured queries + graph links, epistemic staleness on claims, and crash-safe pull-kanban leases") and show a 30-second before/after demo before introducing `kb.yaml`, JSON envelopes, or `.kb/meta/`.
2. **Ship frictionless `v0.1.0` distribution:** Tag `v0.1.0` with prebuilt macOS (`arm64`, `x86_64`), Linux (`x86_64`, `aarch64`), and Windows (`x86_64`) GitHub Release tarballs (semantic + lean variants), update `brew install` tap to serve bottled binaries instead of compiling Rust from source, and ship a reusable zero-config `fes lint` GitHub Action (PR check for broken wikilinks, schema errors, and stale verified claims).
3. **Polish `fes demo` and `fes serve --open`:**
   - Include `fes status` and `fes edit` in `fes demo`'s guided tour so new users see the daily loop immediately.
   - Make `fes serve --open` ergonomic on loopback (e.g., short-lived one-time fragment/bootstrap exchange or an immediately copyable `pbcopy`/one-liner hint that still respects the no-raw-secret-in-TTY-log and `SameSite=Strict` security invariants).
4. **Publish ADR-0005 hallway benchmark proof:** Add a reproducible benchmark note/table comparing raw-grep/file-read coding-agent loops vs. `fes orient` + `fes query` + `fes meta stale-diff` on token spend, latency, and stale-claim catch rate.

## Acceptance Criteria

- `README.md` opens with a plain-Markdown 30-second example and clearly articulates the 3-pillar coding-agent wedge in the first screen.
- `v0.1.0` release assets install cleanly via Homebrew bottle, `cargo-binstall`, and direct tarball download without requiring a local Rust compiler.
- A reusable `fes lint` GitHub Action runs cleanly in CI against `fes2/kb` and annotates broken links / stale claims on PRs.
- `fes demo` walks through `status`, `query`, `meta verify` + stale detection, `queue claim`, and `edit`.
- A reproducible benchmark report backs up ADR-0005 claims with measured token and latency numbers.
