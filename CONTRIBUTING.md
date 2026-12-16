# Contributing to FeS2

Thank you for helping build FeS2. Before writing code, read [`kb/design.md`](kb/design.md) and [`AGENTS.md`](AGENTS.md) so your changes fit the workspace architecture and guarantees.

## Setup

1. Install **Rust 1.89+** (`rust-toolchain.toml` selects `stable` with `rustfmt` and `clippy`) and Python 3.11+.
2. Install the repository's pre-push hook so formatting, size/DAG guardrails, Clippy, and tests run before every push:

```bash
./scripts/install-hooks.sh
```

## Non-Negotiable Engineering Guardrails

- **Respect user bytes:** Existing `.md` entries are never deserialized and re-serialized. All mutations go through `crates/fes2-patch/` under per-KB `flock` and whole-file `blake3` CAS.
- **Strict crate DAG & zero sprawl:** Dependencies flow one way (`fes2-model -> fes2-patch -> fes2-protocols -> fes2-index -> fes2-engine -> fes2-surfaces`), checked programmatically by `python3 scripts/check-code-health`.
- **Boring Rust lints:** Workspace `[workspace.lints]` forbids `unsafe` and denies `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `too_many_lines`, `too_many_arguments`, and `wildcard_enum_match_arm` across non-test code. Every `.rs` file must stay `<= 600` lines.
- **Red-first verification:** When fixing a bug or changing behavior, write a failing test first and verify it fails on the base revision (`./scripts/verify-red`) before fixing.
- **No internal mocks:** Write tests against real temporary KBs, real SQLite WAL files, and real CLI processes.

## Verification Checklist

Run the full check suite locally before pushing or opening a PR:

```bash
cargo fmt --check
python3 scripts/check-code-health
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

When staging changes, stage explicit file paths (`git add path/to/file`) rather than `git add -A`, `-u`, or `.`.

## Licensing

By submitting a contribution, you agree to dual-license your changes under MIT OR Apache-2.0, matching [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
