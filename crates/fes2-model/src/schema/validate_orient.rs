//! Checks the orient profiles declared in `kb.yaml`, and that a KB, library or archive name
//! holds no path separators or control characters.

use crate::error::{ErrorCode, FesError};
use crate::glob::has_unclosed_glob_bracket;
use crate::schema::{OrientProfileSpec, OrientSectionSpec};
use std::collections::BTreeSet;

pub fn validate_safe_name(label: &str, name: &str) -> Result<(), FesError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{label} must not be empty"),
        ));
    }
    if trimmed == "."
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.contains('\0')
        || name.chars().any(char::is_control)
    {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{label} '{name}' contains forbidden path or control characters (must not contain '/', '\\', '..', NUL, or control characters)"
            ),
        ));
    }
    Ok(())
}

pub(crate) fn validate_orient_profile(
    prof_name: &str,
    prof: &OrientProfileSpec,
) -> Result<(), FesError> {
    if prof_name.trim().is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            "orient_profiles key must not be empty",
        ));
    }
    if prof.budget_words == 0 {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("orient_profile '{prof_name}' budget_words must be >= 1"),
        ));
    }
    if prof.meta_tail_cap_words == Some(0) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("orient_profile '{prof_name}' meta_tail_cap_words must be >= 1"),
        ));
    }
    for field in &prof.fields {
        if field.trim().is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("orient_profile '{prof_name}' fields entries must be non-empty strings"),
            ));
        }
    }
    for kind in &prof.priority_kinds {
        validate_meta_kind_name(
            &format!("orient_profile '{prof_name}' priority_kinds"),
            kind,
        )?;
    }
    let mut seen_sections = BTreeSet::new();
    for sec in &prof.sections {
        if !seen_sections.insert(sec.name.as_str()) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "orient_profile '{prof_name}' declares duplicate section name '{}'",
                    sec.name
                ),
            ));
        }
        validate_orient_section(prof_name, sec)?;
    }
    Ok(())
}

fn validate_orient_section(prof_name: &str, sec: &OrientSectionSpec) -> Result<(), FesError> {
    if sec.name.trim().is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("orient_profile '{prof_name}' contains a section with empty name"),
        ));
    }
    let ctx = format!("orient_profile '{prof_name}' section '{}'", sec.name);
    match sec.source.as_str() {
        "entry" => {
            if sec.id.as_deref().map(str::trim).is_none_or(str::is_empty) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("{ctx} with source 'entry' requires non-empty 'id'"),
                ));
            }
        }
        "refs" => {
            if sec.follow.is_empty() {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("{ctx} with source 'refs' requires non-empty 'follow'"),
                ));
            }
        }
        "siblings" => {
            if sec.from.as_deref().map(str::trim).is_none_or(str::is_empty) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("{ctx} with source 'siblings' requires non-empty 'from'"),
                ));
            }
        }
        "hubs" | "pack_cards" => {}
        "file" => {
            if sec.path.as_deref().map(str::trim).is_none_or(str::is_empty) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("{ctx} with source 'file' requires non-empty 'path'"),
                ));
            }
            if let Some(glob) = sec.fallback_glob.as_deref().map(str::trim) {
                if has_unclosed_glob_bracket(glob) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("{ctx} has malformed fallback_glob '{glob}' (unclosed '[')"),
                    ));
                }
            }
        }
        other => {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{ctx} has unknown source '{other}'; expected entry, refs, siblings, hubs, file, or pack_cards"
                ),
            ));
        }
    }
    for (label, val) in [
        ("max", sec.max),
        ("cap_words", sec.cap_words),
        ("meta_tail_cap_words", sec.meta_tail_cap_words),
    ] {
        if val == Some(0) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("{ctx} '{label}' must be >= 1"),
            ));
        }
    }
    for kind in sec.meta_tail.keys() {
        validate_meta_kind_name(&format!("{ctx} meta_tail"), kind)?;
    }
    for kind in &sec.priority_kinds {
        validate_meta_kind_name(&format!("{ctx} priority_kinds"), kind)?;
    }
    Ok(())
}

fn validate_meta_kind_name(ctx: &str, raw: &str) -> Result<(), FesError> {
    let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
    match norm.as_str() {
        "verification" | "sweep" | "challenge" | "work_log" | "pass_log" | "review"
        | "absorption" | "comment" => Ok(()),
        _ => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{ctx} references unknown meta kind '{raw}'"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::{ErrorCode, KbSchema};

    #[test]
    fn validates_rich_orient_section_sources_and_rejects_invalid_specs() {
        let valid = r#"version: 2
name: rich
orient_profiles:
  worker:
    budget_words: 2000
    meta_tail_cap_words: 120
    priority_kinds: [verification, pass_log]
    sections:
      - name: focal
        source: entry
        id: "{id}"
        meta_tail: { verification: 5, pass_log: 5 }
      - name: parent
        source: entry
        id: "{parent}"
      - name: peers
        source: siblings
        from: parent
        max: 4
      - name: topics
        source: hubs
        max: 3
        keep: [id, title]
      - name: guide
        source: file
        path: "docs/map.md#Overview"
        fallback_glob: "docs/*.md"
"#;
        let parsed = KbSchema::parse_yaml(valid).unwrap();
        assert_eq!(parsed.orient_profiles["worker"].sections.len(), 5);

        let bad_source = valid.replace("source: hubs", "source: magic");
        let err = KbSchema::parse_yaml(&bad_source).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("unknown source 'magic'"));

        let missing_from = valid.replace("        from: parent\n", "");
        let err = KbSchema::parse_yaml(&missing_from).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("requires non-empty 'from'"));

        let missing_path = valid.replace("        path: \"docs/map.md#Overview\"\n", "");
        let err = KbSchema::parse_yaml(&missing_path).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("requires non-empty 'path'"));

        let bad_kind = valid.replace(
            "priority_kinds: [verification, pass_log]",
            "priority_kinds: [bogus]",
        );
        let err = KbSchema::parse_yaml(&bad_kind).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("unknown meta kind"));
    }

    #[test]
    fn rejects_path_traversal_and_control_chars_in_kb_name() {
        for bad in [
            "foo/../../../pwn",
            "../../pwn/x",
            "a\\b",
            "..",
            ".",
            "bad..name",
            "bad\nname",
            "bad\rname",
            "bad\tname",
            "bad\u{0000}name",
            "   ",
        ] {
            let yaml = format!(
                "version: 2\nname: {}\ntypes: {{}}\n",
                serde_json::json!(bad)
            );
            let err = KbSchema::parse_yaml(&yaml).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "bad={bad:?}");
        }
        assert!(KbSchema::parse_yaml("version: 2\nname: my-kb_v2\ntypes: {}\n").is_ok());
    }
}
