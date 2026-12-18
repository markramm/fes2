---
id: m4-unify-field-hash-and-typed-protocol-bindings
title: "M4: Unify canonical field hashing, index nested objects, type ProtocolBindings, and project durable claims into SQLite"
type: backlog_item
summary: "Converge anchor.rs and jcs.rs onto one canonical RFC 8785 JCS field hash, index declared nested object paths in sync_entry.rs, replace dead trait Protocol and untyped YAML maps with typed ProtocolBindings, and project durable claim state into SQLite during sync."
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 9
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-patch
  - fes2-protocols
  - fes2-index
  - fes2-engine
tracks:
  - adr-0001
  - adr-0002
  - adr-0008
tags:
  - m4
  - protocols
  - meta
  - index
  - wave-d
---

# M4: Unify canonical field hashing, index nested objects, type `ProtocolBindings`, and project durable claims into SQLite

## Goal

Clean up four structural split-brains across `fes2-model`, `fes2-patch`, `fes2-protocols`, and `fes2-index`:

1. **Single canonical field-hash engine:** Converge `crates/fes2-patch/src/anchor.rs` (currently Rust-sorted `blake3:`) and `crates/fes2-model/src/jcs.rs` (RFC 8785 JCS `sha256:`) onto one canonical RFC 8785 JCS representation for newly written `field:<name>` anchors (while continuing to verify historical `blake3:` records read-only for backwards compatibility, keeping all 15 `tests/conformance/meta/` vectors green).
2. **Index declared nested `object` scalar paths (`sync_entry.rs`):** Recursively project declared `object.properties` scalar/list leaves under dotted paths (e.g., `schedule.due_date`) into `idx_field_scalar` / `idx_field_list` during `sync` so `--where 'schedule.due_date>=2026-01-01'` works reliably instead of returning silent zeros.
3. **Replace dead `trait Protocol` with strongly-typed `ProtocolBindings`:** Delete the zero-implementer `pub trait Protocol` (`crates/fes2-protocols/src/lib.rs`) and parse `TypeSpec.protocols` into typed `ProtocolBindings` structs/enums in `fes2-model` at `kb.yaml` load time (also preparing cleanly for Pyrite ADR-0056 `protocols: [...]` + `slots:` compatibility and `each:` list-of-object bindings).
4. **Project durable claim state into SQLite during `sync_kb`:** Index active `.kb/meta/` `durable_claim` holder/expiry into SQLite during sync so `collect_queue` (`ops_queue.rs`, `ops_queue_durable.rs`) serves `queue ready` and `queue board` purely from SQLite without reading `.kb/meta/*.jsonl` files from disk per item.

## Acceptance Criteria

- Newly created `field:<name>` verifications and `meta_fields` split records share one canonical RFC 8785 JCS hash algorithm while legacy `blake3:` verifications still verify cleanly.
- `--where` filters on declared nested `object.properties` scalar/list fields match accurately via `idx_field_scalar`/`idx_field_list`.
- `TypeSpec.protocols` is parsed into typed `ProtocolBindings` at schema load time and dead `pub trait Protocol` is removed.
- `fes queue ready` / `fes queue board` read durable claim state from SQLite without per-entry `.kb/meta/` disk reads.
- All 15 ADR-0055 conformance vectors and workspace tests pass.
