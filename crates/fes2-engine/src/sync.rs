//! `fes sync`: brings the SQLite index up to date with the files on disk.

use crate::authz::ScopedLibrary;
use crate::library::cache::sync_specific_kbs;
use crate::library::LibraryContext;
use fes2_index::{SemanticQueryContext, SqliteIndex};
#[cfg(feature = "semantic")]
use fes2_model::FesError;
#[cfg(not(feature = "semantic"))]
use fes2_model::{ErrorCode, FesError};
use fes2_model::{Outcome, SyncOutcome};

pub(crate) struct SyncDispatchMeta<'a> {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub warnings: Vec<String>,
    pub already_synced: bool,
    pub semantic: &'a SemanticQueryContext<'a>,
}

pub(crate) fn exec_sync(
    ctx: &LibraryContext,
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    kb: Option<String>,
    embed: bool,
    meta: &SyncDispatchMeta<'_>,
) -> Result<Outcome, FesError> {
    if let Some(name) = &kb {
        scoped.resolve_kb_for(Some(name), fes2_model::Capability::Read)?;
    }
    let (idx_n, rem_n, warnings, kbs_synced) = if meta.already_synced {
        let synced = kb.map_or_else(|| scoped.read_scope().kbs(), |k| vec![k]);
        (
            meta.files_indexed,
            meta.files_removed,
            meta.warnings.clone(),
            synced,
        )
    } else {
        let mut cloned_ctx = ctx.clone();
        let target_kbs = kb
            .as_ref()
            .map_or_else(|| scoped.read_scope().kbs(), |name| vec![name.clone()]);
        let res = sync_specific_kbs(&mut cloned_ctx, index, &target_kbs)?;
        (
            res.files_indexed,
            res.files_removed,
            res.warnings,
            target_kbs,
        )
    };
    let vec_stats = if embed {
        run_sync_embeddings(index, &kbs_synced, meta.semantic)?
    } else {
        fes2_index::VecSyncStats::default()
    };
    Ok(Outcome::Sync(SyncOutcome {
        library: scoped.library_name().to_owned(),
        kbs_synced,
        files_indexed: idx_n,
        files_removed: rem_n,
        entries_embedded: vec_stats.entries_embedded,
        chunks_embedded: vec_stats.chunks_embedded,
        chunks_skipped: vec_stats.chunks_skipped,
        chunks_pruned: vec_stats.chunks_pruned,
        warnings,
    }))
}

fn run_sync_embeddings(
    index: &mut SqliteIndex,
    kbs_synced: &[String],
    semantic: &SemanticQueryContext<'_>,
) -> Result<fes2_index::VecSyncStats, FesError> {
    #[cfg(not(feature = "semantic"))]
    {
        let _ = (index, kbs_synced, semantic);
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            "embedding generation (`sync --embed`) requires the `semantic` Cargo feature",
        )
        .with_suggestion(
            "Rebuild with default Cargo features (`semantic`) enabled, or run `fes sync` without `--embed`.",
        ))
    }
    #[cfg(feature = "semantic")]
    {
        let owned_emb;
        let embedder: &dyn fes2_index::Embedder = match semantic.embedder {
            Some(e) => e,
            None => {
                owned_emb = fes2_index::default_embedder();
                owned_emb.as_ref()
            }
        };
        fes2_index::sync_kb_embeddings(index, kbs_synced, embedder)
    }
}
