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
```

Let each worktree keep its own `target/`. Do not point `CARGO_TARGET_DIR` at one folder for several worktrees: it has led to testing the wrong branch.

### The cycle for every change

1. **Code** on a branch in its own worktree.
2. **Review and test:** get a cold review of the diff and, from inside the worktree, run every check in [Verification & PR Checklist](#verification--pr-checklist). `scripts/heavy_lock -- bash .githooks/pre-push` is a quick first pass, not the whole list. Git runs that hook on push only if you set `git config core.hooksPath .githooks`, so do not assume it ran.
3. **Fix** what the review and tests find, then test again.
4. **Push** the branch and open or update the PR.
5. **Remove the worktree**, every time, without waiting for the merge. Each one can hold several GB of build output.

From the main checkout:

```bash
git fetch origin
git -C ../worktrees/<slug> status --short                       # must print nothing
git -C ../worktrees/<slug> log --oneline origin/<branch>..HEAD  # must print nothing
git -C ../worktrees/<slug> status --short --ignored             # deleted too: copy out anything but build output
git worktree remove ../worktrees/<slug>                         # never --force
```

The branch stays. When a PR needs more changes, add a worktree for it again, from the main checkout, and repeat the cycle:

```bash
git fetch origin
git worktree add ../worktrees/<slug> <branch>
git -C ../worktrees/<slug> merge --ff-only origin/<branch>
```

Remove only worktrees you created; others may belong to a running agent.

### Working in a worktree

- **Always stage explicit file paths:** Use `git add path/to/file` — never `git add -A`, `git add -u`, or `git add .`. This prevents accidental commits of untracked scratch files, editor state, or stray local fixtures.
- **Serialize heavy runs across worktrees (`scripts/heavy_lock`):** Full workspace test runs, `scripts/verify-red`, and benchmarks can saturate workstation CPU, RAM, or disk when multiple worktrees run simultaneously. Wrap heavy invocations with [`scripts/heavy_lock`](scripts/heavy_lock):

```bash
# Wait for exclusive kernel flock ($XDG_CACHE_HOME/fes2/heavy.lock, or ~/.cache/fes2/heavy.lock)
scripts/heavy_lock -- cargo test --workspace --no-default-features

# Fail cleanly with exit code 124 if not acquired within 30 seconds, or fail immediately
scripts/heavy_lock --timeout 30 -- cargo test --workspace
scripts/heavy_lock --non-blocking -- cargo test --workspace
```

`scripts/heavy_lock` uses POSIX `fcntl.flock`, writes PID/command diagnostics after acquiring the lock, forwards the child exit code, and releases automatically on normal exit or crash/`SIGKILL` (override the lock path in tests via `FES2_HEAVY_LOCK_PATH`).

### Keeping build output small

A full check run (Clippy and tests, with and without default features) leaves several GB in `target/debug`, and it grows as you work.

- **Clean debug output:** `cargo clean --profile dev` removes `target/debug` and keeps `target/release`. It also keeps `target/verify-red-base`, which you can delete at any time. Plain `cargo clean` deletes everything in `target/`, including a release `fes` that your `PATH` may reach through a symlink.
- **Short-lived worktrees and agent runs:** `export CARGO_INCREMENTAL=0` skips the state cargo saves to speed up small rebuilds. Leave it unset where you edit and rebuild often.
- **Builds outside the repository:** if you point a build at a temporary folder, delete the folder when you finish.
- **Debug info:** workspace crates build with `debug = "line-tables-only"`, so backtraces show file and line, but a debugger cannot show local variables. For a debugger session, build with `CARGO_PROFILE_DEV_DEBUG=full`.

## Using the Dogfooded Project KB (`fes -C kb`)

FeS2 maintains its own design documents, ADRs, component specs, standards, and pull-kanban backlog inside [`kb/`](kb/). Use the built `fes` binary to inspect and validate it before and after changes:

```bash
# Quickstart alias (or use an installed `fes` binary directly)
alias fes-dev='cargo run -q --no-default-features -p fes2 --bin fes --'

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
- **Strict 6-crate DAG:** Dependencies flow strictly leaf-to-top (`fes2-model -> fes2-patch -> fes2-protocols -> fes2-index -> fes2-engine -> fes2`). Surface crates never depend on `rusqlite`, `fes2-index`, or `fes2-patch`. `fes2-conformance` stands outside it: it depends on no `fes2` crate and none depends on it. Enforced by `python3 scripts/check-code-health`.
- **Boring, Go-legible Rust:** Workspace `[workspace.lints]` forbids `unsafe_code` and denies `unused_must_use`, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `too_many_lines` (`<= 100` lines), `too_many_arguments` (`<= 6` args), and `wildcard_enum_match_arm` in non-test code. Every `.rs` source file must stay `<= 600` lines (`scripts/check-code-health`).
- **No internal mocks:** `mockall` and internal service mocks are banned. Write integration tests against real `TempDir` KBs, real SQLite WAL databases, and real CLI/daemon processes, plus `proptest` patcher and rebuild-equivalence oracles.
- **One integration test program per crate:** Add a new file under `crates/<crate>/tests/` and declare it in `tests/integration/main.rs`, or it never runs (`scripts/check-code-health` fails until you do). Tests that change environment variables belong in `fes2-engine`'s `tests/env/main.rs` and must hold its `env_lock`. Run one file with `cargo test -p <crate> --test integration <file_name>::`.
- **Public hygiene:** Never commit local absolute paths, real private investigative subjects, credentials, or unredacted user data. Use neutral synthetic fixtures (`<person-a>`, `<vendor-b>`).
- **Protected pins stop-rule (`scripts/protected_pins.json`):** Security/write-safety `guards`, conformance/schema `goldens`, wire/architecture `contract_tests`, and shrink-only `ratchets` are declared in [`scripts/protected_pins.json`](scripts/protected_pins.json) and enforced in CI by [`scripts/check-protected-pins.py`](scripts/check-protected-pins.py).
  - Verify manifest integrity locally with `python3 scripts/check-protected-pins.py --verify-manifest`.
  - Check a branch diff with `python3 scripts/check-protected-pins.py --diff main..HEAD`.
  - Renaming a protected file is allowed when the manifest names the new path under the same kind; the renamed file is still checked for removed or ignored tests.
  - **Stop-rule:** Additive tests and tighter assertions are allowed, but deleting a protected pin, removing a `#[test]` function, adding `#[ignore]`, or introducing new entries into a shrink-only ratchet allowlist fails CI. Stop and ask a maintainer rather than weakening a pin; intentional breaking changes require an explicit maintainer override (`--allow-pin-change` or `PR_ALLOW_PIN_CHANGE=1`) documented in the PR description.

## Red-First Verification (`scripts/verify-red`)

When fixing a bug or changing observable behavior, prove your new test fails on the base revision before passing on your branch using [`scripts/verify-red`](scripts/verify-red):

```bash
# Run a specific integration test against base (default: HEAD~1) and HEAD in a disposable worktree
./scripts/verify-red <test_filter> main
```

`scripts/verify-red` builds the base in its own `target/verify-red-base`, so cargo does not take the base's build for your working tree's. The first run there compiles every dependency again; later runs reuse them. The script verifies that the test compiles and fails on an assertion against base, confirms it passes on your working tree, and records a receipt in `.git/fes2-red-receipt.json`.

- **New public API that cannot compile on base:** `./scripts/verify-red --bootstrap`
- **Behavior-preserving refactor covered by existing tests:** `./scripts/verify-red --refactor`
- **Verify receipt freshness:** `./scripts/verify-red --check-receipt`

## Changelog Fragments (`changelog.d/`) & Release Rehearsal (`scripts/release`)

User-facing changes add a one-file-per-change fragment under [`changelog.d/`](changelog.d/README.md) named `<slug>.<category>.md` (`added`, `changed`, `fixed`, `security`, `docs`, `removed`) instead of editing `CHANGELOG.md` directly. This prevents `CHANGELOG.md` merge conflicts across parallel branches.

Before cutting or rehearsing a release, run the dry-run-first release rehearsal script [`scripts/release`](scripts/release):

```bash
# Default safe mode (--dry-run): read-only validation + CHANGELOG preview
scripts/release --dry-run

# Rehearse against an already-built binary with machine-readable JSON output
scripts/release --dry-run --fes-bin target/release/fes --format json

# Rehearse while local changes are still uncommitted (warns instead of failing clean-tree check)
scripts/release --dry-run --allow-dirty
```

`scripts/release` verifies SemVer formatting, clean git worktree, version alignment (`Cargo.toml`, workspace crates, `package.json`, `docs/api-versioning.md`, CLI `CARGO_PKG_VERSION`), `changelog.d/` fragment structure and assembled preview, `scripts/check-code-health`, `scripts/check-protected-pins.py --verify-manifest`, recent GitHub Actions `main` CI status (skippable offline via `--skip-ci-check`), and isolated `FES2_DENY_DEFAULT_CACHE=1` binary smoke checks (`--version`, `version --format json`, `init`, `create`, `get`, `lint`). Passing `--execute` (only on a clean worktree with all gates green) updates `CHANGELOG.md`, removes consumed fragments, commits `chore(release): v<version>`, and creates the annotated `v<version>` git tag (or skips tagging with `--no-tag`).

## Verification & PR Checklist

Run the full check suite matching [`.github/workflows/ci.yml`](.github/workflows/ci.yml) before opening or updating a pull request (or run `FES2_PREPUSH_FULL=1 git push` to run both feature sets in the pre-push hook):

```bash
cargo fmt --all -- --check
python3 scripts/check-code-health
python3 scripts/check-protected-pins.py --verify-manifest
python3 -m unittest discover -s scripts/tests -v
scripts/heavy_lock -- cargo clippy --workspace --all-targets --no-default-features -- -D warnings
scripts/heavy_lock -- cargo test --workspace --no-default-features
scripts/heavy_lock -- cargo clippy --workspace --all-targets -- -D warnings
scripts/heavy_lock -- cargo test --workspace
cargo run --locked -p fes2 --bin fes -- -C kb lint --format text
```

In CI, a pull request that changes only prose or KB records (`*.md` at the root, in `docs/`, `kb/`, `changelog.d/` or `feedback/`, plus `kb/.kb/meta/*.jsonl`) skips the build matrix and runs only the hygiene, KB lint and doc-test jobs, on Linux. `scripts/ci_scope.py` holds the rule. Any other file runs clippy and all tests on Linux and Windows, as does every push to `main`. `CI Result` reports the outcome in both cases. Branch protection on `main` requires it, and requires the branch to be up to date with `main`, so two pull requests that each pass alone cannot break `main` together.

Each system in the build matrix also grades the built `fes` against the shared KB format conformance suite, mirrored from Pyrite in `tests/conformance/pyrite/`. To do the same locally:

```bash
cargo build -p fes2 -p fes2-conformance --bin fes --bin fes2-conformance
FES2_CONFORMANCE_CLI=target/debug/fes target/debug/fes2-conformance \
  --suite tests/conformance/pyrite --adapter "python3 scripts/conformance-adapter.py" --level L0
```

`.github/workflows/deps.yml` runs `cargo deny` against [`deny.toml`](deny.toml) when dependencies change and once a week: known vulnerabilities, yanked versions, licences and sources. It is separate from `CI Result`. A new licence fails until it is added to `deny.toml`.

`.github/workflows/release.yml` builds nothing for publication unless the tag equals the workspace version in `Cargo.toml` and `CI Result` passed on the tagged commit.

The same tests run on macOS in a separate workflow, `macOS (advisory)`, which `CI Result` does not wait for: GitHub often has no Mac free, and the job then ends with "not acquired by Runner" without testing anything. If it ran and a test failed, treat that as a real failure. Before a release, make sure it passed on the commit you will tag; re-run it if it never started.

Before opening a PR, verify every item in [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md):

1. Summary clearly states **what** changed, **why**, and links any relevant issue or `kb/backlog/` item.
2. Formatting, `scripts/check-code-health`, Clippy (`-D warnings`), and tests pass for both `--no-default-features` and default features.
3. Red-first verification (`./scripts/verify-red`) was run for bugfixes and behavior changes.
4. Dogfooded KB lint (`fes -C kb lint`) passes cleanly.
5. Diff is free of local paths, secrets, or private data, and was staged with explicit `git add <path>` commands.

## Licensing

By submitting a contribution, you agree to dual-license your changes under `MIT OR Apache-2.0`, matching [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
