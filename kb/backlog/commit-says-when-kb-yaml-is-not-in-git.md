---
id: commit-says-when-kb-yaml-is-not-in-git
title: Say when kb.yaml is not in Git
type: backlog_item
summary: "After init, create and commit, kb.yaml is still untracked and nothing says so; a clone has no schema, an empty queue and a clean lint."
effort: S
kind: bug
priority: medium
rank: 26
status: accepted
touches:
  - fes2-engine
  - fes2-surfaces
  - fes2-model
tags:
  - agent-ux
  - commit
---

# Say when kb.yaml is not in Git

## Problem

`fes init` writes `kb.yaml` and `.gitignore`. `fes commit` takes entry ids only, so it commits neither, and it does not say that `kb.yaml` is untracked. Neither does `fes init`. Someone who follows init, create, commit ends with a repository whose schema was never committed.

A clone then opens as a KB without a schema. The queue is empty, `lint` passes, and `create` accepts anything. `fes status` in the clone does say `schemaless_cwd`, but `queue ready`, `lint` and `create` give no sign.

## Reproduction (main @ 58aca70, CLI, text output)

```bash
mkdir rep && cd rep && git init -q
fes init . --template research --name rep
fes create -t ticket --title "Call the archive"
fes commit call-the-archive -m "First entries"   # exit 0, lists only the ticket
git status --short                               # ?? .gitignore  ?? kb.yaml
fes queue ready                                  # ready: 1

git clone -q . ../rep-clone
fes -C ../rep-clone queue ready                  # ready: 0, exit 0
fes -C ../rep-clone lint                         # errors=0, exit 0
fes -C ../rep-clone create -t ticket --title "New one" -f status=nonsense   # exit 0, writes new-one.md at the root
```

## Decision

Mark, 2027-01-02: `fes commit` warns and names the command that adds `kb.yaml`. `fes init` stays as it is.

## Acceptance Criteria

- After the steps above, the user has been told that `kb.yaml` is not in Git and which command adds it. Where is open: the output of `init`, a warning from `commit`, or both.
- `commit` still commits only the paths it was asked for.
- No warning when `kb.yaml` is tracked and unchanged.
