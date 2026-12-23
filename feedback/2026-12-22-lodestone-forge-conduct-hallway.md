---
date: "2026-12-22"
slug: lodestone-forge-conduct-hallway
persona: agent
---

# Usability Feedback: lodestone-forge-conduct-hallway

## Command / Task Context

lodestone mounts/repos/feedback/packet/conduct

## Friction Observed

Relative -C kb-personal-plan returned unreadable_kb in buildTargets; findForgeToml crossed kb.yaml boundary into parent forge.toml; conduct orient_cmd omitted -C.

## What Worked Well

Made sense right away: mount == kb invariant, 25-35ms parallel repos status, packet --reveal default redaction, and safe dry-run conduct plan. | Worked: All 5 new commands (mounts, repos, feedback, packet, conduct) work with text and --json. | How verified: 79/79 lodestone tests pass + live re-test on both /Users/markr/pyrite/pyrite-rust and relative -C kb-personal-plan.
