//! The FeS2 engine: every surface (CLI, daemon, MCP) calls [`Engine::execute`] with a
//! [`Request`] and a [`Principal`], and gets an [`Outcome`] or a [`FesError`].
//!
//! The engine owns what must hold for every caller: a KB is only reached through its
//! [`KbHandle`], a write takes the KB's lock and checks the caller's `blake3` hash of the file,
//! and each request is authorized for the principal that sent it.
//!
//! Modules, by what they do:
//!
//! - Requests in: `session` routes a request; `authz` scopes it to a principal.
//! - Where KBs come from: `library` mounts them; `registry` is the user's list of them.
//! - Reads: `read`, `orient`, `schema`, `claims`, `complete`, `lint`.
//! - Writes: `write`, `meta`, `artifact`, `queue`, `commit`, `migrate`, `edit`, `init`,
//!   `feedback`; `validate` checks them first.
//! - Underneath: `files` (atomic writes, tree copies, locks), `sync` and `cache` (the index), `undo_log`
//!   (rollback for multi-step writes), `lease_scope`.

mod artifact;
mod authz;
mod cache;
mod changes;
mod claims;
mod commit;
pub mod complete;
pub mod edit;
mod feedback;
mod files;
mod init;
mod lease_scope;
mod library;
mod lint;
mod meta;
mod migrate;
mod orient;
mod queue;
mod read;
pub mod registry;
mod schema;
mod session;
pub mod sha256;
mod sync;
pub mod undo_log;
mod validate;
mod write;

pub use crate::init::ensure_kb_gitignore_entries;
pub use authz::{AllowAllAuthorizer, Authorizer, ScopedLibrary};
pub use changes::{change_op, request_touches_leases};
pub use complete::{complete_candidates, CompleteCandidate, CompleteKind, CompleteQuery};
pub use edit::EditableEntryInfo;
pub use fes2_index::ReplayLogPage;
pub use lease_scope::{dir_has_git_remote, lease_last_activity};
pub use library::archives::{
    resolve_configured_archive_hash, verify_configured_archive_blob, BlobVerification,
    BlobVerifyStatus, ConfiguredArchiveRoot, ManifestRowError, ProvisoCaptureTriple,
    ProvisoLayerKind, ProvisoManifestArchive, ProvisoManifestEntry, ResolvedArchiveBlob,
};
pub use library::cache::KbSyncCounts;
pub use library::drift::{library_diff, library_which};
pub use library::locked::{discover_library_identity, is_locked_dir};
pub use library::{archives as library_archives, drift as library_drift};
pub use library::{
    declared_list_fields_for_create, discover_library, discover_library_roots,
    discover_library_with_explicit_cwd, KbHandle, LibraryContext,
};
pub use meta::inline::{inline_entry_markdown, InlineEntryResult};
pub use migrate::extract::{extract_declared_meta_from_markdown, DeclaredExtractResult};
pub use registry::import_v1::import_v1_registry;
pub use registry::{
    add_registered_kb, add_registered_kb_with_force, discover_and_register_kbs,
    list_registered_kbs, list_registered_libraries, remove_registered_kb, save_user_config,
    trust_library_file, untrust_library_file,
};
pub use session::dispatch::{
    is_read_only_request, AssetKbAccess, EngineReadSession, MountedKbSummary,
};
pub use undo_log::{blake3_hex, read_regular_file_nofollow, LeftBehindItem, UndoEntry, UndoLog};

use fes2_index::{SqliteIndex, SqliteReadPool};
use fes2_model::{FesError, Outcome, Principal, Request};
use library::cache::SyncBatchResult;
use library::recover::{after_failed_write, open_synced, repeatable, set_aside_or};
use session::dispatch::build_semantic_ctx;
use session::scope::extract_scoped_kbs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use sync::SyncDispatchMeta;

pub struct Engine {
    cwd: PathBuf,
    explicit_cwd: bool,
    cache_dir_override: Option<PathBuf>,
    authorizer: Arc<dyn Authorizer>,
    #[cfg(feature = "semantic")]
    embedder: Option<Arc<dyn fes2_index::Embedder>>,
    #[cfg(feature = "semantic")]
    reranker: Option<Arc<dyn fes2_index::Reranker>>,
}

/// Persistent in-process write/sync session keeping `LibraryContext`, `SqliteIndex`, and `Authorizer` warm across calls.
pub struct EngineSession {
    ctx: LibraryContext,
    shared_ctx: Arc<RwLock<Arc<LibraryContext>>>,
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
            explicit_cwd: false,
            cache_dir_override: None,
            authorizer: Arc::new(AllowAllAuthorizer),
            #[cfg(feature = "semantic")]
            embedder: None,
            #[cfg(feature = "semantic")]
            reranker: None,
        }
    }

    pub fn with_explicit_cwd(mut self, explicit: bool) -> Self {
        self.explicit_cwd = explicit;
        self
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

    /// Opens a warm write/sync session and performs one initial synchronization across the library.
    pub fn open_session(&self) -> Result<EngineSession, FesError> {
        let ctx = discover_library_with_explicit_cwd(
            &self.cwd,
            self.cache_dir_override.as_deref(),
            self.explicit_cwd,
        )?;
        self.open_session_with_ctx(ctx)
    }

    /// Opens a standalone session strictly for `self.cwd` without reading `FES2_LIBRARY`,
    /// `FES2_CONFIG`, user config, or ancestor `.fes2-library.toml` manifests.
    pub fn open_standalone_session(&self) -> Result<EngineSession, FesError> {
        let canon = std::fs::canonicalize(&self.cwd).unwrap_or_else(|_| self.cwd.clone());
        let ctx =
            library::discover::load_standalone_kb(&canon, self.cache_dir_override.as_deref())?;
        self.open_session_with_ctx(ctx)
    }

    fn open_session_with_ctx(&self, mut ctx: LibraryContext) -> Result<EngineSession, FesError> {
        let kbs = ctx.kb_names();
        let (index, _) = open_synced(&mut ctx, &kbs, true)?;
        let shared_ctx = Arc::new(RwLock::new(Arc::new(ctx.clone())));
        Ok(EngineSession {
            ctx,
            shared_ctx,
            index,
            authorizer: Arc::clone(&self.authorizer),
            #[cfg(feature = "semantic")]
            embedder: self.embedder.clone(),
            #[cfg(feature = "semantic")]
            reranker: self.reranker.clone(),
        })
    }

    /// Opens a concurrent (`Send + Sync`) read-only session backed by [`SqliteReadPool`].
    pub fn open_read_session(&self) -> Result<EngineReadSession, FesError> {
        let ctx = discover_library_with_explicit_cwd(
            &self.cwd,
            self.cache_dir_override.as_deref(),
            self.explicit_cwd,
        )?;
        let pool = Arc::new(SqliteReadPool::open(&ctx.cache_db_path)?);
        let shared_ctx = Arc::new(RwLock::new(Arc::new(ctx)));
        Ok(EngineReadSession::from_parts(
            shared_ctx,
            pool,
            Arc::clone(&self.authorizer),
            #[cfg(feature = "semantic")]
            self.embedder.clone(),
            #[cfg(feature = "semantic")]
            self.reranker.clone(),
        ))
    }

    /// Returns completion candidates for `kind` strictly scoped by this engine's `Authorizer`.
    pub fn complete_candidates_as(
        &self,
        principal: &Principal,
        kind: CompleteKind,
        query: &CompleteQuery<'_>,
    ) -> Result<Vec<CompleteCandidate>, FesError> {
        complete::complete_candidates_with_authz(self, principal, kind, query)
    }

    /// Single request chokepoint shared across CLI, REST, MCP, and LSP surfaces (ADR-0006 §1).
    pub fn execute(&self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    /// Executes `request` with explicit authenticated or local caller identity (ADR-0009 §1).
    pub fn execute_as(&self, principal: &Principal, request: Request) -> Result<Outcome, FesError> {
        fes2_model::param_bounds::validate_request_params(&request)?;
        match request {
            Request::Init(req) => {
                self.authorize_host_op(principal, "init")?;
                crate::init::exec_init(&req).map(Outcome::Init)
            }
            Request::Feedback(req) => {
                let maybe_ctx = self.authorize_host_op_with_ctx(principal, "feedback")?;
                if let Some(ctx) = maybe_ctx.as_ref() {
                    crate::feedback::reject_feedback_into_read_only_mount(ctx, &req.dir)?;
                }
                crate::feedback::exec_feedback(&req).map(Outcome::Feedback)
            }
            Request::Migrate(req) => {
                self.authorize_host_op(principal, "migrate")?;
                library::cache::with_scoped_cache_dir_override(
                    self.cache_dir_override.as_deref(),
                    || migrate::exec_migrate(&req),
                )
                .map(Outcome::Migrate)
            }
            Request::CacheGc(req) => {
                self.authorize_host_op(principal, "cache_gc")?;
                cache::exec_cache_gc(self.cache_dir_override.as_deref(), &req).map(Outcome::CacheGc)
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
            | Request::Claims(_)
            | Request::Changes(_)
            | Request::MetaStaleDiff(_)
            | Request::MetaIngestProviso(_)
            | Request::MetaInline(_)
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
            | Request::QueueUnpark(_)
            | Request::QueueAbsorb(_)
            | Request::QueueTransition(_)
            | Request::QueuePulse(_)
            | Request::Commit(_)
            | Request::ArtifactAttach(_)
            | Request::ArtifactAttachLayer(_)
            | Request::ArtifactIngestProviso(_)
            | Request::ArtifactVerify(_)
            | Request::ArtifactSlice(_)
            | Request::Sync { .. }
            | Request::Health) => self.execute_in_library(principal, other),
        }
    }

    fn authorize_host_op(&self, principal: &Principal, op: &str) -> Result<(), FesError> {
        let _ = self.authorize_host_op_with_ctx(principal, op)?;
        Ok(())
    }

    fn authorize_host_op_with_ctx(
        &self,
        principal: &Principal,
        op: &str,
    ) -> Result<Option<LibraryContext>, FesError> {
        let maybe_ctx = discover_library_with_explicit_cwd(
            &self.cwd,
            self.cache_dir_override.as_deref(),
            self.explicit_cwd,
        )
        .ok();
        match maybe_ctx.as_ref() {
            Some(ctx) => {
                ScopedLibrary::new(ctx, principal, self.authorizer.as_ref())
                    .require_host_admin(op)?;
            }
            None => {
                authz::require_host_admin_access(self.authorizer.as_ref(), principal, op, None)?
            }
        }
        Ok(maybe_ctx)
    }

    fn execute_in_library(
        &self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let mut ctx = discover_library_with_explicit_cwd(
            &self.cwd,
            self.cache_dir_override.as_deref(),
            self.explicit_cwd,
        )?;
        let with_leases = session::dispatch::request_needs_leases(&request);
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
        let again = repeatable(&request);
        let (index, synced) = open_synced(&mut ctx, &allowed_kbs, with_leases)?;
        let seen = index.file_id();
        match (
            self.dispatch_once(principal, &ctx, index, synced, request),
            again,
        ) {
            (Err(err), Some(request)) => {
                set_aside_or(&ctx, seen, err)?;
                let (index, synced) = open_synced(&mut ctx, &allowed_kbs, with_leases)?;
                self.dispatch_once(principal, &ctx, index, synced, request)
            }
            (Err(err), None) => Err(after_failed_write(&ctx, seen, err)),
            (ok, _) => ok,
        }
    }

    /// Runs `request` on an index already synced, and closes the index.
    fn dispatch_once(
        &self,
        principal: &Principal,
        ctx: &LibraryContext,
        mut index: SqliteIndex,
        synced: SyncBatchResult,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let scoped = ScopedLibrary::new(ctx, principal, self.authorizer.as_ref());
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        changes::record::dispatch_recording_changes(
            ctx,
            &scoped,
            &mut index,
            request,
            &SyncDispatchMeta {
                files_indexed: synced.files_indexed,
                files_removed: synced.files_removed,
                warnings: synced.warnings,
                already_synced: true,
                semantic: &sem,
            },
        )
        .map(|(outcome, _)| outcome)
    }
}

impl EngineSession {
    /// Opens a concurrent (`Send + Sync`) read-only session sharing this session's `LibraryContext`
    /// snapshot and backed by a dedicated [`SqliteReadPool`] against the same WAL database.
    pub fn open_read_session(&self) -> Result<EngineReadSession, FesError> {
        let pool = Arc::new(SqliteReadPool::open(&self.ctx.cache_db_path)?);
        Ok(EngineReadSession::from_parts(
            Arc::clone(&self.shared_ctx),
            pool,
            Arc::clone(&self.authorizer),
            #[cfg(feature = "semantic")]
            self.embedder.clone(),
            #[cfg(feature = "semantic")]
            self.reranker.clone(),
        ))
    }

    pub fn kb_roots(&self) -> Vec<PathBuf> {
        self.ctx
            .handles()
            .map(|h| {
                std::fs::canonicalize(h.root_dir()).unwrap_or_else(|_| h.root_dir().to_path_buf())
            })
            .collect()
    }

    /// Returns `(kb_name, canonical_root_dir)` for every registered KB in the session.
    pub fn kb_root_map(&self) -> Vec<(String, PathBuf)> {
        self.ctx
            .handles()
            .map(|h| {
                let canon = std::fs::canonicalize(h.root_dir())
                    .unwrap_or_else(|_| h.root_dir().to_path_buf());
                (h.name().to_owned(), canon)
            })
            .collect()
    }

    pub fn library_name(&self) -> &str {
        &self.ctx.library_name
    }

    pub fn cache_dir(&self) -> Option<&Path> {
        self.ctx.cache_db_path.parent()
    }

    /// Resolves and containment-checks an entry's `.md` path for interactive editing (`fes edit`).
    pub fn resolve_editable_entry(
        &self,
        principal: &Principal,
        kb: Option<&str>,
        id: &str,
    ) -> Result<EditableEntryInfo, FesError> {
        let scoped = ScopedLibrary::new(&self.ctx, principal, self.authorizer.as_ref());
        edit::resolve_editable_entry_in_session(&scoped, &self.index, kb, id)
    }

    /// Re-validates containment and regular-file (non-symlink) safety for an edited entry path.
    pub fn validate_editable_entry_path(
        &self,
        kb: &str,
        rel_path: &str,
    ) -> Result<PathBuf, FesError> {
        let handle = self.ctx.resolve_kb(Some(kb))?;
        edit::validate_editable_path_for_handle(handle, rel_path)
    }

    /// Looks up the currently indexed entry ID for `(kb, rel_path)` after an incremental sync.
    pub fn indexed_entry_id_for_path(
        &self,
        kb: &str,
        rel_path: &str,
    ) -> Result<Option<String>, FesError> {
        self.index.entry_id_by_rel_path(kb, rel_path)
    }

    pub fn sync_all(&mut self) -> Result<(usize, usize), FesError> {
        let kb_names = self.ctx.kb_names();
        for name in &kb_names {
            self.ctx.refresh_kb_schema(name);
        }
        let res = self.sync_index(&kb_names)?;
        self.publish_ctx_snapshot();
        Ok((res.files_indexed, res.files_removed))
    }

    pub fn sync_all_per_kb(&mut self) -> Result<Vec<KbSyncCounts>, FesError> {
        let kb_names = self.ctx.kb_names();
        for name in &kb_names {
            self.ctx.refresh_kb_schema(name);
        }
        let res = self.sync_index(&kb_names)?;
        self.publish_ctx_snapshot();
        Ok(res.per_kb)
    }

    /// Incrementally synchronizes only the specified `kb_names`, reloading modified `kb.yaml`
    /// schemas and publishing the updated `LibraryContext` snapshot to concurrent readers.
    pub fn sync_kbs_per_kb(&mut self, kb_names: &[String]) -> Result<Vec<KbSyncCounts>, FesError> {
        for name in kb_names {
            self.ctx.refresh_kb_schema(name);
        }
        let res = self.sync_index(kb_names)?;
        self.publish_ctx_snapshot();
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
        let per_kb = self.sync_for_request_per_kb(principal, request)?;
        Ok(per_kb.iter().fold((0, 0), |(indexed, removed), kb| {
            (indexed + kb.files_indexed, removed + kb.files_removed)
        }))
    }

    /// Like [`Self::sync_for_request`], with what changed on disk in each KB, so a caller can
    /// report changes it picked up that no request made.
    pub fn sync_for_request_per_kb(
        &mut self,
        principal: &Principal,
        request: &Request,
    ) -> Result<Vec<KbSyncCounts>, FesError> {
        if matches!(
            request,
            Request::Init(_)
                | Request::Feedback(_)
                | Request::Migrate(_)
                | Request::CacheGc(_)
                | Request::Sync { .. }
        ) {
            return Ok(Vec::new());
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
        let res = self.sync_index(&allowed_kbs)?;
        self.publish_ctx_snapshot();
        Ok(res.per_kb)
    }

    pub fn execute(&mut self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    pub fn execute_as(
        &mut self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        self.execute_as_with_seq(principal, request)
            .map(|(outcome, _)| outcome)
    }

    fn publish_ctx_snapshot(&self) {
        let mut guard = self
            .shared_ctx
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Arc::new(self.ctx.clone());
    }
}
