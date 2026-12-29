//! Works out which KBs a request touches, so that only those are synced before it runs.

use fes2_model::{split_entry_ref, Request};
use std::collections::BTreeSet;

fn scope_from_kb_or_id(kb: &Option<String>, raw_id: &str) -> Option<String> {
    let (prefix, _) = split_entry_ref(raw_id);
    prefix.map(str::to_owned).or_else(|| kb.clone())
}

/// Returns the narrow subset of KB names that must be synced before executing `req`, or `None`
/// when all readable KBs should be synced (e.g. cross-KB links, epistemic edges, or blockers).
pub(crate) fn extract_scoped_kbs(req: &Request) -> Option<Vec<String>> {
    let single = |kb: &Option<String>, id: &str| scope_from_kb_or_id(kb, id).map(|k| vec![k]);
    match req {
        Request::Sync { kb, .. } => kb.as_ref().map(|k| vec![k.clone()]),
        Request::Section(s) => single(&s.kb, &s.id),
        Request::Create(c) => c.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Patch(p) if p.validate_link_targets && !p.force => None,
        Request::Patch(p) => single(&p.kb, &p.id),
        Request::Move(m) => single(&m.kb, &m.id),
        Request::Delete(d) => single(&d.kb, &d.id),
        Request::MetaAppend(m) => single(&m.kb, &m.id),
        Request::MetaResolve(m) => single(&m.kb, &m.id),
        Request::MetaIngestProviso(m) => single(&m.kb, &m.id),
        Request::MetaInline(m) => {
            m.id.as_deref()
                .and_then(|id| single(&m.kb, id))
                .or_else(|| m.kb.as_ref().map(|k| vec![k.clone()]))
        }
        Request::Schema(s) => s.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Changes(c) => c.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueAsks(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueHeartbeat(q) => single(&q.kb, &q.id),
        Request::QueueRelease(q) => single(&q.kb, &q.id),
        Request::QueuePark(q) => single(&q.kb, &q.id),
        Request::QueueUnpark(q) => single(&q.kb, &q.id),
        Request::QueueAbsorb(q) => single(&q.kb, &q.id),
        Request::QueueTransition(q) => single(&q.kb, &q.id),
        Request::ArtifactAttach(a) => a.kb.as_ref().map(|k| vec![k.clone()]),
        Request::ArtifactAttachLayer(a) => a.kb.as_ref().map(|k| vec![k.clone()]),
        Request::ArtifactIngestProviso(a) => a.kb.as_ref().map(|k| vec![k.clone()]),
        Request::ArtifactVerify(a) => a.kb.as_ref().map(|k| vec![k.clone()]),
        Request::ArtifactSlice(a) => a.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Commit(c) if !c.ids.is_empty() => {
            let mut kbs = BTreeSet::new();
            for id in &c.ids {
                kbs.insert(scope_from_kb_or_id(&c.kb, id)?);
            }
            Some(kbs.into_iter().collect())
        }
        // Operations that evaluate cross-KB epistemic edges or cross-KB blockers sync all
        // readable KBs (unchanged KBs take zero write locks via stat-only checks).
        Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::MetaList(_)
        | Request::Claims(_)
        | Request::MetaStaleDiff(_)
        | Request::Neighbors(_)
        | Request::Lint(_)
        | Request::Orient(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueCheckReady(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Health => None,
    }
}
