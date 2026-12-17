---
id: m3-security-path-containment-rpc-authz-and-csrf
title: "M3.x: Fix create path traversal, RPC Authorizer bypass on Migrate/Init/Feedback, localhost CSRF cookie, and atomic temp-file O_EXCL"
type: backlog_item
summary: "Close path traversal in exec_create template expansion, enforce Authorizer/ScopedLibrary checks on Migrate/Init/Feedback over HTTP RPC, harden daemon session cookies and Unix socket auth against cross-port localhost CSRF and spoofing, and use O_EXCL temp files in atomic_write_bytes."
kind: bug
status: accepted
milestone: M3
priority: critical
effort: M
rank: 16
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0003
  - adr-0009
  - adr-0010
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - security
  - daemon
  - p0
---

# M3.x: Fix `create` path traversal, RPC `Authorizer` bypass, localhost CSRF cookie, and `O_EXCL` atomic writes

## Goal

Eliminate host filesystem escape paths, unauthenticated/unscoped RPC privilege bypasses, and cross-port localhost CSRF vulnerabilities across `fes2-engine` and `fes2-surfaces` before running `fes2 serve` or multi-agent tools against production libraries.

## Scope

- **Canonical path containment on `create` (`fes2-model`, `fes2-engine`):**
  - Sanitize `..` and path separators in `expand_template` (`crates/fes2-engine/src/validate.rs`) when interpolating caller-supplied fields into `TypeSpec::default_path`.
  - Enforce canonical `root_dir` containment in `exec_create` (`crates/fes2-engine/src/ops_write.rs`) matching `validate_move_destination`, and reject escaping `default_path` templates in `KbSchema::validate_type_spec` (`crates/fes2-model/src/schema_validate.rs`).
- **Gate `Request::Migrate`, `Init`, and `Feedback` behind `Authorizer` / scope checks (`fes2-engine`, `fes2-surfaces`):**
  - Stop dispatching `Migrate`, `Init`, and `Feedback` in `crates/fes2-engine/src/lib.rs` before constructing `ScopedLibrary` and enforcing `Authorizer` checks so HTTP/RPC callers cannot read or overwrite arbitrary host directories via `Migrate { force: true }`.
- **Harden daemon HTTP & Unix-socket auth (`daemon_http.rs`, `daemon.rs`):**
  - Replace raw long-lived master token cookies + `?token=` URL minting with scoped ephemeral session tokens, enforce `Content-Type: application/json` on `POST /api/v2/rpc`, and harden `is_loopback_origin` against cross-port localhost CSRF.
  - Stop blindly trusting caller-supplied `wire.principal` / `X-Fes2-Actor` under policy auth, and eliminate the Unix socket `bind()` -> `chmod(0o600)` TOCTOU race.
- **Symlink-safe atomic writes (`fs_lock.rs`):**
  - Switch `atomic_write_bytes` from `File::create` on predictable `.fes2-tmp-<pid>-<seq>` filenames to `OpenOptions::create_new(true)` (`O_EXCL`) with unpredictable temp names.

## Acceptance Criteria

- Integration tests prove `create` with `../` field values or escaping `default_path` templates fails closed with path containment errors, and HTTP RPC `Migrate`/`Init` requests from non-admin/restricted principals are rejected.
- HTTP integration tests verify cross-port localhost CSRF requests (`text/plain` or unpermitted origins) are rejected and `GET /auth/session` does not expose the static master token as a cookie.
- Unix socket creation sets `0600` without a world-accessible race window, and `atomic_write_bytes` uses `O_EXCL` unpredictable temp files.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
