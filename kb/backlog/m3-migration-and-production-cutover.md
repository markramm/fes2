---
id: m3-migration-and-production-cutover
title: "M3: fes2 migrate, frontmatter log extraction, winning hybrid search, and production cutover"
type: backlog_item
kind: milestone
status: planned
milestone: M3
priority: high
effort: L
blocked_by:
  - m2-core-protocols-queues-and-daemon
  - spike-search-backend-benchmark
  - m3-3-rich-orient-profiles-sources-and-cold-copy
  - m3-5-registry-cli-and-daily-ux-ergonomics
  - m3-6-hybrid-semantic-search-integration
  - m3-ignore-globs-and-migrate-type-normalization
  - m3-qualify-cross-kb-wikilinks-and-lint-triage
  - m3-unreadable-kb-resilience-and-cache-path-parity
  - m3-import-v1-registry-config
tracks:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - milestone
  - migration
  - production
rank: 15
---

# M3: `fes2 migrate`, frontmatter log extraction, hybrid search, and production cutover

## Goal

Migrate existing Pyrite v1 production knowledge bases (17+ KBs), skill wrappers, and external operator UIs cleanly onto **FeS2** (`fes2` / `fes`) with zero data loss, verified diff safety, and hallway-tested agent ergonomics.

## Scope

### Already Shipped on `main` (Wave 2 + Coercion Polish)

- Native Rust `fes migrate` converting Pyrite v1 `kb.yaml` files, extracting frontmatter claim/source/log arrays into `.kb/meta/<encoded-id>.jsonl`, synthesizing v2 types/relations, coercing mixed scalar/list/text values with refreshed verification hashes (verified at `0` `schema_validation` errors across 7,863 `sample-research-kb` entries), and supporting `--dry-run`, `--out`, `--in-place`, and `--max-entries`.

### Active Unblocked Subtasks

- [[m3-1-trial-readiness-pin-ids-profiles-and-skills]]: *(Done)* `--pin-ids` diff migration, editorial/research `orient_profiles` + `drafts` pass-log verification, bundled `fes skill install` / `fes mcp-setup` parity, and shadow-trial setup.
- [[m3-2-conditional-state-rules-nested-schema-and-dedupe]]: *(Done)* Conditional per-state field rules (`state_requirements`), nested object sub-schemas, and atomic open-entry dedupe keys.
- [[m3-3-rich-orient-profiles-sources-and-cold-copy]]: Field interpolation (`{parent}`), `siblings`/`hubs`/`file` section sources, `--cold-copy` blind-review mode, and word-capped `meta_tail`.
- [[m3-4-queue-workflow-verbs-park-retest-and-asks]]: *(Done)* Remaining queue verbs (`pull-next`, `check-ready`, `submit`, `review`, `review-queue`, `oldest`, `park`/`retest-due`, `asks`, `absorb`) plus structured transition history.
- [[m3-5-registry-cli-and-daily-ux-ergonomics]]: Atomic CLI registry (`kb list|add|remove|discover`, `library trust`), `--sort mtime`, `tags`/`timeline`/`link` shortcuts, `--format markdown`, and software template parity.
- [[m3-ignore-globs-and-migrate-type-normalization]]: Declarative `kb.yaml` `ignore_globs` across `sync`/`lint`/`orient`/`migrate` plus `fes migrate --normalize-types` / `--type-map`.
- [[m3-qualify-cross-kb-wikilinks-and-lint-triage]]: Opt-in `fes migrate --qualify-cross-kb-links` plus per-KB `broken_link` rollups and `unqualified_cross_kb` classification in `fes lint`.
- [[m3-unreadable-kb-resilience-and-cache-path-parity]]: Per-KB graceful degradation (`unreadable_kbs`), explicit `--from-index` read fallback, and `docs/shadow-trial.md` cache-path parity.
- [[m3-import-v1-registry-config]]: *(Blocked by [[m3-5-registry-cli-and-daily-ux-ergonomics]])* Atomic `fes kb import-v1 <config.yaml>` multi-KB registry converter.
- [[m3-6-hybrid-semantic-search-integration]]: *(Planned behind [[spike-search-backend-benchmark]])* Winning semantic/hybrid search & rerank leg (`--mode semantic|hybrid`).

### Remaining M3 Work

1. **`fes2 migrate` Parity Gaps (`[[adr-0001]]`, `[[adr-0002]]`)**
   - `--pin-ids`: Pin missing `id:` lines on legacy files under `--dry-run` unified diff preview.
   - Verify 100% editorial pass-log preservation and `orient` profile rendering (`editorial-reviser`, `editorial-fact-checker`) on migrated `drafts`.
2. **Winning Semantic / Rerank Search Leg (`[[adr-0004]]`)**
   - Integrate the winner of `[[spike-search-backend-benchmark]]` behind lazy initialization, Cargo feature flags, and whole-entry passage chunking.
3. **Agent Skill & External UI Cutover (`[[adr-0005]]`)**
   - Replace legacy Python CLI wrappers (`kb`, `orient.py`, `backlog.py`) in agent skills with direct `fes2` CLI commands and declarative `orient_profiles`.
   - Switch external operator UIs from raw disk byte-scanning and 1s-per-write Python CLI calls to `fes2 query` / `fes2 patch` / `/api/v2/events` SSE while keeping external GitHub/CI/Proviso-gate readers intact.

## Acceptance Criteria

- Side-by-side shadow run on operator queue summaries and conductor state checks produces 100% matching item sets against the pre-cutover baseline in `<100ms`.
- Every extracted draft in `drafts` preserves 100% of its historical pass-log entries in `.kb/meta/<encoded-id>.jsonl` and renders equivalent role-scoped output in `fes2 orient editorial-reviser <piece>` and `fes2 orient editorial-fact-checker <piece>`.
- Zero-coaching M3 Hallway Agent Test runs both a research-ticket turn and an editorial-pass turn against migrated scratch copies and logs subject-redacted feedback under `fes2/feedback/`.
