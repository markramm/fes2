---
id: proviso-verify-from-proviso-and-tier-guard
title: "Add fes meta verify --from-proviso with conservative primary-source tiering and pipefail docs"
type: backlog_item
summary: "Implement ADR-0008 §4 Hit -> verification handshake via fes meta verify --from-proviso, preserving source_hash/layer_hash/as_of/verbatim_text_layer while refusing OCR misses, blockers, and unconfirmed auto-tiering."
effort: S
kind: feature
milestone: M2
priority: medium
rank: 11
status: proposed
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0008
  - adr-0009
tags:
  - m2b
  - proviso
  - epistemics
  - cli
---

# Add `fes meta verify --from-proviso` with conservative primary-source tiering and `pipefail` docs

## Goal

Complete the `Hit` half of the `[[adr-0008]]` §4 Proviso evidence handshake by supporting `fes meta verify <id> --from-proviso <PATH|->` alongside `fes meta sweep --from-proviso`.

## Context

Currently `--from-proviso` only exists on `fes meta sweep`, where a Proviso `Hit` maps to a `corroborates` sweep (`supported`, not `verified`), while `fes meta verify` requires manually transcribing `--source`, `--source-hash`, `--layer-hash`, `--locator`, and `--as-of`. At the same time, Proviso `extract` works on arbitrary URLs/files and OCR misses return `Hit` with `grep_matched: false` and `provenance.verbatim_text_layer: false`, so FeS2 must never blindly auto-promote arbitrary `extract` hits to `source_tier: 1A`.

## Scope

- Add `--from-proviso <PATH|->` to `MetaSubcommand::Verify` (`crates/fes2-surfaces/src/cli_meta_args.rs`, `cli_meta_convert.rs`, and `proviso.rs`):
  - Accept Proviso `Hit` payloads from single-source searches (`results[0].url`, `results[0].meta.record_id` -> `proviso:record:<id>`) and `extract` (`target`, `raw_sha256` -> `sha256:<hex>`, `archived.extracted.sha256` -> `layer_hash`, `matches[0]` page/offset -> `source_locator`, `provenance.verbatim_text_layer`).
  - Derive `as_of` automatically from `now - coverage.cache_age_s` (or current UTC date when `cache_age_s` is null) unless `--as-of` is explicitly passed.
  - Refuse `VerifiedAbsence`, `AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`, and `extract` OCR grep misses (`grep_matched == false`) with clear error messages and suggestions (`fes meta sweep` or `fes meta log --kind work-log`).
  - Enforce conservative tier policy: require explicit `--source-tier 1A|1B|2` (or default to `1B` only for structured authoritative system-of-record searches if declared by policy, never auto-promoting `web`/`news`/`gdelt` or arbitrary `extract` URLs to `1A`), and record `verbatim_text_layer` loudly in `MetaRecord.data`.
- Document safe shell capture idioms for Proviso's non-zero `10`/`11` exit codes under `set -o pipefail` in CLI `--help` and `crates/fes2-surfaces/src/setup_skill.rs`.

## Acceptance Criteria

- `fes meta verify <id> --from-proviso <file|-> --source-tier 1A --note "..."` populates `source_ref`, `source_hash`, `layer_hash`, `source_locator`, `as_of`, and `verbatim_text_layer` deterministically from real Proviso `Hit` JSON payloads.
- `AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`, `VerifiedAbsence`, and `extract` OCR misses (`grep_matched: false`) are refused on `fes meta verify --from-proviso`.
- Arbitrary `extract` URLs and Tier 2/3 discovery sources (`web`, `news`, `gdelt`) cannot silently self-promote to `source_tier: 1A` without explicit caller confirmation.
- Integration tests in `fes2-surfaces` cover `Hit` search, `Hit` extract (native + OCR), and negative/blocker refusals.
