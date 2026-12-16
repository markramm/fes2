//! Single application facade enforcing `KbHandle` library containment, per-KB write locks,
//! whole-file `blake3` CAS, truth-functional epistemic queries, and persona projections.

mod library;
mod ops_orient_lint;
mod ops_read;
mod ops_write;
mod validate;

pub use library::{discover_library, KbHandle, LibraryContext};

use fes2_index::SqliteIndex;
use fes2_model::{FesError, Outcome, Request, SyncOutcome};
use library::sync_all_kbs;
use std::path::{Path, PathBuf};

pub struct Engine {
    cwd: PathBuf,
    cache_dir_override: Option<PathBuf>,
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

    /// Single request chokepoint shared across CLI, REST, MCP, and LSP surfaces (ADR-0006 §1).
    pub fn execute(&self, request: Request) -> Result<Outcome, FesError> {
        match request {
            Request::Init(req) => ops_write::exec_init(&req).map(Outcome::Init),
            Request::Feedback(req) => ops_write::exec_feedback(&req).map(Outcome::Feedback),
            other => self.execute_in_library(other),
        }
    }

    fn execute_in_library(&self, request: Request) -> Result<Outcome, FesError> {
        let ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        let (files_indexed, files_removed) = sync_all_kbs(&ctx, &mut index)?;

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
            Request::Health => ops_read::exec_health(&ctx, &index).map(Outcome::Health),
            Request::Orient(req) => ops_orient_lint::exec_orient(&ctx, &index, &req)
                .map(|o| Outcome::Orient(Box::new(o))),
            Request::Query(req) => {
                ops_read::exec_query(&ctx, &index, &req).map(|q| Outcome::Query(Box::new(q)))
            }
            Request::Get(req) => {
                ops_read::exec_get(&ctx, &index, &req).map(|e| Outcome::Entry(Box::new(e)))
            }
            Request::GetMany(reqs) => {
                ops_read::exec_get_many(&ctx, &index, &reqs).map(Outcome::Entries)
            }
            Request::Section(req) => {
                ops_read::exec_section(&ctx, &index, &req).map(Outcome::Section)
            }
            Request::Create(req) => {
                ops_write::exec_create(&ctx, &mut index, &req).map(Outcome::Write)
            }
            Request::Patch(req) => {
                ops_write::exec_patch(&ctx, &mut index, &req).map(Outcome::Write)
            }
            Request::Move(req) => ops_write::exec_move(&ctx, &mut index, &req).map(Outcome::Write),
            Request::Delete(req) => {
                ops_write::exec_delete(&ctx, &mut index, &req).map(Outcome::Write)
            }
            Request::MetaAppend(req) => {
                ops_write::exec_meta_append(&ctx, &mut index, &req).map(Outcome::Meta)
            }
            Request::MetaList(req) => {
                ops_read::exec_meta_list(&ctx, &index, &req).map(Outcome::Meta)
            }
            Request::Neighbors(req) => {
                ops_read::exec_neighbors(&ctx, &index, &req).map(Outcome::Neighbors)
            }
            Request::Lint(req) => ops_orient_lint::exec_lint(&ctx, &index, &req).map(Outcome::Lint),
            Request::Init(req) => ops_write::exec_init(&req).map(Outcome::Init),
            Request::Feedback(req) => ops_write::exec_feedback(&req).map(Outcome::Feedback),
        }
    }
}
