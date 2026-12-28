---
id: adr-0008
title: "Truth-functional epistemic engine, source tiers, and artifact bridge"
type: adr
summary: "Governs the EpistemicState lattice, primary-source tiering ('KB is a map, never a source'), double-ended claim/artifact hash anchoring, adversarial two-pass verification, and the Proviso JSON + SHA-256 archive handshake."
adr_number: "0008"
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0002
  - adr-0004
  - adr-0007
  - adr-0009
status: accepted
tags:
  - epistemic
  - verification
  - provenance
  - artifacts
  - proviso
  - architecture
---

# ADR-0008: Truth-functional epistemic engine, source tiers, and artifact bridge

## Context

Truth maintenance is FeS2's sharpest differentiating capability: hash-anchoring claims in Markdown entries so edits automatically mark affected anchors `stale` and propagate `compromised` status across `depends_on` DAGs with full causal attribution. However, Milestone 1 shipped the initial epistemic rollups in code without a governing ADR defining the state lattice, propagation rules, sweep polarity, or how frontmatter `status` interacts with computed truth state.

Real-world fact-checking and external record acquisition workflows (structured source tiering, two-pass adversarial verification where an independent verifier rejects a large share of false-positive first-pass findings, non-Markdown source archiving, and Proviso's typed `Hit` / `VerifiedAbsence` / `AccessBlocker` / `RateLimited` / `AwaitingHuman` / `Held` outcomes) reveal two critical failure modes that M1 alone did not prevent:

1. **Error laundering ("verifying against the KB"):** Citing another KB writeup, note, or summary as a verification source turns consistency-checking into confirmation bias—converting an earlier error into a `verified` claim.
2. **False-negative sweeps:** Treating blocked, rate-limited, or un-scoped empty searches as negative evidence (`VerifiedAbsence`).

At the same time, Proviso is a rapidly evolving Python acquisition tool targeting volatile web APIs and public-records portals, while FeS2 is a durable Rust core for structured claims, long-lived Markdown truth ledgers, and non-bloat Git repositories. Merging scraping/OCR into FeS2 would couple stable core code to fragile upstream scrapers, whereas leaving archived non-Markdown files disconnected from `.kb/meta/` breaks auditability.

## Decision

### 1. Canonical `EpistemicState` Lattice & Precedence

Every KB entry has a deterministic computed `EpistemicState` evaluated in **strict total precedence order**:

`refuted > contested > stale > compromised > verified > supported > unverified` ^epistemic-lattice

| State | Trigger Condition |
| :--- | :--- |
| **`refuted`** | Frontmatter `status` is settled in `{refuted, retracted, rejected}`. |
| **`contested`** | Active incoming `contradicts` edge (excluding non-refuted targets), **or** >= 1 unresolved `challenge` record, **or** unresolved contradicting `sweep`, **or** unresolved verification/review verdict in `{wrong, overstated}`. |
| **`stale`** | >= 1 active `verification` anchor whose `blake3` `value_hash` no longer matches current entry bytes on disk (`entry`, `field:<name>`, `block:<^id>`, `heading:<slug>`, or normalized `quote`). |
| **`compromised`** | Entry's own bytes and anchors are clean, but transitive `depends_on` traversal reaches >= 1 premise whose own state is `refuted`, `contested`, or `stale`. Reported with full causal `compromised_premises` attribution (`kb`, `id`, `state`, `reason`). |
| **`verified`** | >= 1 fresh active `verification` meeting the KB's primary-source tier policy (`source_tier` in `{1A, 1B, 2}` by default, never bare `kb:*` or Tier `3` alone), with zero higher-precedence conflicts. |
| **`supported`** | Corroborated by incoming `supports` edges or clean `supports_absence` / `corroborates` sweeps, with zero higher-precedence conflicts. |
| **`unverified`** | Default baseline—including `unconfirmed`, `unverifiable_at_tier_1_2`, `undisclosed_scoping`, and coverage-only `negative` sweeps. |

- **Reconciling frontmatter `status` vs. computed `epistemic_state`:** Frontmatter `status` captures editorial/workflow lifecycle (`hypothesis`, `reported`, `draft`, `accepted`, `refuted`) and is never silently overwritten by index runs. `epistemic_state` is always derived dynamically from disk hashes, `.kb/meta/`, and `idx_edge`: frontmatter `status: supported` alone never self-promotes an entry to `supported`, and sources (or connective `via` nodes) with `status` in `{refuted, retracted, rejected}` deactivate their outgoing `supports`/`contradicts` edges. `fes2 lint` warns whenever frontmatter `status` asserts `verified` while computed `epistemic_state` is `unverified`, `stale`, `contested`, or `compromised`.
- **Cross-KB `ReadScope` redaction (`[[adr-0010]]`):** Epistemic rollups enforce caller `ReadScope` across `get`, `query`, `orient`, `neighbors`, `meta`, `lint`, and `queue`. Out-of-scope `supports`/`contradicts` edges are omitted from `supported_by`/`contradicted_by`/`state`, while out-of-scope `depends_on` failures preserve `compromised` taint with redacted `kb: "<restricted>"`, `id: "<restricted>"` entries deduplicated by failure state (and without exposing missing out-of-scope targets).

### 2. Primary-Source Tiering ("The KB Is a Map, Never a Source")

Verifications carry an explicit `source_tier` aligned with investigative editorial standards:

- **`1A` — Archived Primary Document:** Court filing, contract/award PDF, statute, Federal Register notice, SEC/IRS/IG filing, sworn testimony, or archived source file itself (referenced by content digest, never its KB writeup).
- **`1B` — Live System of Record:** Re-queried authoritative API or database (e.g., Proviso query, statutory register, court docket) paired with an explicit `as_of` date.
- **`2` — Established Original Reporting:** Full-text verified primary journalism fetched and read in full.
- **`3` — Background & Leads:** Commentary, aggregators, blogs, secondary summaries (valid leads, **never** sufficient for `verified` alone).
- **Anti-laundering rule:** Another KB entry (`kb:<id>` or cross-KB `<kb>:<id>`) is an internal map pointer, never a primary verification source. A `verification` record with empty provenance (neither `source_ref` nor `source_tier`), `source_tier: "3"`, or an internal KB handle cannot promote an entry to `verified` (unless `epistemic.allow_kb_self_citation: true`). When `epistemic.require_primary_tier: true` is configured in `kb.yaml`, an explicit `source_tier` in `{1A, 1B, 2}` is required on both `meta verify` write validation and index projection.

### 3. Double-Ended Anchoring & Adversarial Two-Pass Ledger (`.kb/meta/<encoded-id>.jsonl`)

`MetaRecord` anchors **both ends** of every verification without mutating Markdown bytes:

- **Claim end (inside Markdown):** `target` (`entry` | `field:<name>` | `block:<^id>` | `heading:<slug>` | `quote`) + `value_hash: blake3:<hex>`.
- **Source end (outside Markdown, stored in `MetaRecord` + `data` map):**
  - `source_tier`: `"1A"` | `"1B"` | `"2"` | `"3"`
  - `source_ref`: canonical URI, docket/filing identifier, or `proviso:record:<id>`
  - `source_hash`: optional `sha256:<hex>` matching the archived non-Markdown primary document
  - `source_locator`: page, paragraph, JSON field path, table cell, or OCR fidelity note (`verbatim_text_layer: bool`)
  - `source_excerpt`: optional concise verbatim quote from the primary source so an independent adversarial verifier can audit claims without re-fetching external URLs
  - `as_of`: ISO date for `1B` live-system snapshots so time-sensitive claims can be queued for periodic re-verification without being falsely conflated with `wrong`
- **Fact-check verdict granularity:** `.kb/meta/` distinguishes `verified`, `wrong`, `overstated`, `understated` (informational `can_be_stronger` flag; does not degrade `verified`), and `unconfirmed` / `unverifiable_at_tier_1_2` / `undisclosed_scoping` (kept distinct from `wrong` so unsourced or in-house-scoped calculations stay `unverified` rather than `contested`).
- **Two-pass adversarial workflow:** First-pass challenges or findings (`challenge`, `pass_log`) remain append-only; an independent verifier pass can resolve or supersede prior records cleanly using `resolved: true` and `supersedes: <prior_rec_id>`.

### 4. Non-Markdown Artifact Store & Proviso Evidence Handshake

Proviso and FeS2 stay **decoupled by contract** (one JSON + SHA-256 evidence handshake, zero Python runtime or scraper dependencies inside FeS2):

- **Content-addressed & Proviso manifest archive roots (outside Git):** `.fes2-library.toml` (`[archives]`) and `kb.yaml` (`archives:`) may declare external read-only archive roots with explicit `kind: cas_sha256` (content-addressed `<root>/<sha256>`) or `kind: proviso_manifest` (`$PROVISO_ARCHIVE` flat human-named files indexed read-only via `MANIFEST-proviso.txt` with legacy `MANIFEST-evidence-search.txt` fallback and `#cap=<capture_id>` capture-triple rows) plus an optional gitignored local `.kb/artifacts/` store, avoiding blob duplication into Git. Planned Milestone 2b verbs:
  - `fes2 artifact attach <file> [--source-ref <url>]` — computes `sha256`, writes immutably (never-overwrite), and returns `sha256:<hex>`.
  - `fes2 artifact verify` — checks every `source_hash` referenced across `.kb/meta/` exists in a configured root and still matches its SHA-256 bytes (integrated into `fes2 lint`).
- **Typed Proviso ingest contract (`fes2 meta sweep --from-proviso -` / `meta verify`):**
  - Proviso `Hit` (`exit 10`) maps to source-anchored `verification` carrying `source_tier: 1B` (or `1A` for extracted PDFs), `source_hash`, `source_locator`, and `as_of`.
  - Proviso `VerifiedAbsence` (`exit 11`) is accepted as a scoped negative `sweep` **only** when `coverage.is_clean == true`, recording `asked`, `not_searched`, and `caveats` into `.kb/meta/`.
  - Proviso `AccessBlocker` (`exit 12`), `RateLimited` (`exit 13`), `AwaitingHuman` (`exit 14`), and `Held` (`exit 15`) are **refused** as negative sweeps and may only be logged as operational `work_log` / `pass_log` entries so incomplete searches never become `supported`.
- **Layered artifacts & log slices (`[[adr-0009]]` §3):** Primary sources remain immutable `raw_sha256` blobs while OCR text, transcripts, and extracted tables attach as immutable `layer_hash` artifacts (`fes2 artifact attach-layer` or automatic single-shot `fes2 artifact ingest --from-proviso -`) with double-ended `(source_hash, layer_hash, source_locator)` anchoring and line/row slice locators for logs.

## Consequences

- **Positive:** Prevents KB self-citation errors (`kb:*` verified against itself) and blocked-search false negatives; unifies Markdown claims, `.kb/meta/` ledgers, external primary-source PDFs/CSVs, and Proviso's epistemic outcomes without bloating Git with binaries or coupling FeS2 to external scrapers.
- **Tradeoffs & Guardrails:**
  - Strict default tier rules (`1A`/`1B`/`2`) require explicit `--source-tier` metadata on production verifications (personal KBs can relax via `epistemic.require_primary_tier: false`).
  - Configuring `$PROVISO_ARCHIVE` paths follows `ADR-0003` library trust rules so shared clones never silently read arbitrary host directories.

## Implementation Status

- **Shipped (`M1`, `M2a`, `M2b-1`, `[[m3-fts5-phrase-alias-indexing-and-epistemic-enforcement]]`):** Canonical 7-state `EpistemicState` lattice (`refuted > contested > stale > compromised > verified > supported > unverified`), transitive `depends_on` compromise attribution with `ReadScope` `<restricted>` redaction, `epistemic.require_primary_tier` and `allow_kb_self_citation` enforcement, blocking evidence-free `status: supported` self-promotion, deactivating `refuted`/`retracted`/`rejected`-source outgoing edges, `status_epistemic_mismatch` / `stale_verification` / `compromised_premise` `lint` rules, double-ended `.kb/meta/` fields (`source_tier`, `source_ref`, `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`, `supersedes`), adversarial `challenge` / `resolve`, `idx_verification` projection, and `fes meta sweep --from-proviso` rejecting incomplete outcomes (`AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`) and requiring `coverage.is_clean == true` for `VerifiedAbsence`.
- **Still planned:** Content-addressed artifact commands (`fes artifact attach|attach-layer|ingest|verify`) and Proviso manifest/verify alignment (`[[m2b-4-layered-artifacts-and-proviso-ingest]]`, `[[proviso-manifest-archive-resolver-for-m2b4]]`, `[[proviso-sweep-schema-alignment-and-fallback]]`, `[[proviso-verify-from-proviso-and-tier-guard]]`).

## References

- [[adr-0001]] — Three-tier storage and `.kb/meta/` companion JSONL ledger
- [[adr-0002]] — Declarative `kb.yaml` v2 schemas and `verifiable` protocol
- [[adr-0004]] — Search seam and epistemic search verdicts
- [[adr-0007]] — Protocol table projections (`idx_verification`, `idx_edge`, `idx_quantity`)
- [[fes2-index]] — SQLite WAL derived index and `idx_verification`
- [[fes2-protocols]] — Compiled Rust `verifiable` protocol
- [[m2a-coordination-leases-orient-commit-mcp]] — M2a scope enforcing source-tier & double-ended meta rules
- [[m2b-protocols-query-algebra-and-rest-sse]] — M2b scope delivering `artifact attach/verify` and `verifiable` table queries
