---
id: adr-0010
title: "Collection durability, ephemeral retention, and cross-collection access control seams"
type: adr
summary: "Establishes collection-level durability/retention tiers (markdown_dir, durable sqlite, ephemeral ttl), verb-scoped collection ACLs, mandatory ReadScope across shared protocol/R*Tree/graph tables, canonical reference collection ownership rules, and SSE principal filtering."
adr_number: "0010"
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0002
  - adr-0007
  - adr-0008
  - adr-0009
status: accepted
tags:
  - architecture
  - authz
  - security
  - storage
  - retention
  - protocols
---

# ADR-0010: Collection durability, ephemeral retention, and cross-collection access control seams

## Context

An FeS2 library composes heterogeneous collections under a shared query, graph, protocol, and epistemic engine (`[[adr-0009]]`):

1. **Git-versioned Markdown collections (`markdown_dir`):** Human-editable prose, ADRs, verified claims, and durable syntheses requiring Git audit history.
2. **Durable database collections (`sqlite`, `log_stream`):** High-volume structured records, docket indexes, and primary-source logs stored in DB tables rather than loose `.md` files.
3. **Ephemeral DB collections (`sqlite` + `ttl`):** Agent scratchpads, intermediate search sweeps, and transient run state meant to age out automatically.

Even before full RBAC and multi-user tokens ship, bolting collection-level access control onto shared index tables (`idx_fts`, `idx_edge`, `idx_location`, `idx_location_rtree`, `idx_quantity`, `idx_temporal` from `[[adr-0007]]`) and SSE event streams later fails cleanly only if the durability, ownership, and query-filtering seams are established up front.

## Decision

### 1. Collection-First Trust, Storage, and Retention Boundary

- **Primary unit of authorization and durability:** Both storage/retention policies (`storage: markdown_dir | sqlite | log_stream`, `retention: permanent | ttl(<duration>)`) and access control grants bind to the **collection (KB)** boundary rather than per-entry or per-row ACLs.
- **Durability invariant across premises:** A `permanent` collection MUST NOT declare `depends_on` edges pointing into an ephemeral (`ttl`) collection (`fes lint` validation), preventing a durable synthesis from silently losing its verification premises when transient records expire.

### 2. Verb-Scoped Collection Capabilities

Collection grants scope capabilities by FeS2's verb algebra rather than coarse read/write flags alone:

| Capability | Permitted Operations | Typical Caller |
| :--- | :--- | :--- |
| `read` | `orient`, `query`, `get`, `section`, `neighbors`, `meta list`, `lint` | Search / read-only assistant |
| `claim` | `queue claim`, `heartbeat`, `release`, `orient --claim` | Dispatch worker |
| `meta:append` | Append `work_log`, `comment`, `challenge`, `sweep`, `verification` | Fact-checker / reviewer agent |
| `write` | `create`, `patch`, `move` | Drafting / dev worker |
| `transition:approve` | Guarded settled transitions (`review -> done`), `meta resolve` | Maintainer / lead reviewer |
| `admin` | `delete`, schema edits, `commit`, retention/GC configuration | Library administrator |

### 3. Cross-Collection Protocol Table & Graph Isolation (`ReadScope` + `Authorizer`)

1. **`Authorizer` capability seam:** `[[fes2-engine]]` routes handle discovery (`resolve_kb`, `handles`, `candidate_kbs`) and write authorization through an `Authorizer` trait parameterized by `Principal` (defaulting to `AllowAll` in standalone local CLI mode).
2. **Mandatory `ReadScope` on all index reads:** Every derived SQLite table carries an owning `kb` column (or joins 1:1 to a parent table carrying `kb`, such as `idx_location_rtree -> idx_location.kb`). Every query, facet aggregation, spatial lookup, and graph traversal on `SqliteIndex` / `QueryPlanner` requires a non-optional `ReadScope` (`All` | `Kbs(&[String])`).
3. **Spatial (`idx_location` + `idx_location_rtree`) and numeric (`idx_quantity`) leak prevention:** `kb IN (<allowed>)` MUST be pushed into spatial `R*Tree` joins, `--group-by locatable.address` deduplication, and `quantifiable` aggregations *before* `COUNT`, `SUM`, `LIMIT`, or Haversine ranking.
4. **Graph traversal (`idx_edge`) bridge prevention:** Multi-hop traversals enforce `src_kb IN allowed AND dst_kb IN allowed AND (via_kb IS NULL OR via_kb IN allowed)` at **every hop** so restricted intermediate nodes cannot act as hidden bridges between readable collections.
5. **Canonical shared reference collections (`places`, `entities`):** Reference collections holding shared GIS geometry or entity hierarchies grant broad `read` and narrow `write`. Restricted assertions (`dockets`, `restricted-tips`) keep their derived edges and rows strictly in their own `kb` and MUST NOT denormalize restricted backlinks or counts onto reference entries; spatial/entity lookups join filtered `idx_edge` rows dynamically under `ReadScope`.
6. **Cross-boundary `depends_on` propagation:** Lower-visibility collections either forbid `depends_on` into higher-visibility collections or project a redacted premise stub (`{ ref: "<restricted>", state: "refuted" }`) that preserves truth-functional compromise status without revealing restricted entry IDs or titles.
7. **SSE event scoping:** Every broadcast event in `fes2 serve` carries its owning `kb` tag so subscriber streams filter events by the subscriber `Principal`'s `read` scope.

### 4. Honest Threat Model & Hard Trust Domains

- **Single-user workstation:** OS filesystem permissions belong to the local user; collection ACLs act as **agent guardrails** (scoping MCP and worker bearer tokens inside their assigned collections and verbs).
- **Shared server:** `fes2 serve` runs under a dedicated OS service account owning data and SQLite WAL files, enforcing `PolicyAuthorizer` against scoped bearer tokens, Tailscale identity, or mTLS/OIDC `Principal`s.
- **Hard confidentiality isolation:** When shared FTS5 IDF statistics, WAL files, or backups must never coexist between sensitivity tiers, separate libraries / SQLite trust-domain index files provide physical DB isolation outside shared `ReadScope` filtering.

## Consequences & Phasing

- **M2b (`[[m2b-protocols-query-algebra-and-rest-sse]]`):** Introduces zero-cost compile-time seams (`ReadScope`, `Authorizer` defaulting to `AllowAll`, `SseEvent.kb`, durable->ephemeral `lint` check) alongside `idx_location_rtree`, `idx_quantity`, `idx_temporal`, `idx_edge`, and remote `FES2_URL`.
- **Authz & Retention Epic (`[[authz-collection-acls-scoped-tokens-and-retention]]`):** Implements declarative collection ACL policy config, verb-scoped token management, security leak-oracle conformance tests, ephemeral TTL GC, and optional multi-index trust-domain partitioning.

## Implementation Status

- **Shipped (`M2a`, `M2b-1..3`, Wave D, `[[m3-fts5-phrase-alias-indexing-and-epistemic-enforcement]]`):** `Authorizer` trait (defaulting to `AllowAllAuthorizer`), `ScopedLibrary`, verb-scoped `Capability` enum (`read`, `claim`, `meta:append`, `write`, `transition:approve`, `admin`), mandatory `ReadScope` pushed into `idx_fts`, `idx_field_*`, `idx_location` + `idx_location_rtree`, `idx_quantity`, `idx_temporal`, `idx_verification`, multi-hop `idx_edge` traversals (`src_kb`, `dst_kb`, `via_kb`), and `compute_epistemic_summary` (`<restricted>` redaction for out-of-scope compromised premises), `SseEvent.kb` principal filtering, server-bound `Principal` derivation on HTTP & Unix policy-auth paths, `AuthMode::Local` gating for host-level operations (`init`, `migrate`, `feedback`), and `kb.yaml` `read_only: true` enforcement (`[[m3-security-path-containment-rpc-authz-and-csrf]]`).
- **Still planned:** Durable->ephemeral `depends_on` `lint` check (`[[m2b-6-remote-daemon-client-and-retention-lint]]`), and declarative collection ACL policy config (`PolicyAuthorizer`), verb-scoped token management, leak-oracle conformance suite, ephemeral `ttl` GC, and multi-index trust-domain partitioning (`[[authz-collection-acls-scoped-tokens-and-retention]]`).

## References

- [[adr-0001]] — Three-tier storage and companion `.kb/meta/`
- [[adr-0002]] — Declarative `kb.yaml` v2 schemas and extensible Protocols
- [[adr-0007]] — Protocol table projections, unified graph topologies, and query algebra
- [[adr-0008]] — Truth-functional epistemic engine, source tiers, and artifact bridge
- [[adr-0009]] — Service daemon topology, pluggable storage backends, and layered artifacts
- [[m2b-protocols-query-algebra-and-rest-sse]] — M2b protocol projections, stores, and daemon seams
- [[authz-collection-acls-scoped-tokens-and-retention]] — Full authz and ephemeral retention backlog plan
