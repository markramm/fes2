---
id: query-inline-field-filters-parse-or-warn
title: "Parse or warn about inline `field:value` filters in `fes query`"
type: backlog_item
summary: "`fes query \"type:x status:y\"` silently runs as free text and reports a strong match."
effort: S
kind: bug
priority: medium
rank: 0
status: done
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - cli
  - hallway-friction
milestone: M4
---

# `fes query` parses inline `field:value` filters, or says it did not

## Decision (2026-12-22)

Accepted for M4, and to be done before v0.1.0. Option 2: keep the free-text search and **warn**, naming the equivalent `-t` / `--where` command. On this KB `type:backlog_item status:accepted` reported a `strong` match with 1 hit, when 4 entries matched the filter.

## Status (done, 2026-12-22)

The text search is unchanged, and each inline filter is listed in `filters_dropped`, which the text, agent, markdown and MCP views already carried or now carry. A token counts as a filter when it names `type`, `tag`, or a field that a searched KB declares or uses. Quoted phrases, URLs, `kb:id`, and `note: …` do not.

## Problem

`fes query 'type:backlog_item status:accepted'` runs as a free-text search. It exits 0 with a confident answer that has nothing to do with the filter:

- The inline form returned `match_verdict: strong` and 1 hit on the ecosystem KB (2026-12-21).
- `fes query -t backlog_item --where status=accepted` is the query that was meant.

An agent that uses the inline form, which Pyrite and most search tools accept, gets a wrong answer and no sign that it is wrong.

## Scope

Pick one behaviour and record why:

1. **Parse it:** treat `field:value` tokens as `-t` / `--where` filters when `field` is `type` or a field the searched KB declares.
2. **Warn:** keep the free-text search, and add a warning to the reply that names the equivalent `-t` / `--where` command.

Recommendation: warn first. Parsing changes what existing queries return, and text such as `http://…`, `kb:entry-id` and `note: …` also contains colons.

## Acceptance Criteria

- `fes query 'type:backlog_item status:accepted'` returns a warning that gives the `-t` / `--where` form.
- The CLI and MCP query surfaces behave the same way.
- A quoted phrase, a URL and a `kb:id` reference are not treated as filters, and tests cover each.
