---
id: m1-storage-patcher-and-core-cli
title: "M1: Core storage, strict-CAS patcher, FTS5/facet index, and foundational CLI"
type: backlog_item
kind: milestone
status: accepted
milestone: M1
priority: critical
effort: L
tracks:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - milestone
  - storage
  - cli
  - search
---

# M1: Core storage, strict-CAS patcher, FTS5/facet index, and foundational CLI

## Goal

Deliver a sub-5ms single-binary `fes2` (and `fes` alias) CLI over the 6-crate workspace (`[[adr-0006]]`) that validates `kb.yaml` v2 schemas, surgically patches `.md` entries and `.kb/meta/` ledgers, keeps an always-fresh SQLite FTS5 + dynamic-facet index, and dogfoods cleanly on `fes2-kb` itself.

## Scope (Slimmed per Cold-Read Audit)

1. **Workspace Guardrails & Test Harness (`[[adr-0006]]`)**
   - Scaffold the workspace crates, Clippy denials, 600-line file check, `scripts/test-changed`, `scripts/verify-red`, `TestWorld` builder, and `cargo nextest` Small/Medium/Large profiles.
2. **Library Config, `$XDG_CACHE_HOME` Index & Path Containment (`[[adr-0003]]`)**
   - Named operator library profiles (`~/.config/fes2/config.toml`), `.fes2-library.toml` walk-up with `trusted_library_files` containment check, compile-time `KbHandle`, and `library` echoed in all responses.
3. **`kb.yaml` v2 Schema Engine (`[[adr-0002]]`)**
   - Universal base fields (`id`, `title`, `type`, `summary`, `tags`, `aliases`), 1:1 `relations`, `types`, `fields` (including double-quoted `sequence` allocation + `id_template`), `default_path`/`enforce_path`, directed `state_machine` transitions (`reason_required`), `context` folder annotations, and `protocols` slot-binding validation.
4. **Byte-Preserving Patch Writer & `.kb/meta/` Ledger (`[[adr-0001]]`)**
   - Per-KB `flock` + whole-file `blake3` `content_hash` CAS (`CONFLICT` on mismatch; `UNSAFE_YAML_CONSTRUCT` refusal on anchors/flow-roots), surgical `set`/`append`/`remove`/`unset` + body heading/block edits, safe YAML 1.1+1.2 scalar quoting, `--dry-run` unified diffs, and `.kb/meta/<encoded-id>.jsonl` with `field`, `block`, `heading`, and `quote` staleness hashes.
5. **Synchronized SQLite WAL Derived Index (`[[adr-0001]]`, `[[adr-0004]]`)**
   - `blake3(kb.yaml)` schema stamp, `FTS5` lexical search, dynamic `idx_field_scalar`/`idx_field_list` facets, heading/`^block-id`/line-span map, `ref` + `[[wikilink]]` graph (`resolved` flag), and per-file `(mtime_ns, size, inode)` stat-delta sync (never directory-`mtime` short-circuited).
6. **Foundational CLI Verbs & Agent UX Validation (`[[adr-0003]]`, `[[adr-0005]]`)**
   - `init --template <software|research|task|empty>`, `orient` (library/KB mode), `query` (lexical + facets + `group_by` + exact `total` + epistemic `match`/`searched`/`not_searched`), `get`, `section`, `neighbors`, `create`, `patch` (`link`/`unlink` over `ref`/`ref_list`), `move`, `delete`, `meta`, `lint`, `feedback`, `sync`, and `health`.
   - Pre-freeze Agent User Interview on CLI flags/JSON envelopes + M1 Zero-Coaching Hallway Agent Test dogfooding `fes2` on `fes2-kb`.
   - *(Deferred to M2 per cold read: `fes2 commit`, compiled Protocol projections, WAL queue leases, `serve`, and `mcp`.)*

## Acceptance Criteria

- `fes2 lint` passes with zero errors or warnings on `fes2-kb` itself.
- `proptest` patch and rebuild-equivalence suites (`[[val-patch-and-rebuild-oracles]]`) pass across 1,000+ randomized cases, and `[[val-clippy-and-size-budgets]]` + `[[val-red-first-and-prepush-suite]]` complete in `<5s`.
- Zero-coaching M1 Hallway Agent Test completes an end-to-end ticket workflow on a scratch KB and logs its friction report under `fes2/feedback/`.
