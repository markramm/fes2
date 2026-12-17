---
id: m4-executable-docs-runner-and-user-kb-compat-corpus
title: "M4: Executable documentation test runner and permanent user-KB compatibility corpus"
type: backlog_item
summary: "Run fenced CLI blocks across README, quickstarts, and patch/upgrade guides top-to-bottom in isolated temp HOME during CI, and pin a permanent real-world user-KB compatibility fixture corpus."
effort: M
kind: feature
milestone: M4
priority: high
rank: 9
status: accepted
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-patch
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0006
tags:
  - m4
  - docs
  - testing
  - quality
---

# M4: Executable documentation test runner and permanent user-KB compatibility corpus

## Goal

Prevent documentation drift and upgrade regressions by executing user-facing CLI guides as automated tests in CI and pinning a permanent compatibility corpus of hand-authored and legacy-version KB shapes.

## Scope

- **Executable Markdown doc runner (`scripts/` + CI):**
  - Execute fenced CLI blocks in `README.md`, quickstarts, `docs/how-fes2-edits-your-files.md`, and upgrade guides top-to-bottom inside an isolated temporary `HOME`/`XDG_*` workspace.
  - Support strict phrase/exit-code/JSON-key assertions (`expect-exit`, exact `expect-text`, `output-keys`) so stale flags or broken examples fail CI immediately.
- **Permanent user-KB compatibility corpus (`tests/fixtures/user-kbs/`):**
  - Pin hand-authored and prior-version KB fixtures covering UTF-8 BOM, CRLF endings, YAML 1.1 scalars (`yes`/`no`/`on`/`off`), id-less Markdown notes, inline comments, nested metadata, and legacy schemas.
  - Exercise `sync`, `query`, `get`, `patch`, `lint`, and `migrate` against the corpus on every release.

## Acceptance Criteria

- CI runs the executable doc runner against all marked documentation guides in an isolated temp `HOME` with zero host state mutation.
- The `tests/fixtures/user-kbs/` compatibility corpus runs end-to-end as part of the workspace test suite.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
