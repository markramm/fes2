//! SQL for `--since` and `--until`: parses each bound (a relative duration, a date or an RFC 3339
//! timestamp) and adds the matching `WHERE` condition.
//!
//! A bound finer than a day is compared with timestamps only, so an entry that carries a bare
//! `YYYY-MM-DD` date does not match just because its day touches the window.

use fes2_model::param_bounds::parse_relative_duration_secs;
use fes2_model::{ErrorCode, FesError, QueryRequest};
use fes2_protocols::parse_temporal_bounds;
use rusqlite::types::Value as SqlValue;

const SECS_PER_DAY: i64 = 86_400;
const NS_PER_SEC: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy)]
enum ParsedSince {
    SubDayRelative(i64),
    DayOrLongerRelative(i64),
    SubDayTimestamp(i64),
    CalendarOrMidnight(i64),
}

impl ParsedSince {
    const fn start_s(self) -> i64 {
        match self {
            Self::SubDayRelative(s)
            | Self::DayOrLongerRelative(s)
            | Self::SubDayTimestamp(s)
            | Self::CalendarOrMidnight(s) => s,
        }
    }
}

pub(crate) fn push_date_range_filter(
    where_parts: &mut Vec<String>,
    args: &mut Vec<SqlValue>,
    req: &QueryRequest,
    now_s: i64,
) -> Result<(), FesError> {
    let since = req
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let until = req
        .until
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if since.is_none() && until.is_none() {
        return Ok(());
    }

    let parsed_since = since.map(|s| parse_since_bound(s, now_s)).transpose()?;
    let parsed_until = until.map(|u| parse_until_bound(u, now_s)).transpose()?;
    let until_end_excl = parsed_until.map(|(end_excl, _)| end_excl);

    if let (Some(ps), Some(u_end_excl)) = (parsed_since, until_end_excl) {
        if ps.start_s() >= u_end_excl {
            where_parts.push("1 = 0".to_owned());
            return Ok(());
        }
    }

    match (parsed_since, parsed_until) {
        (Some(ParsedSince::SubDayRelative(cutoff_s)), _) => {
            push_subday_relative_filter(where_parts, args, cutoff_s, until_end_excl);
        }
        (Some(ParsedSince::SubDayTimestamp(s_start)), None) => {
            push_subday_timestamp_filter(where_parts, args, s_start, None);
        }
        (Some(ParsedSince::SubDayTimestamp(s_start)), Some((u_end_excl, true))) => {
            push_subday_timestamp_filter(where_parts, args, s_start, Some(u_end_excl));
        }
        (since_opt, _) => {
            push_calendar_overlap_filter(
                where_parts,
                args,
                since_opt.map(ParsedSince::start_s),
                until_end_excl,
            );
        }
    }
    Ok(())
}

fn parse_since_bound(raw: &str, now_s: i64) -> Result<ParsedSince, FesError> {
    if let Some(dur_secs) = parse_relative_duration_secs(raw) {
        let cutoff = now_s.saturating_sub(dur_secs);
        return if dur_secs < SECS_PER_DAY {
            Ok(ParsedSince::SubDayRelative(cutoff))
        } else {
            Ok(ParsedSince::DayOrLongerRelative(cutoff))
        };
    }
    match parse_temporal_bounds(raw) {
        Some((start, _, "timestamp")) if start.rem_euclid(SECS_PER_DAY) != 0 => {
            Ok(ParsedSince::SubDayTimestamp(start))
        }
        Some((start, _, _)) => Ok(ParsedSince::CalendarOrMidnight(start)),
        None => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid --since date '{raw}'; expected YYYY, YYYY-MM, YYYY-MM-DD, RFC3339 timestamp, or relative duration (e.g. 15m, 1h, 7d)"
            ),
        )),
    }
}

/// Returns `(end_excl_s, is_subday_bound)` for `--until`.
fn parse_until_bound(raw: &str, now_s: i64) -> Result<(i64, bool), FesError> {
    if let Some(dur_secs) = parse_relative_duration_secs(raw) {
        return Ok((
            now_s.saturating_sub(dur_secs).saturating_add(1),
            dur_secs < SECS_PER_DAY,
        ));
    }
    match parse_temporal_bounds(raw) {
        Some((start, end_excl, "timestamp")) => Ok((end_excl, start.rem_euclid(SECS_PER_DAY) != 0)),
        Some((_, end_excl, _)) => Ok((end_excl, false)),
        None => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid --until date '{raw}'; expected YYYY, YYYY-MM, YYYY-MM-DD, RFC3339 timestamp, or relative duration (e.g. 15m, 1h, 7d)"
            ),
        )),
    }
}

/// Filters a sub-day relative window (e.g. `--since 15m`, `--since 1h`) using only sub-day
/// precision signals: RFC3339 `date`, RFC3339 `updated`/`updated_at`, timestamp `idx_temporal`,
/// and file `mtime_ns`. Date-only `YYYY-MM-DD` values never spuriously match on their own.
fn push_subday_relative_filter(
    where_parts: &mut Vec<String>,
    args: &mut Vec<SqlValue>,
    cutoff_s: i64,
    until_end_excl: Option<i64>,
) {
    let cutoff_ns = cutoff_s.saturating_mul(NS_PER_SEC);
    let mut branches = Vec::with_capacity(4);

    // 1. Timestamp-precision `date` field (interval width == 1s).
    let mut b_date = "(e.date_start_s IS NOT NULL AND e.date_end_excl_s IS NOT NULL \
        AND (e.date_end_excl_s - e.date_start_s) = 1 AND e.date_start_s >= ?"
        .to_owned();
    args.push(SqlValue::Integer(cutoff_s));
    if let Some(u) = until_end_excl {
        b_date.push_str(" AND e.date_start_s < ?");
        args.push(SqlValue::Integer(u));
    }
    b_date.push(')');
    branches.push(b_date);

    // 2. Timestamp-precision `updated` / `updated_at` scalar field.
    branches.push(build_updated_ts_clause(args, cutoff_s, until_end_excl));

    // 3. Timestamp-precision `idx_temporal` fallback when scalar `date` is absent.
    let mut b_temp = "(e.date_start_s IS NULL \
        AND NOT EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '') \
        AND EXISTS (SELECT 1 FROM idx_temporal t WHERE t.kb = e.kb AND t.id = e.id AND t.precision = 'timestamp' AND t.start_s >= ?"
        .to_owned();
    args.push(SqlValue::Integer(cutoff_s));
    if let Some(u) = until_end_excl {
        b_temp.push_str(" AND t.start_s < ?");
        args.push(SqlValue::Integer(u));
    }
    b_temp.push_str("))");
    branches.push(b_temp);

    // 4. File modification time fallback (`mtime_ns`).
    let mut b_mtime = "(e.mtime_ns >= ?".to_owned();
    args.push(SqlValue::Integer(cutoff_ns));
    if let Some(u) = until_end_excl {
        b_mtime.push_str(" AND e.mtime_ns < ?");
        args.push(SqlValue::Integer(u.saturating_mul(NS_PER_SEC)));
    }
    b_mtime.push(')');
    branches.push(b_mtime);

    where_parts.push(format!("({})", branches.join(" OR ")));
}

/// Filters a sub-day RFC3339 `--since <timestamp>` (open-ended or paired with a sub-day
/// `--until`) so date-only `YYYY-MM-DD` entries do not falsely match across a UTC midnight
/// boundary unless backed by a qualifying `updated` RFC3339 timestamp or file `mtime_ns`.
fn push_subday_timestamp_filter(
    where_parts: &mut Vec<String>,
    args: &mut Vec<SqlValue>,
    s_start: i64,
    until_end_excl: Option<i64>,
) {
    let s_plus_day = s_start.saturating_add(SECS_PER_DAY);
    let s_ns = s_start.saturating_mul(NS_PER_SEC);
    let u_ns = until_end_excl.map(|u| u.saturating_mul(NS_PER_SEC));
    let mut branches = Vec::with_capacity(5);

    // 1. Timestamp-precision `date`.
    let mut b1 = "(e.date_start_s IS NOT NULL AND e.date_end_excl_s IS NOT NULL \
         AND (e.date_end_excl_s - e.date_start_s) = 1 AND e.date_start_s >= ?"
        .to_owned();
    args.push(SqlValue::Integer(s_start));
    if let Some(u) = until_end_excl {
        b1.push_str(" AND e.date_start_s < ?");
        args.push(SqlValue::Integer(u));
    }
    b1.push(')');
    branches.push(b1);

    // 2. Date-only `YYYY-MM-DD` (width == 86400): strictly later day (>24h after cutoff) OR mtime in range.
    if let (Some(u), Some(u_ns_val)) = (until_end_excl, u_ns) {
        branches.push(
            "(e.date_start_s IS NOT NULL AND e.date_end_excl_s IS NOT NULL \
             AND (e.date_end_excl_s - e.date_start_s) = 86400 \
             AND ((e.date_start_s >= ? AND e.date_start_s < ?) \
                  OR (e.mtime_ns >= ? AND e.mtime_ns < ?)))"
                .to_owned(),
        );
        args.push(SqlValue::Integer(s_plus_day));
        args.push(SqlValue::Integer(u));
        args.push(SqlValue::Integer(s_ns));
        args.push(SqlValue::Integer(u_ns_val));
    } else {
        branches.push(
            "(e.date_start_s IS NOT NULL AND e.date_end_excl_s IS NOT NULL \
             AND (e.date_end_excl_s - e.date_start_s) = 86400 \
             AND (e.date_start_s >= ? OR e.mtime_ns >= ?))"
                .to_owned(),
        );
        args.push(SqlValue::Integer(s_plus_day));
        args.push(SqlValue::Integer(s_ns));
    }

    // 3. Coarser month/year `date` (width > 86400): preserve interval overlap.
    let mut b3 = "(e.date_start_s IS NOT NULL AND e.date_end_excl_s IS NOT NULL \
         AND (e.date_end_excl_s - e.date_start_s) > 86400 AND e.date_end_excl_s > ?"
        .to_owned();
    args.push(SqlValue::Integer(s_start));
    if let Some(u) = until_end_excl {
        b3.push_str(" AND e.date_start_s < ?");
        args.push(SqlValue::Integer(u));
    }
    b3.push(')');
    branches.push(b3);

    // 4. Timestamp-precision `updated` / `updated_at` scalar field.
    branches.push(build_updated_ts_clause(args, s_start, until_end_excl));

    // 5. `idx_temporal` fallback when scalar `date` is absent.
    let u_cap = until_end_excl.unwrap_or(i64::MAX);
    branches.push(
        "(e.date_start_s IS NULL \
         AND NOT EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '') \
         AND EXISTS (SELECT 1 FROM idx_temporal t WHERE t.kb = e.kb AND t.id = e.id AND (\
             (t.precision = 'timestamp' AND t.start_s >= ? AND t.start_s < ?) \
             OR (t.precision = 'day' AND t.start_s >= ? AND t.start_s < ?) \
             OR (t.precision NOT IN ('timestamp', 'day') AND t.end_excl_s > ? AND t.start_s < ?)\
         )))"
            .to_owned(),
    );
    args.push(SqlValue::Integer(s_start));
    args.push(SqlValue::Integer(u_cap));
    args.push(SqlValue::Integer(s_plus_day));
    args.push(SqlValue::Integer(u_cap));
    args.push(SqlValue::Integer(s_start));
    args.push(SqlValue::Integer(u_cap));

    where_parts.push(format!("({})", branches.join(" OR ")));
}

fn push_calendar_overlap_filter(
    where_parts: &mut Vec<String>,
    args: &mut Vec<SqlValue>,
    since_start: Option<i64>,
    until_end_excl: Option<i64>,
) {
    let mut b1 = vec![
        "e.date_start_s IS NOT NULL".to_owned(),
        "e.date_end_excl_s IS NOT NULL".to_owned(),
    ];
    if let Some(s_start) = since_start {
        b1.push("e.date_end_excl_s > ?".to_owned());
        args.push(SqlValue::Integer(s_start));
    }
    if let Some(u_end_excl) = until_end_excl {
        b1.push("e.date_start_s < ?".to_owned());
        args.push(SqlValue::Integer(u_end_excl));
    }

    let since_s = since_start.unwrap_or(i64::MIN);
    let until_excl_s = until_end_excl.unwrap_or(i64::MAX);
    let b2 = "(e.date_start_s IS NULL \
              AND NOT EXISTS (SELECT 1 FROM idx_field_scalar ds WHERE ds.kb = e.kb AND ds.id = e.id AND ds.field = 'date' AND TRIM(ds.val_text) != '') \
              AND EXISTS (SELECT 1 FROM idx_temporal t WHERE t.kb = e.kb AND t.id = e.id AND t.start_s < ? AND t.end_excl_s > ?))";
    args.push(SqlValue::Integer(until_excl_s));
    args.push(SqlValue::Integer(since_s));

    where_parts.push(format!("(({}) OR {b2})", b1.join(" AND ")));
}

fn build_updated_ts_clause(
    args: &mut Vec<SqlValue>,
    cutoff_s: i64,
    until_end_excl: Option<i64>,
) -> String {
    let mut sql = "EXISTS (SELECT 1 FROM idx_field_scalar us WHERE us.kb = e.kb AND us.id = e.id \
        AND us.field IN ('updated', 'updated_at') \
        AND LENGTH(TRIM(us.val_text)) >= 20 \
        AND (INSTR(us.val_text, 'T') > 0 OR INSTR(us.val_text, 't') > 0) \
        AND strftime('%s', TRIM(us.val_text)) IS NOT NULL \
        AND CAST(strftime('%s', TRIM(us.val_text)) AS INTEGER) >= ?"
        .to_owned();
    args.push(SqlValue::Integer(cutoff_s));
    if let Some(u) = until_end_excl {
        sql.push_str(" AND CAST(strftime('%s', TRIM(us.val_text)) AS INTEGER) < ?");
        args.push(SqlValue::Integer(u));
    }
    sql.push(')');
    sql
}
