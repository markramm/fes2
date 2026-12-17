use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_ENTRY_ID_LEN: usize = 180;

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

    /// Lenient parser for pre-existing on-disk v1 IDs that may contain uppercase ASCII letters.
    pub fn parse_lenient(raw: &str) -> Result<Self, FesError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_ENTRY_ID_LEN {
            return Self::parse(trimmed);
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

    /// Flat `%2F`-encoded `.kb/meta/<encoded-id>.jsonl` filename (ADR-0001 §4).
    pub fn encoded_meta_filename(&self) -> String {
        let mut encoded = String::with_capacity(self.0.len() + 8);
        for ch in self.0.chars() {
            if ch == '%' {
                encoded.push_str("%25");
            } else if ch == '/' {
                encoded.push_str("%2F");
            } else {
                encoded.push(ch);
            }
        }
        encoded.push_str(".jsonl");
        encoded
    }

    /// Reverses `encoded_meta_filename` back to an `EntryId`.
    pub fn from_encoded_meta_filename(filename: &str) -> Result<Self, FesError> {
        let Some(stem) = filename.strip_suffix(".jsonl") else {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("meta filename '{filename}' must end with .jsonl"),
            ));
        };
        let decoded = stem
            .replace("%2F", "/")
            .replace("%2f", "/")
            .replace("%25", "%");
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
}
