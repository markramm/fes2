---
id: fes2-model
title: "fes2-model: Pure domain types, schema specs, interface envelopes, and FesError"
type: component
summary: "Zero-I/O leaf crate holding TypeSpec, entry/meta structs, persona request/outcome projections, and the exhaustive FesError enum."
kind: crate
repo_path: "crates/fes2-model"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
  - adr-0007
tags:
  - crate
  - model
  - contracts
---

# `fes2-model`

Leaf crate of the workspace DAG (`depends_on: []`). It has no SQLite, Git or network dependencies. Its only filesystem code is `safe_fs.rs`, the helpers that open files without following symlinks out of a KB.

## Public Seam (`src/lib.rs`)

- **Domain & Schema Types:** `EntryId` (enforcing `ADR-0001` §2 ID grammar), `KbSchema` (with optional top-level `read_only: bool`, `ignore_globs: Vec<String>`, `is_ignored_path`, and `is_ignored_dir`), `TypeSpec` (with optional `unique_while_open: Option<DedupeSpec>`, canonical `settled_states`, `effective_settled_states`, and `is_status_settled` alongside `DEFAULT_SETTLED_STATES` / `is_default_settled_status`), `FieldSpec` (recursive `properties` for `object` and `items: Option<Box<FieldItemSpec>>` for `list`), `FieldItemSpec` (`item_type`, `options`, `target_types`, `properties`, `items`), `RelationSpec` (including `RelationTopology` `tree|dag|network|symmetric` and `TreeParent` `dst|src` with `effective_topology`), `StateMachineSpec` (including `state_requirements: BTreeMap<String, Vec<StateRequirementSpec>>`), `StateRequirementSpec` (`path`, `non_empty`, `message`, `any_item_matches`), `DedupeSpec` (`path`, `settled_states`, `effective_settled_states`), `OrientProfileSpec` (`budget_words`, `meta_tail_cap_words` / `meta_tail_words`, `priority_kinds`, `sections`), `OrientSectionSpec` (`source: entry|refs|siblings|hubs|file`, `id`, `from`, `path`/`file`, `fallback_glob`, `section`/`heading`, `follow`, `keep`, `max`, `cap_words`, `meta_tail`, `meta_tail_cap_words`, `priority_kinds`), `ProtocolBinding`, `MetaRecord`, `MetaTarget` (`Field`, `Block`, `Heading`, `Quote`).
- **Declarative Glob Matcher & Schema Self-Validation (`glob.rs`, `schema_validate.rs`, `schema_validate_orient.rs`):** `glob.rs` implements zero-dependency KB-relative glob matching (`glob_matches`, `dir_could_match_glob`, `is_ignored_by_globs`, `is_dir_ignored_by_globs`, `is_relative_kb_pattern`, `validate_ignore_globs`, `has_unclosed_glob_bracket`) supporting `*`, `?`, `[...]`/`[!...]`/`[^...]` character classes, and `**`. `KbSchema::validate_self` validates `version: 2`, `ignore_globs` (non-empty relative patterns without `..`, leading `/`, or unclosed/empty `[...]`), `TypeSpec::default_path` containment (rejecting `..`, `.`, leading/trailing `/`, backslashes, NUL bytes, and Windows drive prefixes), relation topology/`parent` invariants, recursive `FieldSpec.properties` / `FieldItemSpec` shapes (non-empty `select` options, `properties` on `object` only, `items` on `list` only, local/cross-KB `target_types`), `state_requirements` declared states, declared paths, and `any_item_matches` criteria, `unique_while_open` declared paths and `settled_states`, and `orient_profiles` (`validate_orient_profile`: non-empty names, `budget_words >= 1`, per-`source` required keys, non-zero `max`/`cap_words`/`meta_tail_cap_words`, and valid `MetaKind` names).
- **Persona Interface Envelopes (`ADR-0005`):** Typed `Request` and `Outcome` structs for `orient` (`OrientRequest.cold_copy`, `OrientRequest.from_index`, `OrientOutcome.cold_copy`, `OrientOutcome.from_index`, and `EntryProjection.meta_tail_omitted`), `query` (including epistemic `MatchVerdict`, `searched`, `not_searched`), `get` (`GetRequest.from_index`, `EntryProjection.from_index`), `section`, `neighbors`, `create`, `patch`, `move`, `delete`, `meta`, `queue`, `lint` (`KNOWN_LINT_RULES` including `"duplicate_dedupe_key"`, `LintRequest.summary`, `LintOutcome.{summary, per_kb, broken_links}`, `KbLintSummary`, `BrokenLinkBreakdown`, and `LintFinding.{classification, target_kb, candidate_kbs, hint}` with `BrokenLinkClassification`), `schema` (`SchemaOutcome`, `KbTypeSummary` carrying `state_machine` and `unique_while_open`), `commit`, `feedback`, and `migrate` (`MigrateRequest.{pin_ids, normalize_types, type_map, qualify_cross_kb_links}`, `MigrateOutcome.{types_normalized, qualify_cross_kb_links, links_qualified, links_ambiguous_skipped, links_missing_skipped, qualified_links}`, and `QualifiedLinkDetail`). `UnreadableKb { kb, path, error_code, reason }` is surfaced via `unreadable_kbs` on `HealthOutcome`, `OrientOutcome`, `QueryOutcome`, and `LintOutcome` (exposed via `Outcome::unreadable_kbs()`).
- **Queue Workflow Contracts (`queue.rs`, `queue_workflows.rs`, `request.rs`, `templates.rs`):** Adds typed inspection requests/outcomes (`QueueCheckReadyRequest`/`QueueCheckReadyOutcome`, `QueueReviewQueueRequest`/`QueueReviewQueueOutcome`, `QueueOldestRequest`/`QueueOldestOutcome` with `QueueOldestItem`, `QueueRetestDueRequest`/`QueueRetestDueOutcome` with `QueueParkedItem`, `QueueAsksRequest`/`QueueAsksOutcome` with `QueueAskSpec` and `QueueAskItem`), action requests/outcomes (`QueueClaimRequest.durable`, `QueueReleaseRequest.force`, `QueueTransitionRequest.{worker_id, force}`, `QueuePullNextRequest.durable`/`QueuePullNextOutcome`, `QueueSubmitRequest.force`, `QueueReviewRequest`/`QueueReviewOutcome` with `ReviewVerdict::{Approved, ChangesRequested}`, `QueueParkRequest.{worker_id, force}`, `QueueAbsorbRequest`, and `OrientRequest.claim_durable`), and `parked_awaiting`/`retest_after`/`ask` schema fields on `InitTemplate::{Research, Software}`.
- **Registry Outcomes & Software Template Parity (`registry.rs`, `templates.rs`, M3.5):** Defines operator registry outcomes (`RegistryOutcome::{List, Write, Discover, ImportV1, Trust}`, `KbListOutcome`, `RegisteredKbEntry`, `KbRegistryWriteOutcome`, `KbDiscoverOutcome`, `DiscoveredKbEntry`, `KbImportV1Outcome`, `ImportedKbEntry`, `LibraryTrustOutcome`). `InitTemplate::Software` includes `validation` and `convention` entry types (`standards/{id}.md`, `enforce_path: true`), `validates` / `governs` relations (`inverse: validated_by` / `governed_by`), `standards` sections in `dev` / `reviewer` `orient_profiles`, and `default: today` on `adr.date`.
- **Hybrid Semantic Search & Embedding Sync Contracts (`request.rs`, `outcome.rs`, M3.6):** Adds `SearchMode::{Lexical, Semantic, Hybrid}` and `rerank: bool` to `QueryRequest`, `embed: bool` to `Request::Sync`, and `entries_embedded`, `chunks_embedded`, `chunks_skipped`, and `chunks_pruned` counts to `SyncOutcome` (with `#[serde(default)]` backward wire compatibility).
- **Canonical Refusals:** Exhaustive `FesError` and `ErrorCode` enums (including `ErrorCode::OutsideKbRoot` and `ErrorCode::ProtocolNotBound` in `ExitCategory::DomainRefusal`) carrying `retryable`, `suggestion`, `did_you_mean`, `candidate_kbs`, and per-field `FieldViolation` items.

## Query Algebra & Aggregation Contracts (`where_clause.rs`, `outcome.rs`)

- **Structured `WhereClause` & `WhereOperator` (`[[adr-0007]]` §4):** Deserializes transparently from structured `{target, op, value}` objects (snake_case operators plus symbolic aliases `=`, `!=`, `<`, `<=`, `>`, `>=`), string expressions (`TARGET>=VAL`, `IN`, `WITHIN`, `OVERLAPS`), and legacy `(field, op_val)` pairs, normalizing `.overlaps` / `.within` sugar, validating parenthesized graph target syntax (`graph.<op>(<rel1>,<rel2>)`), and rejecting unsupported operators (`==`, `~`, empty `IN []`).
- **Fixed-Point `QuantityAggregation` (`outcome.rs`):** `QueryOutcome.aggregations` maps `"<UNIT>:<kind>"` keys to `QuantityAggregation { unit, kind, count, entry_count, sum_micros, sum, avg, min_micros, min, max_micros, max }`.
