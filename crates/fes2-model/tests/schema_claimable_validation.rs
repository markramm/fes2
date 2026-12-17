#![allow(clippy::unwrap_used, clippy::expect_used)]

use fes2_model::{ErrorCode, KbSchema};

#[test]
fn write_through_requires_declared_scalar_assignee_field() {
    let missing_default = r#"version: 2
name: wt_missing
types:
  task:
    protocols:
      claimable:
        state: status
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done] }
"#;
    let err = KbSchema::parse_yaml(missing_default).unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert!(err.message.contains("task"), "got: {}", err.message);
    assert!(err.message.contains("assignee"), "got: {}", err.message);

    let list_assignee = r#"version: 2
name: wt_list
types:
  task:
    protocols:
      claimable:
        state: status
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done] }
      assignee: { type: list }
"#;
    let err_list = KbSchema::parse_yaml(list_assignee).unwrap_err();
    assert_eq!(err_list.code, ErrorCode::SchemaMismatch);
    assert!(
        err_list.message.contains("assignee"),
        "got: {}",
        err_list.message
    );

    let object_assignee = r#"version: 2
name: wt_obj
types:
  task:
    protocols:
      claimable:
        state: status
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done] }
      assignee: { type: object }
"#;
    let err_obj = KbSchema::parse_yaml(object_assignee).unwrap_err();
    assert_eq!(err_obj.code, ErrorCode::SchemaMismatch);
    assert!(
        err_obj.message.contains("assignee"),
        "got: {}",
        err_obj.message
    );

    let missing_custom = r#"version: 2
name: wt_custom_missing
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: owner
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done] }
      assignee: { type: text }
"#;
    let err_custom = KbSchema::parse_yaml(missing_custom).unwrap_err();
    assert_eq!(err_custom.code, ErrorCode::SchemaMismatch);
    assert!(
        err_custom.message.contains("owner"),
        "got: {}",
        err_custom.message
    );

    let valid_custom = r#"version: 2
name: wt_custom_ok
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: owner
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done] }
      owner: { type: text }
"#;
    assert!(KbSchema::parse_yaml(valid_custom).is_ok());
}

#[test]
fn claimable_rejects_unknown_keys_and_invalid_state_machine_references() {
    let typo_key = r#"version: 2
name: typo_kb
types:
  task:
    protocols:
      claimable:
        state: status
        exclude_assignee: [alice]
    fields:
      status: { type: text }
"#;
    let err_typo = KbSchema::parse_yaml(typo_key).unwrap_err();
    assert_eq!(err_typo.code, ErrorCode::SchemaMismatch);
    assert!(
        err_typo.message.contains("unknown key 'exclude_assignee'"),
        "got: {}",
        err_typo.message
    );
    assert!(err_typo
        .did_you_mean()
        .iter()
        .any(|s| s == "exclude_assignees"));

    for (key, value) in [
        ("claimed_state", "working"),
        ("release_state", "backlog"),
        ("claimable_states", "[Accepted, ghost_state]"),
    ] {
        let yaml = format!(
            r#"version: 2
name: bad_state
types:
  task:
    protocols:
      claimable:
        state: status
        {key}: {value}
    state_machine:
      field: status
      initial: Accepted
      states: [Accepted, In_Progress, Done]
      settled: [Done]
    fields:
      status: {{ type: select, options: [Accepted, In_Progress, Done] }}
      assignee: {{ type: text }}
"#
        );
        let err = KbSchema::parse_yaml(&yaml).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch, "{key}={value}");
        assert!(err.message.contains(key), "got: {}", err.message);
        assert!(err.did_you_mean().iter().any(|s| s == "In_Progress"));
    }

    let valid_ci = r#"version: 2
name: ok_ci_states
types:
  task:
    protocols:
      claimable:
        state: status
        write_through: true
        claimed_state: in_progress
        release_state: accepted
        claimable_states: [accepted, in_progress]
    state_machine:
      field: status
      initial: Accepted
      states: [Accepted, In_Progress, Done]
      settled: [Done]
    fields:
      status: { type: select, options: [Accepted, In_Progress, Done] }
      assignee: { type: text }
"#;
    assert!(KbSchema::parse_yaml(valid_ci).is_ok());
}
