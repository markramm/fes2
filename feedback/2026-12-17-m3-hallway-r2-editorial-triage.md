## 2026-12-17 · Round-2 hallway usability test (queue, query projections/facets, cold-copy, CAS patch, meta log, commit) · antigravity-agent

### Summary of Tasks Executed
Evaluated `fes` (`fes2 0.1.0`, `FES2_LIBRARY=shadow`) across `<triage-kb>`, `<staging-kb>` (read-only), and `<editorial-kb>`:
- Queried `fes queue asks`, `fes queue board`, projected `fes query --fields`, and `--group-by ... --facets-only` across `<triage-kb>` and `<staging-kb>`.
- Audited `<editorial-kb>` `editorial-reviser` and `--cold-copy` blind-review scrubbing in both text and `--json` modes.
- Applied CAS `fes patch --expect-hash --append-section`, logged a `pass-log` via `fes meta log`, and ran `fes commit --dry-run` + apply, leaving clean `git status`.

---

### 1. Silent truncation in `fes queue asks` vs `fes queue board`
- **Command:** `FES2_LIBRARY=shadow fes queue asks -k <triage-kb>`
- **Expected:** Either all open asks or an explicit truncation indicator telling how many were omitted and which flag retrieves the rest (matching `fes queue board`).
- **Observed:** Exited `0`. Printed `[shadow] asks: 131` followed by 25 lines (`<triage-kb>:<ask-1> (for=<operator-a>, kind=deep, status=open) — ...`), then stopped with no truncation notice. By contrast, `FES2_LIBRARY=shadow fes queue board -k <triage-kb>` (exit `0`) printed `[shadow] queue board: ready=119 proposed=0 active_leases=0`, listed 20 items under `[open] (139)`, and appended `... (+119 more; pass --limit 0 for all)`.
- **Worked around / had to look up:** Ran `FES2_LIBRARY=shadow fes queue asks --help` (exit `0`) to verify `--limit <LIMIT>` (default `25`, `0 = unlimited`) and `--for <FOR_ACTOR>` (since `asks` includes non-`<operator-a>` actors such as `for=<conductor-a>` and `status=in_progress`).
- **Would have helped:** Emit the same `... (+N more; pass --limit 0 for all)` footer on `fes queue asks` when output is truncated by `--limit`.
- **Worked well:** `fes queue board -k <triage-kb>` truncation hint; `--for` and `--kind` filters documented clearly in `queue asks --help`.
- **Severity:** annoyed

### 2. Piped stdout switching to JSON breaks `| grep` / `| tail` unless `--format text` is passed
- **Command:** `FES2_LIBRARY=shadow fes get <editorial-kb>:<entry-a> | grep -n '^#'` and `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --budget 30000 | tail -n 80`
- **Expected:** Expected Markdown text lines so `grep -n '^#'` would list section headings and `tail -n 80` would show the end of the text output.
- **Observed:** `fes get ... | grep -n '^#'` exited `1` (empty output) because piping caused `fes` to switch to `--format json`, where `body` is a single JSON string with escaped `\n` newlines; `fes orient ... | tail -n 80` exited `0` but printed the tail of the JSON envelope.
- **Worked around / had to look up:** Re-ran both with explicit `--format text` (`exit 0`).
- **Would have helped:** Documented in `--help` (`defaults to text on TTY, json when piped, or FES2_FORMAT`), though a reminder when agents expect line-oriented text helps.
- **Worked well:** Uniform `--format text` / `--json` / `--jsonl` / `--ids` across commands.
- **Severity:** annoyed

### 3. Finding entries with `.kb/meta/` records (`pass_log`) via `fes query`
- **Command:**
  - `FES2_LIBRARY=shadow fes orient -k <editorial-kb>` (exit `0`, showed `3581` entries, `337` of type `draft`)
  - `FES2_LIBRARY=shadow fes queue pulse -k <editorial-kb>` (exit `0`, `recent_meta=25`)
  - `FES2_LIBRARY=shadow fes query -k <editorial-kb> -t draft --fields status,<reviewer_status> --limit 20` (exit `0`)
  - `FES2_LIBRARY=shadow fes query -k <editorial-kb> "<phrase-a>" -t draft --limit 10` (exit `0`, `total=15`)
- **Expected:** A `fes query` flag or facet to filter entries that have `.kb/meta/` records (e.g., `pass_log`) without scanning `.kb/meta/*.jsonl` on disk.
- **Observed:** `fes query --help` shows no `--has-meta` or `--meta-kind` filter, and `queue pulse` showed the 25 most recent meta records (mostly `fes-migrate` `comment` records). Scanning `.kb/meta/*.jsonl` with `grep -l '"pass_log"'` plus a lexical query located `<editorial-kb>:<entry-a>`, which had 2 `pass_log` records in `fes meta list` and internal body sections (`## Open items`, `## Work Log`, `## Revision log`, `## Fact-check log`).
- **Worked around / had to look up:** Combined `grep -l '"pass_log"'` on `.kb/meta/*.jsonl` with `fes query` + `fes meta list`.
- **Would have helped:** A `fes query --has-meta` / `--meta-kind <KIND>` filter.
- **Worked well:** `fes meta list <id> --kind pass-log --compact` formats multi-KB historical logs cleanly.
- **Severity:** slowed

### 4. `fes orient editorial-reviser <id> --cold-copy` blind-review cleanliness (text and `--json`)
- **Command:**
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --format text` (exit `0`)
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --json` (exit `0`)
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --format text --budget 30000` (exit `0`)
  - `FES2_LIBRARY=shadow fes orient editorial-reviser <editorial-kb>:<entry-a> --cold-copy --budget 30000 --json` (exit `0`, `35595` bytes)
- **Expected:** Prose body + title/subtitle only, with internal review sections, internal editorial frontmatter, `meta_tail`, and linked sources stripped.
- **Observed:**
  - In **both** text and `--json` modes, all 4 internal review/workflow sections (`## Open items`, `## Work Log`, `## Revision log`, `## Fact-check log`) were completely stripped from the body, internal editorial frontmatter was stripped (leaving only `fields.subtitle`), `meta_tail`/`sources`/`left_out` were omitted, and `path` in `--json` was `""`.
  - Default `editorial-reviser` word budget (`3500` words) truncated the ~21,086-word draft at `3448` words (`[body truncated at 3448 words — increase --budget for full body]`); `--budget 30000` returned the full body (`"body_truncated": false`).
  - Minor notes: `## Sources` (with tier annotations and companion pieces) remained in `--cold-copy`; `--json` still emits `entry_ref`, `kb`, `id`, `content_hash`, `frontmatter_hash`, `body_hash`, `frontmatter_lines`, `body_lines`, and `epistemic`.
- **Would have helped:** Document stripped vs kept sections in `fes orient --help`, offer an option to strip `## Sources` / higher default budget in `--cold-copy`.
- **Worked well:** Blind-review stripping on internal review sections, editorial frontmatter, `meta_tail`, `sources`, `left_out`, and `path` worked reliably across 3 tested pieces.
- **Severity:** cosmetic

### 5. `fes patch --append-section` places appended text after trailing `---` horizontal rule
- **Command:** `FES2_LIBRARY=shadow fes patch <editorial-kb>:<entry-a> --expect-hash blake3:... --append-section "Open items" --content "- Synthetic Round-2 hallway usability CAS edit check." --dry-run` (and apply)
- **Expected:** Appended bullet would appear at the end of the `## Open items` bullet list, before the section-closing `---` separator.
- **Observed:** Both `--dry-run` and apply exited `0`; unified diff showed the new line inserted *after* the trailing `---` at the bottom of `## Open items`, immediately before `## Work Log`.
- **Would have helped:** Insert `--append-section` content before a trailing thematic break (`---`) when one immediately precedes the next heading.
- **Worked well:** `--expect-hash` CAS guard + `--dry-run` unified diff made exact byte placement visible before writing.
- **Severity:** cosmetic

### 6. Verified Clean Passes (`query --fields`, `--facets-only`, `meta log`, `commit`)
- `fes query` `--fields` text/JSON projections and `--group-by ... --facets-only` across `<triage-kb>` and `<staging-kb>` (`hits: []` in JSON facets-only, exact field lines in text) worked on the first try.
- `fes meta log` (`pass-log`, `--verdict revise-line`) and `fes commit --dry-run` / apply (`2 paths`: `.kb/meta/<entry-a>.jsonl`, `<editorial-kb>/<entry-a>.md`) succeeded cleanly, leaving `git status --short` empty.
