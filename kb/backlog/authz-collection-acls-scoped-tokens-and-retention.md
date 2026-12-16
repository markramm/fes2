---
id: authz-collection-acls-scoped-tokens-and-retention
title: "Authz & Retention: Collection ACLs, verb-scoped tokens, cross-collection leak tests, and ephemeral TTL GC"
type: backlog_item
summary: "Implements the full ADR-0010 authorization and retention story on top of the M2b ReadScope/Authorizer seams: declarative policy config, scoped agent/user tokens, cross-collection leak-oracle tests, ephemeral TTL GC, and hard trust-domain index isolation."
blocked_by:
  - m2b-protocols-query-algebra-and-rest-sse
effort: M
kind: epic
milestone: M3
priority: medium
rank: 14
status: planned
touches:
  - fes2-model
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0009
  - adr-0010
tags:
  - authz
  - security
  - retention
  - daemon
---

# Authz & Retention: Collection ACLs, verb-scoped tokens, cross-collection leak tests, and ephemeral TTL GC

## Goal

Implement the complete collection-level authorization and ephemeral retention lifecycle specified in `[[adr-0010]]` across CLI daemon clients, REST `/api/v2/*`, Streamable HTTP `/mcp`, SSE `/api/v2/events`, and cross-collection protocol/graph queries—ensuring worker agents, reviewers, external users, and shared reference tables stay isolated without resorting to fragile per-row ACLs.

## Scope & Todo Checklist

1. **Declarative Collection Policy & Retention Schema (`[[fes2-model]]`)**
   - Add per-collection `retention` (`permanent` | `ttl:<duration>`) and role/capability policy grammar in `.fes2-library.toml` / policy config (`read`, `claim`, `meta:append`, `write`, `transition:approve`, `admin`).
   - Support mapping identities (`token_id`, Tailscale/mTLS subject, OIDC claim) to named roles across collections.
2. **Verb-Scoped Token Management (`fes2 token` / `fes2 serve`)**
   - Mint, list, rotate, and revoke hashed scoped tokens (`Argon2id` or `blake3` keyed token hashes) with explicit collection patterns, capability sets, and expiration timestamps.
   - Support `--remote` / HTTP `Authorization: Bearer` / `X-Fes2-Token` resolving to rich scoped `Principal` claims rather than a single global admin token.
3. **`PolicyAuthorizer` Enforcement Across Surfaces (`[[fes2-engine]]`, `[[fes2-surfaces]]`)**
   - Enforce verb-level capabilities on every `Request` variant before mutation and construct strict `ReadScope::Kbs(...)` for every query, `orient`, `neighbors`, and `schema` call.
   - Suppress unauthorized collection names from `candidate_kbs` error details to eliminate collection-existence side channels.
   - Filter `SseEvent` broadcasts in `fes2 serve` using subscriber `Principal` + `event.kb`.
4. **Cross-Boundary Graph, Spatial & Epistemic Isolation (`[[fes2-index]]`)**
   - Enforce `ReadScope` on shared `idx_location_rtree -> idx_location`, `--group-by locatable.address`, `quantifiable` rollups, and multi-hop `idx_edge` (`src_kb`, `dst_kb`, `via_kb`) queries.
   - Enforce canonical reference collection (`places` / `entities`) isolation so restricted mentions/backlinks never leak onto broadly readable reference entries.
   - Implement cross-boundary `depends_on` redaction stubs (preserving `Compromised` truth propagation without exposing restricted IDs/titles) or strict cross-tier policy refusal.
5. **Ephemeral `ttl` Collection GC & Durability Invariants (`[[fes2-protocols]]`, `[[fes2-engine]]`)**
   - Implement background and manual (`fes2 gc`) TTL expiration for `sqlite` / `log_stream` collections configured with `retention: ttl:<duration>`.
   - Enforce policy-level retention checks building on the base durable->ephemeral `depends_on` `fes lint` rule introduced in `[[m2b-6-remote-daemon-client-and-retention-lint]]`.
6. **Hard Trust-Domain Partitioning (`[[adr-0010]]` §4)**
   - Optional configuration mapping sensitive collections into dedicated SQLite trust-domain index files so FTS5 IDF term statistics and WAL backups stay physically separated when required.
7. **Security Leak-Oracle Conformance Suite**
   - Dedicated adversarial integration suite exercising spatial `R*Tree` counts, `--group-by locatable.address` dedup, cyclic `idx_edge` secret bridges, SSE subscribers, and capability escalation attempts.

## Acceptance Criteria

- An agent token granted `read` on `[places, public-notes]`, `claim + meta:append` on `tasks`, and `write` on `scratch` can pull tasks, log verifications, and query `places`—while attempts to `write` `places`, `transition:approve` `tasks`, `delete` anything, or enumerate restricted collections return permission refusals with zero metadata leakage.
- Spatial `within`, `--group-by locatable.address`, and `quantifiable` aggregation queries exclude rows in unauthorized collections *before* `COUNT`, `SUM`, dedup, or `LIMIT`, and `graph.*` multi-hop traversals never route through restricted intermediate `idx_edge` nodes.
- SSE `/api/v2/events` streams connected as a scoped `Principal` never deliver events for unauthorized `kb` collections.
- Ephemeral `ttl` records expire cleanly via GC, and `fes lint` flags any `depends_on` edge from a `permanent` collection into a `ttl` collection.
