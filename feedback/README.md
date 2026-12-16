# Agent & Human Hallway Usability Feedback

One file per report: `feedback/YYYY-MM-DD-<slug>.md` (so parallel branches never conflict on a shared log).

## Rules (from `ADR-0005`)

1. **Report silent workarounds first.** If you had to guess a flag twice, re-filter output by hand, or script around an unexpected behavior, log it—even if you succeeded anyway.
2. **Never include real investigative subjects.** Replace real people, organizations, or locations from research KBs with stable placeholders (`<person-a>`, `<vendor-b>`, `<county-c>`) in feedback files, docstrings, and test fixtures. Keep public technical schemas, flag spellings, error codes, and ID formats exact so the command reproduces.
3. **Quote exact invocations and separate observation from conclusion.** Include pipes/redirects verbatim; state the observed output/exit code separately from your hypothesis.
4. **Never rewrite prior reports.** Maintainers prepend `[fixed <sha>]`, `[tracked <backlog-id>]`, or `[wontfix: <reason>]` to the heading so recurring friction patterns stay visible.

## Template

```markdown
## YYYY-MM-DD · <task-or-context> · <model-or-human>
- **Command:** `<exact command or MCP tool payload>`
- **Expected:** <what you thought would happen>
- **Observed:** <exact exit code / output shape>
- **Worked around / had to look up:** <what cost extra turns>
- **Would have helped:** <specific flag, key, hint, or default>
- **Worked well:** <what carried its weight>
- **Severity:** blocked | slowed | annoyed | cosmetic
```
