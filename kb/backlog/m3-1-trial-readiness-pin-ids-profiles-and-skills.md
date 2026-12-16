---
id: m3-1-trial-readiness-pin-ids-profiles-and-skills
title: "M3.1: Trial readiness — --pin-ids migration, editorial/research profiles, and bundled skills/MCP setup"
type: backlog_item
summary: "Add fes migrate --pin-ids (--dry-run diff), editorial/research orient_profiles + drafts pass-log parity, bundled fes skill install / mcp-setup parity, and documented shadow-trial workflow."
effort: S
kind: feature
milestone: M3
priority: high
rank: 4
status: in_progress
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0005
tags:
  - m3
  - trial-readiness
  - migration
  - skills
---

# M3.1: Trial readiness — `--pin-ids` migration, editorial/research profiles, and bundled skills/MCP setup

## Goal

Bring `fes2` to daily-driver trial readiness for core personal KB workflows (research + editorial) ahead of semantic search and full production cutover, while keeping `m2b-4`, `m2b-5`, and `m2b-6` active on the roadmap.

## Scope

- Implement `fes migrate --pin-ids` (with `--dry-run` unified diff preview) to preserve stable entry IDs and prevent wikilink churn when migrating legacy KBs.
- Support and verify editorial & research `orient_profiles` (`editorial-reviser`, `editorial-fact-checker`, `research-worker`) plus `drafts` pass-log parity against sample/real editorial and research KBs.
- Deliver bundled `fes skill install` and `fes mcp-setup` parity replacing legacy Python wrappers so local agent harnesses discover and invoke `fes` directly.
- Document and verify a local shadow-trial setup (`PATH` + `~/.config/fes2/config.toml` pointing at user KBs) with a zero-regression smoke checklist.

## Acceptance Criteria

- `fes migrate --pin-ids --dry-run` prints deterministic unified diffs and `--pin-ids` preserves existing IDs with zero broken wikilinks or schema errors on re-lint.
- `fes orient` supports `editorial-reviser`, `editorial-fact-checker`, and `research-worker` profiles and verifies `drafts` pass-log workflows with integration tests.
- `fes skill install` and `fes mcp-setup` emit valid agent skill and MCP configs pointing at `fes` (zero legacy Python wrapper references), verified by automated tests.
- Shadow-trial runbook (`PATH` + `~/.config/fes2/config.toml`) is documented and verified end-to-end; `clippy`, `cargo test --workspace`, `check-code-health`, and `fes lint` are green.
