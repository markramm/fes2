---
id: adr-0002
adr_number: "0002"
title: "100% declarative kb.yaml v2 schemas and the Protocol architecture"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0003
tags:
  - schema
  - protocols
  - extensibility
---

# ADR-0002: Declarative `kb.yaml` v2 schemas and extensible Protocols

## Context

In Pyrite v1, domain extensibility relied on 20-method imperative Python plugin classes (`software-kb`, `journalism-investigation`, `zettelkasten`, `social`, `encyclopedia`) combined with model subclass inheritance and `kb.yaml` overrides. By November 2026:

- "What is type `T` in KB `K`?" had **nine** different code paths, and global plugin imports caused cross-KB behavior drift.
- `journalism-investigation` write tools drifted from the core write pipeline and broke under the real MCP server.
- Adding custom fields required manually "promoting" SQLite columns in code (`fips`, `state`), while implicit field-name assumptions collided (`state: TX` for location vs. `state: open` for workflow; `status` vs. `readiness`; conflicting relation inverses).

At the same time, patterns like `locatable`, `claimable`, `temporal`, `verifiable`, and `connective` share one conceptual structure: **specific fields on a type unlock new indexing, query predicates, lint rules, and workflow transitions**.

## Decision

### 1. Zero in-process imperative plugins; `kb.yaml` v2 is the sole type authority

- Every KB's schema is completely determined by its own `kb.yaml`.
- One resolved `TypeSpec` per `(kb, type_name)` combines universal base fields (`id`, `title`, `type`, `summary`, `tags`, `aliases`) with type-specific `fields`, `id_template`, `default_path` (`enforce_path: bool`), directed `state_machine`, and explicit `protocols` bindings.
- **Dynamic indexing of every declared field:** Every field in `types.<type>.fields` (`text`, `number`, `date`, `datetime`, `bool`, `select`, `multi_select`, `ref`, `ref_list`, `list`, `sequence`) plus universal `tags` and `aliases` is automatically indexed in SQLite (`idx_field_scalar` / `idx_field_list`) for fast filtering, sorting, range queries, and `group_by` facets.
- **Declarative monotonic sequences (`type: sequence`):** A field declared `{ type: sequence, format: "{:04}" }` paired with `id_template: "adr-{adr_number}"` allocates `max(existing) + 1` under the KB write lock during `fes2 create`, serializing as a **double-quoted string** (`"0005"`, preventing YAML 1.1 octal parsing of `"0010"`) while indexing numerically (`5`) in `idx_field_scalar`. If two Git branches allocate the same sequence ID and merge, `fes2 lint` reports `DUPLICATE_ID` and reads attach `load_problems`.
- **1:1 `relations` vocabulary & `ref`/`ref_list` links:**
  - Top-level `relations:` maps every relation name to a unique 1:1 `inverse` (`implements` $\leftrightarrow$ `implemented_by`, `validates` $\leftrightarrow$ `validated_by`, `governs` $\leftrightarrow$ `governed_by`, symmetric `related_adrs` $\leftrightarrow$ `related_adrs`). Every `ref`/`ref_list` field's `inverse` must agree with `relations:`.
  - Cross-KB references use `"<kb>:<id>"` syntax (or bare `"<id>"` for same-KB targets). `link`/`unlink` convenience operations mutate declared `ref`/`ref_list` fields—there is no shadow untyped `links:` frontmatter array.
- **Directed `state_machine` transitions:** `transitions: [{ from, to, reason_required? }]` plus `settled` states (which lift `blocked_by` dependencies automatically) enforce valid moves on every write surface, returning allowed targets on refusal.

### 2. Explicit Protocol binding with slot mapping (supporting multi-field lists)

Types opt into Protocols explicitly under `protocols:` in `kb.yaml`, mapping protocol semantic slots to the type's own field names (including lists of fields where an entry carries multiple instances, such as `ceiling_amount`, `obligated_amount`, and `per_diem_rate` on a contract):

```yaml
types:
  agreement:
    default_path: "agreements/{us_state}/{id}.md"
    enforce_path: true
    protocols:
      locatable:  { state: us_state, fips: county_fips }
      temporal:   { start: signed_date, end: expiration_date }
      financial:
        figures:
          - { amount: ceiling_amount, kind_literal: ceiling }
          - { amount: per_diem_rate,  kind_literal: per_diem }
      verifiable: { required_on: [ceiling_amount, per_diem_rate, signed_date] }
```

- Runtime duck-typing on field names is **never** used (preventing `state: TX` vs. `state: open` ambiguity).
- `fes2 migrate` and `fes2 lint --suggest-protocols` inspect unmapped types and propose explicit `protocols:` blocks.

### 3. Resolving WAL ephemeral leases with `.md` `state_machine` (`claimable`)

To uphold `ADR-0001` Principle 4 (active claiming/heartbeating writes zero bytes to `.md`) without deadlocking `.md` state machines:

- An active, unexpired SQLite WAL lease on an entry in `dispatchable_states` (e.g., `accepted` or `open`) projects **`effective_status = effective_in_progress_state`** (`in_progress`) and `effective_assignee = lease.worker_id` in `query`, `queue board` (counting toward `In Progress` `wip_limit` when `include_active_leases: true`), and `queue ready` (excluding leased items from dispatch).
- On disk, `state_machine` allows `accepted -> [in_progress, review, done, deferred]` so `queue submit` (`-> review`) or `queue absorb` (`-> done` or `parked_awaiting`) transitions the `.md` file directly without requiring an intermediate `.md` write—and still succeeds if a worker's WAL lease expired just before completion or `<library>.db` was rebuilt.
- Setting `status: in_progress` directly in `<id>.md` remains valid for multi-day human or cross-machine holds; `queue claims` classifies items cleanly into `active_leased` (live WAL lease), `expired_lease` (WAL lease past `expires_at` with no absorption/submit), `parked` (`parked_awaiting` non-empty), and `disk_in_progress_unleased` (`.md` says `in_progress` with no WAL lease and no `parked_awaiting`).
- Built-in declarative board `gates` check deterministic predicates only: `no_unresolved_blockers`, `has_section:<Heading>`, `has_field:<field>`, `has_meta:<kind>`, and `lint_clean`.

### 4. Four clean engine seams per compiled Rust `Protocol` (Milestone 2)

Every compiled Rust `Protocol` (`crates/fes2-protocols/src/<name>.rs`) implements one Rust `Protocol` trait with four pure/transactional seams (never file serialization, and **no dynamic mutation of CLI/MCP tool schemas**):

1. **Slot Binding & Validators:** Validates `kb.yaml` slot mappings at schema load and validates entry field values on write.
2. **Derived SQLite Projection Tables:** Populated transactionally during `index_entry(entry, meta_records)` and wiped/rebuilt on `sync --rebuild`.
3. **Composable `query` / `neighbors` Predicates & Aggregations:** Contributes typed filter clauses, sort keys, and facet/rollup aggregations to the **single unified query planner**.
4. **Deterministic `lint` Rules:** Contributes protocol-specific checks to `fes2 lint`.

*(Domain patterns like `decision_packet`, `errand`, `foia_request`, and `docket_filing` are expressed directly as standard `kb.yaml` types using `fields`, `relations`, `state_machine`, and `orient_profiles`—avoiding a speculative custom YAML scripting DSL.)*

### 5. First-party compiled Protocols (Milestone 2)

| Protocol | Key Slots | Derived Index, Query Predicates & Lint Rules |
| :--- | :--- | :--- |
| **`temporal`** | `point` or `start`..`end`, `valid_from`..`valid_until` | `idx_temporal` interval bounds (`YYYY`, `YYYY-MM`, `YYYY-MM-DD`); timeline slicing, `overlaps`, and `as_of` bi-temporal filtering. |
| **`locatable`** | `state`, `fips`, `jurisdiction`, `lat`, `lon` | `idx_location`; FIPS-to-state hierarchy validation, county/state rollups, bbox/radius filters. |
| **`claimable`** | `state`, `dispatchable_states`, `assignee`, `priority`, `rank`, `blocked_by`, `parked_awaiting`, `retest_after`, `human_step`, `board` | Joins entry slots with runtime WAL `leases`; powers `queue` (`board`, `ready`, `oldest`, `retest_due`, `claims`, `claim`, `heartbeat`, `release`, `transition`, `log`, `submit`, `review`, `absorb`). |
| **`verifiable`** | `sources`, `required_on` fields + `.kb/meta/` `verification` & `sweep` records | `idx_verification`; `blake3` field/block/heading/quote staleness, `claim_strength` filters, Proviso `VerifiedAbsence` sweep tracking, required-verification lint gates, QC sampling. |
| **`connective`** | Named `endpoints` (`field`, `target_types`, `optional`, `inverse`) | `idx_edge` hyperedge projection; 1-to-N hop traversal *through* relationship entries (contracts, bonds, agreements, memberships) with zero mutating save hooks. |
| **`identifiable`** | `aliases`, `schemes` (`piid`, `uei`, `cage`, `ein`, `docket`, `cik`, `lei`) | `idx_identifier` + `idx_alias`; exact cross-KB external-ID resolution matching Proviso extractions, alias-aware link lookup, duplicate-entity lint checks. |
| **`financial`** | `figures` (`[{ amount, currency?, kind \| kind_literal, fiscal_year? }]`) | `idx_financial`; multi-figure numeric range queries and `sum_by_kind` rollups that refuse summing incompatible `amount_kind`s. |
| **`synthesizing`** | `role` (`hub\|theme\|spoke`), `hubs`, `draws_on`, `spokes_reviewed_not_cited`, `tested` | `idx_hub_spoke`; derived `stale` flag on themes whenever a `draws_on` hub gains new spokes not yet cited or listed in `spokes_reviewed_not_cited`. |

### 6. Automatic Protocol Conformance Suite

Every `Protocol` implementation runs through one shared conformance harness verifying: (a) zero byte mutation on read/index, (b) `dump(incremental_index) == dump(rebuild_from_disk)`, (c) library/KB scope isolation, and (d) canonical `FesError` refusal codes (`PROTOCOL_NOT_BOUND` when `queue` operations target a type without `claimable`).

## Consequences

- Adding investigative or editorial types (`pitch`, `field_operation`, `conduit_bond`) requires editing `kb.yaml` only—zero code, zero restarts, immediate faceting, multi-figure financial safety, and validation.
- Extending `FeS2` with a new engine-level capability later means adding one self-contained Rust `Protocol` file guarded by the conformance harness.

## Implementation Status

- **Shipped (`M1`, `M2a`, `M2b-1..3`, `M3.2`, `M3.4`):** Sole-authority `kb.yaml` v2 schemas (`fields`, `sequence`, 1:1 `relations`, `state_machine`, `state_requirements`, nested `object` schemas, `dedupe_key`, `ignore_globs`, `read_only`), dynamic `idx_field_scalar` / `idx_field_list` indexing, explicit `protocols:` bindings (`temporal`, `locatable`, `claimable`, `verifiable`, `connective`, `identifiable`, `quantifiable` aliasing `financial` per `[[adr-0007]]`, `synthesizing`), and `claimable` WAL leases + full `queue` verbs (`board`, `ready`, `check-ready`, `review-queue`, `oldest`, `retest-due`, `asks`, `pull-next`, `claim`, `heartbeat`, `release`, `submit`, `review`, `park`, `absorb`, `transition`, `pulse`).
- **Evolved in code:** `FieldType` uses `boolean`, `timestamp`, `list`, and `object` (instead of `bool` / `datetime` / `multi_select`); protocol inference runs in `fes migrate` rather than a `fes2 lint --suggest-protocols` flag. There is no `queue claims` verb; `queue board` and `queue pulse` report leases instead. The `Protocol` trait in §4 was not built: the same four jobs are done by plain functions across `[[fes2-protocols]]`, `[[fes2-index]]` and `[[fes2-engine]]`.
- **Shipped since:** `has_field:<field>`, `has_meta:<kind>` and `lint_clean` board gates, `PROTOCOL_NOT_BOUND` (`[[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]]`), and protocol slot lint (`[[m2b-protocol-slot-lint-and-schema-visibility]]`). Imperative legacy v1 plugin hooks stay out of core; see `docs/v1-cutover-and-extension-boundaries.md`.
