---
id: m4-prebuilt-release-binaries-ci
title: "M4.x: Automated prebuilt fes/fes2 GitHub Release binaries (macOS & Linux)"
type: backlog_item
summary: "Ship automated signed/checksummed prebuilt fes and fes2 GitHub Release tarballs (default ONNX semantic + minimal lexical-only builds) at Phase 0 cutover so early Phase 1 testers avoid compiling Rust/ONNX from source."
kind: chore
status: accepted
milestone: M4
priority: high
rank: 8
effort: S
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-surfaces
tracks:
  - adr-0001
tags:
  - m4
  - release
  - ci
  - binaries
  - phase-0
---

# M4.x: Automated prebuilt `fes`/`fes2` GitHub Release binaries (macOS & Linux)

## Goal

Eliminate the `cargo install` Rust/ONNX source-compile barrier before Phase 1 external hallway testing of Seam and Touchstone Step 0 by shipping automated prebuilt `fes` + `fes2` release archives.

## Scope

- **Release workflow (`.github/workflows/release.yml` or `cargo-dist`):**
  - Trigger on version tags (`v*`) and manual workflow dispatch.
  - Build both `fes` and `fes2` release binaries across macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`) and Linux (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`).
  - Publish both default (ONNX semantic search enabled) and compact `--no-default-features` (lexical-only) archives alongside a `SHA256SUMS.txt` manifest (and provenance attestations where supported).
- **Smoke verification:**
  - Verify extracted archive binaries run `fes --version` and `fes lint` cleanly in CI before uploading release assets.

## Acceptance Criteria

- Tagged/dispatched release workflow produces verified `fes` + `fes2` archives for macOS (arm64/x64) and Linux (x64/arm64) in both semantic and lexical-only variants with `SHA256SUMS.txt`.
- Workflow passes YAML/action lint and smoke-checks extracted binaries before release publication.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` remain green.
