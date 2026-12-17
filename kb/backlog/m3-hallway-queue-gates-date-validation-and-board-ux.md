---
id: m3-hallway-queue-gates-date-validation-and-board-ux
title: "Hallway Fix 2 (Queue/Schema): enforce submit/review blockers, gates & reviewer independence, validate type:date, and fix board lane order & parked display"
type: backlog_item
summary: "Close workflow-bypass gaps in queue submit/review, validate ISO dates on type:date fields, preserve kb.yaml lane order and parked metadata in queue board, surface challenges in software orient_profiles, and improve validation/since UX."
kind: bug
priority: high
rank: 20
status: accepted
tags:
  - m3
  - queue
  - schema
  - hallway
---

# Hallway Fix 2 (Queue/Schema): enforce submit/review blockers, gates & reviewer independence, validate type:date, and fix board lane order & parked display

## Scope
Fixes High & Medium workflow enforcement, schema validation, and board/orient ergonomics discovered in Zero-Coaching Hallway Testing (`H1`, `H2`):

1. **[High] Queue `submit` and `review --approve` bypass blockers, gates & reviewer independence:**
   - Enforce `blocked_by` and configured `board.gates` on `queue submit` and `queue review --approve`.
   - Reject self-approval (`--reviewer` == last submitter) in `queue review --approve` unless `--force` is passed.
   - Validate `board.gates` keys in `kb.yaml` schema validation instead of silently ignoring unknown keys.
2. **[High] `type: date` validation:** Validate ISO-8601 `YYYY-MM-DD` (or RFC3339) format on `type: date` fields in `create`, `patch`, and `lint` with an actionable format hint.
3. **[Medium] `queue board` lane order & parked visibility:** Preserve declared `kb.yaml` lane order (not alphabetical) in both text and JSON, and include `parked_awaiting` / `retest_after` (`[parked]` badge in text, explicit fields in JSON).
4. **[Medium] `software` template `orient_profiles` & `--since` / validation UX:**
   - Add `challenge` to default `software` template `orient_profiles` `meta_tail` so `[CONTESTED]` entries show open challenges.
   - Accept `YYYY-MM-DD` (as `T00:00:00Z`) in `queue pulse --since` with format example on invalid input.
   - Include `violations[].expected` in text validation errors and emit allowed enum options (not `"Select"`) for missing required `select` fields.

## Acceptance Criteria
- `queue submit` rejects blocked items and items failing configured gates; `queue review --approve` rejects self-approval without `--force`; unknown `board.gates` keys fail schema validation.
- Non-ISO strings on `type: date` fields fail `create`, `patch`, and `lint` cleanly.
- `queue board` renders lanes in `kb.yaml` declaration order and visibly marks parked items in text and JSON.
- `queue pulse --since 2026-12-17` succeeds; validation errors display allowed `select` options in text and JSON.
- Regression tests pass under `cargo test` and `check-code-health` stays green.
