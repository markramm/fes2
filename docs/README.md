# FeS2 Documentation Index

Task-oriented map of FeS2 (`fes2` / `fes`) documentation across user guides, wire contracts, architecture, and contributor standards.

---

## Start Here & Core Concepts

| Document | Audience | What It Covers |
| :--- | :--- | :--- |
| [`README.md`](../README.md) | New users & evaluators | Alpha pitch, `v0.1.0` install (`curl \| sh`, Homebrew, `cargo-binstall`), 30-second before/after and `fes demo`, 3-rung onboarding ladder, shipped capabilities vs. roadmap |
| [`docs/how-fes2-edits-your-files.md`](how-fes2-edits-your-files.md) | KB authors & engineers | Surgical byte-preserving patching, YAML 1.1/1.2 quoting, whole-file & layer CAS guards, and `.kb/meta/` separation |
| [`docs/kb-yaml-reference.md`](kb-yaml-reference.md) | KB authors & schema designers | Complete `kb.yaml` v2 reference: field types, nested `object.properties` & `list.items`, `relations:` topologies, `state_machine` & `state_requirements` (`any_item_matches`), `unique_while_open`, `protocols`, `orient_profiles`, `ignore_globs`, and CLI nested-value authoring |
| [`docs/architecture.md`](architecture.md) | Engineers & integrators | 6-crate DAG, 3-tier storage, byte-preserving CAS patcher, epistemic lattice, `ReadScope`/authz seams, daemon/MCP/CLI surfaces |
| [`kb/design.md`](../kb/design.md) | Architects & contributors | FeS2's twelve design principles, non-goals, shipped vs. planned ledger, architecture map |
| [`kb/adrs/`](../kb/adrs/) | Contributors & reviewers | Governing Architecture Decision Records (`ADR-0001` through `ADR-0010`) |

---

## Using FeS2 with AI Agents & External Pipelines

| Document | Audience | What It Covers |
| :--- | :--- | :--- |
| [`docs/agent-integrations.md`](agent-integrations.md) | AI agent users & harness builders | Copy-paste setup for **Claude Code**, **Claude Desktop**, **Antigravity IDE/CLI**, **Codex**, **Cursor**, and **Pi**; CLI vs. 15-tool MCP vs. `fes2 serve`; skill installs & shell piping |
| [`docs/proviso-integration.md`](proviso-integration.md) | Fact-checkers & research engineers | Composing FeS2 with [Proviso](https://github.com/pyrite-wiki/proviso): verifiable captures, `fes meta sweep --from-proviso`, typed epistemic outcomes, archive digests, and `set -o pipefail` capture idioms |
| [`docs/fes-lint-action.md`](fes-lint-action.md) | Maintainers & CI authors | Reusable `fes lint` GitHub Action: PR annotations for broken links, schema errors and stale claims; inputs, outputs, and `v0.1.0` packaging consistency |
| [`docs/adr-0005-benchmark.md`](adr-0005-benchmark.md) | Evaluators & agent builders | Reproducible ADR-0005 benchmark (`benches/adr0005_loop_benchmark.py`): raw grep/read vs. `fes orient`, `query` + `links`, and `meta stale-diff` on tokens, latency, and stale-claim catch rate |
| [`docs/org-transfer-checklist.md`](org-transfer-checklist.md) | Maintainers | Single-switch checklist for updating manifests, scripts, templates, and docs for `markramm/fes2` → `pyrite-wiki/fes2` |

---

## Wire Contracts, Security & Migration

| Document | Audience | What It Covers |
| :--- | :--- | :--- |
| [`docs/json-contracts.md`](json-contracts.md) | Tool & UI developers | Canonical `FesError` envelope & exit codes, HTTP `/api/v2/rpc` + SSE + session cookie security, `QueryOutcome`, `SectionOutcome`/`Patch`, 15-tool MCP contracts, queue claim gates, and `EpistemicSummary` `ReadScope` redaction |
| [`docs/api-versioning.md`](api-versioning.md) | API clients & operators | `/api/v2` additive vs. `/api/v3` breaking policy, deprecation headers, `GET /api/v2` capability discovery, MCP 15-tool contract versioning, `kb.yaml` & SQLite index compatibility, and checksummed release upgrades |
| [`docs/shadow-trial.md`](shadow-trial.md) | Migrating v1 operators | Installing `fes2`/`fes`, multi-KB `~/.config/fes2/config.toml`, declared `meta_fields:` extraction & `--inline`, standalone `scripts/fes2-legacy-tools.py` cleanup helpers, hybrid search, and zero-regression smoke checklist |
| [`docs/v1-cutover-and-extension-boundaries.md`](v1-cutover-and-extension-boundaries.md) | Production teams | Settled native cutover strategy (no v1 shim), phased cutover + rollback checklist, and external adapter boundaries for legacy imperative v1 plugin hooks |
| [`docs/yaml-parser-migration.md`](yaml-parser-migration.md) | Maintainers & contributors | Technical evaluation and two-phase migration plan off archived `serde_yaml 0.9` (`unsafe-libyaml`) to pure-Rust `serde-saphyr` while preserving offline builds and differential `yaml-rust2` oracles |

---

## Contributing & Governance

| Document | Audience | What It Covers |
| :--- | :--- | :--- |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | Human contributors | Local Rust toolchain setup, `cargo-nextest` tiers, clippy/health checks, branch & PR workflow |
| [`AGENTS.md`](../AGENTS.md) | AI coding agents | Repo layout, dogfooded `kb/` workflow, non-negotiable engineering rules, red-first testing |
| [`SECURITY.md`](../SECURITY.md) | Security researchers & operators | Vulnerability disclosure and loopback/containment security model |
| [`CODE_OF_CONDUCT.md`](../CODE_OF_CONDUCT.md) | Community members | Contributor community standards |
| [`kb/standards/`](../kb/standards/) | Contributors | Programmatic validations (`val-*`) and engineering judgment conventions (`conv-*`) |
