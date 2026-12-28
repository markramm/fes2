//! Queries over the protocol tables: time overlap, locations within a radius or at an address,
//! quantities, identifiers, aliases, hub spokes and verifications.
//!
//! Every query is limited to the KBs in the caller's `ReadScope`.

use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EntryKey, ErrorCode, FesError, ReadScope};
use fes2_patch::collapse_ascii_whitespace;
use fes2_protocols::{
    normalize_address, AliasRow, HubSpokeRow, IdentifierRow, LocationRow, QuantityRow, TemporalRow,
    VerificationRow,
};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::BTreeMap;

const EARTH_RADIUS_KM: f64 = 6371.0088;
const RTREE_F32_PAD_DEG: f64 = 1e-4;

fn radius_to_lat_deg(radius_km: f64) -> f64 {
    (radius_km / EARTH_RADIUS_KM).to_degrees() + RTREE_F32_PAD_DEG
}

pub(crate) fn scope_in_clause(scope: &ReadScope, col: &str) -> Option<(String, Vec<SqlValue>)> {
    let kbs = scope.kbs();
    if kbs.is_empty() {
        return None;
    }
    let placeholders: Vec<&str> = kbs.iter().map(|_| "?").collect();
    let sql = format!("{col} IN ({})", placeholders.join(", "));
    let vals = kbs.into_iter().map(SqlValue::Text).collect();
    Some((sql, vals))
}

/// Exact great-circle distance (km) on WGS84 mean sphere.
pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let a = (d_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (d_lon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * a.sqrt().min(1.0).asin()
}

fn lon_ranges_for_radius(lat: f64, lon: f64, radius_km: f64) -> Vec<(f64, f64)> {
    let lat_deg = radius_to_lat_deg(radius_km);
    if lat.abs() + lat_deg >= 89.9 {
        return vec![(-180.0, 180.0)];
    }
    let max_lat = (lat.abs() + lat_deg).min(89.9);
    let cos_lat = max_lat.to_radians().cos().max(0.001);
    let lon_deg = (lat_deg / cos_lat).min(180.0);
    if lon_deg >= 180.0 {
        return vec![(-180.0, 180.0)];
    }
    let min_lo = lon - lon_deg;
    let max_lo = lon + lon_deg;
    if min_lo < -180.0 {
        vec![(min_lo + 360.0, 180.0), (-180.0, max_lo)]
    } else if max_lo > 180.0 {
        vec![(min_lo, 180.0), (-180.0, max_lo - 360.0)]
    } else {
        vec![(min_lo, max_lo)]
    }
}

impl SqliteIndex {
    pub fn query_temporal_overlaps(
        &self,
        scope: &ReadScope,
        start_s: i64,
        end_excl_s: i64,
    ) -> Result<Vec<TemporalRow>, FesError> {
        if start_s >= end_excl_s {
            return Ok(Vec::new());
        }
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        args.push(SqlValue::Integer(end_excl_s));
        args.push(SqlValue::Integer(start_s));
        let sql = format!(
            "SELECT kb, id, slot, start_s, end_excl_s, end_open, precision
             FROM idx_temporal
             WHERE {in_sql} AND start_s < ? AND end_excl_s > ?
             ORDER BY start_s, kb, id, slot"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(TemporalRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    slot: r.get(2)?,
                    start_s: r.get(3)?,
                    end_excl_s: r.get(4)?,
                    end_open: r.get::<_, i64>(5)? != 0,
                    precision: r.get(6)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_locations_within(
        &self,
        scope: &ReadScope,
        lat: f64,
        lon: f64,
        radius_km: f64,
    ) -> Result<Vec<(String, String, f64)>, FesError> {
        if !lat.is_finite()
            || !lon.is_finite()
            || !radius_km.is_finite()
            || !(-90.0..=90.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
            || radius_km < 0.0
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "invalid coordinates or radius for locatable.within",
            ));
        }
        let Some((in_sql, base_args)) = scope_in_clause(scope, "l.kb") else {
            return Ok(Vec::new());
        };
        let lat_deg = radius_to_lat_deg(radius_km);
        let min_lat = (lat - lat_deg).max(-90.0);
        let max_lat = (lat + lat_deg).min(90.0);
        let has_rtree = self.has_rtree_support();
        let mut min_dist_by_entry: BTreeMap<EntryKey, f64> = BTreeMap::new();

        for (min_lo, max_lo) in lon_ranges_for_radius(lat, lon, radius_km) {
            let mut args = base_args.clone();
            args.extend([
                SqlValue::Real(min_lat),
                SqlValue::Real(max_lat),
                SqlValue::Real(min_lo),
                SqlValue::Real(max_lo),
            ]);
            let sql = if has_rtree {
                format!(
                    "SELECT l.kb, l.id, l.lat, l.lon
                     FROM idx_location l
                     JOIN idx_location_rtree r ON l.loc_rowid = r.loc_rowid
                     WHERE {in_sql} AND l.lat IS NOT NULL AND l.lon IS NOT NULL
                       AND r.max_lat >= ? AND r.min_lat <= ?
                       AND r.max_lon >= ? AND r.min_lon <= ?"
                )
            } else {
                format!(
                    "SELECT l.kb, l.id, l.lat, l.lon
                     FROM idx_location l
                     WHERE {in_sql} AND l.lat IS NOT NULL AND l.lon IS NOT NULL
                       AND l.lat BETWEEN ? AND ? AND l.lon BETWEEN ? AND ?"
                )
            };
            let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
            let mut rows = stmt.query(params_from_iter(args)).map_err(sql_err)?;
            while let Some(r) = rows.next().map_err(sql_err)? {
                let kb: String = r.get(0).map_err(sql_err)?;
                let id: String = r.get(1).map_err(sql_err)?;
                let rlat: f64 = r.get(2).map_err(sql_err)?;
                let rlon: f64 = r.get(3).map_err(sql_err)?;
                let dist = haversine_km(lat, lon, rlat, rlon);
                if dist <= radius_km {
                    min_dist_by_entry
                        .entry(EntryKey::new(kb, id))
                        .and_modify(|d| *d = d.min(dist))
                        .or_insert(dist);
                }
            }
        }
        let mut out: Vec<(String, String, f64)> = min_dist_by_entry
            .into_iter()
            .map(|(key, d)| (key.kb, key.id, d))
            .collect();
        out.sort_by(|a, b| {
            a.2.total_cmp(&b.2)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.cmp(&b.1))
        });
        Ok(out)
    }

    pub fn query_locations_by_address(
        &self,
        scope: &ReadScope,
        raw_addr: &str,
    ) -> Result<Vec<LocationRow>, FesError> {
        let norm = normalize_address(raw_addr);
        if norm.is_empty() {
            return Ok(Vec::new());
        }
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        args.push(SqlValue::Text(norm));
        let sql = format!(
            "SELECT kb, id, slot, precision, country, region, subregion, code, normalized_address,
                    lat, lon, min_lat, max_lat, min_lon, max_lon
             FROM idx_location
             WHERE {in_sql} AND normalized_address = ?
             ORDER BY kb, id, slot"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(LocationRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    slot: r.get(2)?,
                    precision: r.get(3)?,
                    country: r.get(4)?,
                    region: r.get(5)?,
                    subregion: r.get(6)?,
                    code: r.get(7)?,
                    normalized_address: r.get(8)?,
                    lat: r.get(9)?,
                    lon: r.get(10)?,
                    min_lat: r.get(11)?,
                    max_lat: r.get(12)?,
                    min_lon: r.get(13)?,
                    max_lon: r.get(14)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_quantities(
        &self,
        scope: &ReadScope,
        unit: Option<&str>,
        kind: Option<&str>,
    ) -> Result<Vec<QuantityRow>, FesError> {
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        let mut sql = format!(
            "SELECT kb, id, slot, value, value_micros, unit, kind, summable, as_of, period, denominator
             FROM idx_quantity WHERE {in_sql}"
        );
        if let Some(u) = unit {
            sql.push_str(" AND unit = ?");
            args.push(SqlValue::Text(u.trim().to_ascii_uppercase()));
        }
        if let Some(k) = kind {
            sql.push_str(" AND LOWER(kind) = LOWER(?)");
            args.push(SqlValue::Text(k.trim().to_owned()));
        }
        sql.push_str(" ORDER BY value_micros DESC, kb, id, slot");
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(QuantityRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    slot: r.get(2)?,
                    value: r.get(3)?,
                    value_micros: r.get(4)?,
                    unit: r.get(5)?,
                    kind: r.get(6)?,
                    summable: r.get::<_, i64>(7)? != 0,
                    as_of: r.get(8)?,
                    period: r.get(9)?,
                    denominator: r.get(10)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_by_identifier(
        &self,
        scope: &ReadScope,
        scheme: Option<&str>,
        value: &str,
    ) -> Result<Vec<IdentifierRow>, FesError> {
        let norm = collapse_ascii_whitespace(value).to_ascii_uppercase();
        if norm.is_empty() {
            return Ok(Vec::new());
        }
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        args.push(SqlValue::Text(norm));
        let mut sql = format!(
            "SELECT kb, id, scheme, value, normalized FROM idx_identifier WHERE {in_sql} AND normalized = ?"
        );
        if let Some(sch) = scheme {
            sql.push_str(" AND scheme = ?");
            args.push(SqlValue::Text(sch.trim().to_ascii_lowercase()));
        }
        sql.push_str(" ORDER BY kb, id, scheme");
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(IdentifierRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    scheme: r.get(2)?,
                    value: r.get(3)?,
                    normalized: r.get(4)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_by_alias(
        &self,
        scope: &ReadScope,
        alias: &str,
    ) -> Result<Vec<AliasRow>, FesError> {
        let norm = collapse_ascii_whitespace(alias).to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(Vec::new());
        }
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        args.push(SqlValue::Text(norm));
        let sql = format!(
            "SELECT kb, id, alias, normalized FROM idx_alias WHERE {in_sql} AND normalized = ? ORDER BY kb, id"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(AliasRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    alias: r.get(2)?,
                    normalized: r.get(3)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_hub_spokes(
        &self,
        scope: &ReadScope,
        hub_kb: &str,
        hub_id: &str,
    ) -> Result<Vec<HubSpokeRow>, FesError> {
        if !scope.contains(hub_kb) {
            return Ok(Vec::new());
        }
        let Some((spoke_in, mut args)) = scope_in_clause(scope, "spoke_kb") else {
            return Ok(Vec::new());
        };
        let mut final_args = vec![
            SqlValue::Text(hub_kb.to_owned()),
            SqlValue::Text(hub_id.to_owned()),
        ];
        final_args.append(&mut args);
        let sql = format!(
            "SELECT kb, id, spoke_kb, spoke_id, role
             FROM idx_hub_spoke
             WHERE kb = ? AND id = ? AND {spoke_in}
             ORDER BY spoke_kb, spoke_id, role"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(final_args), |r| {
                Ok(HubSpokeRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    spoke_kb: r.get(2)?,
                    spoke_id: r.get(3)?,
                    role: r.get(4)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }

    pub fn query_verifications(
        &self,
        scope: &ReadScope,
        state: Option<&str>,
        source_tier: Option<&str>,
    ) -> Result<Vec<VerificationRow>, FesError> {
        let Some((in_sql, mut args)) = scope_in_clause(scope, "kb") else {
            return Ok(Vec::new());
        };
        let mut sql = format!(
            "SELECT kb, id, record_id, target, verdict, source_tier, source_ref, source_hash, layer_hash, as_of, state
             FROM idx_verification WHERE {in_sql}"
        );
        if let Some(st) = state {
            sql.push_str(" AND state = ?");
            args.push(SqlValue::Text(st.trim().to_ascii_lowercase()));
        }
        if let Some(tier) = source_tier {
            sql.push_str(" AND UPPER(source_tier) = UPPER(?)");
            args.push(SqlValue::Text(tier.trim().to_owned()));
        }
        sql.push_str(" ORDER BY kb, id, record_id");
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok(VerificationRow {
                    kb: r.get(0)?,
                    id: r.get(1)?,
                    record_id: r.get(2)?,
                    target: r.get(3)?,
                    verdict: r.get(4)?,
                    source_tier: r.get(5)?,
                    source_ref: r.get(6)?,
                    source_hash: r.get(7)?,
                    layer_hash: r.get(8)?,
                    as_of: r.get(9)?,
                    state: r.get(10)?,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    }
}
