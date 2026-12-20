---
id: locatable-requires-geometry-geocoding-as-derived-layer
title: "locatable means geometry: require coordinates or a bounding box, and treat geocoding as a derived layer"
type: backlog_item
effort: M
kind: feature
milestone: M5
priority: medium
rank: 0
status: deferred
touches:
  - fes2-protocols
  - fes2-index
  - fes2-model
tags:
  - protocols
---

# locatable means geometry: require coordinates or a bounding box, and treat geocoding as a derived layer

## Principle

A protocol earns its place when it gives a kind of query that plain field filters and full-text search cannot, and the substrate runs it efficiently. For `locatable` that ability is spatial: "within R of a point" and "intersects this box", run by SQLite's R*Tree with an exact Haversine post-filter ([[adr-0007]] §2). The data it needs is therefore a geometry, and nothing else:

- a **point** (`lat`, `lon`), or
- an **area** as a bounding box (`min_lat`, `max_lat`, `min_lon`, `max_lon`).

Point vs area is the only precision that matters, because it changes what `within` means: an area is either *inside* the circle or *intersects* it. That choice should be explicit (`locatable.within` vs `locatable.intersects`).

## Problem

Today `locatable` also accepts text slots (`place`, `address`) with no coordinates and projects them into `idx_location`. On a 7.8k-entry timeline KB with `locatable: { place: location }` bound, all 1,140 located events were indexed with `precision=address`, including "United States", "Ukraine", "national" and "online", and none could answer a spatial query. Those rows claim to be places but carry no geometry; the text itself was already searchable through FTS. `--where 'locatable.place=...'` is also rejected (`unknown locatable protocol column 'place'`) although `place` is a binding slot.

The protocol currently mixes three abilities:

| In `locatable` today | Ability | Belongs in |
|---|---|---|
| lat/lon, bounding box, `within` | spatial search | `locatable` |
| country / region / subregion / FIPS codes | exact match and roll-up (county within state) | plain fields, or a `tree` relation (containment is a graph ability) |
| `normalized_address`, `group-by locatable.address` | identity and de-duplication ("shared address") | identity / aliases, near `identifiable` |

## Proposal

1. **`locatable` requires a geometry.** A binding with no `lat`/`lon` or bounding-box slots is a lint error. An entry whose bound slots are empty or unparseable projects no row and is reported by lint, not stored as `precision=address`.
2. **Place text stays a text field.** It remains searchable through FTS and ordinary field filters; nothing about it is spatial.
3. **Administrative codes move out of the spatial projection.** Exact-match codes are ordinary fields; containment (county within state) is modelled as a `tree` relation so `graph.descendants_of` answers roll-ups.
4. **Geocoding is an optional derived layer, never authored data.** Text to coordinates follows the existing derived-layer pattern (`sync --embed`; artifact layers): computed, cached and stored with provenance (gazetteer and version, match level, confidence or uncertainty radius), and kept distinct from coordinates written by hand. Hits should say when a spatial match rests on derived coordinates, since a city-centroid guess is weaker evidence than a surveyed point (relevant to [[adr-0008]]).
5. **Where geocoding runs is the maintainer's call.** Either an external enrichment step (ingest is a non-goal), or `fes sync --geocode` with a bundled offline gazetteer at city/county level and no network dependency, consistent with `sync --embed`.

## Out of scope (separate items if wanted)

- **Place spelling variants** ("washington, d.c" / "washington, dc" / "washington dc" / "washington d.c", 562 events) are an identity problem: two strings refer to the same place whether or not anything has coordinates. That belongs with aliases / canonical keys, not geometry.
- **`IN` quoting** affects every field and is tracked on [[query-errors-instead-of-silent-zero-on-unknown-targets]].

## Acceptance Criteria

- `locatable` rows exist only for entries with a geometry; text-only bindings fail lint with a message pointing to FTS and to geocoding.
- `within` and `intersects` are distinct and documented for areas.
- If geocoding ships, derived coordinates carry provenance and are reported as derived in hits and `get`.
- Docs (`docs/kb-yaml-reference.md` §6, ADR-0007 §2) describe `locatable` as geometry-only and say where codes and place identity go.
