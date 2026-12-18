---
id: locatable-free-text-places-precision-normalisation-and-in-quoting
title: "locatable on free-text places: precision, normalisation, place target, and IN quoting"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: medium
rank: 0
status: proposed
touches:
  - fes2-protocols
  - fes2-index
  - fes2-surfaces
tags:
  - protocols
---

# locatable on free-text places: precision, normalisation, place target, and IN quoting

## Problem

`locatable` is designed for coordinates and structured address parts. On free-text places, as most research and timeline KBs have them, it gives poor results. Measured on a 7.8k-entry timeline KB with `locatable: { place: location }` bound (1,146 located events):

1. **Wrong precision.** Every free-text place is classed `precision=address`, including "United States", "Ukraine", "national" and "online".
2. **No normalisation.** 562 Washington events are split across `washington, d.c` (401), `washington, dc` (129), `washington dc` (22) and `washington d.c` (10); `new york, ny`, `new york, new york` and `new york` also split.
3. **`place` is a binding slot but not a query target.** `--where 'locatable.place=...'` fails with `unknown locatable protocol column 'place'`; the value is queryable only as `locatable.address`, by exact normalised string.
4. **`IN` cannot express these values.** `IN` splits on commas with no quoting, so `locatable.address IN washington, dc,washington d.c` is parsed into the wrong values.

## Proposal

- Classify free-text precision conservatively: a country or region name becomes `jurisdiction` or `area`, not `address`; unknown text becomes a new `place` precision.
- Normalise common variants (punctuation, `d.c.`/`dc`, state abbreviations) into a canonical key, keeping the original text; or let `kb.yaml` declare place aliases (`identifiable` already handles aliases for entries).
- Accept `locatable.place` as a query target, matching the binding name.
- Add quoting to `IN` (for example `IN "washington, dc","washington d.c"`) and document it; the same issue affects any value with a comma.
- Lint: report place values that normalise to the same key but are spelled differently.

## Acceptance

- The four cases above behave as proposed, with tests on free-text places.
- No geocoding or network dependency; coordinates remain optional.
