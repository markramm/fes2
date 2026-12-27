//! Turning date and address text into the forms the index stores.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use fes2_patch::collapse_ascii_whitespace;

/// Parses ISO dates (`YYYY`, `YYYY-MM`, `YYYY-MM-DD`) or RFC3339 timestamps into
/// half-open UTC epoch seconds `[start_s, end_excl_s)` plus precision label.
pub fn parse_temporal_bounds(raw: &str) -> Option<(i64, i64, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        let s = dt.timestamp();
        return Some((s, s.saturating_add(1), "timestamp"));
    }
    if trimmed.len() == 10 {
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            let start = Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?).timestamp();
            let next = d.succ_opt()?;
            let end_excl = Utc
                .from_utc_datetime(&next.and_hms_opt(0, 0, 0)?)
                .timestamp();
            return Some((start, end_excl, "day"));
        }
    }
    if trimmed.len() == 7 {
        if let Some((y_s, m_s)) = trimmed.split_once('-') {
            if let (Ok(year), Ok(month)) = (y_s.parse::<i32>(), m_s.parse::<u32>()) {
                let start_date = NaiveDate::from_ymd_opt(year, month, 1)?;
                let (ny, nm) = if month == 12 {
                    (year.checked_add(1)?, 1)
                } else {
                    (year, month.checked_add(1)?)
                };
                let end_date = NaiveDate::from_ymd_opt(ny, nm, 1)?;
                let start = Utc
                    .from_utc_datetime(&start_date.and_hms_opt(0, 0, 0)?)
                    .timestamp();
                let end_excl = Utc
                    .from_utc_datetime(&end_date.and_hms_opt(0, 0, 0)?)
                    .timestamp();
                return Some((start, end_excl, "month"));
            }
        }
    }
    if trimmed.len() == 4 {
        if let Ok(year) = trimmed.parse::<i32>() {
            let start_date = NaiveDate::from_ymd_opt(year, 1, 1)?;
            let end_date = NaiveDate::from_ymd_opt(year.checked_add(1)?, 1, 1)?;
            let start = Utc
                .from_utc_datetime(&start_date.and_hms_opt(0, 0, 0)?)
                .timestamp();
            let end_excl = Utc
                .from_utc_datetime(&end_date.and_hms_opt(0, 0, 0)?)
                .timestamp();
            return Some((start, end_excl, "year"));
        }
    }
    None
}

/// Normalizes street addresses for consistent FTM deduplication (`--group-by locatable.address`).
pub fn normalize_address(raw: &str) -> String {
    let collapsed = collapse_ascii_whitespace(raw).to_ascii_lowercase();
    collapsed
        .trim_end_matches([',', '.', ';'])
        .trim()
        .to_owned()
}
