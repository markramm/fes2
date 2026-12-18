---
id: m4-yaml-parser-serde-saphyr-cutover
title: "M4: Complete serde-saphyr YAML cutover, unify O_NOFOLLOW helper, and audit unimplemented wire stubs"
type: backlog_item
summary: "Replace deprecated serde_yaml (unsafe-libyaml C dependency) and dual yaml-rust2 stack with one pure-Rust YAML parser, share a single safe-open/O_NOFOLLOW helper across crates, and reconcile premature unimplemented StorageKind/RetentionPolicy wire stubs."
effort: M
kind: refactor
milestone: M4
priority: high
rank: 25
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0006
  - adr-0010
tags:
  - m4
  - security
  - yaml
  - architecture
  - neon-review
---

# M4: Complete `serde-saphyr` YAML cutover, unify `O_NOFOLLOW` helper, and audit unimplemented wire stubs

## Goal

Close three architectural hygiene gaps surfaced in the Neon cold review of the FeS2 workspace:

1. **Single pure-Rust YAML parser (`serde-saphyr` Phase 2 cutover):** Replace deprecated `serde_yaml 0.9` (which pulls in the unmaintained `unsafe-libyaml` C crate) and collapse the split between `serde_yaml` and `yaml-rust2` onto one pure-Rust YAML stack across `fes2-model`, `fes2-patch`, `fes2-engine`, and `fes2-surfaces`. Where `serde_yaml::Value` passthrough maps remain in model structs, narrow them to typed structs or `serde_json::Value` so no YAML parser types leak across crate boundaries.
2. **Unified symlink-safe file open (`O_NOFOLLOW`) helper:** Consolidate the separate symlink-refusal / `O_NOFOLLOW` implementations across `fes2-engine`, `fes2-index`, and `fes2-surfaces` (e.g., `daemon_http_assets_fs.rs`, `cli_edit.rs`, and engine writers) into a single audited helper so every disk read/write path shares identical symlink and TOCTOU guarantees.
3. **Wire-stub honesty audit:** Reconcile `StorageKind::{Sqlite, LogStream}` and `RetentionPolicy::TtlDays` on `kb.yaml` / `schema.json` — either complete `m2b-5-collection-store-backends` + `authz-collection-acls-scoped-tokens-and-retention` before `v0.1.0`, or gate/mark unimplemented enum variants cleanly so users and external SDKs cannot configure options that always return `UNSUPPORTED`.

## Acceptance Criteria

- Zero `serde_yaml` or `unsafe-libyaml` dependencies remain in `Cargo.lock`, with `cargo tree` confirming one pure-Rust YAML stack.
- Every crate uses one shared `O_NOFOLLOW` / canonical-root file-open helper for KB files, `.kb/meta/` sidecars, assets, and `fes edit`.
- `schema.json` and `kb.yaml` reference docs match only implemented or explicitly gated storage/retention variants, with zero silent no-ops.
- All 15 ADR-0055 conformance vectors, protected pins, and workspace tests pass.
