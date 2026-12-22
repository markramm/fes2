---
id: lease-warning-opt-out-for-single-machine-git-kbs
title: Allow silencing the local-cache lease warning on intentional single-machine Git KBs
type: backlog_item
summary: Let KBs or library configs explicitly declare single-machine local leases so orient/claim briefs do not repeat the multi-machine Git-remote warning on every claim.
effort: XS
kind: feature
milestone: M4
priority: low
rank: 0
status: proposed
touches:
  - fes2-model
  - fes2-engine
tags:
  - queue
  - leases
  - ux
  - hallway
---

# Allow silencing the local-cache lease warning on intentional single-machine Git KBs

## Problem

Every `fes orient --claim` and `fes queue claim` on a Git-backed KB prints a multi-line warning that local-cache leases are invisible to other machines. When a solo developer or single-machine multi-agent setup intentionally uses local WAL leases (and Git is only a backup/PR remote), the warning repeats on every claim and consumes orient prompt budget.

## Proposed Scope

- Support an explicit opt-in setting (for example `lease_scope: local` under `protocols.claimable` or a per-library/per-KB setting in `.fes2-library.toml`) that acknowledges single-machine local leases and suppresses the repeated multi-machine warning.
- Keep the warning on by default when unset, preserving the safety contract from [[claim-leases-report-scope-and-warn-on-multi-machine-kbs]].

## Acceptance Criteria

- With the setting unset, the existing multi-machine warning behavior is unchanged.
- With the setting enabled, `queue claim` and `orient --claim` still report `local cache: this machine only` in the lease line without emitting the multi-machine warning.
