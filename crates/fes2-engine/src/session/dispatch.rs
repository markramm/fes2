//! Maps each `Request` variant to the function that runs it.
//!
//! `EngineReadSession` runs read-only requests concurrently on a pool of read connections, so
//! they do not wait behind writes or syncs.

use crate::authz::{Authorizer, ScopedLibrary};
use crate::library::LibraryContext;
use crate::sync::{exec_sync, SyncDispatchMeta};
use crate::{
    artifact, cache, changes, claims, commit, lint, meta, migrate, orient, queue, read, schema,
    write,
};
use fes2_index::{SemanticQueryContext, SqliteIndex, SqliteReadPool};
use fes2_model::{Capability, ErrorCode, FesError, Outcome, Principal, Request};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// Returns `true` for requests that read or mutate ephemeral lease state in `leases.db`.
pub(crate) fn request_needs_leases(request: &Request) -> bool {
    matches!(
        request,
        Request::QueueBoard(_)
            | Request::QueueReady(_)
            | Request::QueueCheckReady(_)
            | Request::QueueReviewQueue(_)
            | Request::QueueOldest(_)
            | Request::QueueRetestDue(_)
            | Request::QueueAsks(_)
            | Request::QueuePulse(_)
            | Request::QueuePullNext(_)
            | Request::QueueClaim(_)
            | Request::QueueHeartbeat(_)
            | Request::QueueRelease(_)
            | Request::QueueSubmit(_)
            | Request::QueueReview(_)
            | Request::QueuePark(_)
            | Request::QueueUnpark(_)
            | Request::QueueAbsorb(_)
            | Request::QueueTransition(_)
    ) || matches!(request, Request::Orient(req) if req.claim_worker.is_some())
}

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
        | Request::Claims(_)
        | Request::Changes(_)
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
        | Request::QueueUnpark(_)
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
    pub(crate) shared_ctx: Arc<RwLock<Arc<LibraryContext>>>,
    pub(crate) read_pool: Arc<SqliteReadPool>,
    pub(crate) authorizer: Arc<dyn Authorizer>,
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

/// Summary of a mounted KB authorized for `Capability::Read` in HTTP API discovery.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MountedKbSummary {
    pub kb: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub read_only: bool,
    pub storage: fes2_model::StorageKind,
    pub retention: fes2_model::RetentionPolicy,
    pub types: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub orient_profiles: Vec<String>,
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

    /// Returns metadata summaries for mounted KBs visible to `principal` under `Capability::Read`.
    pub fn mounted_kbs_for(&self, principal: &Principal) -> Vec<MountedKbSummary> {
        let ctx = self.ctx_snapshot();
        let scoped = ScopedLibrary::new(&ctx, principal, self.authorizer.as_ref());
        scoped
            .authorized_handles(Capability::Read)
            .into_iter()
            .map(|h| MountedKbSummary {
                kb: h.name().to_owned(),
                description: h.schema().description.clone(),
                read_only: h.is_read_only(),
                storage: h.storage(),
                retention: h.retention(),
                types: h.schema().types.keys().cloned().collect(),
                orient_profiles: h.schema().orient_profiles.keys().cloned().collect(),
            })
            .collect()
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
            return schema::exec_schema(&scoped, &req).map(Outcome::Schema);
        }
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        self.read_index(&ctx, |index| {
            dispatch_read_only(&scoped, index, request.clone(), &sem)
        })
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

pub(crate) fn dispatch_read_only(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    request: Request,
    semantic: &SemanticQueryContext<'_>,
) -> Result<Outcome, FesError> {
    match request {
        Request::Health => read::exec_health(scoped, index).map(Outcome::Health),
        Request::Schema(req) => schema::exec_schema(scoped, &req).map(Outcome::Schema),
        Request::Get(req) => {
            read::exec_get(scoped, index, &req).map(|e| Outcome::Entry(Box::new(e)))
        }
        Request::GetMany(reqs) => read::exec_get_many(scoped, index, &reqs).map(Outcome::Entries),
        Request::Section(req) => read::exec_section(scoped, index, &req).map(Outcome::Section),
        Request::Query(req) => {
            read::exec_query(scoped, index, &req, semantic).map(|q| Outcome::Query(Box::new(q)))
        }
        Request::Orient(req) => {
            orient::exec_orient_read_only(scoped, index, &req).map(|o| Outcome::Orient(Box::new(o)))
        }
        Request::Neighbors(req) => {
            read::exec_neighbors(scoped, index, &req).map(Outcome::Neighbors)
        }
        Request::MetaList(req) => read::exec_meta_list(scoped, index, &req).map(Outcome::Meta),
        Request::Claims(req) => claims::exec_claims(scoped, index, &req).map(Outcome::Claims),
        Request::Changes(req) => changes::exec_changes(scoped, index, &req),
        Request::MetaStaleDiff(req) => {
            meta::exec_meta_stale_diff(scoped, index, &req).map(Outcome::MetaStaleDiff)
        }
        Request::Lint(req) => lint::exec_lint(scoped, index, &req).map(Outcome::Lint),
        Request::QueueBoard(req) => {
            queue::exec_queue_board(scoped, index, &req).map(Outcome::QueueBoard)
        }
        Request::QueueReady(req) => {
            queue::exec_queue_ready(scoped, index, &req).map(Outcome::QueueReady)
        }
        Request::QueueCheckReady(req) => {
            queue::inspect::exec_queue_check_ready(scoped, index, &req)
                .map(Outcome::QueueCheckReady)
        }
        Request::QueueReviewQueue(req) => {
            queue::inspect::exec_queue_review_queue(scoped, index, &req)
                .map(Outcome::QueueReviewQueue)
        }
        Request::QueueOldest(req) => {
            queue::inspect::exec_queue_oldest(scoped, index, &req).map(Outcome::QueueOldest)
        }
        Request::QueueRetestDue(req) => {
            queue::inspect::exec_queue_retest_due(scoped, index, &req).map(Outcome::QueueRetestDue)
        }
        Request::QueueAsks(req) => {
            queue::inspect::exec_queue_asks(scoped, index, &req).map(Outcome::QueueAsks)
        }
        Request::QueuePulse(req) => {
            queue::exec_queue_pulse(scoped, index, &req).map(Outcome::QueuePulse)
        }
        Request::ArtifactVerify(req) => {
            artifact::exec_artifact_verify(scoped, index, &req).map(Outcome::ArtifactVerify)
        }
        Request::ArtifactSlice(req) => {
            artifact::exec_artifact_slice(scoped, &req).map(Outcome::ArtifactSlice)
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
        | Request::QueueUnpark(_)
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
        Request::Health => read::exec_health(scoped, index).map(Outcome::Health),
        Request::Orient(req) => {
            orient::exec_orient(scoped, index, &req).map(|o| Outcome::Orient(Box::new(o)))
        }
        Request::Query(req) => read::exec_query(scoped, index, &req, meta.semantic)
            .map(|q| Outcome::Query(Box::new(q))),
        Request::Get(req) => {
            read::exec_get(scoped, index, &req).map(|e| Outcome::Entry(Box::new(e)))
        }
        Request::GetMany(reqs) => read::exec_get_many(scoped, index, &reqs).map(Outcome::Entries),
        Request::Section(req) => read::exec_section(scoped, index, &req).map(Outcome::Section),
        Request::Create(req) => write::exec_create(scoped, index, &req).map(Outcome::Write),
        Request::Patch(req) => dispatch_patch_request(scoped, index, &req),
        Request::Move(req) => write::exec_move(scoped, index, &req).map(Outcome::Write),
        Request::Delete(req) => write::exec_delete(scoped, index, &req).map(Outcome::Write),
        Request::MetaAppend(req) => meta::exec_meta_append(scoped, index, &req).map(Outcome::Meta),
        Request::MetaResolve(req) => {
            meta::exec_meta_resolve(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaList(req) => read::exec_meta_list(scoped, index, &req).map(Outcome::Meta),
        Request::Claims(req) => claims::exec_claims(scoped, index, &req).map(Outcome::Claims),
        Request::Changes(req) => changes::exec_changes(scoped, index, &req),
        Request::MetaStaleDiff(req) => {
            meta::exec_meta_stale_diff(scoped, index, &req).map(Outcome::MetaStaleDiff)
        }
        Request::MetaIngestProviso(req) => {
            meta::proviso::exec_meta_ingest_proviso(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaInline(req) => {
            meta::inline::exec_meta_inline(scoped, index, &req).map(Outcome::MetaInline)
        }
        Request::Neighbors(req) => {
            read::exec_neighbors(scoped, index, &req).map(Outcome::Neighbors)
        }
        Request::Schema(req) => schema::exec_schema(scoped, &req).map(Outcome::Schema),
        Request::Lint(req) => lint::exec_lint(scoped, index, &req).map(Outcome::Lint),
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
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::QueuePulse(_)) => dispatch_queue_request(scoped, index, q),
        Request::Commit(req) => commit::exec_commit(scoped, index, &req).map(Outcome::Commit),
        Request::ArtifactAttach(req) => {
            artifact::exec_artifact_attach(scoped, index, &req).map(Outcome::ArtifactAttach)
        }
        Request::ArtifactAttachLayer(req) => {
            artifact::exec_artifact_attach_layer(scoped, index, &req).map(Outcome::ArtifactAttach)
        }
        Request::ArtifactIngestProviso(req) => {
            artifact::exec_artifact_ingest_proviso(scoped, index, &req).map(Outcome::ArtifactAttach)
        }
        Request::ArtifactVerify(req) => {
            artifact::exec_artifact_verify(scoped, index, &req).map(Outcome::ArtifactVerify)
        }
        Request::ArtifactSlice(req) => {
            artifact::exec_artifact_slice(scoped, &req).map(Outcome::ArtifactSlice)
        }
        Request::Init(req) => {
            scoped.require_host_admin("init")?;
            crate::init::exec_init(&req).map(Outcome::Init)
        }
        Request::Feedback(req) => {
            scoped.require_host_admin("feedback")?;
            crate::feedback::reject_feedback_into_read_only_mount(ctx, &req.dir)?;
            crate::feedback::exec_feedback(&req).map(Outcome::Feedback)
        }
        Request::Migrate(req) => dispatch_migrate_request(ctx, scoped, &req),
        Request::CacheGc(req) => {
            scoped.require_host_admin("cache_gc")?;
            cache::exec_cache_gc(ctx.cache_db_path.parent(), &req).map(Outcome::CacheGc)
        }
    }
}

fn dispatch_patch_request(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &fes2_model::PatchRequest,
) -> Result<Outcome, FesError> {
    let out = write::exec_patch(scoped, index, req)?;
    if !out.dry_run && out.changed {
        queue::durable::maybe_release_durable_claim_after_manual_patch(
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
    crate::library::cache::with_scoped_cache_dir_override(ctx.cache_db_path.parent(), || {
        migrate::exec_migrate(req)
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
            queue::exec_queue_board(scoped, index, &req).map(Outcome::QueueBoard)
        }
        Request::QueueReady(req) => {
            queue::exec_queue_ready(scoped, index, &req).map(Outcome::QueueReady)
        }
        Request::QueueCheckReady(req) => {
            queue::inspect::exec_queue_check_ready(scoped, index, &req)
                .map(Outcome::QueueCheckReady)
        }
        Request::QueueReviewQueue(req) => {
            queue::inspect::exec_queue_review_queue(scoped, index, &req)
                .map(Outcome::QueueReviewQueue)
        }
        Request::QueueOldest(req) => {
            queue::inspect::exec_queue_oldest(scoped, index, &req).map(Outcome::QueueOldest)
        }
        Request::QueueRetestDue(req) => {
            queue::inspect::exec_queue_retest_due(scoped, index, &req).map(Outcome::QueueRetestDue)
        }
        Request::QueueAsks(req) => {
            queue::inspect::exec_queue_asks(scoped, index, &req).map(Outcome::QueueAsks)
        }
        Request::QueuePullNext(req) => {
            queue::workflows::exec_queue_pull_next(scoped, index, &req).map(Outcome::QueuePullNext)
        }
        Request::QueueClaim(req) => {
            queue::exec_queue_claim(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueHeartbeat(req) => {
            queue::exec_queue_heartbeat(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueRelease(req) => {
            queue::exec_queue_release(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueSubmit(req) => {
            queue::workflows::exec_queue_submit(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueueReview(req) => {
            queue::workflows::exec_queue_review(scoped, index, &req).map(Outcome::QueueReview)
        }
        Request::QueuePark(req) => {
            queue::workflows::exec_queue_park(scoped, index, &req).map(Outcome::Write)
        }
        Request::QueueUnpark(req) => {
            queue::unpark::exec_queue_unpark(scoped, index, &req).map(Outcome::Write)
        }
        Request::QueueAbsorb(req) => {
            queue::workflows::exec_queue_absorb(scoped, index, &req).map(Outcome::Meta)
        }
        Request::QueueTransition(req) => {
            queue::exec_queue_transition(scoped, index, &req).map(Outcome::Lease)
        }
        Request::QueuePulse(req) => {
            queue::exec_queue_pulse(scoped, index, &req).map(Outcome::QueuePulse)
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
        | Request::Claims(_)
        | Request::Changes(_)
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
