---
id: m3-terminal-output-sanitization-and-non-tty-tables
title: "M3.x: Escape terminal control characters in human CLI output and disable non-TTY ID truncation"
type: backlog_item
summary: Sanitize untrusted KB content against ANSI/OSC/CSI/BiDi terminal control injection in human-readable CLI formats and preserve full untruncated entry IDs when stdout is not a TTY.
effort: S
kind: bug
milestone: M3
priority: medium
rank: 27
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0010
tags:
  - m3
  - security
  - cli
  - ux
---

# M3.x: Escape terminal control characters in human CLI output and disable non-TTY ID truncation

## Goal

Treat KB entry titles, bodies, paths, and lint messages strictly as untrusted data when rendering human-readable CLI output, and prevent silent entry-ID truncation when CLI output is piped to scripts or agents.

## Scope

- **Terminal control-character sanitization (`fes2-surfaces`):**
  - Escape ANSI/CSI/OSC escape sequences, C0/C1 control bytes, and Unicode bidirectional override characters from untrusted KB fields in `--format text`, `--format markdown`, lint findings, and error diagnostics while keeping structured JSON/YAML/JSONL payloads byte-faithful.
- **Non-TTY table ergonomics (`fes2-surfaces`):**
  - When stdout is not a TTY (and `COLUMNS` is unset), never truncate `kb:id` handles or entry refs in text tables so downstream pipelines and agents never receive broken ellipsis-truncated IDs.

## Acceptance Criteria

- Integration tests prove entries containing ESC/OSC/BiDi sequences render safely escaped in `--format text` and `--format markdown` while remaining intact in `--format json`.
- Piped non-TTY output preserves full long entry IDs without truncation.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
