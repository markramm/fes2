# YAML Parser Migration Evaluation: Replacing Archived `serde_yaml 0.9`

> **Status: done.** FeS2 no longer depends on `serde_yaml` or `unsafe-libyaml`. All YAML goes through `fes2_model::yaml`, backed by `yaml-rust2`. The plan below recommended `serde-saphyr`; the cutover used `yaml-rust2` instead. The rest of this page is kept as the record of the evaluation.

This document records the technical evaluation and two-phase migration plan for replacing `serde_yaml = "0.9.34+deprecated"` across the FeS2 workspace without regressing offline builds, YAML 1.1/1.2 corpus compatibility (`ADR-0001` §3), or differential `patch_oracle` coverage (`ADR-0006` §3.2).

---

## 1. Lockfile State Before the Cutover & Problem Statement

Before the cutover, `Cargo.lock` held two YAML crates:

| Crate in `Cargo.lock` | Version | Transitive Dependencies | Current Role in FeS2 |
| :--- | :--- | :--- | :--- |
| `serde_yaml` | `0.9.34+deprecated` | `indexmap`, `itoa`, `ryu`, `serde`, `unsafe-libyaml 0.2.11` | Production frontmatter decoding (`fes2-patch`), `kb.yaml` deserialization (`fes2-model`), and `--format yaml` CLI output (`fes2-surfaces`) |
| `yaml-rust2` | `0.9.0` | `arraydeque`, `encoding_rs`, `hashlink` | Independent pure-Rust YAML 1.2 differential oracle in `fes2-patch` `[dev-dependencies]` |

Why `serde_yaml 0.9` must be retired in a dedicated dependency cutover:

1. **Archived upstream:** `serde_yaml` was archived and published as `0.9.34+deprecated` in March 2024; it receives no bug fixes, security advisories, or YAML 1.2 conformance updates.
2. **Large `unsafe` surface in `unsafe-libyaml`:** While FeS2 workspace crates enforce `unsafe_code = "forbid"`, `unsafe-libyaml = "0.2.11"` is a mechanical C2Rust translation of C `libyaml` operating on raw pointers across untrusted Markdown frontmatter and `kb.yaml` inputs.
3. **Offline lockfile discipline:** FeS2 feature waves build strictly with `--offline` against the committed `Cargo.lock`. Neither `serde-saphyr` (`saphyr`) nor `serde_yaml_ng` is present in `Cargo.lock` today, so adding a new crates.io dependency must happen in an explicit online `Cargo.lock` update PR rather than mid-wave.

---

## 2. Inventory of `serde_yaml` Usage Across the 6-Crate DAG

Auditing `crates/*` shows that **entry emission is already 100% independent of `serde_yaml`**, and remaining read/render call sites cluster cleanly:

1. **`fes2-patch` (3 internal read-only call sites; zero public `serde_yaml` types):**
   - `src/yaml_emit.rs`: **Zero `serde_yaml` usage.** Emits scalars, nested mappings, and block lists of objects directly with YAML 1.1/1.2 hazard quoting.
   - `src/document.rs` (`parse_frontmatter_values`): Parses `&str` frontmatter in `O(1)` passes per `parse_entry` or `apply_patch_ops` batch (1 parse for reads/no-ops/body-only patches; 2 constant parses—pre-batch and post-batch verification oracle—for frontmatter-mutating batches) into `BTreeMap<String, serde_json::Value>`.
   - `src/frontmatter_scan.rs` (`split_top_level_key_colon`): Uses `serde_yaml::from_str::<String>` solely to unescape double-quoted top-level mapping keys (`"a:b": ...`).
   - `src/patcher_list.rs` (`verify_single_list_field_yaml`): Validates surgically appended or removed block-list snippets against the expected `Vec<serde_json::Value>`.
2. **`fes2-model`:**
   - `KbSchema::parse_yaml`: Deserializes `kb.yaml` via `serde::Deserialize`.
   - `jcs.rs` (`yaml_value_to_jcs_json`): Converts YAML values to RFC 8785 JCS JSON (rejecting non-finite floats and non-string mapping keys).
3. **`fes2-protocols` & `fes2-engine`:**
   - Protocol binding parsing now uses typed `ProtocolBindings` (`schema_protocols.rs` and `ops_queue_helpers.rs` no longer use `serde_yaml::Value`), though passthrough `extra`/`unknown` maps on schema structs and `kb.yaml` compatibility helpers (`protocol_bindings.rs`, `schema.rs`, `schema_compat.rs`, `version.rs`, `meta_decl.rs`) still hold `serde_yaml::Value` pending Phase 2.
4. **`fes2-surfaces`:**
   - Read-only `--format yaml` CLI output rendering (~11 `serde_yaml::to_string` calls on `Serialize` outcomes).

---

## 3. Candidate Comparison

| Criterion | `serde_yaml 0.9` (Current) | `yaml-rust2 0.9` (In `Cargo.lock`) | `serde-saphyr` (`saphyr`) | `serde_yaml_ng` |
| :--- | :--- | :--- | :--- | :--- |
| **Maintenance** | Archived (`+deprecated`) | Maintenance mode (authors moved active work to `saphyr`) | Actively maintained (`saphyr-rs` org) | Community fork of `serde_yaml` |
| **Memory safety** | Depends on `unsafe-libyaml` (C2Rust raw pointers) | 100% safe Rust | 100% safe Rust (`#![forbid(unsafe_code)]`) | Still depends on `unsafe-libyaml` |
| **Native `serde` (`Deserialize` / `Serialize`)** | Yes | **No** (AST `Yaml` enum only; requires manual `Yaml -> Value` / custom `Deserializer` glue for `KbSchema` and `--format yaml`) | **Yes** (direct streaming `serde` deserializer & serializer without intermediate AST allocation) | Yes (drop-in fork) |
| **YAML 1.2 Core Schema** | Mostly YAML 1.2, with quirks (`=` value key, singleton map tags) | YAML 1.2 Core Schema (`YamlLoader`) | YAML 1.2 Core Schema with explicit toggles for strict booleans, legacy octals (`0777`), and duplicate-key policy | Same quirks as `serde_yaml 0.9` |
| **DoS / Alias-bomb & Duplicate-key controls** | Relies on FeS2's pre-parse `check_unsafe_yaml_constructs` | No built-in alias expansion budget; preserves `Hash` order via `hashlink` | Built-in alias expansion budgets + configurable `DuplicateKeyPolicy::Error` + line/column spans | Same as `serde_yaml 0.9` |
| **Offline availability today** | In `Cargo.lock` | In `Cargo.lock` | Requires online `Cargo.lock` update | Requires online `Cargo.lock` update |

### Why Not Switch Production Directly to `yaml-rust2 0.9` Offline?

Although `yaml-rust2 = "0.9.0"` is already in `Cargo.lock`, promoting it to the sole production parser has two drawbacks:

1. **No `serde` implementation:** `KbSchema` (`crates/fes2-model`) and `--format yaml` (`crates/fes2-surfaces`) rely heavily on `#[derive(Serialize, Deserialize)]` with `#[serde(flatten)]`, `#[serde(untagged)]`, and enum tagging. Bridging `yaml_rust2::Yaml` through `serde_json::Value` loses YAML line/column error locations on `kb.yaml` syntax/schema errors and still leaves `--format yaml` needing a serializer.
2. **Collapsing the differential oracle (`ADR-0006` §3.2):** `patch_oracle.rs`, `m3_patcher_hardening.rs`, `m3_patcher_edge_cases.rs`, and `m3_patcher_stage3.rs` currently achieve high confidence specifically because production frontmatter parsing and emitted YAML are cross-checked by **two independent parser implementations** (`libyaml` vs `yaml-rust2`). Making `yaml-rust2` both the parser-under-test and the test oracle would turn differential tests into tautologies, and `yaml-rust2`'s own maintainers recommend `saphyr` / `serde-saphyr` for new `serde` workloads.

### Why Not `serde_yaml_ng`?

`serde_yaml_ng` un-archives the crate name on crates.io, but retains `unsafe-libyaml` underneath. It does not eliminate the C2Rust `unsafe` attack surface on untrusted Markdown/YAML inputs.

---

## 4. Recommended Target & Two-Phase Migration Plan

**Recommendation:** Adopt **`serde-saphyr`** as the workspace `serde` YAML 1.2 engine in an online dependency-update PR, while retaining **`yaml-rust2`** (or `saphyr` vs `yaml-rust2` cross-check) in `fes2-patch` `[dev-dependencies]` and keeping `fes2-patch`'s pre-parse `check_unsafe_yaml_constructs` guard (`UNSAFE_YAML_CONSTRUCT` on `&anchor`, `*alias`, `<<:`, duplicate top-level keys, and root flow mappings).

### Phase 1: Isolate YAML Behind Narrow Internal Seams (Offline-Clean)

- [x] **Eliminate JSON/YAML library dependence from frontmatter emission (`yaml_emit.rs`):** All scalar, nested `object`, and `list`-of-`object` edits emit deterministic, YAML 1.1/1.2 hazard-quoted block YAML directly without `serde_yaml::to_string` or `serde_json::to_string`.
- [x] **`O(1)` frontmatter decoding seam (`fes2-patch`):** `apply_patch_ops` isolates YAML decoding behind `document::parse_frontmatter_values(&str) -> Result<BTreeMap<String, serde_json::Value>, FesError>` (eliminating `N + 2` per-op full-document re-parses while preserving the post-patch verification oracle) and exposes only `serde_json::Value` on `ParsedEntry` and `LazyParsedEntry`.
- [x] **Typed `ProtocolBindings` & JCS `sha256:` field hashing (`m4-unify-field-hash-and-typed-protocol-bindings`):** Replaced untyped `TypeSpec.protocols` maps with typed `ProtocolBindings` and converged `field:<name>` anchors onto RFC 8785 JCS `sha256:` hashing over `serde_json::Value` (`schema_protocols.rs` and `ops_queue_helpers.rs` no longer depend on `serde_yaml::Value`).
- [x] **Remove remaining `serde_yaml::Value` passthrough maps:** Converted all remaining public `extra`/`unknown` passthrough maps in `protocol_bindings.rs`, `schema.rs`, `schema_compat.rs`, `schema_pack.rs`, `version.rs`, and `meta_decl.rs` to `serde_json::Value`.
- [x] **Phase 2 Cutover Completed (Single Pure-Rust YAML 1.2 Stack):** Removed `serde_yaml 0.9` and `unsafe-libyaml` completely from `Cargo.toml` and `Cargo.lock`. All YAML parsing and `--format yaml` rendering across `fes2-model`, `fes2-patch`, `fes2-engine`, and `fes2-surfaces` now route through `fes2_model::yaml` backed solely by pure-Rust `yaml-rust2` (`yaml12.rs` Core Schema + nesting/alias caps + `serde_json::Value` AST), keeping builds 100% offline-clean with zero C/unsafe YAML code.

### Phase 2 as first planned: cutover to `serde-saphyr` (not used)

Replaced by the `yaml-rust2` cutover above. Kept for the reasoning.

Execute in a dedicated dependency PR with network access to crates.io:

1. **Workspace dependency swap (`Cargo.toml` & `Cargo.lock`):**
   - Add `serde-saphyr` to `[workspace.dependencies]`.
   - Configure a single shared `fes2_model::yaml` options profile enforcing YAML 1.2 Core Schema semantics:
     - `duplicate_keys`: error (aligns with `ErrorCode::UnsafeYamlConstruct`).
     - `strict_booleans` / YAML 1.2 Core Schema: unquoted `yes`, `no`, `on`, `off`, `y`, `n` remain strings (`"yes"`), matching `serde_yaml 0.9` and `docs/meta-format.md` JCS hashing rules, while `yaml_emit.rs` continues double-quoting them on write for YAML 1.1 reader safety (`PyYAML`).
     - `legacy_octal_numbers = false`: leading-zero unquoted tokens (`0123`, `06037` FIPS codes) parse under YAML 1.2 rules rather than silent YAML 1.1 base-8 conversion.
     - Bounded alias budget as defense-in-depth behind `check_unsafe_yaml_constructs` (and covering `kb.yaml` parsing).
2. **Replace the 3 internal `fes2-patch` sites:**
   - Replace `serde_yaml::from_str` in `document::parse_frontmatter_values` and `patcher_list::verify_single_list_field_yaml` with `serde_saphyr::from_str_with_options`.
   - Replace `serde_yaml::from_str::<String>(key_raw)` in `frontmatter_scan::split_top_level_key_colon` with a ~30-line pure-Rust YAML double-quoted escape decoder (`\"`, `\\`, `\n`, `\r`, `\t`, `\0`, `\xNN`, `\uNNNN`, `\UNNNNNNNN`).
3. **Replace `fes2-model` & `fes2-surfaces` adapters:**
   - Switch `KbSchema::parse_yaml` to `serde_saphyr::from_str_with_options`, mapping duplicate-key or syntax errors to `ErrorCode::ValidationFailed` / `ErrorCode::SchemaMismatch`.
   - Switch `--format yaml` CLI output in `fes2-surfaces` to `serde_saphyr::to_string`.
   - Remove `serde_yaml` from all `Cargo.toml` manifests and verify `cargo tree` contains zero `serde_yaml` or `unsafe-libyaml` nodes.
4. **Verification Gate:**
   - All `fes2-patch` proptests (`patch_oracle.rs`, `replace_body_proptest.rs`, `wave_d_patcher_block_yaml.rs`) must pass with `yaml-rust2` retained as an independent differential parser.
   - All 15 `tests/conformance/meta/` vectors (`meta_format_conformance.rs`) and `m4_user_kb_compat_corpus.rs` fixtures (BOM, CRLF, PyYAML zero-indented lists, YAML 1.1 scalar round-trips) must pass unchanged.
