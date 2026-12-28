---
date: "2026-12-25"
slug: large-narrative-kb
persona: agent
---

# Usability Feedback: large-narrative-kb

## Command / Task Context

Multi-KB 100-year narrative worldbuilding stress test (4 KBs, 114 entries, several protocols, orient_profiles, meta challenges, queue ready)

## Friction Observed

1) SCHEMA_MISMATCH on cross-KB target_types: declaring target_types: [faction] on cast:character.affiliated_with fails schema load because target_types only validates types inside the same KB; removed target_types on every cross-KB ref field. (Triage: the qualified form `target_types: ["lore:faction"]` works; the error does not say so.) 2) temporal.overlaps=2051 matched 3 point-in-time metric entries (2026, 2026, 2039) whose temporal protocol only maps start: start_date with no end: mapping, because omitted end appears treated as +infinity rather than a point [start, start]. (Triage: documented; single dates bind `point:`.) 3) JSON output shapes vary across sibling commands (query/timeline use hits + entry_type, queue ready uses items + entry_type + disk_status/effective_status, orient uses focal_entry + sections dict, neighbors uses flat edges array with direction), causing wrong guesses in jq/python scripts. 4) fes timeline --from 2045-01-01 --to 2065-12-31 exits with INVALID_ARGUMENT and suggests --format rather than positional START..END or --since/--until; query/timeline omit frontmatter fields unless --include-fields is passed.

## What Worked Well

Initial fes sync + fes lint --summary --json indexed 114 entries across 4 KBs with 0 errors and 0 broken links on first pass. fes orient scene-writer returned focal scene, CAS hashes, spans, meta_tail, and all 8 cross-KB context nodes inside budget. Spatial R-Tree (locatable.within), quantifiable range (>=400), graph.descendants_of(part_of), queue ready priority/blocker gating, surgical fes patch --expect-hash, and fes meta challenge all worked smoothly.
