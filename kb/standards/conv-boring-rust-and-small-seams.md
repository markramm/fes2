---
id: conv-boring-rust-and-small-seams
title: "Boring, Go-legible Rust and narrow pub interfaces"
type: convention
category: rust_style
governs:
  - adr-0006
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - rust
  - readability
  - design
---

# Boring, Go-legible Rust and narrow `pub` interfaces

Code in `FeS2` is written so an experienced Go, Java, or Python architect can read any crate's `src/lib.rs` in two minutes and audit design decisions without decoding clever Rust tricks:

- **Design the crate's `lib.rs` seam before implementing internals.** Keep `pub` types and traits minimal and documented; mark internal modules and helpers `pub(crate)`.
- **No custom macros where structs, enums, or traits work.** Avoid declarative `macro_rules!` and custom proc-macros in domain logic.
- **Owned types across boundaries.** Pass owned structs (`String`, `Vec<T>`, `KbHandle`) across module and crate seams; keep lifetime annotations (`'a`) confined to local zero-copy slice helpers inside `fes2-patch`.
- **Solve the model, not the symptom.** Before adding a branch or helper, check which single enforcement point owns the invariant (`[[design]]` Principle 10 & 12).
