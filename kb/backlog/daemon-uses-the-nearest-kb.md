---
id: daemon-uses-the-nearest-kb
title: "A daemon on an outer KB takes requests meant for a KB nested inside it"
type: backlog_item
summary: "With a daemon on `here`, `fes -C here/inner create` writes into `here`."
effort: S
kind: bug
priority: high
rank: 0
status: proposed
touches:
  - fes2-surfaces
tags:
  - hardening
  - daemon
  - trust
---

# A daemon on an outer KB takes requests meant for a KB nested inside it

## Problem

Found in the review of `refuse-a-directory-that-does-not-exist`. `here/` and `here/inner/` each hold a `kb.yaml`, and `fes -C here serve --socket …` is running:

| Command, run from `here` | Entry created in |
| --- | --- |
| `fes --no-daemon -C inner create …` | `here/inner/` |
| `fes -C inner create …` | `here/` |

`fes -C inner lint` reports on `here` in the same way. The same command reads and writes a different KB depending on whether a daemon is running. `cwd_belongs_to_library` in `crates/fes2/src/daemon/unix_session.rs` accepts any directory below a KB root and does not look for a nearer `kb.yaml`.

## Proposal

The daemon answers only when the caller's directory resolves to the library it serves, by the same rule the CLI uses. Otherwise it returns the existing `library_mismatch` reply and the CLI runs the request itself. A missing `cwd` sent over the socket gets the same treatment, instead of resolving to the default library.

## Acceptance Criteria

- Test: for a nested KB, `create` and `lint` give the same result with and without a daemon on the outer KB.
- Test: a socket request whose `cwd` does not exist never reads or writes another library.
- A request from an ordinary subfolder of the served KB is still answered by the daemon.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
