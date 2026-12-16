---
id: m3-qualify-cross-kb-wikilinks-and-lint-triage
title: "M3.x: Qualify unambiguous bare cross-KB wikilinks in migrate and classify them in lint"
type: backlog_item
summary: "Add an opt-in --qualify-cross-kb-links pass in fes migrate for bare wikilinks that resolve uniquely in another library KB, plus per-KB broken-link rollups and unqualified_cross_kb classification in fes lint."
kind: feature
status: accepted
milestone: M3
priority: high
effort: M
rank: 11
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0003
  - adr-0007
touches:
  - fes2-patch
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - migrate
  - links
  - lint
  - multi-kb
---

# M3.x: Qualify unambiguous bare cross-KB wikilinks in migrate and classify them in lint

## Goal

In legacy multi-KB corpora, many entries contain bare `[[slug]]` wikilinks whose targets live in a sibling KB rather than the source KB. While `[[m3-migrate-cross-kb-wikilinks-and-crlf]]` preserves already-prefixed `[[kb:id]]` links, cutover also needs a safe, opt-in way to qualify unambiguous bare cross-KB wikilinks and prevent `fes lint` from conflating cross-KB naming drift with truly missing targets.

## Scope

- **Opt-in `fes migrate --qualify-cross-kb-links` (`fes2-patch`, `fes2-engine`, `fes2-surfaces`):**
  - Scan bare `[[slug]]` wikilinks whose target ID is absent from the source KB across the active library.
  - When `slug` resolves to a unique entry ID in exactly one sibling KB in the library, rewrite `[[slug]]` to `[[target-kb:slug]]` via byte-preserving `fes2-patch` (with `--dry-run` unified diff preview).
  - Leave ambiguous targets (matching multiple KBs) and truly missing targets untouched, reporting counts and details in the migration summary.
- **Structured `fes lint --rule broken_link` triage & rollup (`fes2-index`, `fes2-engine`, `fes2-surfaces`):**
  - Add per-KB summary counts (`--summary` flag and structured envelope rollup) so large multi-KB runs do not require external aggregation or hit truncation blind spots.
  - Classify broken-link findings into distinct categories: `missing` (absent across the library), `unqualified_cross_kb` (unique candidate `target_kb` exists), and `ambiguous_cross_kb` (multiple candidate KBs exist).

## Acceptance Criteria

- `fes migrate --qualify-cross-kb-links` supports `--dry-run` and `--in-place` / `--out`, preserves untouched bytes, leaves ambiguous/missing links untouched, and passes round-trip idempotency tests in `crates/fes2-engine/tests/`.
- `fes lint --rule broken_link` reports per-KB summary rollups and distinguishes `missing`, `unqualified_cross_kb`, and `ambiguous_cross_kb` targets in both JSON and text output.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
