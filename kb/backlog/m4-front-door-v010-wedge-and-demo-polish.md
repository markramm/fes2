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
status: review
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

## Status (checked 2026-12-22, after #19, #22 and #23)

`v0.1.0` is published from `main` (`060227a`) with Apple silicon and Linux archives, checksums and build records. Every install route is checked against the live release:

- Direct tarball: the installer on x86_64 Linux for both variants, and the Apple silicon archive on macOS after the `xattr` step the README gives.
- Homebrew: `brew install markramm/fes2/fes2` installs the prebuilt binary on Apple silicon; `brew test` passes since #19.
- `cargo binstall --git https://github.com/markramm/fes2 fes2-surfaces`, restricted to prebuilt downloads, installs `fes` and `fes2` 0.1.0 in about 3 s on Apple silicon without compiling.

CI runs the `fes-lint` Action on `kb/`, building `fes` from the branch's source (#22). The ADR-0005 benchmark is published in `docs/adr-0005-benchmark.md` (#22).

## Remaining Scope

1. ~~Check `cargo binstall` on the live release~~: done 2026-12-22 (see Status).
2. ~~Publish ADR-0005 hallway benchmark proof~~: done in #22 (see Status).
3. *(Optional polish)* Keep `fes serve --open` loopback auth ergonomics smooth alongside `fes status`/`edit` in `fes demo`.

## Acceptance Criteria

- `README.md` opens with a plain-Markdown 30-second example and clearly articulates the 3-pillar coding-agent wedge in the first screen.
- `v0.1.0` release assets install cleanly via Homebrew bottle, `cargo-binstall`, and direct tarball download without requiring a local Rust compiler.
- A reusable `fes lint` GitHub Action runs cleanly in CI against `fes2/kb` and annotates broken links / stale claims on PRs.
- `fes demo` walks through `status`, `query`, `meta verify` + stale detection, `queue claim`, and `edit`.
- A reproducible benchmark report backs up ADR-0005 claims with measured token and latency numbers.
