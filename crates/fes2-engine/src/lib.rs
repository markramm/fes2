//! Single application facade enforcing `KbHandle` library containment, per-KB write locks,
//! whole-file `blake3` CAS, capability-scoped authorization, and persona projections.

mod authz;
mod fs_lock;
mod library;
pub mod library_archives;
mod library_archives_parse;
mod library_cache;
mod library_discover;
mod lint_links;
mod lint_topology;
mod ops_commit;
mod ops_commit_git;
mod ops_commit_path;
mod ops_lint;
mod ops_meta;
mod ops_migrate;
mod ops_migrate_io;
mod ops_migrate_links;
mod ops_migrate_logs;
mod ops_migrate_meta;
mod ops_migrate_pin;
mod ops_migrate_protocols;
mod ops_migrate_rels;
mod ops_migrate_schema;
mod ops_migrate_sources;
mod ops_migrate_task;
mod ops_migrate_transform;
mod ops_migrate_types;
mod ops_migrate_yaml;
mod ops_orient;
mod ops_orient_budget;
mod ops_orient_file;
mod ops_orient_index;
mod ops_orient_sources;
mod ops_queue;
mod ops_queue_durable;
mod ops_queue_gates;
mod ops_queue_helpers;
mod ops_queue_inspect;
mod ops_queue_workflows;
mod ops_read;
mod ops_schema;
mod ops_sync;
mod ops_write;
mod ops_write_paths;
pub mod registry;
mod registry_helpers;
pub mod registry_import_v1;
pub mod sha256;
mod validate;
mod validate_patch;
mod validate_state_rules;

pub use authz::{AllowAllAuthorizer, Authorizer, ScopedLibrary};
pub use library::{discover_library, discover_library_roots, KbHandle, LibraryContext};
pub use library_archives::{
    resolve_configured_archive_hash, verify_configured_archive_blob, BlobVerification,
    BlobVerifyStatus, ConfiguredArchiveRoot, ManifestRowError, ProvisoCaptureTriple,
    ProvisoLayerKind, ProvisoManifestArchive, ProvisoManifestEntry, ResolvedArchiveBlob,
};
pub use library_cache::KbSyncCounts;
pub use registry::{
    add_registered_kb, discover_and_register_kbs, list_registered_kbs, remove_registered_kb,
    trust_library_file,
};
pub use registry_import_v1::import_v1_registry;

use fes2_index::{SemanticQueryContext, SqliteIndex};
use fes2_model::{split_entry_ref, FesError, Outcome, Principal, Request};
use library_cache::{sync_all_kbs, sync_specific_kbs};
use ops_sync::{exec_sync, SyncDispatchMeta};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Engine {
    cwd: PathBuf,
    cache_dir_override: Option<PathBuf>,
    authorizer: Arc<dyn Authorizer>,
    #[cfg(feature = "semantic")]
    embedder: Option<Arc<dyn fes2_index::Embedder>>,
    #[cfg(feature = "semantic")]
    reranker: Option<Arc<dyn fes2_index::Reranker>>,
}

/// Persistent in-process session keeping `LibraryContext`, `SqliteIndex`, and `Authorizer` warm across calls.
pub struct EngineSession {
    ctx: LibraryContext,
    index: SqliteIndex,
    authorizer: Arc<dyn Authorizer>,
    #[cfg(feature = "semantic")]
    embedder: Option<Arc<dyn fes2_index::Embedder>>,
    #[cfg(feature = "semantic")]
    reranker: Option<Arc<dyn fes2_index::Reranker>>,
}

impl Engine {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            cache_dir_override: None,
            authorizer: Arc::new(AllowAllAuthorizer),
            #[cfg(feature = "semantic")]
            embedder: None,
            #[cfg(feature = "semantic")]
            reranker: None,
        }
    }

    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir_override = Some(dir.into());
        self
    }

    pub fn with_authorizer(mut self, authorizer: Arc<dyn Authorizer>) -> Self {
        self.authorizer = authorizer;
        self
    }

    #[cfg(feature = "semantic")]
    pub fn with_embedder(mut self, embedder: Arc<dyn fes2_index::Embedder>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    #[cfg(feature = "semantic")]
    pub fn with_reranker(mut self, reranker: Arc<dyn fes2_index::Reranker>) -> Self {
        self.reranker = Some(reranker);
        self
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Opens a warm session and performs one initial synchronization across the library.
    pub fn open_session(&self) -> Result<EngineSession, FesError> {
        let mut ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        sync_all_kbs(&mut ctx, &mut index)?;
        Ok(EngineSession {
            ctx,
            index,
            authorizer: Arc::clone(&self.authorizer),
            #[cfg(feature = "semantic")]
            embedder: self.embedder.clone(),
            #[cfg(feature = "semantic")]
            reranker: self.reranker.clone(),
        })
    }

    /// Single request chokepoint shared across CLI, REST, MCP, and LSP surfaces (ADR-0006 §1).
    pub fn execute(&self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    /// Executes `request` with explicit authenticated or local caller identity (ADR-0009 §1).
    pub fn execute_as(&self, principal: &Principal, request: Request) -> Result<Outcome, FesError> {
        match request {
            Request::Init(req) => {
                self.authorize_host_op(principal, "init")?;
                fs_lock::exec_init(&req).map(Outcome::Init)
            }
            Request::Feedback(req) => {
                self.authorize_host_op(principal, "feedback")?;
                fs_lock::exec_feedback(&req).map(Outcome::Feedback)
            }
            Request::Migrate(req) => {
                self.authorize_host_op(principal, "migrate")?;
                ops_migrate::exec_migrate(&req).map(Outcome::Migrate)
            }
            other @ (Request::Orient(_)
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
            | Request::Neighbors(_)
            | Request::Schema(_)
            | Request::Lint(_)
            | Request::QueueBoard(_)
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
            | Request::QueuePulse(_)
            | Request::Commit(_)
            | Request::Sync { .. }
            | Request::Health) => self.execute_in_library(principal, other),
        }
    }

    fn authorize_host_op(&self, principal: &Principal, op: &str) -> Result<(), FesError> {
        let maybe_ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref()).ok();
        match maybe_ctx.as_ref() {
            Some(ctx) => {
                ScopedLibrary::new(ctx, principal, self.authorizer.as_ref()).require_host_admin(op)
            }
            None => authz::require_host_admin_access(self.authorizer.as_ref(), principal, op, None),
        }
    }

    fn execute_in_library(
        &self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let mut ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        let allowed_kbs: Vec<String> = {
            let scoped = ScopedLibrary::new(&ctx, principal, self.authorizer.as_ref());
            match extract_scoped_kbs(&request) {
                Some(kbs) => kbs
                    .into_iter()
                    .filter(|kb| scoped.permits(kb, fes2_model::Capability::Read))
                    .collect(),
                None => scoped.read_scope().kbs(),
            }
        };
        let sync_res = sync_specific_kbs(&mut ctx, &mut index, &allowed_kbs)?;
        let scoped = ScopedLibrary::new(&ctx, principal, self.authorizer.as_ref());
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        dispatch_with_index(
            &ctx,
            &scoped,
            &mut index,
            request,
            &SyncDispatchMeta {
                files_indexed: sync_res.files_indexed,
                files_removed: sync_res.files_removed,
                warnings: sync_res.warnings,
                already_synced: true,
                semantic: &sem,
            },
        )
    }
}

impl EngineSession {
    pub fn kb_roots(&self) -> Vec<PathBuf> {
        self.ctx
            .handles()
            .map(|h| {
                std::fs::canonicalize(h.root_dir()).unwrap_or_else(|_| h.root_dir().to_path_buf())
            })
            .collect()
    }

    pub fn library_name(&self) -> &str {
        &self.ctx.library_name
    }

    pub fn sync_all(&mut self) -> Result<(usize, usize), FesError> {
        let res = sync_all_kbs(&mut self.ctx, &mut self.index)?;
        Ok((res.files_indexed, res.files_removed))
    }

    pub fn sync_all_per_kb(&mut self) -> Result<Vec<KbSyncCounts>, FesError> {
        let res = sync_all_kbs(&mut self.ctx, &mut self.index)?;
        Ok(res.per_kb)
    }

    pub fn write_tx_count(&self) -> usize {
        self.index.write_tx_count()
    }

    pub fn sync_for_request(
        &mut self,
        principal: &Principal,
        request: &Request,
    ) -> Result<(usize, usize), FesError> {
        if matches!(
            request,
            Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::Sync { .. }
        ) {
            return Ok((0, 0));
        }
        let allowed_kbs: Vec<String> = {
            let scoped = ScopedLibrary::new(&self.ctx, principal, self.authorizer.as_ref());
            match extract_scoped_kbs(request) {
                Some(kbs) => kbs
                    .into_iter()
                    .filter(|kb| scoped.permits(kb, fes2_model::Capability::Read))
                    .collect(),
                None => scoped.read_scope().kbs(),
            }
        };
        let res = sync_specific_kbs(&mut self.ctx, &mut self.index, &allowed_kbs)?;
        Ok((res.files_indexed, res.files_removed))
    }

    pub fn execute(&mut self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    pub fn execute_as(
        &mut self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let scoped = ScopedLibrary::new(&self.ctx, principal, self.authorizer.as_ref());
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        dispatch_with_index(
            &self.ctx,
            &scoped,
            &mut self.index,
            request,
            &SyncDispatchMeta {
                files_indexed: 0,
                files_removed: 0,
                warnings: Vec::new(),
                already_synced: false,
                semantic: &sem,
            },
        )
    }
}

#[cfg(feature = "semantic")]
fn build_semantic_ctx<'a>(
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
fn build_semantic_ctx<'a>() -> SemanticQueryContext<'a> {
    SemanticQueryContext::default()
}

fn scope_from_kb_or_id(kb: &Option<String>, raw_id: &str) -> Option<String> {
    let (prefix, _) = split_entry_ref(raw_id);
    prefix.map(str::to_owned).or_else(|| kb.clone())
}

fn extract_scoped_kbs(req: &Request) -> Option<Vec<String>> {
    let single = |kb: &Option<String>, id: &str| scope_from_kb_or_id(kb, id).map(|k| vec![k]);
    match req {
        Request::Sync { kb, .. } => kb.as_ref().map(|k| vec![k.clone()]),
        Request::Section(s) => single(&s.kb, &s.id),
        Request::Create(c) => c.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Patch(p) => single(&p.kb, &p.id),
        Request::Move(m) => single(&m.kb, &m.id),
        Request::Delete(d) => single(&d.kb, &d.id),
        Request::MetaAppend(m) => single(&m.kb, &m.id),
        Request::MetaResolve(m) => single(&m.kb, &m.id),
        Request::Schema(s) => s.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueReviewQueue(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueOldest(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueRetestDue(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueAsks(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueHeartbeat(q) => single(&q.kb, &q.id),
        Request::QueueRelease(q) => single(&q.kb, &q.id),
        Request::QueueSubmit(q) => single(&q.kb, &q.id),
        Request::QueueReview(q) => single(&q.kb, &q.id),
        Request::QueuePark(q) => single(&q.kb, &q.id),
        Request::QueueAbsorb(q) => single(&q.kb, &q.id),
        Request::QueueTransition(q) => single(&q.kb, &q.id),
        Request::QueuePulse(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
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
        | Request::Neighbors(_)
        | Request::Lint(_)
        | Request::Orient(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::Commit(_)
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::Health => None,
    }
}

fn dispatch_with_index(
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
        Request::Patch(req) => {
            let out = ops_write::exec_patch(scoped, index, &req)?;
            if !out.dry_run && out.changed {
                ops_queue_durable::maybe_release_durable_claim_after_manual_patch(
                    scoped, index, &out.kb, &out.id, &req.ops,
                )?;
            }
            Ok(Outcome::Write(out))
        }
        Request::Move(req) => ops_write::exec_move(scoped, index, &req).map(Outcome::Write),
        Request::Delete(req) => ops_write::exec_delete(scoped, index, &req).map(Outcome::Write),
        Request::MetaAppend(req) => {
            ops_meta::exec_meta_append(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaResolve(req) => {
            ops_meta::exec_meta_resolve(scoped, index, &req).map(Outcome::Meta)
        }
        Request::MetaList(req) => ops_read::exec_meta_list(scoped, index, &req).map(Outcome::Meta),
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
        Request::Init(req) => {
            scoped.require_host_admin("init")?;
            fs_lock::exec_init(&req).map(Outcome::Init)
        }
        Request::Feedback(req) => {
            scoped.require_host_admin("feedback")?;
            fs_lock::exec_feedback(&req).map(Outcome::Feedback)
        }
        Request::Migrate(req) => {
            scoped.require_host_admin("migrate")?;
            ops_migrate::exec_migrate(&req).map(Outcome::Migrate)
        }
    }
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
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::Feedback(_)
        | Request::Commit(_)
        | Request::Migrate(_)
        | Request::Sync { .. }
        | Request::Health => Err(FesError::new(
            fes2_model::ErrorCode::InvalidArgument,
            "unexpected non-queue request in dispatch_queue_request",
        )),
    }
}
