#![allow(clippy::expect_used, clippy::unwrap_used)]

//! A request with a misspelled field is refused, so a typo cannot drop a conflict check or a filter.

use fes2_model::Request;

fn decode(json: &str) -> Result<Request, String> {
    serde_json::from_str::<Request>(json).map_err(|e| e.to_string())
}

#[test]
fn misspelled_expect_hash_is_refused_instead_of_patching_unchecked() {
    let err = decode(r#"{"op":"patch","params":{"id":"a","expectHash":"blake3:00","ops":[]}}"#)
        .expect_err("camelCase expect_hash must not be ignored");
    assert!(err.contains("unknown field `expectHash`"), "{err}");

    let ok = decode(r#"{"op":"patch","params":{"id":"a","expect_hash":"blake3:00","ops":[]}}"#)
        .expect("correct spelling still decodes");
    let Request::Patch(patch) = ok else {
        panic!("expected a patch request");
    };
    assert_eq!(patch.expect_hash.as_deref(), Some("blake3:00"));
}

#[test]
fn misspelled_query_filter_is_refused_and_every_unknown_field_is_named() {
    let err = decode(r#"{"op":"query","params":{"entrytype":"note","limt":3}}"#)
        .expect_err("a dropped filter would run the query unfiltered");
    assert!(err.contains("entrytype") && err.contains("limt"), "{err}");
}

#[test]
fn documented_aliases_and_open_field_maps_still_decode() {
    decode(r#"{"op":"query","params":{"where":[]}}"#).expect("`where` alias");
    decode(r#"{"op":"orient","params":{"durable":true}}"#).expect("`durable` alias");
    // `fields` is an open map: its keys are data, not request fields.
    decode(
        r#"{"op":"create","params":{"entry_type":"note","title":"T","fields":{"anyKey":1,"nested":{"x":2}}}}"#,
    )
    .expect("arbitrary entry fields");
}
