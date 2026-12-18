use crate::authz::{Authorizer, ScopedLibrary};
use crate::library::LibraryContext;
use crate::ops_sync::{exec_sync, SyncDispatchMeta};
use crate::{
    fs_lock, ops_artifact, ops_cache, ops_commit, ops_lint, ops_meta, ops_meta_inline,
    ops_meta_proviso, ops_migrate, ops_orient, ops_queue, ops_queue_durable, ops_queue_inspect,
    ops_queue_workflows, ops_read, ops_schema, ops_write,
};
use fes2_index::{SemanticQueryContext, SqliteIndex, SqliteReadPool};
use fes2_model::{split_entry_ref, Capability, ErrorCode, FesError, Outcome, Principal, Request};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// Returns `true` for pure read requests that can execute concurrently on a read-only WAL pool
/// without acquiring the serialized write/sync session lock.
pub fn is_read_only_request(request: &Request) -> bool {
    match request {
        Request::Health
        | Request::Schema(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Query(_)
        | Request::Neighbors(_)
        | Request::MetaList(_)
        | Request::MetaStaleDiff(_)
        | Request::Lint(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePulse(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_) => true,
        Request::Orient(req) => req.claim_worker.is_none(),
        Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::Sync { .. }
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_) => false,
    }
}

/// Concurrent (`Send + Sync`) read-only execution handle backed by [`SqliteReadPool`].
///
/// Shares a copy-on-write `LibraryContext` snapshot with its parent [`crate::EngineSession`] so
/// read requests execute concurrently without blocking behind serialized writes or background syncs,
/// while preserving full [`Authorizer`] / [`ScopedLibrary`] enforcement.
#[derive(Clone)]
pub struct EngineReadSession {
    shared_ctx: Arc<RwLock<Arc<LibraryContext>>>,
    read_pool: Arc<SqliteReadPool>,
    authorizer: Arc<dyn Authorizer>,
    #[cfg(feature = "semantic")]
    embedder: Option<Arc<dyn fes2_index::Embedder>>,
    #[cfg(feature = "semantic")]
    reranker: Option<Arc<dyn fes2_index::Reranker>>,
}

/// Resolved KB filesystem root and read-only policy for authorized static asset access.
#[derive(Debug, Clone)]
pub struct AssetKbAccess {
    pub root_dir: PathBuf,
    pub read_only: bool,
}

impl EngineReadSession {
    pub(crate) fn from_parts(
        shared_ctx: Arc<RwLock<Arc<LibraryContext>>>,
        read_pool: Arc<SqliteReadPool>,
        authorizer: Arc<dyn Authorizer>,
        #[cfg(feature = "semantic")] embedder: Option<Arc<dyn fes2_index::Embedder>>,
        #[cfg(feature = "semantic")] reranker: Option<Arc<dyn fes2_index::Reranker>>,
    ) -> Self {
        Self {
            shared_ctx,
            read_pool,
            authorizer,
            #[cfg(feature = "semantic")]
            embedder,
            #[cfg(feature = "semantic")]
            reranker,
        }
    }

    fn ctx_snapshot(&self) -> Arc<LibraryContext> {
        Arc::clone(
            &self
                .shared_ctx
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    pub fn library_name(&self) -> String {
        self.ctx_snapshot().library_name.clone()
    }

    pub fn kb_roots(&self) -> Vec<PathBuf> {
        self.ctx_snapshot()
            .handles()
            .map(|h| {
                std::fs::canonicalize(h.root_dir()).unwrap_or_else(|_| h.root_dir().to_path_buf())
            })
            .collect()
    }

    pub fn cache_db_path(&self) -> PathBuf {
        self.ctx_snapshot().cache_db_path.clone()
    }

    pub fn pool_idle_count(&self) -> usize {
        self.read_pool.idle_count()
    }

    /// Resolves a KB's root directory and effective read-only state for `principal` under
    /// `capability`, returning `None` when unauthorized or unknown so callers never leak KB
    /// existence across unauthorized boundaries.
    pub fn resolve_asset_kb(
        &self,
        principal: &Principal,
        kb: &str,
        capability: Capability,
    ) -> Option<AssetKbAccess> {
        if !self.authorizer.permits(principal, kb, capability) {
            return None;
        }
        let ctx = self.ctx_snapshot();
        let handle = ctx.resolve_kb(Some(kb)).ok()?;
        Some(AssetKbAccess {
            root_dir: handle.root_dir().to_path_buf(),
            read_only: handle.is_read_only(),
        })
    }

    pub fn execute(&self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    pub fn execute_as(&self, principal: &Principal, request: Request) -> Result<Outcome, FesError> {
        fes2_model::param_bounds::validate_request_params(&request)?;
        if !is_read_only_request(&request) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "request '{}' mutates state or claims a lease and requires a writable session",
                    request.op_name()
                ),
            ));
        }
        let ctx = self.ctx_snapshot();
        let scoped = ScopedLibrary::new(&ctx, principal, self.authorizer.as_ref());
        if let Request::Schema(req) = request {
            return ops_schema::exec_schema(&scoped, &req).map(Outcome::Schema);
        }
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        self.read_pool
            .with_reader(|index| dispatch_read_only(&scoped, index, request, &sem))
    }
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EngineReadSession>();
};

#[cfg(feature = "semantic")]
pub(crate) fn build_semantic_ctx<'a>(
    embedder: Option<&'a dyn fes2_index::Embedder>,
    reranker: Option<&'a dyn fes2_index::Reranker>,
) -> SemanticQueryContext<'a> {
    SemanticQueryContext {
        embedder,
        reranker,
        tau_cos: fes2_index::DEFAULT_TAU_COS,
    }
}

#[cfg(not(feature = "semantic"))]
pub(crate) fn build_semantic_ctx<'a>() -> SemanticQueryContext<'a> {
    SemanticQueryContext::default()
}

fn scope_from_kb_or_id(kb: &Option<String>, raw_id: &str) -> Option<String> {
    let (prefix, _) = split_entry_ref(raw_id);
    prefix.map(str::to_owned).or_else(|| kb.clone())
}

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
        Request::QueueReviewQueue(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueAsks(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueHeartbeat(q) => single(&q.kb, &q.id),
        Request::QueueRelease(q) => single(&q.kb, &q.id),
        Request::QueueSubmit(q) => single(&q.kb, &q.id),
        Request::QueueReview(q) => single(&q.kb, &q.id),
        Request::QueuePark(q) => single(&q.kb, &q.id),
        Request::QueueAbsorb(q) => single(&q.kb, &q.id),
        Request::QueueTransition(q) => single(&q.kb, &q.id),
        Request::QueuePulse(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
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
        | Request::MetaStaleDiff(_)
        | Request::Neighbors(_)
        | Request::Lint(_)
        | Request::Orient(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueCheckReady(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::Commit(_)
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Health => None,
    }
}

pub(crate) fn dispatch_read_only(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    request: Request,
    semantic: &SemanticQueryContext<'_>,
) -> Result<Outcome, FesError> {
    match request {
        Request::Health => ops_read::exec_health(scoped, index).map(Outcome::Health),
        Request::Schema(req) => ops_schema::exec_schema(scoped, &req).map(Outcome::Schema),
        Request::Get(req) => {
            ops_read::exec_get(scoped, index, &req).map(|e| Outcome::Entry(Box::new(e)))
        }
        Request::GetMany(reqs) => {
            ops_read::exec_get_many(scoped, index, &reqs).map(Outcome::Entries)
        }
        Request::Section(req) => ops_read::exec_section(scoped, index, &req).map(Outcome::Section),
        Request::Query(req) => {
            ops_read::exec_query(scoped, index, &req, semantic).map(|q| Outcome::Query(Box::new(q)))
        }
        Request::Orient(req) => ops_orient::exec_orient_read_only(scoped, index, &req)
            .map(|o| Outcome::Orient(Box::new(o))),
        Request::Neighbors(req) => {
            ops_read::exec_neighbors(scoped, index, &req).map(Outcome::Neighbors)
        }
        Request::MetaList(req) => ops_read::exec_meta_list(scoped, index, &req).map(Outcome::Meta),
        Request::MetaStaleDiff(req) => {
            ops_meta::exec_meta_stale_diff(scoped, index, &req).map(Outcome::MetaStaleDiff)
        }
        Request::Lint(req) => ops_lint::exec_lint(scoped, index, &req).map(Outcome::Lint),
        Request::QueueBoard(req) => {
            ops_queue::exec_queue_board(scoped, index, &req).map(Outcome::QueueBoard)
        }
        Request::QueueReady(req) => {
            ops_queue::exec_queue_ready(scoped, index, &req).map(Outcome::QueueReady)
        }
        Request::QueueCheckReady(req) => {
            ops_queue_inspect::exec_queue_check_ready(scoped, index, &req)
                .map(Outcome::QueueCheckReady)
        }
        Request::QueueReviewQueue(req) => {
            ops_queue_inspect::exec_queue_review_queue(scoped, index, &req)
                .map(Outcome::QueueReviewQueue)
        }
        Request::QueueOldest(req) => {
            ops_queue_inspect::exec_queue_oldest(scoped, index, &req).map(Outcome::QueueOldest)
        }
        Request::QueueRetestDue(req) => {
            ops_queue_inspect::exec_queue_retest_due(scoped, index, &req)
                .map(Outcome::QueueRetestDue)
        }
        Request::QueueAsks(req) => {
            ops_queue_inspect::exec_queue_asks(scoped, index, &req).map(Outcome::QueueAsks)
        }
        Request::QueuePulse(req) => {
            ops_queue::exec_queue_pulse(scoped, index, &req).map(Outcome::QueuePulse)
        }
        Request::ArtifactVerify(req) => {
            ops_artifact::exec_artifact_verify(scoped, index, &req).map(Outcome::ArtifactVerify)
        }
        Request::ArtifactSlice(req) => {
            ops_artifact::exec_artifact_slice(scoped, &req).map(Outcome::ArtifactSlice)
        }
        Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::Sync { .. }
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected writable request in dispatch_read_only",
        )),
    }
}

pub(crate) fn dispatch_with_index(
    ctx: &LibraryContext,
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    request: Request,
    meta: &SyncDispatchMeta<'_>,
) -> Result<Outcome, FesError> {
    match request {
        Request::Sync { kb, embed } => exec_sync(ctx, scoped, index, kb, embed, meta),
        Request::Health => ops_read::exec_health(scoped, index).map(Outcome::Health),
        Request::Orient(req) => {
            ops_orient::exec_orient(scoped, index, &req).map(|o| Outcome::Orient(Box::new(o)))
        }
        Request::Query(req) => ops_read::exec_query(scoped, index, &req, meta.semantic)
            .map(|q| Outcome::Query(Box::new(q))),
        Request::Get(req) => {
            ops_read::exec_get(scoped, index, &req).map(|e| Outcome::Entry(Box::new(e)))
        }
        Request::GetMany(reqs) => {
            ops_read::exec_get_many(scoped, index, &reqs).map(Outcome::Entries)
        }
        Request::Section(req) => ops_read::exec_section(scoped, index, &req).map(Outcome::Section),
        Request::Create(req) => ops_write::exec_create(scoped, index, &req).map(Outcome::Write),
        Request::Patch(req) => dispatch_patch_request(scoped, index, &req),
        Request::Move(req) => ops_write::exec_move(scoped, index, &req).map(Outcome::Write),
        Request::Delete(req) => ops_write::exec_delete(scoped, index, &req).map(Outcome::Write),
        Request::MetaAppend(req) => {
            ops_meta::exec_meta_append(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaResolve(req) => {
            ops_meta::exec_meta_resolve(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaList(req) => ops_read::exec_meta_list(scoped, index, &req).map(Outcome::Meta),
        Request::MetaStaleDiff(req) => {
            ops_meta::exec_meta_stale_diff(scoped, index, &req).map(Outcome::MetaStaleDiff)
        }
        Request::MetaIngestProviso(req) => {
            ops_meta_proviso::exec_meta_ingest_proviso(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaInline(req) => {
            ops_meta_inline::exec_meta_inline(scoped, index, &req).map(Outcome::MetaInline)
        }
        Request::Neighbors(req) => {
            ops_read::exec_neighbors(scoped, index, &req).map(Outcome::Neighbors)
        }
        Request::Schema(req) => ops_schema::exec_schema(scoped, &req).map(Outcome::Schema),
        Request::Lint(req) => ops_lint::exec_lint(scoped, index, &req).map(Outcome::Lint),
        q @ (Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::QueuePulse(_)) => dispatch_queue_request(scoped, index, q),
        Request::Commit(req) => ops_commit::exec_commit(scoped, index, &req).map(Outcome::Commit),
        Request::ArtifactAttach(req) => {
            ops_artifact::exec_artifact_attach(scoped, index, &req).map(Outcome::ArtifactAttach)
        }
        Request::ArtifactAttachLayer(req) => {
            ops_artifact::exec_artifact_attach_layer(scoped, index, &req)
                .map(Outcome::ArtifactAttach)
        }
        Request::ArtifactIngestProviso(req) => {
            ops_artifact::exec_artifact_ingest_proviso(scoped, index, &req)
                .map(Outcome::ArtifactAttach)
        }
        Request::ArtifactVerify(req) => {
            ops_artifact::exec_artifact_verify(scoped, index, &req).map(Outcome::ArtifactVerify)
        }
        Request::ArtifactSlice(req) => {
            ops_artifact::exec_artifact_slice(scoped, &req).map(Outcome::ArtifactSlice)
        }
        Request::Init(req) => {
            scoped.require_host_admin("init")?;
            fs_lock::exec_init(&req).map(Outcome::Init)
        }
        Request::Feedback(req) => {
            scoped.require_host_admin("feedback")?;
            fs_lock::exec_feedback(&req).map(Outcome::Feedback)
        }
        Request::Migrate(req) => dispatch_migrate_request(ctx, scoped, &req),
        Request::CacheGc(req) => {
            scoped.require_host_admin("cache_gc")?;
            ops_cache::exec_cache_gc(ctx.cache_db_path.parent(), &req).map(Outcome::CacheGc)
        }
    }
}

fn dispatch_patch_request(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &fes2_model::PatchRequest,
) -> Result<Outcome, FesError> {
    let out = ops_write::exec_patch(scoped, index, req)?;
    if !out.dry_run && out.changed {
        ops_queue_durable::maybe_release_durable_claim_after_manual_patch(
            scoped, index, &out.kb, &out.id, &req.ops,
        )?;
    }
    Ok(Outcome::Write(out))
}

fn dispatch_migrate_request(
    ctx: &LibraryContext,
    scoped: &ScopedLibrary<'_>,
    req: &fes2_model::MigrateRequest,
) -> Result<Outcome, FesError> {
    scoped.require_host_admin("migrate")?;
    crate::library_cache::with_scoped_cache_dir_override(ctx.cache_db_path.parent(), || {
        ops_migrate::exec_migrate(req)
    })
    .map(Outcome::Migrate)
}

fn dispatch_queue_request(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    request: Request,
) -> Result<Outcome, FesError> {
    match request {
        Request::QueueBoard(req) => {
            ops_queue::exec_queue_board(scoped, index, &req).map(Outcome::QueueBoard)
        }
        Request::QueueReady(req) => {
            ops_queue::exec_queue_ready(scoped, index, &req).map(Outcome::QueueReady)
        }
        Request::QueueCheckReady(req) => {
            ops_queue_inspect::exec_queue_check_ready(scoped, index, &req)
                .map(Outcome::QueueCheckReady)
        }
        Request::QueueReviewQueue(req) => {
            ops_queue_inspect::exec_queue_review_queue(scoped, index, &req)
                .map(Outcome::QueueReviewQueue)
        }
        Request::QueueOldest(req) => {
            ops_queue_inspect::exec_queue_oldest(scoped, index, &req).map(Outcome::QueueOldest)
        }
        Request::QueueRetestDue(req) => {
            ops_queue_inspect::exec_queue_retest_due(scoped, index, &req)
                .map(Outcome::QueueRetestDue)
        }
        Request::QueueAsks(req) => {
            ops_queue_inspect::exec_queue_asks(scoped, index, &req).map(Outcome::QueueAsks)
        }
        Request::QueuePullNext(req) => {
            ops_queue_workflows::exec_queue_pull_next(scoped, index, &req)
                .map(Outcome::QueuePullNext)
        }
        Request::QueueClaim(req) => {
            ops_queue::exec_queue_claim(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueHeartbeat(req) => {
            ops_queue::exec_queue_heartbeat(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueRelease(req) => {
            ops_queue::exec_queue_release(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueSubmit(req) => {
            ops_queue_workflows::exec_queue_submit(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueReview(req) => {
            ops_queue_workflows::exec_queue_review(scoped, index, &req).map(Outcome::QueueReview)
        }
        Request::QueuePark(req) => {
            ops_queue_workflows::exec_queue_park(scoped, index, &req).map(Outcome::Write)
        }
        Request::QueueAbsorb(req) => {
            ops_queue_workflows::exec_queue_absorb(scoped, index, &req).map(Outcome::Meta)
        }
        Request::QueueTransition(req) => {
            ops_queue::exec_queue_transition(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueuePulse(req) => {
            ops_queue::exec_queue_pulse(scoped, index, &req).map(Outcome::QueuePulse)
        }
        Request::Init(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::Feedback(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Sync { .. }
        | Request::Health => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected non-queue request in dispatch_queue_request",
        )),
    }
}
