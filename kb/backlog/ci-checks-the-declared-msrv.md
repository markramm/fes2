---
id: ci-checks-the-declared-msrv
title: CI builds the workspace with the declared MSRV (1.89)
type: backlog_item
summary: rust-version is declared but never built in CI.
effort: XS
kind: chore
priority: medium
rank: 0
status: proposed
tags:
  - hardening
  - ci
---

# CI builds the workspace with the declared MSRV (1.89)

## Problem

`Cargo.toml` declares `rust-version = "1.89"`, but CI builds only with stable, so nothing checks that 1.89 still builds the workspace. Code using a newer std API (for example `File::try_lock_shared`, used in #54) can slip in unnoticed.

## Acceptance Criteria

- A CI job builds (and ideally tests) the workspace with the declared MSRV toolchain; or `rust-version` is raised to what the code needs, and the job pins that.
- The MSRV is in the README or CONTRIBUTING install notes.
