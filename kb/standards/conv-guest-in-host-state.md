---
id: conv-guest-in-host-state
title: "FeS2 is a guest in state it does not own (host configs, UndoLog rollback, and no ambient .env)"
type: convention
category: architecture
governs:
  - adr-0001
  - adr-0003
  - adr-0010
  - fes2-engine
  - fes2-surfaces
tags:
  - security
  - config
  - reliability
---

# FeS2 is a guest in state it does not own

Applies to any command that edits files owned by the user or another tool (MCP client configs, IDE/agent skill folders, operator TOML registries, Git hooks, and migration output trees):

1. **Never infer ownership from an entry's name or shape.** A user following the documentation writes the same name and shape that FeS2 generates. Decide from the file on disk as-is, never by assuming an entry belongs to FeS2.
2. **Preserve untouched bytes, comments, and symlinks — or refuse untouched.** Use lossless/comment-preserving editors (`toml_edit`, byte-preserving `fes2-patch`) and verify with a lossless no-op round-trip test.
3. **Reserve `--force` strictly for discarding user-written content.** Without `--force`, refuse lossy rewrites; with `--force`, print exactly what was replaced.
4. **Unwind compound writes with `UndoLog`.** Multi-step creation commands (`init`, `kb add`, `migrate --out`, client installers) record created paths and unwind in reverse order on failure — removing a file only if its bytes still match what FeS2 wrote, removing directories only while empty, never touching pre-existing files, and emitting `left_behind` diagnostics if rollback itself fails.
5. **Never read ambient `.env` files.** Untrusted repositories can supply `.env` files; runtime configuration comes strictly from explicit CLI flags, process environment variables, and trusted user config paths.
