//! Runs a query so that a row that cannot be read is an error, never a row that is not there.
//!
//! The engine rebuilds a damaged index only when a read fails, so a read that hides the error also
//! hides the damage, and the caller gets a shorter answer that looks complete.

use crate::sync::entry::sql_err;
use fes2_model::FesError;
use rusqlite::{Connection, OptionalExtension, Params, Row};

/// The first row of the result, or `None` when there is none.
pub(crate) fn find_row<T>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
    map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>, FesError> {
    conn.prepare_cached(sql)
        .and_then(|mut stmt| stmt.query_row(params, map).optional())
        .map_err(sql_err)
}

/// Whether the query finds any row.
pub(crate) fn row_exists(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<bool, FesError> {
    Ok(find_row(conn, sql, params, |_| Ok(()))?.is_some())
}

/// Every row of the result.
pub(crate) fn all_rows<T>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, FesError> {
    conn.prepare_cached(sql)
        .and_then(|mut stmt| stmt.query_map(params, map)?.collect())
        .map_err(sql_err)
}
