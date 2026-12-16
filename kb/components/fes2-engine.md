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

- **`KbHandle` & Library Trust Boundary (`ADR-0003` §2, `ADR-0006` §1):** Loads `~/.config/fes2/config.toml` and walk-up `.fes2-library.toml`, enforces `trusted_library_files` path containment, and mints the opaque `KbHandle` required by all inner operations.
- **`Engine::execute(Request) -> Result<Outcome, FesError>`:**
  - Acquires per-KB `flock` + verifies whole-file `blake3` CAS + runs `TypeSpec` & `Protocol` validation + `fsync`/atomic `rename` + synchronous SQLite index projection on every write.
  - Executes persona-oriented UX projections (`ADR-0005`): role-profiled, word-budgeted `orient` (with 2-hop traversal, line offsets, `left_out`, and atomic `--claim`), epistemic `query` planning, `queue` workflows, `lint`, `feedback`, `migrate`, and Milestone 2's path-scoped `commit`.
