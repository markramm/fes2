---
id: m4-public-readme-contributor-setup-and-ecosystem-docs
title: "M4: Public README, contributor setup, Pyrite attribution, Proviso & authz docs"
type: backlog_item
summary: Polish README.md and contributor onboarding; credit Pyrite as inspiration; document Proviso integration and baked-in collection authorization architecture.
effort: S
kind: docs
milestone: M4
priority: high
rank: 8
status: proposed
touches:
  - fes2-model
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0008
  - adr-0009
  - adr-0010
tags:
  - m4
  - docs
  - readme
  - contributors
  - proviso
subtask_of: m4-api-ui-readiness-and-public-launch
---

# M4: Public README, contributor setup, Pyrite attribution, Proviso & authz docs

## Goal

Make the repository approachable, well-documented, and ready for external users and contributors by pairing a crisp public `README.md` and contributor workflow with clear architectural guides on Pyrite's inspiration, Proviso integration, and baked-in authorization.

## Scope

- **Public `README.md` & Quickstart:** Clear project positioning, installation, 5-minute walkthrough (init, create, query, queue, MCP), design philosophy, and explicit acknowledgment + link to **Pyrite** as design inspiration.
- **Contributor Onboarding (`CONTRIBUTING.md` & repo setup):** Document workspace layout, 6-crate DAG (`[[adr-0006]]`), build/test/`scripts/check-code-health` commands, ADR process, issue/PR templates, and good-first-issue labels/conventions.
- **Ecosystem Architecture Guides (`docs/` & main FeS2 website):**
  - **Agent & Client Integration Guides:** Dedicated copy-pasteable setup and workflow guides on the main FeS2 website and `docs/` for **Claude Code**, **Claude Desktop**, **Antigravity CLI (`agy`) & IDE**, **OpenAI Codex**, **Cursor**, and **Pi** (CLI-first `bash` + `SKILL.md` + `fes skill install --target pi` with zero MCP overhead), explaining when to use CLI-first vs. 15-tool MCP vs. hybrid workflows.
  - **Proviso Integration Guide:** Explain how Proviso feeds verified provenance, manifest archives, and layered artifacts (`[[adr-0008]]`, `[[adr-0009]]`) into `fes2` KBs and `.kb/meta/` journals.
  - **Authorization-First Design Guide:** Document how `ReadScope`, `Authorizer` seams, collection-level ACLs, scoped tokens, and trust-domain boundaries (`[[adr-0010]]`, `[[authz-collection-acls-scoped-tokens-and-retention]]`) are baked in from the engine core upward so external UIs and multi-agent daemons can rely on enforced isolation.

## Acceptance Criteria

- A new contributor can clone the repository, build and run health/test checks, understand Pyrite's lineage, understand how Proviso and collection authorization fit together, and file a compliant PR using only `README.md`, `CONTRIBUTING.md`, and `docs/`.
- All cross-references, CLI flags, and file paths in public docs pass verification against the current binary and `fes lint`.

## Positioning & Narrative Notes

- **Lineage & relationship to Pyrite:** FeS2 (iron pyrite — Pyrite distilled to its elemental core) is a clean-sheet rethink from first principles inspired by Pyrite. Pyrite continues as a living project and absorbs key learnings back; FeS2 explores a headless single-binary architecture built around lessons from running multi-agent KBs in practice.
- **Lead with the four proven core bets:** (1) plain Markdown + YAML in Git with a strict byte-preserving CAS patcher and disposable SQLite index, (2) declarative compiled protocols in `kb.yaml` replacing bespoke plugin sprawl, (3) fast agent-native ergonomics (`<5ms` non-semantic CLI, lazy local hybrid semantic search, static 15-tool MCP surface, role-profiled `orient`, WAL task leases, path-scoped commits), and (4) headless engine architecture supporting external UIs, static sites, and IDE tooling.
- **Self-hosted software development proof point:** Highlight that FeS2 already coordinates its own multi-agent development inside `kb/` (ADRs, backlog, component docs, conventions, queue coordination, and `fes lint` gates) — and that inspecting Pyrite's own self-hosted design/history KB is what made this clean-sheet rethink possible.
- **Honest framing for experimental features:** Present `.kb/meta/*.jsonl` sidecar journals and the hash-anchored epistemic ledger explicitly as an early architectural hypothesis entering real-world daily-use validation rather than claiming them as battle-tested yet.
