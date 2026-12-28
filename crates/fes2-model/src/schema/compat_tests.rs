//! Tests for lenient `kb.yaml` parsing: version fields, strict fields, ignore globs, a null
//! `types:` block and type aliases.

use super::parse_known_field_type;
use crate::{ErrorCode, FieldType, KbSchema, CURRENT_META_FORMAT_VERSION};

#[test]
fn parses_format1_schema_version_as_author_counter_and_preserves_unknown_keys() {
    let yaml = concat!(
        "schema_version: 2\n",
        "name: my-f1-kb\n",
        "extensions: [software-kb]\n",
        "templates:\n",
        "  note: _templates/note.md\n",
        "types:\n",
        "  note:\n",
        "    fields:\n",
        "      done: { type: checkbox }\n",
        "      created_at: { type: datetime }\n",
        "      owner: { type: object-ref }\n",
        "      labels: { type: multi-select, options: [a, b] }\n",
        "      label_str: { type: string }\n",
        "      keywords: { type: tags }\n",
        "      fancy: { type: custom_widget, custom_opt: 42 }\n",
    );
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    assert_eq!(schema.version, 1, "absent version must default to Format 1");
    assert!(schema.is_format1());
    assert_eq!(schema.schema_version, Some(serde_json::json!(2)));
    assert!(!schema.is_strict_fields(Some("note")));
    assert!(schema.extra.contains_key("extensions"));
    assert!(schema.extra.contains_key("templates"));
    assert_eq!(
        schema.unknown_top_level_keys(),
        vec!["extensions", "templates"]
    );

    let fields = &schema.types["note"].fields;
    assert_eq!(fields["done"].field_type, FieldType::Boolean);
    assert_eq!(fields["created_at"].field_type, FieldType::Timestamp);
    assert_eq!(fields["owner"].field_type, FieldType::Ref);
    assert_eq!(fields["labels"].field_type, FieldType::List);
    assert_eq!(fields["labels"].options, vec!["a", "b"]);
    assert_eq!(fields["label_str"].field_type, FieldType::Text);
    assert_eq!(fields["keywords"].field_type, FieldType::List);
    assert_eq!(fields["fancy"].field_type, FieldType::Text);
    assert_eq!(schema.unknown_field_types.len(), 1);
    assert_eq!(schema.unknown_field_types[0].raw_type, "custom_widget");
    assert_eq!(schema.unknown_field_types[0].field_path, "fancy");

    // Round-trip preserves unknown keys.
    let serialized = crate::yaml::to_string(&schema).unwrap();
    assert!(serialized.contains("extensions:"));
    assert!(serialized.contains("templates:"));
    assert!(serialized.contains("custom_opt:"));
}

#[test]
fn strict_fields_precedence_and_meta_format_version_degradation() {
    let yaml = concat!(
        "version: 1\n",
        "meta_format_version: 99\n",
        "name: mixed\n",
        "strict_fields: true\n",
        "types:\n",
        "  strict_type:\n",
        "    fields: {}\n",
        "  loose_type:\n",
        "    allow_undeclared_fields: true\n",
        "    fields: {}\n",
    );
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    assert!(schema.is_strict_fields(Some("strict_type")));
    assert!(!schema.is_strict_fields(Some("loose_type")));
    assert!(schema.has_unsupported_meta_format());
    let warn = schema.unsupported_meta_format_warning("mixed").unwrap();
    assert!(warn.contains("99"));
    assert!(warn.contains(&CURRENT_META_FORMAT_VERSION.to_string()));

    // V2 rejects unknown field types while Format 1 degrades to Text.
    let bad_v2 =
        "version: 2\nname: v2\ntypes:\n  note:\n    fields:\n      x: { type: custom_widget }\n";
    let err = KbSchema::parse_yaml(bad_v2).unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);

    assert_eq!(parse_known_field_type("object_ref"), Some(FieldType::Ref));
    assert_eq!(
        parse_known_field_type("multi_select"),
        Some(FieldType::List)
    );
    assert_eq!(parse_known_field_type("checkbox"), Some(FieldType::Boolean));
    assert_eq!(
        parse_known_field_type("datetime"),
        Some(FieldType::Timestamp)
    );
    assert_eq!(parse_known_field_type("unknown_xyz"), None);
}

#[test]
fn parses_and_validates_ignore_globs_and_matches_paths() {
    let valid = concat!(
        "version: 2\n",
        "name: filtered\n",
        "ignore_globs:\n",
        "  - \"**/README*.md\"\n",
        "  - \"**/*.PROVENANCE.md\"\n",
        "  - \"datasets/**\"\n",
        "types:\n",
        "  note:\n",
        "    fields: {}\n",
    );
    let schema = KbSchema::parse_yaml(valid).unwrap();
    assert_eq!(schema.ignore_globs.len(), 3);
    assert!(schema.is_ignored_path("README-notes.md"));
    assert!(schema.is_ignored_path("sub/README_1.md"));
    assert!(schema.is_ignored_path("claims/c1.PROVENANCE.md"));
    assert!(schema.is_ignored_path("datasets/raw/table.md"));
    assert!(schema.is_ignored_dir("datasets"));
    assert!(schema.is_ignored_dir("datasets/raw"));
    assert!(!schema.is_ignored_path("notes/normal.md"));
    assert!(!schema.is_ignored_dir("notes"));

    for bad_glob in [
        "\"\"",
        "\"   \"",
        "\"docs/[unclosed\"",
        "\"../escape/*.md\"",
        "\"/etc/*.md\"",
    ] {
        let bad_yaml = format!(
            "version: 2\nname: bad\nignore_globs: [{bad_glob}]\ntypes:\n  note:\n    fields: {{}}\n"
        );
        let err = KbSchema::parse_yaml(&bad_yaml).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch, "glob={bad_glob}");
    }
}

#[test]
fn parses_null_types_block_as_empty_map() {
    let yaml = "name: null-types\ntypes: null\n";
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    assert_eq!(schema.version, 1);
    assert!(schema.types.is_empty());
}

#[test]
fn validates_and_resolves_type_aliases_and_v1_select_values() {
    let yaml = "version: 2\nname: ops\ntypes:\n  conductor-tick:\n    aliases: [conductor_tick, tick]\n    fields:\n      stage: { type: select, values: [open, closed] }\n  note: { fields: {} }\n";
    let schema = KbSchema::parse_yaml(yaml).unwrap();
    for q in ["conductor-tick", "conductor_tick", "tick"] {
        assert_eq!(schema.resolve_type_name(q), Some("conductor-tick"));
    }
    assert_eq!(schema.resolve_type_name("bogus"), None);
    assert_eq!(
        schema.type_and_aliases("conductor_tick"),
        vec!["conductor-tick", "conductor_tick", "tick"]
    );
    assert_eq!(
        schema.types["conductor-tick"].fields["stage"].options,
        vec!["open", "closed"]
    );
    for bad in [
        "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [\"\"]\n",
        "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [b]\n  b: {}\n",
        "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [x]\n  b:\n    aliases: [x]\n",
    ] {
        assert_eq!(
            KbSchema::parse_yaml(bad).unwrap_err().code,
            ErrorCode::SchemaMismatch
        );
    }
}
