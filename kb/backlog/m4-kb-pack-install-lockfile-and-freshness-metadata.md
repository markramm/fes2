---
id: m4-kb-pack-install-lockfile-and-freshness-metadata
title: "M4: Git-native KB pack CLI (fes kb install/update/verify), .fes2-library.lock, and pack freshness/trust metadata"
type: backlog_item
summary: "Add fes kb install|update|verify to mount curated read-only Git KBs with commit/tree lockfile pinning (.fes2-library.lock), and surface optional pack freshness (covers_version, stale) and trust_tier provenance in API responses."
effort: M
kind: feature
milestone: M5
priority: medium
rank: 5
status: proposed
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0010
tags:
  - m4
  - kb-library
  - cli
  - security
  - registry
blocked_by:
  - m3-image-embed-lint-fix-and-mount-read-only
---

# M4: Git-native KB pack CLI (`fes kb install/update/verify`), `.fes2-library.lock`, and freshness/trust metadata

## Goal

Make mounting curated community/reference KBs (methodologies, framework docs, and awesome-list directories) one-command, version-pinned, offline-capable, and defense-in-depth safe for humans and coding agents.

## Scope

- **KB pack lifecycle CLI (`fes2-engine`, `fes2-surfaces`):**
  - Add `fes kb install <git-url>[@<tag|sha>]`, `fes kb update [<name>]`, and `fes kb verify` writing `read_only = true` mounts in `.fes2-library.toml` and pinning exact `{ url, ref, commit_sha, tree_hash }` in `.fes2-library.lock`.
  - Reject executable hooks/scripts inside mounted reference packs and keep all pack mutations strictly local-admin gated.
- **Pack freshness & trust provenance (`fes2-model`, `fes2-engine`):**
  - Support optional `pack:` metadata block in `kb.yaml` (`covers_version`, `last_verified`, `freshness_days`) and surface `trust_tier: local | external_read_only` plus computed `stale: bool` indicators in `kb list`, `health`, `orient`, and `query` JSON responses so agents and UIs flag drifted framework docs automatically.

## Acceptance Criteria

- `fes kb install` clones/pins a read-only KB pack, records `.fes2-library.lock`, and `fes kb verify` detects tampering or drift cleanly.
- `query` / `orient` / `kb list` surface `trust_tier` and pack staleness cleanly without breaking existing wire contracts.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
