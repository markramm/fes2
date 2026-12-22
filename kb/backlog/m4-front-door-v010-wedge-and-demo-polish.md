---
id: m4-front-door-v010-wedge-and-demo-polish
title: "M4: Sharpen v0.1.0 coding-agent wedge, prebuilt releases, Homebrew bottle, lint Action, and demo polish"
type: backlog_item
summary: "Focus README.md on the 3-pillar coding-agent wedge with a plain-Markdown opening, add fes status and fes edit to fes demo, streamline fes serve --open local auth ergonomics, ship v0.1.0 prebuilt GitHub Release binaries + Homebrew formula + zero-config fes lint GitHub Action, and publish ADR-0005 benchmark proof."
effort: S
kind: feature
milestone: M4
priority: high
rank: 27
status: accepted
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

## Decision (2026-12-22)

- **No Windows download in v0.1.0.** Nothing builds one, and the README promises only macOS and Linux. Windows stays covered by CI.
- **No Intel Mac download in v0.1.0.** The `ort` crate has no prebuilt ONNX Runtime for Intel Macs, so a semantic build is not possible there. Intel Macs build from source with `--no-default-features`.
- **macOS binaries are not signed in v0.1.0.** The README and the release notes give the `xattr` command for browser downloads. Signing and notarizing in CI needs an Apple Developer ID certificate and stays open for a later release.
- **Release runners:** move the Apple silicon builds in `.github/workflows/release.yml` from `macos-latest` to `macos-26`, as CI already did. GitHub could not supply a `macos-latest` machine for a `main` run on 2026-12-22.
- **Before tagging:** the four items chosen on 2026-12-22 are done: [[protocol-bindings-over-list-of-object-fields]], [[claim-leases-report-scope-and-warn-on-multi-machine-kbs]], [[query-inline-field-filters-parse-or-warn]] and [[lint-groups-undeclared-fields-on-foreign-kbs]].

## Shipped in Wave E (`88488ee`)

- 3-pillar coding-agent `README.md` opening with plain-Markdown familiarity and quick demo.
- Expanded 6-step `fes demo` (including `fes status` and `fes edit`), `fes serve` token copy hint, reusable `fes-lint` GitHub Action, `render-homebrew-formula.py`, `pack:` schema key, and parameterless `orient_profiles`.

## Status (checked 2026-12-21, main @ 927d761)

No tag or GitHub Release exists yet. `.github/workflows/release.yml` builds macOS and Linux only. No workflow in this repo runs the `fes-lint` Action against `fes2/kb` yet.

## Remaining Scope

1. **Tag & publish `v0.1.0` distribution:** Tag `v0.1.0` with prebuilt macOS (`arm64`) and Linux (`x86_64`, `aarch64`) GitHub Release tarballs (semantic + lean variants), update `brew install` tap to serve bottled binaries, and verify `cargo-binstall` + `curl | sh` installation without a Rust compiler.
2. **Publish ADR-0005 hallway benchmark proof:** Add a reproducible benchmark note/table comparing raw-grep/file-read coding-agent loops vs. `fes orient` + `fes query` + `fes meta stale-diff` on token spend, latency, and stale-claim catch rate.
3. *(Optional polish)* Keep `fes serve --open` loopback auth ergonomics smooth alongside `fes status`/`edit` in `fes demo`.

## Acceptance Criteria

- `README.md` opens with a plain-Markdown 30-second example and clearly articulates the 3-pillar coding-agent wedge in the first screen.
- `v0.1.0` release assets install cleanly via Homebrew bottle, `cargo-binstall`, and direct tarball download without requiring a local Rust compiler.
- A reusable `fes lint` GitHub Action runs cleanly in CI against `fes2/kb` and annotates broken links / stale claims on PRs.
- `fes demo` walks through `status`, `query`, `meta verify` + stale detection, `queue claim`, and `edit`.
- A reproducible benchmark report backs up ADR-0005 claims with measured token and latency numbers.
