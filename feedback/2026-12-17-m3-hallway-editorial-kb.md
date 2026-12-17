## 2026-12-17 · Shadow editorial workflow (`orient`, `query`, `editorial-reviser`, `--cold-copy`, CAS `patch`, `meta log`, `commit`) · antigravity-agent

### Summary of Task Executed
Tested `fes` (`fes2 0.1.0`) under `FES2_LIBRARY=shadow` against `<editorial-kb>`:
1. Located active draft `<editorial-kb>:<entry-a>`, checked readiness fields via `fes get`, graph edges via `fes neighbors`, and `.kb/meta/` pass logs via `fes meta list`.
2. Oriented with `editorial-reviser` and tested `--cold-copy` across text, `--json`, `--budget`, default profile, and a shorter draft `<editorial-kb>:<entry-b>`.
3. Executed compare-and-swap `fes patch --expect-hash ... --append-section ... --dry-run` then apply, appended a `pass-log` record via `fes meta log`, and committed only the two touched files via `fes commit` (`--dry-run` then apply).

---

### Friction 1 — `fes query --include-fields` and `--fields` silently do nothing in default text output
- **Command:** `FES2_LIBRARY=shadow fes query -k <editorial-kb> -t draft -w readiness=revision-needed --include-fields --limit 10` and `FES2_LIBRARY=shadow fes query -k <editorial-kb> -t draft -w readiness=revision-needed --fields draft_status,readiness,status --limit 5`
- **Expected:** Text output would display the requested frontmatter fields (`draft_status`, `readiness`, `status`) on each hit so active vs. archived pieces could be triaged in one step.
- **Observed:** Exit code `0`. Both commands printed only `<editorial-kb>:<id> [unverified] (draft) [YYYY-MM-DD] — <title>` with zero fields shown. Re-running with `--json` (`--fields draft_status,readiness,status --limit 3 --json`) returned `"fields": {"draft_status": ..., "readiness": ...}`.
- **Worked around / had to look up:** Had to re-run with `--json` (and run `fes get` individually) to inspect `readiness`, `status`, and `path` (which revealed one `readiness=revision-needed` hit was in `archive/<editorial-kb>/...` rather than active items).
- **Would have helped:** Render `--fields` / `--include-fields` in text mode (e.g., as a compact `fields:` line per hit), or warn if text format ignores field projection flags. Also, `--group-by` queries still return 25 full hits because `--limit` requires `>= 1` (no `--limit 0` for facet-only queries).
- **Severity:** slowed

### Friction 2 — `fes orient` and `fes orient -k <editorial-kb>` dump 50–110 KB of unfiltered schema enum values
- **Command:** `FES2_LIBRARY=shadow fes orient` and `FES2_LIBRARY=shadow fes orient -k <editorial-kb>`
- **Expected:** A compact orientation overview of KBs, types, counts, relations, and `orient_profiles`.
- **Observed:** Exit code `0`, `110,941` bytes (`fes orient`) and `49,499` bytes (`fes orient -k <editorial-kb>`). The schema printer lists every inferred `select[...]` value verbatim, including a 457-entry entity type in `<research-kb>` with multi-sentence free-text values inside `role:select[...]`, plus 100+ legacy per-date fields on `<editorial-kb>` types.
- **Worked around / had to look up:** Output was truncated by the runner; switched to `fes query -k <editorial-kb> --group-by type` to get a readable overview.
- **Would have helped:** Cap long `select[...]` enum previews in `fes orient` (e.g., top N values + `(+K more)`) and separate `fes orient` summary from full field-by-field `fes schema` output.
- **Severity:** slowed

### Friction 3 — `editorial-reviser` drops editorial readiness fields and `pass_log` history before truncating body, and hides what was dropped in text mode
- **Command:** `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a>` (and `--json`)
- **Expected:** `editorial-reviser` would surface the draft's editorial state (`readiness`, `draft_status`, `fact_check_status`, `last_reviewed`), recent `pass_log` entries, and the prose draft within its budget.
- **Observed:** Exit code `0`. In text mode, zero frontmatter fields were printed (jumped straight to `# <article-a>`), body ended at `[body truncated — increase --budget for full body]`, followed by `--- meta_tail (0) --- / omitted older: pass_log=2` and `left_out: 18 item(s)` with no breakdown. Inspecting `--json` showed why: to stay under the `3500`-word profile budget on a `21,086`-word file (`~4,900` prose words + `~16,000` words of embedded logs), `fes orient` dropped 15 "non-essential" frontmatter fields (`draft_status`, `fact_check_status`, `readiness`, `last_reviewed`, `word_count`, etc.), omitted both `pass_log` records, dropped the linked `sources` neighbor, and truncated the body at `3,493` words.
- **Worked around / had to look up:** Had to run `--json` to see what `left_out: 18 item(s)` actually dropped, and fall back to `fes get` + `fes meta list` to inspect editorial readiness and pass logs.
- **Would have helped:** (1) Pin editorial workflow fields (`readiness`, `draft_status`, `fact_check_status`, `last_reviewed`) and the latest `pass_log` summary as essential for `editorial-reviser`; (2) print retained `fields` and a short summary of `left_out` reasons in text mode; (3) show the active budget (`3500 words`) in the truncation hint.
- **Severity:** slowed

### Friction 4 — `--cold-copy` leaks internal editorial log sections/HTML comments in body and structural metadata in `--json`
- **Command:**
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy`
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --json`
  - `FES2_LIBRARY=shadow fes orient <editorial-kb>:<entry-a> --cold-copy`
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-b> --cold-copy`
- **Expected:** Per `--help` (`Omit all frontmatter fields, meta_tail, and linked sections; emit prose body only`), blind-review copy would contain only the article prose without editorial scaffolding, review logs, or metadata.
- **Observed:** Exit code `0` for all four:
  1. On `<entry-a>` with `editorial-reviser`, the 3,500-word cap happened to stop before `## Sources` / `## Work Log` / `## Fact-Check Log`. However, without a profile (`fes orient <editorial-kb>:<entry-a> --cold-copy`, `135,224` bytes) or on shorter draft `<entry-b>` (`21,178` bytes), `--cold-copy` emitted `## Sources`, `## Open Items`, `## Work Log`, `## Revision Log`, `## Fact-Check Log`, and `<!-- ... -->` HTML editorial notes verbatim.
  2. With `--cold-copy --json`, `fields` was `{}` and `meta_tail` was omitted, but the JSON still exposed `title`, `id`, `path`, `content_hash`, `epistemic`, `left_out`, and the full `spans` heading index (`#sources`, `#open-items`, `#work-log`, `#revision-log`, `#fact-check-log`).
  3. With `--cold-copy --budget 500`, text output truncated cleanly and printed `[body truncated — increase --budget for full body]`, confirming `--budget` applies in `--cold-copy` mode without stating the unit (words) or default.
- **Worked around / had to look up:** Verified by running both `--json` and an alternate shorter draft `<entry-b>` to see what `--cold-copy` actually strips vs. passes through.
- **Would have helped:** Strip HTML editorial comments and non-prose appendix headings (`## Work Log`, `## Revision Log`, `## Fact-Check Log`, `## Open Items`, optionally `## Sources`) or add a prose-only section boundary for `--cold-copy`, and redact `spans`/`epistemic`/`path` in `--cold-copy --json`.
- **Severity:** slowed

### Friction 5 — `fes meta list` and `fes meta log` dump entire multi-KB historical JSON blobs on every call
- **Command:** `FES2_LIBRARY=shadow fes meta list <editorial-kb>:<entry-a>` and `FES2_LIBRARY=shadow fes meta log <editorial-kb>:<entry-a> --kind pass-log --verdict revision-pass --note "Hallway usability test: appended synthetic Hallway Test Note section via compare-and-swap patch."`
- **Expected:** `fes meta log` would confirm the newly appended record (`m-...`) succinctly; `fes meta list` would offer a readable summary of records.
- **Observed:** Exit code `0`. `fes meta log` appended `m-... pass_log entry (<user-a>) verdict=revision-pass: ...` (author defaulted to `$USER`), then re-printed all 3 records (`16,275` bytes total), including the full migrated `v1` `fact_check_log` JSON blob from `m-mig-...`.
- **Would have helped:** Have `fes meta log` print only the newly created record (plus total record count), and add a `--compact` / `--summary` or truncation option to `fes meta list` for large migrated payloads.
- **Severity:** annoyed

### Friction 6 — Environment / Sandbox note (non-CLI defect, recorded for completeness)
- **Command:** `FES2_LIBRARY=shadow fes --help` (sandboxed)
- **Observed:** Exit code `127`, `zsh:1: operation not permitted: fes`; required running outside the sandbox because `fes` and the shadow KB directory sit outside the active workspace.
- **Severity:** cosmetic

### Worked Well
- **Compare-and-swap `fes patch`:** `fes patch <editorial-kb>:<entry-a> --expect-hash blake3:... --append-section "Hallway Test Note" --content "..." --dry-run` (exit `0`) produced an exact unified diff and predicted the new `blake3:...` hash. Applying without `--dry-run` (exit `0`) produced the exact same hash and left all 1,906 existing lines untouched.
- **Scoped `fes commit`:** `fes commit <editorial-kb>:<entry-a> -m "..." --dry-run` (exit `0`) and `fes commit` (exit `0`) reported `[shadow] commit ... (2 paths): .kb/meta/<entry-a>.jsonl, <editorial-kb>/<entry-a>.md` and `git status --short` confirmed a clean working tree with only those 2 files committed.
- **`fes health` and faceted `fes query`:** `fes health` immediately confirmed `[shadow]` library membership and total count (`16699`), and `fes query --group-by` + `searched` / `not_searched` scope headers made multi-KB targeting transparent.
