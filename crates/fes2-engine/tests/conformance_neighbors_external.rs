//! Verifies `fes neighbors` emits unmounted external cross-KB wikilinks (e.g. `[[atlas:meadow-map]]`)
//! as unresolved leaf edges when the caller can read every mounted KB in the library, while
//! keeping strict fail-closed filtering (zero existence oracle) for restricted principals.
#![allow(clippy::expect_used, clippy::panic)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    render_init_kb_yaml, Capability, InitTemplate, NeighborsRequest, Outcome, Principal, Request,
};
use std::fs;
use std::sync::Arc;
use tempfile::TempDir;

struct PublicOnlyPolicy;

impl Authorizer for PublicOnlyPolicy {
    fn permits(&self, _principal: &Principal, kb: &str, _cap: Capability) -> bool {
        kb == "public"
    }
}

#[test]
fn neighbors_emits_unmounted_external_kb_when_all_mounted_kbs_readable() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();
    let cache = root.join("cache");

    let solo = root.join("solo");
    fs::create_dir_all(solo.join("notes")).expect("mkdir solo");
    fs::write(
        solo.join("notes/field-notes.md"),
        "---\nid: field-notes\ntype: note\ntitle: Field notes\n---\nSee [[welcome]] and [[atlas:meadow-map]].\n",
    )
    .expect("write field-notes");
    fs::write(
        solo.join("welcome.md"),
        "---\nid: welcome\ntype: note\ntitle: Welcome\n---\nHello.\n",
    )
    .expect("write welcome");

    // `solo` has no kb.yaml: name it explicitly so the user's default library is not used instead.
    let solo_engine = Engine::new(&solo)
        .with_explicit_cwd(true)
        .with_cache_dir(cache.join("solo"));
    let Outcome::Neighbors(out) = solo_engine
        .execute(Request::Neighbors(NeighborsRequest {
            kb: None,
            id: "field-notes".into(),
            depth: Some(1),
            direction: Some("out".into()),
            relations: Vec::new(),
            limit: None,
        }))
        .expect("solo neighbors")
    else {
        panic!("expected Neighbors outcome");
    };
    assert!(
        out.edges
            .iter()
            .any(|e| e.kb == "atlas" && e.id == "meadow-map" && !e.resolved),
        "expected unmounted external edge atlas:meadow-map in {:?}",
        out.edges
    );
    assert!(
        out.edges.iter().any(|e| e.id == "welcome" && e.resolved),
        "expected local resolved edge welcome in {:?}",
        out.edges
    );
}

#[test]
fn neighbors_hides_unmounted_and_secret_kbs_for_restricted_principal() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();
    let cache = root.join("cache");

    // Multi-KB library with restricted principal (`public` only; `secret` mounted-unauthorized):
    // neither `secret:classified` nor `atlas:meadow-map` may appear (zero mounted-KB oracle).
    let lib = root.join("lib");
    fs::create_dir_all(lib.join("public/notes")).expect("mkdir public");
    fs::create_dir_all(lib.join("secret/notes")).expect("mkdir secret");
    fs::write(
        lib.join("public/kb.yaml"),
        render_init_kb_yaml("public", InitTemplate::Notes),
    )
    .expect("write public kb.yaml");
    fs::write(
        lib.join("secret/kb.yaml"),
        render_init_kb_yaml("secret", InitTemplate::Notes),
    )
    .expect("write secret kb.yaml");
    fs::write(
        lib.join(".fes2-library.toml"),
        "library = \"iso-ext\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )
    .expect("write library toml");
    fs::write(
        lib.join("public/notes/entry.md"),
        "---\nid: pub-1\ntype: note\ntitle: Public\n---\nLinks [[secret:classified]] and [[atlas:meadow-map]].\n",
    )
    .expect("write public entry");
    fs::write(
        lib.join("secret/notes/classified.md"),
        "---\nid: classified\ntype: note\ntitle: Classified\n---\nTop secret.\n",
    )
    .expect("write secret entry");

    let lib_cache = cache.join("lib");
    let admin = Engine::new(&lib).with_cache_dir(&lib_cache);
    let _ = admin
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .expect("admin sync");

    let restricted = Engine::new(&lib)
        .with_cache_dir(&lib_cache)
        .with_authorizer(Arc::new(PublicOnlyPolicy));
    let reader = Principal::local("reader");
    let Outcome::Neighbors(r_out) = restricted
        .execute_as(
            &reader,
            Request::Neighbors(NeighborsRequest {
                kb: Some("public".into()),
                id: "pub-1".into(),
                depth: Some(1),
                direction: Some("out".into()),
                relations: Vec::new(),
                limit: None,
            }),
        )
        .expect("restricted neighbors")
    else {
        panic!("expected Neighbors outcome");
    };
    assert!(
        r_out.edges.is_empty(),
        "restricted principal must see neither secret nor unmounted external KB edges (oracle prevention); got {:?}",
        r_out.edges
    );
}
