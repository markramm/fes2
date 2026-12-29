//! RFC 8785 canonical JSON, and the SHA-256 the format takes over it.

use sha2::{Digest, Sha256};

use crate::json::{quoted, Json};

/// 2^53 - 1: above it, two integers can be one ECMAScript number.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The canonical form of `value`, or why it has none.
pub(crate) fn jcs(value: &Json) -> Result<String, String> {
    Ok(match value {
        Json::Null | Json::Bool(_) => value.to_string(),
        Json::Int(digits) => {
            let size = digits.trim_start_matches('-').parse::<u64>();
            if !size.is_ok_and(|size| size <= MAX_SAFE_INTEGER) {
                return Err("integer outside +-(2^53 - 1)".to_owned());
            }
            digits.clone()
        }
        Json::Float(number) if !number.is_finite() => return Err("non-finite number".to_owned()),
        Json::Float(number) => ecmascript_number(*number),
        Json::Str(text) => quoted(text),
        Json::Array(items) => {
            let items = items.iter().map(jcs).collect::<Result<Vec<_>, _>>()?;
            format!("[{}]", items.join(","))
        }
        Json::Object(members) => {
            let mut members: Vec<_> = members.iter().collect();
            // RFC 8785 sorts by UTF-16 code unit, which is not Rust's order for strings.
            members.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            let members = members
                .into_iter()
                .map(|(key, value)| Ok(format!("{}:{}", quoted(key), jcs(value)?)))
                .collect::<Result<Vec<_>, String>>()?;
            format!("{{{}}}", members.join(","))
        }
    })
}

/// ECMAScript's `Number::toString` for a finite number.
pub(crate) fn ecmascript_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // Rust gives the shortest digits that read back as the same number, as `d.ddde<exponent>`.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or_default();
    let digits = mantissa.replace('.', "");
    let count = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    // ECMAScript's `n`: the decimal point comes after this many digits.
    let point = exponent + 1;
    let zeros = |count: i32| "0".repeat(usize::try_from(count).unwrap_or_default());
    let text = if (count..=21).contains(&point) {
        format!("{digits}{}", zeros(point - count))
    } else if (1..=21).contains(&point) {
        let (whole, fraction) = digits.split_at(usize::try_from(point).unwrap_or_default());
        format!("{whole}.{fraction}")
    } else if (-5..=0).contains(&point) {
        format!("0.{}{digits}", zeros(-point))
    } else {
        let sign = if exponent >= 0 { "+" } else { "-" };
        format!("{mantissa}e{sign}{}", exponent.abs())
    };
    format!("{sign}{text}")
}

/// Lowercase hexadecimal SHA-256.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_ecmascript() {
        // RFC 8785's appendix and ECMAScript's rule, written out by hand.
        for (value, text) in [
            (1e-7, "1e-7"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (0.000_001, "0.000001"),
            (123.456, "123.456"),
            (-0.5, "-0.5"),
            (-0.0, "0"),
            (1.0, "1"),
            (1.5e300, "1.5e+300"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
            (333_333_333.333_333_3, "333333333.3333333"),
        ] {
            assert_eq!(jcs(&Json::Float(value)), Ok(text.to_owned()));
        }
    }

    #[test]
    fn keys_sort_by_utf16_and_text_keeps_its_characters() {
        let value = Json::parse(r#"{"\uff61":1,"\ud83d\ude00":[true,null],"a":"\u2028\u0001"}"#);
        let text = jcs(&value.expect("valid JSON"));
        assert_eq!(
            text.as_deref(),
            Ok("{\"a\":\"\u{2028}\\u0001\",\"\u{1f600}\":[true,null],\"\u{ff61}\":1}")
        );
    }

    #[test]
    fn a_number_no_double_can_hold_has_no_canonical_form() {
        for text in [
            "9007199254740992",
            "-99999999999999999999999",
            "NaN",
            "1e999",
        ] {
            assert!(jcs(&Json::parse(text).expect("read")).is_err(), "{text}");
        }
        assert!(jcs(&Json::parse("-9007199254740991").expect("read")).is_ok());
    }
}
