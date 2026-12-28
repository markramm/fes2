//! Parses the date range of `fes timeline`: a year, a month, a day, an RFC 3339 timestamp,
//! `START..END`, or a relative duration such as `7d`.
//!
//! Each bound comes back as its date text with the start and the exclusive end of that period in
//! epoch seconds.

use fes2_model::param_bounds::parse_relative_duration_secs;
use fes2_model::{ErrorCode, FesError};

pub(crate) type TimelineBound = (String, i64, i64);

pub(crate) fn parse_timeline_range(
    raw: &str,
) -> Result<(Option<TimelineBound>, Option<TimelineBound>), FesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "timeline range must not be empty",
        ));
    }
    if let Some((a, b)) = trimmed.split_once("..") {
        let a_t = a.trim();
        let b_t = b.trim();
        if a_t.is_empty() && b_t.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid timeline range '{raw}'"),
            ));
        }
        let since = (!a_t.is_empty())
            .then(|| parse_timeline_bound(a_t, false))
            .transpose()?;
        let until = (!b_t.is_empty())
            .then(|| parse_timeline_bound(b_t, true))
            .transpose()?;
        if let (Some(s), Some(u)) = (&since, &until) {
            if s.1 >= u.2 {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid inverted timeline range '{raw}'"),
                ));
            }
        }
        return Ok((since, until));
    }
    if parse_relative_duration_secs(trimmed).is_some() {
        let s = parse_timeline_bound(trimmed, false)?;
        return Ok((Some(s), None));
    }
    let s = parse_timeline_bound(trimmed, false)?;
    let u = parse_timeline_bound(trimmed, true)?;
    Ok((Some(s), Some(u)))
}

pub(crate) fn parse_timeline_bound(raw: &str, is_upper: bool) -> Result<TimelineBound, FesError> {
    let t = raw.trim();
    if t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(year) = t.parse::<i32>() {
            let start = days_from_civil(year, 1, 1) * 86_400;
            let end_excl = days_from_civil(year + 1, 1, 1) * 86_400;
            let iso = if is_upper {
                format!("{t}-12-31")
            } else {
                format!("{t}-01-01")
            };
            return Ok((iso, start, end_excl));
        }
    }
    if t.len() == 7 && t.as_bytes()[4] == b'-' {
        if let Some((y, m)) = parse_ym(t) {
            let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            let start = days_from_civil(y, m, 1) * 86_400;
            let end_excl = days_from_civil(ny, nm, 1) * 86_400;
            let last_day = days_in_month(y, m);
            let iso = if is_upper {
                format!("{t}-{last_day:02}")
            } else {
                format!("{t}-01")
            };
            return Ok((iso, start, end_excl));
        }
    }
    if t.len() == 10 {
        if let Some((y, m, d)) = parse_ymd(t) {
            let start = days_from_civil(y, m, d) * 86_400;
            return Ok((t.to_owned(), start, start + 86_400));
        }
    }
    if let Some(dur_secs) = parse_relative_duration_secs(t) {
        let cutoff = chrono::Utc::now().timestamp().saturating_sub(dur_secs);
        return Ok((t.to_owned(), cutoff, cutoff.saturating_add(1)));
    }
    if let Some(utc_s) = parse_rfc3339_epoch(t) {
        return Ok((t.to_owned(), utc_s, utc_s + 1));
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "invalid timeline date/range bound '{raw}'; expected YYYY, YYYY-MM, YYYY-MM-DD, RFC3339, or relative duration (e.g. 15m, 1h, 7d)"
        ),
    ))
}

fn parse_ym(raw: &str) -> Option<(i32, u32)> {
    let b = raw.as_bytes();
    if b.len() != 7 || b[4] != b'-' {
        return None;
    }
    let y = parse_digits_i32(&raw[0..4])?;
    let m = parse_digits_u32(&raw[5..7])?;
    (1..=12).contains(&m).then_some((y, m))
}

fn parse_ymd(raw: &str) -> Option<(i32, u32, u32)> {
    let b = raw.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y = parse_digits_i32(&raw[0..4])?;
    let m = parse_digits_u32(&raw[5..7])?;
    let d = parse_digits_u32(&raw[8..10])?;
    ((1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d)).then_some((y, m, d))
}

fn parse_rfc3339_epoch(raw: &str) -> Option<i64> {
    if raw.len() < 20 {
        return None;
    }
    let sep = raw.as_bytes()[10];
    if sep != b'T' && sep != b't' {
        return None;
    }
    let (y, m, d) = parse_ymd(&raw[0..10])?;
    let rest = &raw[11..];
    let rb = rest.as_bytes();
    if rb.len() < 9 || rb[2] != b':' || rb[5] != b':' {
        return None;
    }
    let hh = parse_digits_u32(&rest[0..2])?;
    let mm = parse_digits_u32(&rest[3..5])?;
    let ss = parse_digits_u32(&rest[6..8])?;
    if hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut tz_tail = &rest[8..];
    if let Some(after_dot) = tz_tail.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if frac_len == 0 {
            return None;
        }
        tz_tail = &after_dot[frac_len..];
    }
    let offset_s = match tz_tail {
        "Z" | "z" => 0i64,
        _ => {
            let sign = if tz_tail.starts_with('+') {
                1i64
            } else if tz_tail.starts_with('-') {
                -1i64
            } else {
                return None;
            };
            let off = &tz_tail[1..];
            if off.len() != 5 || off.as_bytes()[2] != b':' {
                return None;
            }
            let oh = i64::from(parse_digits_u32(&off[0..2])?);
            let om = i64::from(parse_digits_u32(&off[3..5])?);
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
    };
    let day_s = days_from_civil(y, m, d) * 86_400;
    Some(day_s + i64::from(hh) * 3600 + i64::from(mm) * 60 + i64::from(ss) - offset_s)
}

fn parse_digits_i32(s: &str) -> Option<i32> {
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_digits_u32(s: &str) -> Option<u32> {
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse().ok())
        .flatten()
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let m = i64::from(month);
    let y = i64::from(year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}
