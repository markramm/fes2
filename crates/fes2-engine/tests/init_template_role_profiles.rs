#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{CreateRequest, InitRequest, InitTemplate, OrientRequest, Outcome, Request};
use tempfile::TempDir;

#[test]
fn init_editorial_and_research_templates_support_role_profiles() {
    let tmp = TempDir::new().unwrap();
    let res_dir = tmp.path().join("research-kb");
    let ed_dir = tmp.path().join("editorial-kb");

    for (dir, name, tmpl) in [
        (&res_dir, "research", InitTemplate::Research),
        (&ed_dir, "drafts", InitTemplate::Editorial),
    ] {
        Engine::new(tmp.path())
            .with_cache_dir(tmp.path().join("cache"))
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.into()),
                template: tmpl,
            }))
            .unwrap();
    }

    let res_eng = Engine::new(&res_dir).with_cache_dir(tmp.path().join("cache-res"));
    res_eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "hypothesis".into(),
            id: Some("hyp-1".into()),
            title: "Hypothesis One".into(),
            summary: Some("Initial hypothesis".into()),
            tags: Vec::new(),
            fields: Default::default(),
            body: "Observation body.".into(),
            dry_run: false,
        }))
        .unwrap();
    let Outcome::Orient(rw) = res_eng
        .execute(Request::Orient(OrientRequest {
            kb: None,
            profile: Some("research-worker".into()),
            id: Some("hyp-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(rw.profile.as_deref(), Some("research-worker"));
    assert!(rw.focal_entry.is_some());

    let ed_eng = Engine::new(&ed_dir).with_cache_dir(tmp.path().join("cache-ed"));
    ed_eng
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "draft".into(),
            id: Some("piece-1".into()),
            title: "Editorial Piece".into(),
            summary: Some("Draft summary".into()),
            tags: Vec::new(),
            fields: Default::default(),
            body: "Draft body.".into(),
            dry_run: false,
        }))
        .unwrap();
    for prof in ["editorial-reviser", "editorial-fact-checker"] {
        let Outcome::Orient(or_out) = ed_eng
            .execute(Request::Orient(OrientRequest {
                kb: None,
                profile: Some(prof.into()),
                id: Some("piece-1".into()),
                ..OrientRequest::default()
            }))
            .unwrap()
        else {
            panic!("expected Orient for {prof}");
        };
        assert_eq!(or_out.profile.as_deref(), Some(prof));
        assert!(or_out.focal_entry.is_some());
    }
}
