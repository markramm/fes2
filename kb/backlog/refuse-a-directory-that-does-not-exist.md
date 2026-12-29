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

- The check runs once, where the CLI reads `-C`, before any library, cache or daemon is used. `mcp`, `serve` and the commands that do not go through the engine (`status`, `adopt`, `library`, `feedback`, `mcp-setup`) all pass there. It fails with `INVALID_ARGUMENT`, exit 2.
- `init` and `demo` accept a `-C` directory that does not exist, because they create it. They refuse a file.
- A directory that cannot be inspected for lack of permission is not refused, because it may exist. It is reported as unreadable, as before, and `lint` now fails on it.
- `lint` with no readable KB still prints its report, then fails with the first unreadable KB's error, as `lint --kb <name>` does. That is exit 1 for the codes that mark a KB unreadable. `fes batch` uses the same exit code.
- Not covered: the `cwd` a client sends in a request on the daemon's Unix socket. It selects the library of a daemon that is already running and does not start `fes`. A missing `cwd` there can still resolve to the default library.

