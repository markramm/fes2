---
id: m2b-6-remote-daemon-client-and-retention-lint
title: "M2b-6: Shared-server FES2_URL/--remote client mode and durable-to-ephemeral lint invariant"
type: backlog_item
summary: "Add authenticated FES2_URL/--remote CLI client routing against fes2 serve with per-KB Principal scopes, plus the fes lint rule prohibiting permanent KBs from depending on ttl ephemeral collections."
blocked_by:
  - m2b-5-collection-store-backends
  - m4-daemon-http-server-and-crate-submodule-reorg
effort: S
kind: feature
milestone: M5
priority: medium
rank: 6
status: deferred
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0009
  - adr-0010
tags:
  - m2b
  - daemon
  - remote
  - retention
---

# M2b-6: Shared-server FES2_URL/--remote client mode and durable-to-ephemeral lint invariant

## Decision (2026-12-22)

Deferred. It stays in M5 and is blocked by [[m4-daemon-http-server-and-crate-submodule-reorg]], which is deferred too.

## Goal

Enable remote CLI access to shared `fes2 serve` daemons via `FES2_URL` / `--remote` with per-KB `Principal` scopes and enforce the durable-to-ephemeral `depends_on` invariant in `fes lint` ([[adr-0009]], [[adr-0010]]).

## Scope

- Add `--remote <URL>` / `FES2_URL` HTTP/TLS/Tailscale transport to CLI client routing using Bearer token auth and remote `Principal` scoping.
- Expose clear connection/auth error codes and prevent silent local fallback when `--remote` / `FES2_URL` is explicitly configured.
- Enforce the `fes lint` rule flagging any `depends_on` edge from a `permanent` collection into a `ttl` ephemeral collection.

## Acceptance Criteria

- `fes --remote ...` executes reads, writes, queue actions, and `lint` against a shared `fes2 serve` instance honoring per-KB principal scopes, and `fes lint` catches durable->ephemeral `depends_on` edges.
