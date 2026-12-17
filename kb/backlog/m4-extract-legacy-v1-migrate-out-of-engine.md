---
id: m4-extract-legacy-v1-migrate-out-of-engine
title: "Refactor: shrink in-tree migrate to declared meta extract/inline and move legacy v1 conversion out of fes2-engine"
type: backlog_item
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 11
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
---

# Refactor: shrink in-tree migrate to declared meta extract/inline and move legacy v1 conversion out of fes2-engine

## Why

As of 2026-12-17, `crates/fes2-engine/src/ops_migrate*.rs` spans **14 files and 6,650 LOC** — **22.4% of `fes2-engine`** (29,630 LOC) and **9.3% of the workspace `src/`** (71,852 LOC), plus **4,486 LOC** of migration/qualification tests (~11,500 LOC total):

- **3,524 LOC** (`schema`, `protocols`, `task`, `rels`, `types`, `yaml`, `transform`): v1 -> v2 schema synthesis, type renaming, task-priority coercion, and `links:`-to-top-level-relation rewriting.
- **1,214 LOC** (`logs`, `meta`, `sources`): hardcoded 18-key heuristic frontmatter stripping.
- **2,176 LOC** (`pin`, `links`, `io`, `ops_migrate`): one-time `--pin-ids`, `--qualify-cross-kb-links`, and bulk copy/diff utilities.

With native Format-1 in-place open (`cutover-format1-in-place-open-and-native-links`) and explicit `kb.yaml` `meta_fields:` sub-key extraction/inline (`cutover-migrate-copy-frontmatter-to-meta-and-keep-numeric-priority` + `meta-format-spec-and-conformance-vectors`), users no longer need a legacy v1 -> v2 rewrite engine just to open existing KBs in FeS2.

## Scope

- **Keep in `fes2-engine` (~600–800 LOC):** Only the clean, spec-driven `meta_fields:` extract and `inline` inverse operations backed by `fes2-patch`, `KbWriteLock`, atomic writes, RFC 8785 JCS `sha256:` `value_hash`, and `tests/conformance/meta/{convert,inline}/`.
- **Move out of `fes2-engine`:** Extract or retire the legacy v1->v2 schema/type/task/links rewriters, hardcoded 18-key strippers, and one-off corpus helpers (`--pin-ids`, `--qualify-cross-kb-links`, corpus schema proposer) into an out-of-tree script or separate helper crate/tool (calling `fes` CLI or importing `fes2-patch` for line-preserving edits).
- **Clean up CLI/docs/tests:** Update `docs/` and CLI help once legacy `fes migrate` flags are superseded or relocated (following any required deprecation notice if public flags are retired).

## Acceptance criteria

- `crates/fes2-engine/src/` drops by ~5,000+ LOC of legacy v1 conversion heuristics while keeping all ADR-0055 `tests/conformance/meta/{filename,parse,rebuild,convert,inline}/` vectors green in CI.
- Any retained one-off legacy cleanup utilities (`pin-ids`, `qualify-cross-kb-links`, corpus `meta_fields` proposer) live outside `fes2-engine` (standalone script or separate helper crate) without shipping in the core engine binary.
- `fes` still opens Format-1 and schema-less KBs in place with zero migration step required.
