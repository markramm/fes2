# Contributing to FeS2

Thank you for helping build FeS2. Before writing code, read [`kb/design.md`](kb/design.md) and [`AGENTS.md`](AGENTS.md) so your changes fit the workspace architecture, trust boundaries, and engineering guardrails.

All contributors are expected to follow our [Code of Conduct](CODE_OF_CONDUCT.md). For security-sensitive issues, please follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## Prerequisites & Local Setup

1. **Rust 1.89+**: [`rust-toolchain.toml`](rust-toolchain.toml) selects `stable` with `rustfmt` and `clippy`.
2. **C toolchain**: Required to compile bundled SQLite (`rusqlite`).
3. **Python 3.11+**: Used by [`scripts/check-code-health`](scripts/check-code-health).
4. **Install the git pre-push hook**:

```bash
./scripts/install-hooks.sh
```

This configures `core.hooksPath` to `.githooks/` so formatting, code-health guardrails, hygiene checks, `--no-default-features` Clippy + tests, and `fes -C kb lint` run automatically before every push.

> **Feature flags:** Default features include `semantic` (local ONNX embeddings via `fastembed`). For fast inner-loop compilation without ONNX/network dependencies, pass `--no-default-features`. CI verifies both `--no-default-features` and default features.

## Branching & Git Worktree Workflow

- Never commit directly to `main`. Create a focused branch (`feat/<slug>`, `fix/<slug>`, `docs/<slug>`, `chore/<slug>`).
- When working across parallel tasks or agent sessions, isolate each branch in a **git worktree** rather than sharing one checkout:

```bash
git worktree add ../worktrees/<slug> -b feat/<slug> main
# Optional: share target/ across worktrees to avoid recompiling dependencies
export CARGO_TARGET_DIR="$(pwd)/target"
```

- **Always stage explicit file paths:** Use `git add path/to/file` — never `git add -A`, `git add -u`, or `git add .`. This prevents accidental commits of untracked scratch files, editor state, or stray local fixtures.

## Using the Dogfooded Project KB (`fes -C kb`)

FeS2 maintains its own design documents, ADRs, component specs, standards, and pull-kanban backlog inside [`kb/`](kb/). Use the built `fes` binary to inspect and validate it before and after changes:

```bash
# Quickstart alias (or use an installed `fes` binary directly)
alias fes-dev='cargo run -q --no-default-features -p fes2-surfaces --bin fes --'

# Inspect project KB overview and declared schema
fes-dev -C kb orient --format text
fes-dev -C kb schema

# Search ADRs, standards, components, and backlog items
fes-dev -C kb query "path containment"

# Inspect dispatchable pull-kanban work items
fes-dev -C kb queue ready

# Validate KB schema, links, topologies, and epistemic consistency (must pass with 0 errors)
fes-dev -C kb lint --format text
```

- The derived SQLite WAL index lives outside Git under `$XDG_CACHE_HOME/fes2/` (or `FES2_CACHE_DIR`), so running `fes -C kb` never dirties your working tree.
- When you encounter CLI, MCP, or workflow friction (including silent workarounds), log a redacted report in [`feedback/`](feedback/README.md) or file a **Hallway Usability Friction** issue.

## Non-Negotiable Engineering Guardrails (ADR-0006)

Every change is checked against [`kb/adrs/0006-rust-anti-sprawl-and-test-architecture.md`](kb/adrs/0006-rust-anti-sprawl-and-test-architecture.md):

- **Respect user bytes:** Existing `.md` entries are never deserialized into structs and re-serialized. All mutations go through `crates/fes2-patch/` under per-KB advisory `flock` and whole-file `blake3` `content_hash` CAS.
- **Strict 6-crate DAG:** Dependencies flow strictly leaf-to-top (`fes2-model -> fes2-patch -> fes2-protocols -> fes2-index -> fes2-engine -> fes2-surfaces`). Surface crates never depend on `rusqlite`, `fes2-index`, or `fes2-patch`. Enforced by `python3 scripts/check-code-health`.
- **Boring, Go-legible Rust:** Workspace `[workspace.lints]` forbids `unsafe_code` and denies `unused_must_use`, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `too_many_lines` (`<= 100` lines), `too_many_arguments` (`<= 6` args), and `wildcard_enum_match_arm` in non-test code. Every `.rs` source file must stay `<= 600` lines (`scripts/check-code-health`).
- **No internal mocks:** `mockall` and internal service mocks are banned. Write integration tests against real `TempDir` KBs, real SQLite WAL databases, and real CLI/daemon processes, plus `proptest` patcher and rebuild-equivalence oracles.
- **Public hygiene:** Never commit local absolute paths, real private investigative subjects, credentials, or unredacted user data. Use neutral synthetic fixtures (`<person-a>`, `<vendor-b>`).

## Red-First Verification (`scripts/verify-red`)

When fixing a bug or changing observable behavior, prove your new test fails on the base revision before passing on your branch using [`scripts/verify-red`](scripts/verify-red):

```bash
# Run a specific integration test against base (default: HEAD~1) and HEAD in a disposable worktree
./scripts/verify-red <test_filter> main
```

`scripts/verify-red` shares `CARGO_TARGET_DIR` to stay fast, verifies that the test compiles and fails on an assertion against base, confirms it passes on your working tree, and records a receipt in `.git/fes2-red-receipt.json`.

- **New public API that cannot compile on base:** `./scripts/verify-red --bootstrap`
- **Behavior-preserving refactor covered by existing tests:** `./scripts/verify-red --refactor`
- **Verify receipt freshness:** `./scripts/verify-red --check-receipt`

## Verification & PR Checklist

Run the full check suite matching [`.github/workflows/ci.yml`](.github/workflows/ci.yml) before opening or updating a pull request (or run `FES2_PREPUSH_FULL=1 git push` to run both feature sets in the pre-push hook):

```bash
cargo fmt --all -- --check
python3 scripts/check-code-health
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
cargo test --workspace --no-default-features
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run --locked -p fes2-surfaces --bin fes -- -C kb lint --format text
```

Before opening a PR, verify every item in [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md):

1. Summary clearly states **what** changed, **why**, and links any relevant issue or `kb/backlog/` item.
2. Formatting, `scripts/check-code-health`, Clippy (`-D warnings`), and tests pass for both `--no-default-features` and default features.
3. Red-first verification (`./scripts/verify-red`) was run for bugfixes and behavior changes.
4. Dogfooded KB lint (`fes -C kb lint`) passes cleanly.
5. Diff is free of local paths, secrets, or private data, and was staged with explicit `git add <path>` commands.

## Licensing

By submitting a contribution, you agree to dual-license your changes under `MIT OR Apache-2.0`, matching [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
