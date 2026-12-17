use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_ENTRY_ID_LEN: usize = 180;
pub const MAX_LENIENT_ENTRY_ID_LEN: usize = 512;
const MAX_DIRECT_META_FILENAME_LEN: usize = 240;
const HASHED_META_PREFIX_MAX: usize = 96;

/// Validated entry identifier obeying ADR-0001 §2 (`^[a-z0-9][a-z0-9._/-]*$`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(String);

impl EntryId {
    pub fn parse(raw: &str) -> Result<Self, FesError> {
        if raw.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "entry id cannot be empty",
            ));
        }
        if raw.len() > MAX_ENTRY_ID_LEN {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("entry id exceeds {MAX_ENTRY_ID_LEN} characters: '{raw}'"),
            ));
        }
        if raw.ends_with('/')
            || raw.contains("//")
            || raw.contains("..")
            || raw.split('/').any(|seg| seg == ".")
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("entry id '{raw}' contains forbidden path segments ('.', '..', '//', or trailing '/')"),
            ));
        }
        let mut chars = raw.chars();
        let Some(first) = chars.next() else {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "entry id cannot be empty",
            ));
        };
        if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("entry id '{raw}' must start with lowercase ASCII [a-z0-9]"),
            )
            .with_suggestion(format!("Try '{}'", Self::slugify(raw))));
        }
        for ch in chars {
            let valid = ch.is_ascii_lowercase()
                || ch.is_ascii_digit()
                || matches!(ch, '.' | '_' | '/' | '-');
            if !valid {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "entry id '{raw}' contains invalid character '{ch}'; allowed: [a-z0-9._/-]"
                    ),
                )
                .with_suggestion(format!("Try '{}'", Self::slugify(raw))));
            }
        }
        Ok(Self(raw.to_owned()))
    }

    /// Lenient parser for pre-existing on-disk v1 IDs that may contain uppercase ASCII letters
    /// or exceed the strict 180-character creation cap (up to `MAX_LENIENT_ENTRY_ID_LEN`).
    pub fn parse_lenient(raw: &str) -> Result<Self, FesError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::parse(trimmed);
        }
        if trimmed.len() > MAX_LENIENT_ENTRY_ID_LEN {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("entry id exceeds {MAX_LENIENT_ENTRY_ID_LEN} characters: '{trimmed}'"),
            ));
        }
        if trimmed.ends_with('/')
            || trimmed.contains("//")
            || trimmed.contains("..")
            || trimmed.split('/').any(|seg| seg == ".")
        {
            return Self::parse(trimmed);
        }
        let mut chars = trimmed.chars();
        let Some(first) = chars.next() else {
            return Self::parse(trimmed);
        };
        if !first.is_ascii_alphanumeric() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("entry id '{trimmed}' must start with ASCII [A-Za-z0-9]"),
            ));
        }
        for ch in chars {
            let valid = ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '/' | '-');
            if !valid {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("entry id '{trimmed}' contains invalid character '{ch}'"),
                ));
            }
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns true when this ID maps to a bounded hashed `.kb/meta/` filename rather than a
    /// direct `%2F`-encoded filename (used for legacy IDs `> 180` chars or overly long encoded names).
    pub fn uses_hashed_meta_filename(&self) -> bool {
        self.0.len() > MAX_ENTRY_ID_LEN
            || encode_direct_meta_stem(&self.0).len() + ".jsonl".len()
                > MAX_DIRECT_META_FILENAME_LEN
    }

    /// Flat `%2F`-encoded `.kb/meta/<encoded-id>.jsonl` filename (ADR-0001 §4).
    /// IDs `<= 180` UTF-8 bytes preserve their exact direct `<encoded>.jsonl` filename; longer
    /// IDs map deterministically to a bounded `<prefix>--h<32-hex>.jsonl` filename (`<= 180` bytes).
    pub fn encoded_meta_filename(&self) -> String {
        encode_meta_filename_str(&self.0)
    }

    /// Returns true when `filename` matches the bounded hashed `.kb/meta/` filename shape.
    pub fn is_hashed_meta_filename(filename: &str) -> bool {
        let Some(stem) = filename.strip_suffix(".jsonl") else {
            return false;
        };
        let Some((prefix, hex)) = stem.rsplit_once("--h") else {
            return false;
        };
        !prefix.is_empty()
            && hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    }

    /// Reverses `encoded_meta_filename` back to an `EntryId` (or hashed stem placeholder for index sync).
    pub fn from_encoded_meta_filename(filename: &str) -> Result<Self, FesError> {
        if Self::is_hashed_meta_filename(filename) {
            if let Some(stem) = filename.strip_suffix(".jsonl") {
                return Self::parse_lenient(stem);
            }
        }
        let decoded = decode_direct_meta_filename_str(filename)?;
        Self::parse_lenient(&decoded)
    }

    /// Converts an arbitrary title or string into a valid lowercase slug segment.
    pub fn slugify(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut prev_dash = false;
        for ch in input.chars() {
            let lower = ch.to_ascii_lowercase();
            if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
                out.push(lower);
                prev_dash = false;
            } else if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        }
        while out.ends_with('-') {
            out.pop();
        }
        if out.is_empty() {
            "untitled".to_owned()
        } else if out.len() > MAX_ENTRY_ID_LEN {
            out.truncate(MAX_ENTRY_ID_LEN);
            while out.ends_with('-') {
                out.pop();
            }
            out
        } else {
            out
        }
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Splits an entry handle (`"kb:id"` or bare `"id"`) into `(Some(kb), id)` when a non-empty KB
/// prefix precedes `':'`, or `(None, raw)` otherwise.
pub fn split_entry_ref(raw: &str) -> (Option<&str>, &str) {
    match raw.split_once(':') {
        Some((kb, id)) if !kb.is_empty() => (Some(kb), id),
        _ => (None, raw),
    }
}

/// Encodes an arbitrary UTF-8 entry ID string into its `.kb/meta/<filename>.jsonl` name
/// per `docs/meta-format.md` (direct `%`->`%25` / `/`->`%2F` when `<= 180` UTF-8 bytes and
/// encoded filename `<= 240` bytes; otherwise `<prefix>--h<32-hex fnv1a_128>.jsonl`).
pub fn encode_meta_filename_str(raw: &str) -> String {
    let direct = encode_direct_meta_stem(raw);
    if raw.len() <= MAX_ENTRY_ID_LEN
        && direct.len() + ".jsonl".len() <= MAX_DIRECT_META_FILENAME_LEN
    {
        let mut out = String::with_capacity(direct.len() + 6);
        out.push_str(&direct);
        out.push_str(".jsonl");
        return out;
    }
    let mut prefix = String::with_capacity(HASHED_META_PREFIX_MAX);
    for ch in raw.chars().take(HASHED_META_PREFIX_MAX) {
        if ch == '/' {
            prefix.push('-');
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            prefix.push(ch);
        }
    }
    while prefix.ends_with(['-', '.']) {
        prefix.pop();
    }
    if prefix.is_empty() {
        prefix.push_str("entry");
    }
    let digest = fnv1a_128(raw.as_bytes());
    format!("{prefix}--h{digest:032x}.jsonl")
}

/// Single-pass decoder reversing direct `%25`/`%2F`/`%2f` percent-encoding on a `.jsonl` filename.
pub fn decode_direct_meta_filename_str(filename: &str) -> Result<String, FesError> {
    if EntryId::is_hashed_meta_filename(filename) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("meta filename '{filename}' uses one-way hashed encoding"),
        ));
    }
    let Some(stem) = filename.strip_suffix(".jsonl") else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("meta filename '{filename}' must end with .jsonl"),
        ));
    };
    let bytes = stem.as_bytes();
    let mut out = String::with_capacity(stem.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let pair = &bytes[i + 1..i + 3];
            if pair == b"25" {
                out.push('%');
                i += 3;
                continue;
            }
            if pair == b"2F" || pair == b"2f" {
                out.push('/');
                i += 3;
                continue;
            }
        }
        let rest = &stem[i..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

/// Returns `true` when two distinct IDs produce `.kb/meta/` filenames that collide on
/// case-insensitive filesystems (APFS/NTFS).
pub fn meta_filenames_collide_ci(id_a: &str, id_b: &str) -> bool {
    id_a != id_b
        && encode_meta_filename_str(id_a).eq_ignore_ascii_case(&encode_meta_filename_str(id_b))
}

fn encode_direct_meta_stem(raw: &str) -> String {
    let mut encoded = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        if ch == '%' {
            encoded.push_str("%25");
        } else if ch == '/' {
            encoded.push_str("%2F");
        } else {
            encoded.push(ch);
        }
    }
    encoded
}

/// Deterministic 128-bit FNV-1a hash (zero external dependencies) for bounded long-ID meta files.
fn fnv1a_128(bytes: &[u8]) -> u128 {
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{split_entry_ref, EntryId};

    #[test]
    fn validates_and_encodes_nested_ids() {
        let id = EntryId::parse("events/2026-04-12_hearing").unwrap();
        assert_eq!(
            id.encoded_meta_filename(),
            "events%2F2026-04-12_hearing.jsonl"
        );
        let roundtrip = EntryId::from_encoded_meta_filename(&id.encoded_meta_filename()).unwrap();
        assert_eq!(roundtrip, id);

        let legacy = EntryId::parse_lenient("Legacy/Case-42").unwrap();
        assert_eq!(
            EntryId::from_encoded_meta_filename(&legacy.encoded_meta_filename()).unwrap(),
            legacy
        );
    }

    #[test]
    fn splits_entry_refs_cleanly() {
        assert_eq!(split_entry_ref("boyd:ooda"), (Some("boyd"), "ooda"));
        assert_eq!(
            split_entry_ref("kb:events/2026-04"),
            (Some("kb"), "events/2026-04")
        );
        assert_eq!(split_entry_ref("plain-id"), (None, "plain-id"));
        assert_eq!(split_entry_ref(":bare"), (None, ":bare"));
    }

    #[test]
    fn rejects_invalid_ids_with_slug_suggestion() {
        assert!(EntryId::parse("../escape").is_err());
        assert!(EntryId::parse("Upper-Case").is_err());
        assert!(EntryId::parse("trailing/").is_err());
        assert_eq!(
            EntryId::slugify("FeS2's Design, on One Page!"),
            "fes2-s-design-on-one-page"
        );
    }

    #[test]
    fn long_lenient_ids_map_to_bounded_deterministic_meta_filenames() {
        let exact_180 = "a".repeat(180);
        let id_180 = EntryId::parse(&exact_180).unwrap();
        assert!(!id_180.uses_hashed_meta_filename());
        assert_eq!(id_180.encoded_meta_filename(), format!("{exact_180}.jsonl"));

        let long_a = format!("events/{}-alpha", "segment-".repeat(26));
        let long_b = format!("events/{}-bravo", "segment-".repeat(26));
        assert!(long_a.len() > 180);
        assert!(EntryId::parse(&long_a).is_err());

        let parsed_a = EntryId::parse_lenient(&long_a).unwrap();
        let parsed_b = EntryId::parse_lenient(&long_b).unwrap();
        assert!(parsed_a.uses_hashed_meta_filename());

        let fname_a = parsed_a.encoded_meta_filename();
        let fname_b = parsed_b.encoded_meta_filename();
        assert!(fname_a.len() <= 180, "filename too long: {}", fname_a.len());
        assert!(EntryId::is_hashed_meta_filename(&fname_a));
        assert_eq!(fname_a, parsed_a.encoded_meta_filename());
        assert_ne!(fname_a, fname_b);
        assert!(EntryId::from_encoded_meta_filename(&fname_a).is_ok());

        let too_long = "x".repeat(513);
        assert!(EntryId::parse_lenient(&too_long).is_err());
    }
}
