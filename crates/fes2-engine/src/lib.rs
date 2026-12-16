//! Single application facade enforcing `KbHandle` library containment, per-KB write locks,
//! whole-file `blake3` CAS, truth-functional epistemic queries, and persona projections.

mod fs_lock;
mod library;
mod ops_orient_lint;
mod ops_read;
mod ops_write;
mod validate;

pub use library::{discover_library, KbHandle, LibraryContext};

use fes2_index::SqliteIndex;
use fes2_model::{split_entry_ref, FesError, Outcome, Request, SyncOutcome};
use library::{sync_all_kbs, sync_specific_kbs};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct Engine {
    cwd: PathBuf,
    cache_dir_override: Option<PathBuf>,
}

/// Persistent in-process session keeping `LibraryContext` and `SqliteIndex` warm across `fes batch` calls.
pub struct EngineSession {
    ctx: LibraryContext,
    index: SqliteIndex,
}

impl Engine {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            cache_dir_override: None,
        }
    }

    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir_override = Some(dir.into());
        self
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Opens a warm session and performs one initial synchronization across the library.
    pub fn open_session(&self) -> Result<EngineSession, FesError> {
        let ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        sync_all_kbs(&ctx, &mut index)?;
        Ok(EngineSession { ctx, index })
    }

    /// Single request chokepoint shared across CLI, REST, MCP, and LSP surfaces (ADR-0006 §1).
    pub fn execute(&self, request: Request) -> Result<Outcome, FesError> {
        match request {
            Request::Init(req) => fs_lock::exec_init(&req).map(Outcome::Init),
            Request::Feedback(req) => fs_lock::exec_feedback(&req).map(Outcome::Feedback),
            other => self.execute_in_library(other),
        }
    }

    fn execute_in_library(&self, request: Request) -> Result<Outcome, FesError> {
        let ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        let scoped = extract_scoped_kbs(&request);
        let (files_indexed, files_removed) = if let Some(kbs) = &scoped {
            sync_specific_kbs(&ctx, &mut index, kbs)?
        } else {
            sync_all_kbs(&ctx, &mut index)?
        };
        dispatch_with_index(&ctx, &mut index, request, files_indexed, files_removed)
    }
}

impl EngineSession {
    pub fn execute(&mut self, request: Request) -> Result<Outcome, FesError> {
        match request {
            Request::Init(req) => fs_lock::exec_init(&req).map(Outcome::Init),
            Request::Feedback(req) => fs_lock::exec_feedback(&req).map(Outcome::Feedback),
            Request::Sync { kb } => {
                if let Some(name) = &kb {
                    self.ctx.resolve_kb(Some(name))?;
                }
                let (files_indexed, files_removed) = if let Some(name) = &kb {
                    sync_specific_kbs(&self.ctx, &mut self.index, std::slice::from_ref(name))?
                } else {
                    sync_all_kbs(&self.ctx, &mut self.index)?
                };
                Ok(Outcome::Sync(SyncOutcome {
                    library: self.ctx.library_name.clone(),
                    kbs_synced: kb.map_or_else(|| self.ctx.kb_names(), |k| vec![k]),
                    files_indexed,
                    files_removed,
                }))
            }
            other => dispatch_with_index(&self.ctx, &mut self.index, other, 0, 0),
        }
    }
}

fn scope_from_kb_or_id(kb: &Option<String>, raw_id: &str) -> Option<String> {
    let (prefix, _) = split_entry_ref(raw_id);
    prefix.map(str::to_owned).or_else(|| kb.clone())
}

fn extract_scoped_kbs(req: &Request) -> Option<Vec<String>> {
    let single = |kb: &Option<String>, id: &str| scope_from_kb_or_id(kb, id).map(|k| vec![k]);
    match req {
        Request::Sync { kb } => kb.as_ref().map(|k| vec![k.clone()]),
        Request::Query(q) if !q.kbs.is_empty() => Some(q.kbs.clone()),
        Request::Get(g) => single(&g.kb, &g.id),
        Request::GetMany(reqs) if !reqs.is_empty() => {
            let mut kbs = BTreeSet::new();
            for item in reqs {
                kbs.insert(scope_from_kb_or_id(&item.kb, &item.id)?);
            }
            Some(kbs.into_iter().collect())
        }
        Request::Section(s) => single(&s.kb, &s.id),
        Request::Neighbors(n) => single(&n.kb, &n.id),
        Request::Create(c) => c.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Patch(p) => single(&p.kb, &p.id),
        Request::Move(m) => single(&m.kb, &m.id),
        Request::Delete(d) => single(&d.kb, &d.id),
        Request::MetaAppend(m) => single(&m.kb, &m.id),
        Request::MetaList(m) => single(&m.kb, &m.id),
        Request::Orient(o) if o.profile.is_none() => o.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Lint(l) => l.kb.as_ref().map(|k| vec![k.clone()]),
        _ => None,
    }
}

fn dispatch_with_index(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    request: Request,
    files_indexed: usize,
    files_removed: usize,
) -> Result<Outcome, FesError> {
    match request {
        Request::Sync { kb } => {
            if let Some(name) = &kb {
                ctx.resolve_kb(Some(name))?;
            }
            Ok(Outcome::Sync(SyncOutcome {
                library: ctx.library_name.clone(),
                kbs_synced: kb.map_or_else(|| ctx.kb_names(), |k| vec![k]),
                files_indexed,
                files_removed,
            }))
        }
        Request::Health => ops_read::exec_health(ctx, index).map(Outcome::Health),
        Request::Orient(req) => {
            ops_orient_lint::exec_orient(ctx, index, &req).map(|o| Outcome::Orient(Box::new(o)))
        }
        Request::Query(req) => {
            ops_read::exec_query(ctx, index, &req).map(|q| Outcome::Query(Box::new(q)))
        }
        Request::Get(req) => {
            ops_read::exec_get(ctx, index, &req).map(|e| Outcome::Entry(Box::new(e)))
        }
        Request::GetMany(reqs) => ops_read::exec_get_many(ctx, index, &reqs).map(Outcome::Entries),
        Request::Section(req) => ops_read::exec_section(ctx, index, &req).map(Outcome::Section),
        Request::Create(req) => ops_write::exec_create(ctx, index, &req).map(Outcome::Write),
        Request::Patch(req) => ops_write::exec_patch(ctx, index, &req).map(Outcome::Write),
        Request::Move(req) => ops_write::exec_move(ctx, index, &req).map(Outcome::Write),
        Request::Delete(req) => ops_write::exec_delete(ctx, index, &req).map(Outcome::Write),
        Request::MetaAppend(req) => {
            ops_write::exec_meta_append(ctx, index, &req).map(Outcome::Meta)
        }
        Request::MetaList(req) => ops_read::exec_meta_list(ctx, index, &req).map(Outcome::Meta),
        Request::Neighbors(req) => {
            ops_read::exec_neighbors(ctx, index, &req).map(Outcome::Neighbors)
        }
        Request::Lint(req) => ops_orient_lint::exec_lint(ctx, index, &req).map(Outcome::Lint),
        Request::Init(req) => fs_lock::exec_init(&req).map(Outcome::Init),
        Request::Feedback(req) => fs_lock::exec_feedback(&req).map(Outcome::Feedback),
    }
}
