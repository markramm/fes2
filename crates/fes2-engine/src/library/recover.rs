//! Rebuilds a damaged index database: moves it aside, builds a new one from the files, and warns.
//!
//! A read or a sync that failed on the damage runs again. A write does not, because it may have
//! reached the files before it failed.

use crate::library::cache::{sync_specific_kbs, SyncBatchResult};
use crate::library::LibraryContext;
use crate::session::dispatch::is_read_only_request;
use crate::{EngineReadSession, EngineSession};
use fes2_index::{index_file_id, set_aside_damaged_index, IndexFileId, MovedIndex, SqliteIndex};
use fes2_model::{ErrorCode, FesError, Request};
use std::io::Write;
use std::path::Path;

/// Opens the library's index and syncs `kbs` into it, rebuilding it first if it is damaged.
pub(crate) fn open_synced(
    ctx: &mut LibraryContext,
    kbs: &[String],
    with_leases: bool,
) -> Result<(SqliteIndex, SyncBatchResult), FesError> {
    let seen = index_file_id(&ctx.cache_db_path);
    match try_open_synced(ctx, kbs, with_leases) {
        Ok(opened) => Ok(opened),
        Err(err) => {
            set_aside_or(ctx, seen, err)?;
            try_open_synced(ctx, kbs, with_leases)
        }
    }
}

fn try_open_synced(
    ctx: &mut LibraryContext,
    kbs: &[String],
    with_leases: bool,
) -> Result<(SqliteIndex, SyncBatchResult), FesError> {
    let mut index = if with_leases {
        SqliteIndex::open(&ctx.cache_db_path)?
    } else {
        SqliteIndex::open_without_leases(&ctx.cache_db_path)?
    };
    let synced = sync_specific_kbs(ctx, &mut index, kbs)?;
    Ok((index, synced))
}

/// Returns `Ok` when opening the index again can help: `err` came from a damaged index, which is
/// now moved aside, or the index is no longer the file `seen`. Otherwise returns `err`.
pub(crate) fn set_aside_or(
    ctx: &LibraryContext,
    seen: Option<IndexFileId>,
    err: FesError,
) -> Result<(), FesError> {
    if err.code != ErrorCode::IndexError {
        return Err(err);
    }
    match set_aside_damaged_index(&ctx.cache_db_path) {
        Ok(Some(moved)) => {
            warn_moved(ctx, &moved);
            Ok(())
        }
        // Windows has no file identity to compare, and trying a read once more does no harm.
        Ok(None) if cfg!(windows) || index_file_id(&ctx.cache_db_path) != seen => Ok(()),
        Ok(None) => Err(err),
        Err(move_err) => Err(err.with_suggestion(format!(
            "The index database is damaged and could not be moved aside ({}). Stop other processes that use it, such as `fes serve` or `fes mcp`, and run the command again.",
            move_err.message
        ))),
    }
}

/// Moves a damaged index aside after the write that hit it failed with `err`, and says in the
/// error what to check, since the write is not run again.
pub(crate) fn after_failed_write(ctx: &LibraryContext, err: FesError) -> FesError {
    if err.code != ErrorCode::IndexError {
        return err;
    }
    let Ok(Some(moved)) = set_aside_damaged_index(&ctx.cache_db_path) else {
        return err;
    };
    warn_moved(ctx, &moved);
    err.with_suggestion(
        "The index database was damaged and has been moved aside; the next command rebuilds it. Check whether this write reached the files (for example with `fes get <id>`) before you run it again.",
    )
}

/// The request to run again if the index proves damaged, or `None` for a write.
pub(crate) fn repeatable(request: &Request) -> Option<Request> {
    (is_read_only_request(request) || matches!(request, Request::Sync { .. }))
        .then(|| request.clone())
}

fn warn_moved(ctx: &LibraryContext, moved: &MovedIndex) {
    let text = moved_warning(ctx, moved);
    let _ = writeln!(std::io::stderr().lock(), "warning: {text}");
}

fn moved_warning(ctx: &LibraryContext, moved: &MovedIndex) -> String {
    let mut text = format!(
        "the index database '{}' was damaged. It was moved to '{}', and a new one is built from the files.",
        printable(&ctx.cache_db_path),
        printable(&moved.moved_to)
    );
    if moved.had_change_log != Some(false) {
        text.push_str(" The change log cannot be rebuilt: `fes changes` starts again from here.");
    }
    match moved.had_embeddings {
        Some(true) => text.push_str(
            " Embeddings for semantic search are lost too: `fes sync --embed` makes them again.",
        ),
        None => text.push_str(
            " If it held embeddings for semantic search, `fes sync --embed` makes them again.",
        ),
        Some(false) => {}
    }
    let unreadable: Vec<&str> = ctx.unreadable_kbs().iter().map(|u| u.kb.as_str()).collect();
    if !unreadable.is_empty() {
        text.push_str(&format!(
            " What it held of KBs that cannot be read now ({}) is missing until they can be.",
            unreadable.join(", ")
        ));
    }
    text.push_str(" Delete the moved file when you no longer need it.");
    text
}

fn printable(path: &Path) -> String {
    path.display()
        .to_string()
        .replace(|c: char| c.is_control(), "?")
}

impl EngineSession {
    /// Syncs `kbs`, or every KB into a new index if this one is damaged or was replaced.
    pub(crate) fn sync_index(&mut self, kbs: &[String]) -> Result<SyncBatchResult, FesError> {
        if self.index.is_replaced(&self.ctx.cache_db_path) {
            return self.reopen_index();
        }
        match sync_specific_kbs(&mut self.ctx, &mut self.index, kbs) {
            Ok(synced) => Ok(synced),
            Err(err) => {
                set_aside_or(&self.ctx, self.index.file_id(), err)?;
                self.reopen_index()
            }
        }
    }

    pub(crate) fn reopen_index(&mut self) -> Result<SyncBatchResult, FesError> {
        let kbs = self.ctx.kb_names();
        let (index, synced) = open_synced(&mut self.ctx, &kbs, true)?;
        self.index = index;
        Ok(synced)
    }
}

impl EngineReadSession {
    /// Runs `read` on a pooled connection, and once more if the index proves damaged.
    pub(crate) fn read_index<T>(
        &self,
        ctx: &LibraryContext,
        read: impl Fn(&SqliteIndex) -> Result<T, FesError>,
    ) -> Result<T, FesError> {
        self.follow_index(ctx)?;
        let seen = index_file_id(&ctx.cache_db_path);
        self.read_pool.with_reader(&read).or_else(|err| {
            set_aside_or(ctx, seen, err)?;
            self.follow_index(ctx)?;
            self.read_pool.with_reader(&read)
        })
    }

    /// Syncs every KB into the index if it is a new file, so that no read finds it half empty.
    fn follow_index(&self, ctx: &LibraryContext) -> Result<(), FesError> {
        self.read_pool.follow_replaced_file(|| {
            let mut own = ctx.clone();
            let kbs = own.kb_names();
            open_synced(&mut own, &kbs, false).map(|_| ())
        })
    }
}
