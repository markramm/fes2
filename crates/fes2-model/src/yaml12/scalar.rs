//! Resolves one YAML scalar to a JSON value by the YAML 1.2 Core Schema: lexes integers and
//! floats, and parses plain ISO 8601 date-times for the parser in `yaml12`.

use crate::yaml12::{ParseMode, Yaml12Error, Yaml12Refusal, MAX_SAFE_JCS_INT};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde_json::{Number, Value};
use yaml_rust2::parser::Tag;
use yaml_rust2::scanner::TScalarStyle;

pub(crate) fn resolve_scalar(
    raw: &str,
    style: TScalarStyle,
    tag: Option<&Tag>,
    mode: ParseMode,
) -> Result<Value, Yaml12Error> {
    if let Some(t) = tag {
        if let Some(tagged) = resolve_explicit_tag(raw, t, mode)? {
            return Ok(tagged);
        }
    }
    match style {
        TScalarStyle::SingleQuoted
        | TScalarStyle::DoubleQuoted
        | TScalarStyle::Literal
        | TScalarStyle::Folded => Ok(Value::String(raw.to_owned())),
        TScalarStyle::Plain => resolve_plain_scalar(raw, mode),
    }
}

fn resolve_explicit_tag(
    raw: &str,
    tag: &Tag,
    mode: ParseMode,
) -> Result<Option<Value>, Yaml12Error> {
    if tag.handle != "tag:yaml.org,2002:" && tag.handle != "!!" {
        return Ok(None);
    }
    match tag.suffix.as_str() {
        "str" => Ok(Some(Value::String(raw.to_owned()))),
        "null" => Ok(Some(Value::Null)),
        "bool" => match raw {
            "true" | "True" | "TRUE" => Ok(Some(Value::Bool(true))),
            "false" | "False" | "FALSE" => Ok(Some(Value::Bool(false))),
            _ => Err(Yaml12Error::Syntax(format!(
                "invalid !!bool scalar '{raw}'"
            ))),
        },
        "int" => parse_yaml12_int(raw, mode)?
            .map(Some)
            .ok_or_else(|| Yaml12Error::Syntax(format!("invalid !!int scalar '{raw}'"))),
        "float" => parse_yaml12_float(raw, mode)?
            .map(Some)
            .ok_or_else(|| Yaml12Error::Syntax(format!("invalid !!float scalar '{raw}'"))),
        _ => Ok(None),
    }
}

fn resolve_plain_scalar(raw: &str, mode: ParseMode) -> Result<Value, Yaml12Error> {
    if matches!(raw, "" | "~" | "null" | "Null" | "NULL") {
        return Ok(Value::Null);
    }
    if matches!(raw, "true" | "True" | "TRUE") {
        return Ok(Value::Bool(true));
    }
    if matches!(raw, "false" | "False" | "FALSE") {
        return Ok(Value::Bool(false));
    }
    if is_yaml12_non_finite(raw) {
        return Err(Yaml12Error::Refused(Yaml12Refusal::NonFinite));
    }
    if let Some(int_val) = parse_yaml12_int(raw, mode)? {
        return Ok(int_val);
    }
    if let Some(float_val) = parse_yaml12_float(raw, mode)? {
        return Ok(float_val);
    }
    if mode.is_strict() {
        if let Some(dt) = parse_plain_iso8601_datetime(raw)? {
            return Ok(Value::String(dt));
        }
    }
    Ok(Value::String(raw.to_owned()))
}

fn is_yaml12_non_finite(raw: &str) -> bool {
    let body = raw
        .strip_prefix('+')
        .or_else(|| raw.strip_prefix('-'))
        .unwrap_or(raw);
    matches!(body, ".inf" | ".Inf" | ".INF") || matches!(raw, ".nan" | ".NaN" | ".NAN")
}

fn parse_yaml12_int(raw: &str, mode: ParseMode) -> Result<Option<Value>, Yaml12Error> {
    let parsed: Option<i128> = if let Some(oct) = raw.strip_prefix("0o") {
        if !oct.is_empty() && oct.bytes().all(|b| matches!(b, b'0'..=b'7')) {
            i128::from_str_radix(oct, 8).ok()
        } else {
            return Ok(None);
        }
    } else if let Some(hex) = raw.strip_prefix("0x") {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            i128::from_str_radix(hex, 16).ok()
        } else {
            return Ok(None);
        }
    } else {
        let digits = raw
            .strip_prefix('+')
            .or_else(|| raw.strip_prefix('-'))
            .unwrap_or(raw);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            raw.parse::<i128>().ok()
        } else {
            return Ok(None);
        }
    };

    let Some(val) = parsed else {
        return match mode {
            ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
                Err(Yaml12Error::Refused(Yaml12Refusal::IntegerOutOfRange))
            }
            ParseMode::Frontmatter => Ok(Some(Value::String(raw.to_owned()))),
        };
    };

    match mode {
        ParseMode::StrictJcs | ParseMode::StrictPreserveFloat => {
            if !(-MAX_SAFE_JCS_INT..=MAX_SAFE_JCS_INT).contains(&val) {
                return Err(Yaml12Error::Refused(Yaml12Refusal::IntegerOutOfRange));
            }
            Ok(Some(Value::Number(Number::from(val as i64))))
        }
        ParseMode::Frontmatter => {
            if let Ok(i) = i64::try_from(val) {
                Ok(Some(Value::Number(Number::from(i))))
            } else if let Ok(u) = u64::try_from(val) {
                Ok(Some(Value::Number(Number::from(u))))
            } else {
                Ok(Some(Value::String(raw.to_owned())))
            }
        }
    }
}

fn parse_yaml12_float(raw: &str, mode: ParseMode) -> Result<Option<Value>, Yaml12Error> {
    if !is_yaml12_float_lexeme(raw) {
        return Ok(None);
    }
    let Ok(f) = raw.parse::<f64>() else {
        return Ok(None);
    };
    if !f.is_finite() {
        return Err(Yaml12Error::Refused(Yaml12Refusal::NonFinite));
    }
    match mode {
        ParseMode::StrictJcs => {
            if f == 0.0 {
                return Ok(Some(Value::Number(Number::from(0))));
            }
            if f.fract() == 0.0 && f.abs() <= MAX_SAFE_JCS_INT as f64 {
                return Ok(Some(Value::Number(Number::from(f as i64))));
            }
            let num = Number::from_f64(f).ok_or(Yaml12Error::Refused(Yaml12Refusal::NonFinite))?;
            Ok(Some(Value::Number(num)))
        }
        ParseMode::Frontmatter | ParseMode::StrictPreserveFloat => {
            let clean = if f == 0.0 && f.is_sign_negative() {
                0.0
            } else {
                f
            };
            let num =
                Number::from_f64(clean).ok_or(Yaml12Error::Refused(Yaml12Refusal::NonFinite))?;
            Ok(Some(Value::Number(num)))
        }
    }
}

/// Checks YAML 1.2 Core Schema float syntax: `[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?`
/// requiring at least one `.` or exponent (`e`/`E`).
fn is_yaml12_float_lexeme(raw: &str) -> bool {
    let body = raw
        .strip_prefix('+')
        .or_else(|| raw.strip_prefix('-'))
        .unwrap_or(raw);
    if body.is_empty() {
        return false;
    }
    let (mantissa, exp_opt) = match body.find(['e', 'E']) {
        Some(idx) => (&body[..idx], Some(&body[idx + 1..])),
        None => (body, None),
    };
    let has_dot = mantissa.contains('.');
    if !has_dot && exp_opt.is_none() {
        return false;
    }
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, frac)) => {
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && frac.bytes().all(|b| b.is_ascii_digit())
                || whole.is_empty() && !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    if !mantissa_ok {
        return false;
    }
    match exp_opt {
        None => true,
        Some(exp) => {
            let exp_digits = exp
                .strip_prefix('+')
                .or_else(|| exp.strip_prefix('-'))
                .unwrap_or(exp);
            !exp_digits.is_empty() && exp_digits.bytes().all(|b| b.is_ascii_digit())
        }
    }
}

/// Parses a plain unquoted ISO-8601 datetime (`YYYY-MM-DD[Tt ]HH:MM:SS(.frac)?(Z|z|[+-]HH:?MM)?`).
pub(crate) fn parse_plain_iso8601_datetime(raw: &str) -> Result<Option<String>, Yaml12Error> {
    let bytes = raw.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' {
        return Ok(None);
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return Ok(None);
    }
    let date_part = &raw[..10];
    if NaiveDate::parse_from_str(date_part, "%Y-%m-%d").is_err() {
        return Ok(None);
    }
    let rest = &raw[11..];
    if rest.len() < 8 || rest.as_bytes()[2] != b':' || rest.as_bytes()[5] != b':' {
        return Ok(None);
    }
    let time_hms = &rest[..8];
    if NaiveTime::parse_from_str(time_hms, "%H:%M:%S").is_err() {
        return Ok(None);
    }
    let after_hms = &rest[8..];
    let (frac_part, tz_part) = if let Some(after_dot) = after_hms.strip_prefix('.') {
        let digits_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len == 0 {
            return Ok(None);
        }
        (&after_hms[..1 + digits_len], &after_dot[digits_len..])
    } else {
        ("", after_hms)
    };

    if tz_part.is_empty() {
        return Err(Yaml12Error::Refused(Yaml12Refusal::DatetimeWithoutOffset));
    }
    let Some(tz) = normalize_iso_offset(tz_part) else {
        return Ok(None);
    };
    let rfc3339_in = format!("{date_part}T{time_hms}{frac_part}{tz}");
    let Ok(dt) = DateTime::parse_from_rfc3339(&rfc3339_in) else {
        return Ok(None);
    };
    Ok(Some(format_utc_rfc3339(dt.with_timezone(&Utc))))
}

fn normalize_iso_offset(tz: &str) -> Option<String> {
    if tz == "Z" || tz == "z" {
        return Some("Z".to_owned());
    }
    let b = tz.as_bytes();
    if !matches!(b.first(), Some(b'+' | b'-')) {
        return None;
    }
    if b.len() == 6
        && b[3] == b':'
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5].is_ascii_digit()
    {
        return Some(tz.to_owned());
    }
    if b.len() == 5 && b[1..].iter().all(u8::is_ascii_digit) {
        return Some(format!(
            "{}:{}{}",
            &tz[..3],
            tz.as_bytes()[3] as char,
            tz.as_bytes()[4] as char
        ));
    }
    None
}

fn format_utc_rfc3339(dt: DateTime<Utc>) -> String {
    let base = dt.format("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = dt.timestamp_subsec_nanos();
    if nanos == 0 {
        format!("{base}Z")
    } else {
        let frac_full = format!("{nanos:09}");
        let trimmed = frac_full.trim_end_matches('0');
        format!("{base}.{trimmed}Z")
    }
}
