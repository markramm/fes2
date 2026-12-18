---
id: m3-upstream-cli-artifact-nonkb-and-subday-fixes
title: "M3.x: Fix Proviso ingest hints & text-layer capture, non-KB lint stall, sub-day --since date handling, and library trust onboarding UX"
type: backlog_item
summary: "Fix five real-world upstream CLI friction points reported by ecosystem consumers: accurate archive-root hints, fast-fail/safe-ignore on non-KB directories during lint, Proviso extracted text + verbatim_text_layer ingest, date-only YYYY-MM-DD handling under sub-day --since windows, and smoother .fes2-library.toml trust onboarding without weakening LIBRARY_TRUST_VIOLATION."
effort: M
kind: bug
milestone: M3
priority: high
rank: 25
status: accepted
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0010
tags:
  - m3
  - cli
  - artifacts
  - proviso
  - ux
---

# M3.x: Fix Proviso ingest hints & text-layer capture, non-KB lint stall, sub-day `--since` date handling, and library trust onboarding UX

## Goal

Resolve five concrete upstream CLI/engine friction issues surfaced during ecosystem tool integration (`lodestone`, Proviso capture ingest, and standalone CLI usage):

1. **Contradictory Proviso archive-root hint:** `ops_artifact_proviso.rs` suggests declaring external archive roots in `.fes2-library.toml or kb.yaml` using YAML syntax, even though external archive roots in `kb.yaml` are intentionally rejected with `LIBRARY_TRUST_VIOLATION`. Update the suggestion to emit valid TOML `[archives.<name>]` syntax in a trusted `.fes2-library.toml` (with the `fes library trust` hint) and clarify that `kb.yaml` archive roots must stay inside the KB root.
2. **Non-KB `fes lint` stall:** Running `fes lint` in a non-KB directory containing generic markdown (e.g., a code repo with `README.md` and `target/` / `node_modules/` / `.venv/`) falls back to schema-less KB discovery and walks giant build/dependency trees (~15s+ stall). Default schema-less ignores must skip standard non-KB build/dependency trees (`target`, `node_modules`, `.venv`, `venv`, `dist`, `build`, `__pycache__`, `.git`, `.hg`) and fail fast when no real KB is present or when an explicit non-KB directory has no KB markers.
3. **`fes artifact ingest --from-proviso` missing `text` + `verbatim_text_layer`:** Support Proviso payloads that carry extracted text layers under `archived.text` / `archived.extracted_text` / `layers[].kind == "text"` / inline extracted `text` + `verbatim_text_layer` (preserving `verbatim_text_layer` metadata faithfully on ingested layer records).
4. **Date-only `YYYY-MM-DD` matching sub-day relative `--since` windows:** Prevent date-only frontmatter fields (`YYYY-MM-DD`, which lack time-of-day precision and deserialize as `00:00:00Z`) from falsely matching sub-day relative windows like `--since 15m` / `--since 1h` right after UTC midnight (e.g., fall back to file `mtime` or exclude date-only midnight timestamps from sub-day relative `--since` matches while preserving day/date-range `--since YYYY-MM-DD` semantics).
5. **`.fes2-library.toml` trust onboarding UX:** Preserve the `LIBRARY_TRUST_VIOLATION` security boundary for untrusted external KB/archive paths while smoothing onboarding (never block commands when `.fes2-library.toml` only references in-tree relative paths, ensure `fes library trust` and `fes library which` always work cleanly on untrusted libraries, and surface an exact copy-paste `fes library trust <path>` command in the error suggestion).

## Acceptance Criteria

- `fes artifact ingest --from-proviso` error suggestion shows valid TOML `[archives.<name>]` syntax for `.fes2-library.toml` and no longer tells users to put external archive paths in `kb.yaml`.
- `fes lint` fails fast (or skips build trees without stalling) in non-KB code repositories.
- `fes artifact ingest --from-proviso` ingests `text` / `archived.text` + `verbatim_text_layer` layers cleanly and preserves `verbatim_text_layer`.
- Sub-day relative `--since` queries (e.g. `--since 15m`) do not spuriously match untouched entries that only have a date-only `YYYY-MM-DD` field matching UTC midnight.
- Untrusted `.fes2-library.toml` onboarding keeps all `LIBRARY_TRUST_VIOLATION` security pins intact while giving an exact remediation command and allowing `fes library trust` / `fes library which` and pure in-tree libraries to work smoothly.
- Covered by unit and CLI integration tests across `fes2-engine` and `fes2-surfaces`.
