//! A comment on a key's own line survives a new value, whatever the shape of the old and the new.

use fes2_model::PatchOp;
use fes2_patch::apply_patch_ops;
use serde_json::{json, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn doc(front: &str) -> String {
    format!("---\nid: a\ntitle: A\ntype: note\n{front}status: open\n---\n\nBody.\n")
}

fn set(field: &str, value: Value) -> PatchOp {
    PatchOp::Set {
        field: field.into(),
        value,
    }
}

#[test]
fn set_keeps_the_comment_on_the_line_of_a_multi_line_value() -> TestResult {
    let cases: [(&str, Value, &str); 7] = [
        (
            "refs: # why\n  - one\n  - two\n",
            json!(["three"]),
            "refs: # why\n  - three\n",
        ),
        (
            "refs: # why\n  k: v\n",
            json!({"k": "w"}),
            "refs: # why\n  k: w\n",
        ),
        ("refs: # why\n  k: v\n", json!(5), "refs: 5 # why\n"),
        ("refs: # why\n  - one\n", json!("x"), "refs: x # why\n"),
        ("refs: | # why\n  text\n", json!(5), "refs: 5 # why\n"),
        (
            "refs: >- # why\n  text\n",
            json!(["b"]),
            "refs: # why\n  - b\n",
        ),
        ("refs: # why\n", json!("x"), "refs: x # why\n"),
    ];
    for (before, value, after) in cases {
        let patched = apply_patch_ops(&doc(before), &[set("refs", value)])?;
        assert_eq!(patched.content, doc(after), "from {before:?}");
    }
    Ok(())
}

#[test]
fn the_comment_survives_a_change_of_shape_and_back_in_one_patch() -> TestResult {
    let ops = [
        set("refs", json!(["b", "c"])),
        set("refs", json!(5)),
        set("refs", json!(["d"])),
        PatchOp::Append {
            field: "refs".into(),
            value: json!("e"),
        },
        PatchOp::Remove {
            field: "refs".into(),
            value: json!("d"),
        },
    ];
    let patched = apply_patch_ops(&doc("refs: old # why\n"), &ops)?;
    assert_eq!(patched.content, doc("refs: # why\n  - e\n"));
    Ok(())
}

#[test]
fn a_hash_inside_a_block_scalar_is_text_and_not_a_comment() -> TestResult {
    let patched = apply_patch_ops(
        &doc("refs: |\n  # a heading\n  text # not a comment\n"),
        &[set("refs", json!(5))],
    )?;
    assert_eq!(patched.content, doc("refs: 5\n"));
    Ok(())
}
