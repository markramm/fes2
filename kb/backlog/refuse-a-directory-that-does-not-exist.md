---
id: refuse-a-directory-that-does-not-exist
title: "`-C` with a directory that does not exist is an error, not a silent fallback"
type: backlog_item
summary: "fes -C typo lint exits 0 with nothing checked, or checks a different library."
effort: S
kind: bug
priority: high
rank: 0
status: done
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - hardening
  - cli
  - trust
---

# `-C` with a directory that does not exist is an error, not a silent fallback

## Problem

A mistyped or missing `-C` directory does not stop `fes`. Run from inside a KB on `main` (b8996a8):

| Command | What happens |
| --- | --- |
| `fes -C nope lint` | `checked_entries: 0`, no findings, one `unreadable_kbs` entry, exit 0 |
| `fes -C ./nope lint` | lints the KB around the current directory |
| `fes -C /missing/path lint` | lints the user's default library |

A script or an app built on `fes` reads each of these as "the KB I named is clean". One companion app already reported a KB as verified this way.

## Wanted

- `-C <dir>` naming something that does not exist, or is not a directory, fails before any library is resolved, with a structured error that names the path as given and a suggestion. No fallback to a parent KB or the default library.
- `fes lint` does not exit 0 when every KB in its scope was unreadable, however that came about.

An existing directory with no KB in it keeps today's behaviour.

## Acceptance Criteria

- Tests that run the binary for the three forms above, and for `-C` naming a file: non-zero exit, a structured error with the path, nothing read from another library. At least one read command besides `lint` is covered, and one write command, which must write nothing.
- Every way of starting `fes` that takes a directory (CLI commands, `mcp`, `serve`) refuses the same way, or the ticket records why not. Commands meant to create a directory, such as `init`, still work.
- Test: `lint` with every KB in scope unreadable exits non-zero; with some readable and some not, behaviour is unchanged.
- The exit code used is one the docs already define; `docs/json-contracts.md` and help text match.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.

## Outcome (2026-12-29)

- The check runs once, where the CLI reads `-C`, before any library, cache or daemon is used. `mcp`, `serve` and the commands that do not go through the engine (`status`, `adopt`, `library`, `feedback`, `mcp-setup`) all pass there. It fails with `INVALID_ARGUMENT`, exit 2, for any path not confirmed to be a directory, including one below a locked folder.
- `init` and `demo` do not refuse a missing `-C` directory. `init <dir>` and `demo --dir <dir>` create their target below it; `demo` alone does not use it. Both refuse a file.
- A directory that is itself locked exists, so it is not refused. Discovery reports it as unreadable instead of walking up to the KB around it. It uses a library that lists the directory only if that library does not also list a KB around it. A running daemon does not answer for it.
- `lint` with no readable KB still prints its report, then fails with the first unreadable KB's error, as `lint --kb <name>` does. That is exit 1 for the codes that mark a KB unreadable. `fes batch` uses the same exit code.

Follow-ups, not done here:

- The `cwd` a client sends in a request on the daemon's Unix socket. It does not start `fes`; it is matched against the library of a daemon that is already running. A `cwd` that does not exist can still resolve to the default library.
- In a library of two KBs where one is unreadable, a write without `--kb` goes to the readable one. With both readable it is refused as ambiguous. This does not depend on `-C`.

