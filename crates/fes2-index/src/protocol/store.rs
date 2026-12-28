//! Writes one entry's protocol rows during sync, deletes them when the entry or its KB is removed,
//! and prints the protocol tables for the index dump.

use crate::sync::entry::sql_err;
use fes2_model::FesError;
use fes2_protocols::ProtocolProjections;
use rusqlite::{params, Connection, Transaction};

pub(crate) fn insert_protocol_projections(
    tx: &Transaction<'_>,
    proj: &ProtocolProjections,
    has_rtree: bool,
) -> Result<(), FesError> {
    insert_temporal_loc_qty(tx, proj, has_rtree)?;
    insert_ident_hub_verif(tx, proj)
}

fn insert_temporal_loc_qty(
    tx: &Transaction<'_>,
    proj: &ProtocolProjections,
    has_rtree: bool,
) -> Result<(), FesError> {
    for t in &proj.temporal {
        tx.execute(
            "INSERT INTO idx_temporal (kb, id, slot, start_s, end_excl_s, end_open, precision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                t.kb,
                t.id,
                t.slot,
                t.start_s,
                t.end_excl_s,
                i64::from(t.end_open),
                t.precision
            ],
        )
        .map_err(sql_err)?;
    }
    for loc in &proj.locations {
        tx.execute(
            "INSERT INTO idx_location (
                kb, id, slot, precision, country, region, subregion, code,
                normalized_address, lat, lon, min_lat, max_lat, min_lon, max_lon
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                loc.kb,
                loc.id,
                loc.slot,
                loc.precision,
                loc.country,
                loc.region,
                loc.subregion,
                loc.code,
                loc.normalized_address,
                loc.lat,
                loc.lon,
                loc.min_lat,
                loc.max_lat,
                loc.min_lon,
                loc.max_lon,
            ],
        )
        .map_err(sql_err)?;
        if has_rtree {
            if let (Some(min_la), Some(max_la), Some(min_lo), Some(max_lo)) =
                (loc.min_lat, loc.max_lat, loc.min_lon, loc.max_lon)
            {
                let rid = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO idx_location_rtree (loc_rowid, min_lat, max_lat, min_lon, max_lon)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![rid, min_la, max_la, min_lo, max_lo],
                )
                .map_err(sql_err)?;
            }
        }
    }
    for q in &proj.quantities {
        tx.execute(
            "INSERT INTO idx_quantity (
                kb, id, slot, value, value_micros, unit, kind, summable, as_of, period, denominator
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                q.kb,
                q.id,
                q.slot,
                q.value,
                q.value_micros,
                q.unit,
                q.kind,
                i64::from(q.summable),
                q.as_of,
                q.period,
                q.denominator,
            ],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

fn insert_ident_hub_verif(
    tx: &Transaction<'_>,
    proj: &ProtocolProjections,
) -> Result<(), FesError> {
    for ident in &proj.identifiers {
        tx.execute(
            "INSERT INTO idx_identifier (kb, id, scheme, value, normalized)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ident.kb,
                ident.id,
                ident.scheme,
                ident.value,
                ident.normalized
            ],
        )
        .map_err(sql_err)?;
    }

    for al in &proj.aliases {
        tx.execute(
            "INSERT INTO idx_alias (kb, id, alias, normalized) VALUES (?1, ?2, ?3, ?4)",
            params![al.kb, al.id, al.alias, al.normalized],
        )
        .map_err(sql_err)?;
    }

    for hs in &proj.hub_spokes {
        tx.execute(
            "INSERT INTO idx_hub_spoke (kb, id, spoke_kb, spoke_id, role)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![hs.kb, hs.id, hs.spoke_kb, hs.spoke_id, hs.role],
        )
        .map_err(sql_err)?;
    }

    for v in &proj.verifications {
        tx.execute(
            "INSERT INTO idx_verification (
                kb, id, record_id, target, verdict, source_tier, source_ref, source_hash, layer_hash, as_of, state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                v.kb,
                v.id,
                v.record_id,
                v.target,
                v.verdict,
                v.source_tier,
                v.source_ref,
                v.source_hash,
                v.layer_hash,
                v.as_of,
                v.state,
            ],
        )
        .map_err(sql_err)?;
    }

    for e in &proj.edges {
        tx.execute(
            "INSERT INTO idx_edge (
                src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id,
                src_role, dst_role, weight, epistemic_role, source_kind
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                e.src_kb,
                e.src_id,
                e.relation,
                e.dst_kb,
                e.dst_id,
                e.via_kb,
                e.via_id,
                e.src_role,
                e.dst_role,
                e.weight,
                e.epistemic_role,
                e.source_kind,
            ],
        )
        .map_err(sql_err)?;
    }

    Ok(())
}

pub(crate) fn delete_entry_protocol_rows(
    tx: &Transaction<'_>,
    kb: &str,
    id: &str,
    has_rtree: bool,
) -> Result<(), FesError> {
    if has_rtree {
        tx.execute(
            "DELETE FROM idx_location_rtree
             WHERE loc_rowid IN (SELECT loc_rowid FROM idx_location WHERE kb = ?1 AND id = ?2)",
            params![kb, id],
        )
        .map_err(sql_err)?;
    }
    for sql in [
        "DELETE FROM idx_temporal WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_location WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_quantity WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_identifier WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_alias WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_hub_spoke WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_verification WHERE kb = ?1 AND id = ?2",
    ] {
        tx.execute(sql, params![kb, id]).map_err(sql_err)?;
    }
    Ok(())
}

pub(crate) fn purge_kb_protocol_rows(
    tx: &Transaction<'_>,
    kb: &str,
    has_rtree: bool,
) -> Result<(), FesError> {
    if has_rtree {
        tx.execute(
            "DELETE FROM idx_location_rtree
             WHERE loc_rowid IN (SELECT loc_rowid FROM idx_location WHERE kb = ?1)",
            params![kb],
        )
        .map_err(sql_err)?;
    }
    for sql in [
        "DELETE FROM idx_temporal WHERE kb = ?1",
        "DELETE FROM idx_location WHERE kb = ?1",
        "DELETE FROM idx_quantity WHERE kb = ?1",
        "DELETE FROM idx_identifier WHERE kb = ?1",
        "DELETE FROM idx_alias WHERE kb = ?1",
        "DELETE FROM idx_hub_spoke WHERE kb = ?1",
        "DELETE FROM idx_verification WHERE kb = ?1",
    ] {
        tx.execute(sql, params![kb]).map_err(sql_err)?;
    }
    Ok(())
}

fn push_dump_rows<F>(
    conn: &Connection,
    sql: &str,
    map_fn: F,
    lines: &mut Vec<String>,
) -> Result<(), FesError>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<String>,
{
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    for row in stmt.query_map([], map_fn).map_err(sql_err)? {
        lines.push(row.map_err(sql_err)?);
    }
    Ok(())
}

pub(crate) fn append_protocol_dump_lines(
    conn: &Connection,
    lines: &mut Vec<String>,
) -> Result<(), FesError> {
    dump_temporal_loc_qty(conn, lines)?;
    dump_location_rtree(conn, lines)?;
    dump_ident_hub_verif(conn, lines)
}

fn dump_temporal_loc_qty(conn: &Connection, lines: &mut Vec<String>) -> Result<(), FesError> {
    push_dump_rows(
        conn,
        "SELECT kb, id, slot, start_s, end_excl_s, end_open, precision FROM idx_temporal ORDER BY kb, id, slot, start_s, end_excl_s, end_open, precision",
        |r| {
            Ok(format!(
                "TEMPORAL|{}|{}|{}|{}..{}|open={}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
            ))
        },
        lines,
    )?;
    push_dump_rows(
        conn,
        "SELECT kb, id, slot, precision, COALESCE(normalized_address,''), COALESCE(CAST(lat AS TEXT),''), COALESCE(CAST(lon AS TEXT),'') FROM idx_location ORDER BY kb, id, slot",
        |r| {
            Ok(format!(
                "LOC|{}|{}|{}|{}|{}|{},{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        },
        lines,
    )?;
    push_dump_rows(
        conn,
        "SELECT kb, id, slot, value_micros, unit, kind, summable FROM idx_quantity ORDER BY kb, id, slot, unit, kind, value_micros, summable",
        |r| {
            Ok(format!(
                "QTY|{}|{}|{}|{}|{}|{}|sum={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
            ))
        },
        lines,
    )
}

fn dump_location_rtree(conn: &Connection, lines: &mut Vec<String>) -> Result<(), FesError> {
    let has_rtree: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_location_rtree'",
            [],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    if has_rtree == 0 {
        return Ok(());
    }
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM idx_location_rtree", [], |r| r.get(0))
        .map_err(sql_err)?;
    lines.push(format!("RTREE_COUNT|{count}"));
    push_dump_rows(
        conn,
        "SELECT l.kb, l.id, l.slot, CAST(r.min_lat AS TEXT), CAST(r.max_lat AS TEXT), CAST(r.min_lon AS TEXT), CAST(r.max_lon AS TEXT)
         FROM idx_location l
         JOIN idx_location_rtree r ON l.loc_rowid = r.loc_rowid
         ORDER BY l.kb, l.id, l.slot, r.min_lat, r.min_lon",
        |r| {
            Ok(format!(
                "RTREE|{}|{}|{}|{},{},{},{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        },
        lines,
    )
}

fn dump_ident_hub_verif(conn: &Connection, lines: &mut Vec<String>) -> Result<(), FesError> {
    push_dump_rows(
        conn,
        "SELECT kb, id, scheme, normalized FROM idx_identifier ORDER BY kb, id, scheme, normalized",
        |r| {
            Ok(format!(
                "IDENT|{}|{}|{}={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        },
        lines,
    )?;
    push_dump_rows(
        conn,
        "SELECT kb, id, normalized FROM idx_alias ORDER BY kb, id, normalized",
        |r| {
            Ok(format!(
                "ALIAS|{}|{}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
        lines,
    )?;
    push_dump_rows(
        conn,
        "SELECT kb, id, spoke_kb, spoke_id, role FROM idx_hub_spoke ORDER BY kb, id, spoke_kb, spoke_id, role",
        |r| {
            Ok(format!(
                "HUB|{}|{}->{}:{}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        },
        lines,
    )?;
    push_dump_rows(
        conn,
        "SELECT kb, id, record_id, target, state, COALESCE(source_tier,'') FROM idx_verification ORDER BY kb, id, record_id, target, state",
        |r| {
            Ok(format!(
                "VERIF|{}|{}|{}|{}|{}|tier={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        },
        lines,
    )?;
    Ok(())
}
