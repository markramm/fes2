---
id: val-patch-and-rebuild-oracles
title: "Independent YAML 1.1/1.2 patch oracle and SQLite rebuild-equivalence property suite"
type: validation
category: storage
check_command: "cargo nextest run -p fes2-patch -p fes2-index -- proptest"
pass_criteria: "100% of untouched byte spans survive unchanged; patched files parse identically in YAML 1.2 and strict YAML 1.1 checks; incremental SQLite state equals fresh rebuild from disk across randomized operation sequences."
validates:
  - adr-0001
  - adr-0002
  - adr-0006
  - fes2-patch
  - fes2-index
  - fes2-protocols
tags:
  - storage
  - proptest
  - invariants
---

# Independent YAML 1.1/1.2 patch oracle and SQLite rebuild-equivalence property suite

Pins the two foundational data-integrity promises of `[[adr-0001]]` and `[[adr-0002]]`:

1. **Independent patch oracle (`fes2-patch`):** `proptest` generates files with comments, blank lines, quotes, leading-zero numbers, `"yes"`/`"no"` scalars, CRLF, and UTF-8 BOMs, asserting exact byte preservation outside edited spans and clean parsing across independent YAML 1.2 and YAML 1.1 validators.
2. **Derived-state equivalence (`fes2-index` & `fes2-protocols`):** Stateful `proptest` executes randomized sequences of `create`, `patch`, `move`, `delete`, and `meta` appends and asserts `canonical_dump(incremental_db) == canonical_dump(rebuilt_db)`.
