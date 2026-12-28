---
id: fes2-engine
title: "fes2-engine: runs every request against the KBs of a library"
type: component
summary: "The one crate the CLI, daemon and MCP server call: it finds the KBs, authorizes the caller, runs reads and locked writes, and keeps the index in step."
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
  - adr-0009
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

`fes2-engine` is the one crate the surfaces call. The CLI, the daemon and the MCP server each
build a `Request`, hand it to `Engine::execute` with a `Principal`, and get back an `Outcome` or
a `FesError`. The engine finds the KBs, checks what the caller may do, runs the operation, and
keeps the SQLite index in step with the files. It depends on `fes2-model` (requests, outcomes,
schema types), `fes2-patch` (parsing and editing Markdown entries), `fes2-index` (the SQLite
index) and `fes2-protocols`.

## What it promises

- A KB is reached only through a `KbHandle`, and a handle exists only for a KB in the library
  the command resolved. See [[adr-0003]] and [[adr-0006]].
- A `.fes2-library.toml` may name a KB outside its own directory only when the user has
  trusted that file.
- Every request is authorized for the principal that sent it. A read-only KB refuses anything
  but reads. `init`, `migrate`, `feedback` and `cache gc` need host-admin rights. See
  [[adr-0009]].
- A write takes the per-KB lock (`.kb/.write.lock`) first, and takes it before the index opens
  a write transaction.
- A write is refused when the caller's `blake3` hash does not match the file on disk. A hash
  from a truncated read is refused too.
- Files are written to a temp file and renamed into place, so a reader never sees half a file.
- Entry and `.kb/meta/` paths must resolve inside the KB root. A symlink is refused.
- `fes commit` stages and commits the entries it was given and nothing else in the working
  tree. It refuses to run while a merge or rebase is in progress.
- A delete is journaled first, so a crash midway is finished on a later run.
- A multi-step write that fails undoes the files it created or changed, and reports any it
  could not undo.

## Layout

All paths are under `crates/fes2-engine/src/`.

- `lib.rs`: `Engine` and `EngineSession`, the public entry points.
- `session/`: maps each request to the function that runs it, and runs read-only requests
  concurrently.
- `authz.rs`: the `Authorizer` trait and `ScopedLibrary`, the library as one principal sees it.
- `library/`: finds the library for a directory, mounts its KBs, and resolves external
  archives of source files.
- `registry/`: the user's `config.toml` (the list of KBs) and trusted library files.
- `read/`: `query`, `get`, and resolving an entry reference to one file.
- `orient/`: `fes orient`, a brief of a KB or of one entry, held to a word budget.
- `write/`: `create`, `patch`, `move` and `delete`, with the hash checks and path checks.
- `validate/`: checks fields, ids and state transitions against the schema before a write.
- `meta/`: appends to and reads the `.kb/meta/*.jsonl` ledgers.
- `queue/`: the work queue over claimable entries: board, ready list, claim, release, review.
- `lint/`: `fes lint` findings for schema, links, relation topology and protocols.
- `artifact/`: source files and their derived layers, recorded in `.kb/artifacts/`.
- `migrate/`: `fes migrate`, which moves declared `meta_fields:` between frontmatter and
  ledgers.
- `commit/`: `fes commit` and the `git` calls behind it.
- `files/`: atomic writes, tree copies and the locks.
- `undo_log.rs`: the rollback journal for multi-step writes.
- `sync.rs`, `cache.rs`: bring the index up to date, and remove index databases of KBs that
  are gone.
- `schema.rs`, `claims.rs`, `complete.rs`: `fes schema` and `health`, `fes claims`, and shell
  completion.
- `init.rs`, `edit.rs`, `feedback.rs`: the commands of the same names.
- `lease_scope.rs`: says where a lease is recorded.
- `sha256.rs`: re-exports the hasher from `fes2-model`.

## Where to start reading

1. `crates/fes2-engine/src/lib.rs`: the module doc, then `Engine::execute_as`.
2. `crates/fes2-engine/src/session/dispatch.rs`: which function runs each `Request` variant.
3. `crates/fes2-engine/src/library/mod.rs` and `crates/fes2-engine/src/authz.rs`: `KbHandle`,
   `LibraryContext` and `ScopedLibrary`, which every operation receives.
4. `crates/fes2-engine/src/write/mod.rs`: one write from lock to index sync. Read
   `crates/fes2-engine/src/read/mod.rs` beside it for the read side.
