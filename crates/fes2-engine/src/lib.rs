//! Single application facade enforcing `KbHandle` library containment, per-KB write locks,
//! whole-file `blake3` CAS, truth-functional epistemic queries, and persona projections.

mod fs_lock;
mod library;
mod ops_commit;
mod ops_lint;
mod ops_meta;
mod ops_orient;
mod ops_queue;
mod ops_read;
mod ops_write;
mod validate;

pub use library::{discover_library, KbHandle, LibraryContext};

use fes2_index::SqliteIndex;
use fes2_model::{split_entry_ref, FesError, Outcome, Principal, Request, SyncOutcome};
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
        self.execute_as(&Principal::local_default(), request)
    }

    /// Executes `request` with explicit authenticated or local caller identity (ADR-0009 §1).
    pub fn execute_as(&self, principal: &Principal, request: Request) -> Result<Outcome, FesError> {
        match request {
            Request::Init(req) => fs_lock::exec_init(&req).map(Outcome::Init),
            Request::Feedback(req) => fs_lock::exec_feedback(&req).map(Outcome::Feedback),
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
            | Request::QueueClaim(_)
            | Request::QueueHeartbeat(_)
            | Request::QueueRelease(_)
            | Request::QueueTransition(_)
            | Request::QueuePulse(_)
            | Request::Commit(_)
            | Request::Sync { .. }
            | Request::Health) => self.execute_in_library(principal, other),
        }
    }

    fn execute_in_library(
        &self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let ctx = discover_library(&self.cwd, self.cache_dir_override.as_deref())?;
        let mut index = SqliteIndex::open(&ctx.cache_db_path)?;
        let scoped = extract_scoped_kbs(&request);
        let (files_indexed, files_removed) = if let Some(kbs) = &scoped {
            sync_specific_kbs(&ctx, &mut index, kbs)?
        } else {
            sync_all_kbs(&ctx, &mut index)?
        };
        dispatch_with_index(
            &ctx,
            &mut index,
            principal,
            request,
            files_indexed,
            files_removed,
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
        sync_all_kbs(&self.ctx, &mut self.index)
    }

    pub fn sync_for_request(&mut self, request: &Request) -> Result<(usize, usize), FesError> {
        if matches!(
            request,
            Request::Init(_) | Request::Feedback(_) | Request::Sync { .. }
        ) {
            return Ok((0, 0));
        }
        if let Some(kbs) = extract_scoped_kbs(request) {
            sync_specific_kbs(&self.ctx, &mut self.index, &kbs)
        } else {
            sync_all_kbs(&self.ctx, &mut self.index)
        }
    }

    pub fn execute(&mut self, request: Request) -> Result<Outcome, FesError> {
        self.execute_as(&Principal::local_default(), request)
    }

    pub fn execute_as(
        &mut self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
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
            | Request::QueueClaim(_)
            | Request::QueueHeartbeat(_)
            | Request::QueueRelease(_)
            | Request::QueueTransition(_)
            | Request::QueuePulse(_)
            | Request::Commit(_)
            | Request::Health) => {
                dispatch_with_index(&self.ctx, &mut self.index, principal, other, 0, 0)
            }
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
        Request::Create(c) => c.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Patch(p) => single(&p.kb, &p.id),
        Request::Move(m) => single(&m.kb, &m.id),
        Request::Delete(d) => single(&d.kb, &d.id),
        Request::MetaAppend(m) => single(&m.kb, &m.id),
        Request::MetaResolve(m) => single(&m.kb, &m.id),
        Request::MetaList(m) => single(&m.kb, &m.id),
        Request::Orient(o) if o.profile.is_none() => o.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Schema(s) => s.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueBoard(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueReady(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::QueueClaim(q) => single(&q.kb, &q.id),
        Request::QueueHeartbeat(q) => single(&q.kb, &q.id),
        Request::QueueRelease(q) => single(&q.kb, &q.id),
        Request::QueueTransition(q) => single(&q.kb, &q.id),
        Request::QueuePulse(q) => q.kb.as_ref().map(|k| vec![k.clone()]),
        Request::Commit(c) => {
            if let Some(kb) = &c.kb {
                Some(vec![kb.clone()])
            } else {
                let mut kbs = BTreeSet::new();
                for id in &c.ids {
                    kbs.insert(scope_from_kb_or_id(&c.kb, id)?);
                }
                Some(kbs.into_iter().collect())
            }
        }
        Request::Query(_)
        | Request::GetMany(_)
        | Request::Neighbors(_)
        | Request::Lint(_)
        | Request::Orient(_)
        | Request::Init(_)
        | Request::Feedback(_)
        | Request::Health => None,
    }
}

fn dispatch_with_index(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    principal: &Principal,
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
            ops_orient::exec_orient(ctx, index, &req).map(|o| Outcome::Orient(Box::new(o)))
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
            ops_meta::exec_meta_append(ctx, index, principal, &req).map(Outcome::Meta)
        }
        Request::MetaResolve(req) => {
            ops_meta::exec_meta_resolve(ctx, index, principal, &req).map(Outcome::Meta)
        }
        Request::MetaList(req) => ops_read::exec_meta_list(ctx, index, &req).map(Outcome::Meta),
        Request::Neighbors(req) => {
            ops_read::exec_neighbors(ctx, index, &req).map(Outcome::Neighbors)
        }
        Request::Schema(req) => ops_orient::exec_schema(ctx, &req).map(Outcome::Schema),
        Request::Lint(req) => ops_lint::exec_lint(ctx, index, &req).map(Outcome::Lint),
        Request::QueueBoard(req) => {
            ops_queue::exec_queue_board(ctx, index, &req).map(Outcome::QueueBoard)
        }
        Request::QueueReady(req) => {
            ops_queue::exec_queue_ready(ctx, index, &req).map(Outcome::QueueReady)
        }
        Request::QueueClaim(req) => {
            ops_queue::exec_queue_claim(ctx, index, principal, &req).map(Outcome::Lease)
        }
        Request::QueueHeartbeat(req) => {
            ops_queue::exec_queue_heartbeat(ctx, index, principal, &req).map(Outcome::Lease)
        }
        Request::QueueRelease(req) => {
            ops_queue::exec_queue_release(ctx, index, &req).map(Outcome::Lease)
        }
        Request::QueueTransition(req) => {
            ops_queue::exec_queue_transition(ctx, index, &req).map(Outcome::Lease)
        }
        Request::QueuePulse(req) => {
            ops_queue::exec_queue_pulse(ctx, index, &req).map(Outcome::QueuePulse)
        }
        Request::Commit(req) => ops_commit::exec_commit(ctx, index, &req).map(Outcome::Commit),
        Request::Init(req) => fs_lock::exec_init(&req).map(Outcome::Init),
        Request::Feedback(req) => fs_lock::exec_feedback(&req).map(Outcome::Feedback),
    }
}

#[cfg(test)]
mod tests {
    use super::Engine;
    use fes2_model::{
        CreateRequest, ErrorCode, InitRequest, InitTemplate, LintRequest, MoveRequest, Outcome,
        Request,
    };
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn move_rejects_absolute_parent_and_symlink_escapes_and_enforced_paths() {
        let tmp = TempDir::new().unwrap();
        let kb_dir = tmp.path().join("sec-kb");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
        engine
            .execute(Request::Init(InitRequest {
                dir: kb_dir.clone(),
                name: Some("sec".into()),
                template: InitTemplate::Software,
            }))
            .unwrap();
        engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "adr".into(),
                id: None,
                title: "Safe Move Test".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::from([("date".into(), serde_json::json!("2026-12-16"))]),
                body: "Body.".into(),
                dry_run: false,
            }))
            .unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, kb_dir.join("escape-link")).unwrap();

        for bad_dest in [
            "/tmp/escape.md",
            "../outside/escape.md",
            "escape-link/evil.md",
        ] {
            let err = engine
                .execute(Request::Move(MoveRequest {
                    kb: None,
                    id: "adr-0001".into(),
                    new_rel_path: bad_dest.into(),
                }))
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument, "dest: {bad_dest}");
        }

        // ADR enforce_path=true rejects moving outside adrs/
        let schema_err = engine
            .execute(Request::Move(MoveRequest {
                kb: None,
                id: "adr-0001".into(),
                new_rel_path: "notes/adr-0001.md".into(),
            }))
            .unwrap_err();
        assert_eq!(schema_err.code, ErrorCode::SchemaMismatch);
    }

    #[test]
    fn lint_surfaces_corrupt_yaml_duplicate_ids_and_orphan_meta() {
        let tmp = TempDir::new().unwrap();
        let kb_dir = tmp.path().join("hygiene-kb");
        let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
        engine
            .execute(Request::Init(InitRequest {
                dir: kb_dir.clone(),
                name: Some("hygiene".into()),
                template: InitTemplate::Notes,
            }))
            .unwrap();

        std::fs::create_dir_all(kb_dir.join("notes")).unwrap();
        std::fs::write(
            kb_dir.join("notes/broken.md"),
            "---\nid: [unclosed\n---\nBroken.\n",
        )
        .unwrap();
        std::fs::write(
            kb_dir.join("notes/dup-a.md"),
            "---\nid: dup-id\ntitle: A\ntype: note\n---\nFirst.\n",
        )
        .unwrap();
        std::fs::write(
            kb_dir.join("notes/dup-b.md"),
            "---\nid: dup-id\ntitle: B\ntype: note\n---\nSecond.\n",
        )
        .unwrap();
        std::fs::write(kb_dir.join(".kb/meta/missing-entry.jsonl"), "").unwrap();

        let Outcome::Lint(lint) = engine
            .execute(Request::Lint(LintRequest { kb: None }))
            .unwrap()
        else {
            panic!("expected Lint");
        };
        assert!(lint.findings.iter().any(|f| f.rule == "frontmatter_syntax"));
        assert!(lint.findings.iter().any(|f| f.rule == "duplicate_id"));
        assert!(lint.findings.iter().any(|f| f.rule == "orphan_meta"));
    }

    #[test]
    fn init_canonicalizes_dot_dir_create_rejects_dup_id_and_dry_run_keeps_contested_precedence() {
        let tmp = TempDir::new().unwrap();
        let kb_dir = tmp.path().join("My Notes");
        std::fs::create_dir_all(&kb_dir).unwrap();
        let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

        // 1. Passing `kb_dir/.` infers `"my-notes"`, not `"kb"`
        let Outcome::Init(init) = engine
            .execute(Request::Init(InitRequest {
                dir: kb_dir.join("."),
                name: None,
                template: InitTemplate::Notes,
            }))
            .unwrap()
        else {
            panic!("expected Init");
        };
        assert_eq!(init.kb, "my-notes");

        // 2. Existing entry at a non-default path still blocks duplicate ID on `create`
        std::fs::create_dir_all(kb_dir.join("custom")).unwrap();
        std::fs::write(
            kb_dir.join("custom/alt-claim.md"),
            "---\nid: claim-1\ntitle: Alt\ntype: claim\nstatus: hypothesis\n---\n\nValue is 10. ^b1\n",
        )
        .unwrap();
        let dup_err = engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "claim".into(),
                id: Some("claim-1".into()),
                title: "Duplicate".into(),
                summary: None,
                tags: Vec::new(),
                fields: BTreeMap::new(),
                body: "Dup.".into(),
                dry_run: false,
            }))
            .unwrap_err();
        assert_eq!(dup_err.code, ErrorCode::DuplicateId);

        // 3. Verify ^b1, add Challenge (Contested), then dry-run edit breaking ^b1 -> stays Contested!
        engine
            .execute(Request::MetaAppend(fes2_model::MetaAppendRequest {
                kb: None,
                id: "claim-1".into(),
                author: "tester".into(),
                kind: fes2_model::MetaKind::Verification,
                target: "^b1".into(),
                quote: None,
                source_ref: Some("primary-1".into()),
                scope: None,
                verdict: Some("verified".into()),
                resolved: false,
                data: BTreeMap::new(),
                note: "Verified".into(),
            }))
            .unwrap();
        engine
            .execute(Request::MetaAppend(fes2_model::MetaAppendRequest {
                kb: None,
                id: "claim-1".into(),
                author: "challenger".into(),
                kind: fes2_model::MetaKind::Challenge,
                target: "^b1".into(),
                quote: None,
                source_ref: Some("counter-1".into()),
                scope: None,
                verdict: Some("contested".into()),
                resolved: false,
                data: BTreeMap::new(),
                note: "Disputed".into(),
            }))
            .unwrap();
        let Outcome::Write(dry) = engine
            .execute(Request::Patch(fes2_model::PatchRequest {
                kb: None,
                id: "claim-1".into(),
                expect_hash: None,
                reason: None,
                ops: vec![fes2_model::PatchOp::ReplaceBlock {
                    block_id: "b1".into(),
                    content: "Value is 99.".into(),
                }],
                dry_run: true,
            }))
            .unwrap()
        else {
            panic!("expected Write");
        };
        assert_eq!(dry.epistemic_state, fes2_model::EpistemicState::Contested);
    }
}
