---
id: fes2-engine
title: "fes2-engine: KbHandle boundary resolver, locked write pipeline, orient, query planner, and commit"
type: component
summary: "Single public facade enforcing library containment, per-KB write locks, whole-file blake3 CAS, persona projections, and path-scoped Git commits."
kind: crate
repo_path: "crates/fes2-engine"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
  - adr-0009
depends_on:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
tags:
  - crate
  - engine
  - facade
---

# `fes2-engine`

The single application chokepoint (`depends_on: [fes2-model, fes2-patch, fes2-index, fes2-protocols]`). All internal wiring stays `pub(crate)`.

## Public Seam (`src/lib.rs`)

- **`KbHandle` & Library Trust Boundary (`ADR-0003` §2, `ADR-0006` §1):** Loads `$FES2_CONFIG` (or `~/.config/fes2/config.toml`) and walk-up `.fes2-library.toml` (`library.rs`), expands `~/` in `trusted_library_files` and `[libraries.<name>]` paths, resolves explicit `FES2_LIBRARY` selection (returning `KbNotFound` with `did_you_mean` candidate library names when unknown) ahead of local `kb.yaml`/`.fes2-library.toml` discovery and `default_library`, enforces `trusted_library_files` path containment, and mints the opaque `KbHandle` required by all inner operations.
- **`Engine::execute(Request) -> Result<Outcome, FesError>`:**
  - Acquires per-KB `flock` + verifies whole-file `blake3` CAS + runs `TypeSpec` & `Protocol` validation + `fsync`/atomic `rename` + synchronous SQLite index projection on every write.
  - **Conditional State Rules, Nested Schemas & Open Dedupe (`validate.rs`, `validate_state_rules.rs`, `ops_write.rs`, `ops_schema.rs`):**
    - `validate_field_recursive` enforces nested `object.properties` (missing required subfields, undeclared nested fields unless `permissive`, `null` handling, and open/freeform `object` when `properties` is empty) and `list.items` (`list`-of-`object`, nested `select`/`ref`/`ref_list` value checks) across `create`, `patch`, `queue transition`, and `lint`.
    - `validate_patch_fields` (`validate_patch.rs`, re-exported from `validate.rs`) scopes `exec_patch` validation to caller-touched fields (including universal optional `summary`/`tags`/`aliases`), forbids unsetting/clearing an active `state_machine` field, enforces declared fields and `state_requirements` when re-typing into a declared `TypeSpec` (with coercion resolved against the target `type`), and allows legacy entries carrying pre-existing undeclared fields/values/types (or transitioning out of an undeclared legacy state into a declared `state_machine` state) to be patched safely while strictly rejecting caller-introduced violations or disallowed transitions.
    - `validate_state_requirements` / `validate_state_requirements_scoped` resolve dotted paths (`resolve_dotted_path`) from `StateMachineSpec.state_requirements` for the active/target state, enforcing presence/`non_empty` and single-item `any_item_matches` predicates.
    - `check_unique_while_open` (under `KbWriteLock` in `exec_create` and `exec_patch`) and `lint_kb_unique_while_open` (in `ops_lint.rs`, emitting `duplicate_dedupe_key` findings) enforce `TypeSpec.unique_while_open` against non-settled entries via `DedupeSpec::effective_settled_states`.
    - `ops_schema.rs` (`summarize_schema_types`) formats recursive `Object{...}` and `List[...]` field summaries and projects `state_machine` and `unique_while_open` into `KbTypeSummary`.
  - Supports starter schema templates including `InitTemplate::Editorial` (`templates.rs` in `fes2-model`) with `editorial-reviser` / `editorial-fact-checker` `orient_profiles`, alongside `InitTemplate::Research` (`research-worker`, `triage`, `investigator`).
  - Executes persona-oriented UX projections (`ADR-0005`): role-profiled, word-budgeted `orient` (with 2-hop traversal, line offsets, `left_out`, and atomic `--claim`), epistemic `query` planning, `queue` workflows, `lint` (skipping `handle.schema().is_ignored_path(...)` on indexed/corrupt files in `ops_lint.rs`, `lint_links.rs` classifying `broken_link` findings into `missing` / `unqualified_cross_kb` / `ambiguous_cross_kb` within `ReadScope` plus pre-truncation `per_kb` and library-wide `broken_links` rollups, `lint_topology.rs` `relation_topology` enforcement for `tree` `parent: dst|src` degree `<= 1` and `tree`/`dag` acyclicity over non-wikilink `idx_edge` rows within `ReadScope`, and `duplicate_dedupe_key`), `feedback`, `migrate` (including `ops_migrate_pin.rs` for idempotent, BOM/CRLF-preserving `--pin-ids` pre-flight pinning, `ops_migrate_types.rs` for `ignore_globs` discovery/filtering and opt-in `--normalize-types` / `--type-map` byte-preserving `type:` rewriting via `fes2-patch`, `ops_migrate_links.rs` for idempotent library-wide `--qualify-cross-kb-links` wikilink qualification via `qualify_bare_wikilinks` preserving aliases/anchors/code spans and skipping ambiguous/missing targets, `ops_migrate_logs.rs` for lossless v1 `PassLog` / `WorkLog` companion ledger extraction, and `ops_migrate_schema.rs` role-profile synthesis preserving `ignore_globs`), and Milestone 2's path-scoped `commit`.
  - **Rich `orient_profiles`, Sources & Blind-Review `--cold-copy` (`ops_orient.rs`, `ops_orient_sources.rs`, `ops_orient_file.rs`, `ops_orient_budget.rs`):**
    - `resolve_entry_refs_from_template` / `interpolate_scalar_placeholders` resolve `{id}`, `{<field>}` (scalar or `ref_list` expansion), and composite templates on `source: entry` `id` and `source: file` `path`, skipping missing/empty optional fields gracefully.
    - Supports `source: siblings` (`from` via `SqliteIndex::find_entries_sharing_field`), `source: hubs` (`from`/`follow` or default hub fields plus schema fields targeting `hub`/`topic`/`theme`), and `source: file` (`path` + `fallback_glob` + `#heading`/`section` extraction via `parse_entry_lenient`, delegating glob matching to `fes2_model::glob::{glob_matches, dir_could_match_glob}`, skipping `KbSchema::is_ignored_path`/`is_ignored_dir` matches, enforcing canonical KB-root containment, and returning `ErrorCode::OutsideKbRoot` on `..` or symlink escapes), all subject to `ReadScope`, `max`, `cap_words`, and `budget_words`.
    - `filter_meta_tail_with_caps` / `select_meta_within_words` / `enforce_focal_budget` enforce `meta_tail` count caps, `meta_tail_cap_words`, and `priority_kinds`, accumulating omitted counts into `EntryProjection.meta_tail_omitted` and `OrientOutcome.left_out`.
    - `strip_for_cold_copy` (`OrientRequest.cold_copy: true`, requiring a target entry ID) clears `fields`, `meta_tail`, and `meta_tail_omitted`, resets `epistemic` to `Unverified` with zero counts/relations, skips linked `sections`, and honors `budget_words`.
  - Milestone 2 evolution (`[[adr-0009]]`): attaches authenticated `Principal` context on `Engine::execute`, adds `CollectionStore` storage abstraction beneath `KbHandle` for non-`.md` backends (`sqlite`, `log_stream`), and hosts a serialized write coordinator inside `EngineSession` for `fes2 serve`.

## Queue Inspection & Workflow Verbs (`ops_queue*.rs`)

- **Slot Extraction & Shared Helpers (`ops_queue.rs`, `ops_queue_helpers.rs`):** `ClaimableSlots` binds `claimable` protocol slots (`state`, `blocked_by`, `priority`, `rank`, `parked_awaiting`, `retest_after`, `dispatchable_states`, `effective_in_progress_state`, `review_state`, `approved_state`, `board.gates.ready`). `is_item_ready` withholds leased, parked (`parked_by_ref`), non-dispatchable, blocked (`blocked_by` / settled-or-absent `depends_on`), or missing-gate (`no_unresolved_blockers`, `has_section:<Heading>`) items. `append_queue_meta_record` and `append_transition_work_log` acquire `KbWriteLock`, append structured `transition: {from, to}` and `reason` metadata to `.kb/meta/`, `fsync`, and sync `SqliteIndex`.
- **Inspection Projections (`ops_queue_inspect.rs`):** Implements `exec_queue_check_ready` (readiness diagnosis, `lease_ttl_remaining_secs`, unresolved dependencies, `missing_gates`, `parked_awaiting`), `exec_queue_review_queue` (`review_state` items), `exec_queue_oldest` (ready items ordered by `created`/`created_at`/`date` or `entry_mtime_ns`), `exec_queue_retest_due` (non-settled items with `retest_after <= today` or `--undated` `parked_awaiting` items), and `exec_queue_asks` (filtering non-settled items by `for` / `kind` with `parked_awaiting` fallback `from_fallback: true`).
- **Workflow Mutations (`ops_queue_workflows.rs`, `dispatch_queue_request` in `lib.rs`):** Implements `exec_queue_pull_next` (single-winner atomic lease via `claim_lease_if_unleased`, returning `claimed: false` when empty or `ErrorCode::LeaseHeld` when racing candidates exhaust), `exec_queue_submit` (enforces lease ownership if `worker_id` is supplied, transitions to `review_state`, appends `MetaKind::WorkLog`, releases lease), `exec_queue_review` (transitions to `approved_state` or `pick_changes_requested_target`, enforces `reason_required` transitions, appends `MetaKind::Review` and `MetaKind::WorkLog`, releases lease), `exec_queue_park` (validates `awaiting` and `YYYY-MM-DD` `retest_after`, patches fields, releases lease), and `exec_queue_absorb` (appends `MetaKind::Absorption` and syncs index without altering `.md` bytes or `mtime`).

## Operator Registry, Trust & `today` Defaults (`registry.rs`, `registry_import_v1.rs`, `registry_helpers.rs`, `validate.rs`, M3.5)

- **Atomic Config Registry (`registry.rs`, `registry_import_v1.rs`, `registry_helpers.rs`):** Exposes `list_registered_kbs`, `add_registered_kb`, `remove_registered_kb`, `discover_and_register_kbs` (skipping invalid `kb.yaml`, hidden directories, `_templates`, `target`, and `node_modules`, and reporting `added`/`existing`/`conflict` entries), `import_v1_registry` (parsing legacy v1 `config.yaml` `knowledge_bases` entries with `name`, `path`, optional `read_only`/`description`, expanding `~/` and resolving relative paths against the `config.yaml` parent, supporting `dry_run` and `skip_missing`, preserving custom registry names, and reporting `added`/`existing`/`conflict`/`skipped` entries), and `trust_library_file` (appending canonical `.fes2-library.toml` paths idempotently to `trusted_library_files`). Writes `$FES2_CONFIG` / `~/.config/fes2/config.toml` via `atomic_write_str` while preserving sibling `[defaults]`, `[libraries.*]`, table-form `retention_ttl_days`, and unrelated keys.
- **Dynamic `today` Defaults (`validate.rs`):** `prepare_new_entry` invokes `resolve_field_default` so `FieldType::Date` fields declaring `default: today` (such as `adr.date` in `InitTemplate::Software`) expand to UTC `YYYY-MM-DD` when omitted on `create` (including `--dry-run`).

## Unreadable-KB Resilience, `--from-index` Fallback & Cache-Path Parity (`library.rs`, `library_cache.rs`, `authz.rs`, `ops_read.rs`, `ops_orient_index.rs`, `ops_lint.rs`)

- **Per-KB Graceful Degradation:** `discover_library`, `sync_all_kbs` / `sync_specific_kbs`, and `exec_lint` isolate `PermissionDenied`, `KbNotFound`, and `NotFound` errors per KB into `LibraryContext::unreadable_kbs` (and `LintOutcome.unreadable_kbs`), allowing `health`, `orient`, `query`, and `lint` to succeed across readable KBs (and return empty/zero readable counts when all KBs are unreadable). `LibraryTrustViolation` (escaping paths/symlinks in untrusted `.fes2-library.toml`) and `SchemaMismatch` (invalid `kb.yaml`) remain strictly fail-closed.
- **`ReadScope` Authz Isolation (`authz.rs`):** `ScopedLibrary::unreadable_kbs()` and `ScopedLibrary::find_unreadable()` filter `unreadable_kbs` by `Capability::Read`, ensuring restricted unreadable KBs never leak names/paths into `unreadable_kbs`, `not_searched`, or `--from-index` reads.
- **Security Hardening (`validate.rs`, `ops_write.rs`, `authz.rs`, `lib.rs`, `fs_lock.rs`):** `expand_path_template` performs single-pass placeholder expansion and rejects `..`, `/`, `\`, `\0`, `.`, or drive prefixes in caller-supplied fields interpolated into `default_path`; `exec_create` and `exec_move` share `resolve_contained_md_path` and `ensure_contained_parent_dir` to enforce canonical `root_dir` containment and reject symlink/dangling-symlink escapes; `Request::Init`, `Request::Migrate`, and `Request::Feedback` are gated by `require_host_admin` (`AuthMode::Local` + `Authorizer` `Capability::Admin` across `"*"` and loaded KBs) inside both `Engine::execute_as` and `EngineSession::execute_as`; and `atomic_write_bytes` creates unpredictable 128-bit random temp files via `OpenOptions::create_new(true)` (`O_EXCL`) with retries on `AlreadyExists`.
- **Explicit `--from-index` Read Fallback (`ops_read.rs`, `ops_orient.rs`, `ops_orient_index.rs`):** `exec_get`, `exec_get_many`, and `exec_orient` (`from_index: true`) read indexed entries (`load_entry_projection_from_index`) and KB summaries (`summarize_kb_from_index`) from `SqliteIndex` with `from_index: true`, honoring `ReadScope`, `max_body_lines`, and `cold_copy` zero-leak stripping (`strip_for_cold_copy`); profile-based `orient` on an unreadable KB refuses with `PermissionDenied` and suggests omitting the profile.
- **Cache-Path Resolution (`library_cache.rs`):** `compute_cache_db_path` resolves `$FES2_CACHE_DIR`, `$XDG_CACHE_HOME/fes2/`, `~/.cache/fes2/` (including on macOS, matching `docs/shadow-trial.md`), and `<temp_dir>/fes2-cache/` fallback.

## Hybrid Semantic Search & Decoupled Embedding Sync (`lib.rs`, `ops_read.rs`, `ops_sync.rs`, M3.6)

- **Decoupled `sync --embed` & Feature Gating:** Normal writes (`create`, `patch`, `move`, `delete`) and `sync` (`embed: false`) never load ML weights or block on embedding. `Request::Sync { kb, embed: true }` invokes `fes2_index::sync_kb_embeddings` across authorized `ReadScope` KBs, reporting `entries_embedded`, `chunks_embedded`, `chunks_skipped`, and `chunks_pruned`.
- **Engine/Session Injection & `--no-default-features`:** `Engine::with_embedder` / `Engine::with_reranker` (behind `#[cfg(feature = "semantic")]`) allow deterministic test injection while production defaults lazily initialize `OnceLock` ONNX models only on semantic/hybrid/rerank calls; builds without `semantic` refuse `semantic`/`hybrid`/`rerank`/`embed` with `ErrorCode::InvalidArgument` and a rebuild suggestion.

## Lifecycle-Safe Path-Scoped Commit & Meta Tombstones (`ops_commit.rs`, `ops_commit_git.rs`, `ops_write.rs`, `ops_lint.rs`)

- **Deleted & Moved Entry Commit Resolution:** `exec_commit` resolves deleted entries (removed from `idx_entry`) and prior moved paths (`old_rel` after `fes move`, even across separate CLI invocations) from Git `HEAD`/index state via `git status --porcelain=v1 -z --no-renames` and `git show`, staging additions (`git add`) and deletions (`git rm --cached --ignore-unmatch -f`) strictly scoped to the target entry's `.md` and `.kb/meta/` paths while preserving unrelated staged files and avoiding duplicate IDs in `HEAD`.
- **Contention Retry & Fail-Closed Guards:** `run_git_raw` runs read-only Git queries with `GIT_OPTIONAL_LOCKS=0` and retries `.git/index.lock` and concurrent `HEAD` ref CAS contention with bounded jittered exponential backoff up to a clean deadline (`ErrorCode::Conflict`, `retryable: true`). Commits fail closed when the repo is mid-merge/rebase/cherry-pick/revert (`MERGE_HEAD`, `REBASE_HEAD`, `rebase-merge`, `rebase-apply`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`) or when any target `.md`/`.kb/meta/` path escapes the KB root via symlink (`ErrorCode::OutsideKbRoot`).
- **Delete Tombstone Preservation:** `exec_delete` retains `.kb/meta/<encoded-id>.jsonl` by default and appends a structured deletion tombstone `work_log` record (`tombstone: true`, `event: "deleted"`, `deleted_path`, `deleted_hash`) unless `DeleteRequest.purge_meta` (`--purge-meta`) is set; `ops_lint.rs` skips `orphan_meta` warnings for ledgers ending in a valid deletion tombstone.
