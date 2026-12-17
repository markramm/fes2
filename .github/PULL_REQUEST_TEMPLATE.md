## Summary

<!-- What changed and why? Link related issues or `kb/backlog/` items. -->

-

## Design & Surface Notes

<!-- Note any CLI flags, JSON/MCP/REST contract changes, or ADR updates. Remove if N/A. -->

-

## Verification Checklist

- [ ] `cargo fmt --all -- --check` passes
- [ ] `python3 scripts/check-code-health` passes (600-line `.rs` cap + 6-crate DAG)
- [ ] `cargo clippy --workspace --all-targets --no-default-features -- -D warnings` passes
- [ ] `cargo test --workspace --no-default-features` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
- [ ] Red-first verification run (`./scripts/verify-red <test_filter>`) for bugfixes / behavioral changes (or noted why `--bootstrap` / `--refactor` / docs-only)
- [ ] Dogfooded KB lint passes (`cargo run --locked -p fes2-surfaces --bin fes -- -C kb lint --format text`)
- [ ] Public-hygiene check: zero local absolute paths, secrets, or unredacted private data; staged via explicit `git add <path>`
