//! Watches KB directories for edits made outside the daemon, re-indexes the KBs that changed and
//! broadcasts an `fs.synced` event for each.
//!
//! File events are debounced, and a periodic full sync covers events the OS dropped. Cache files,
//! `.git/` and any path that passes through a symlink are ignored.

use crate::daemon::events::DaemonEvent;
use crate::daemon::watch_leases::{self, is_leases_db_event, Unlogged};
use crate::daemon::DaemonState;
use fes2_engine::{EngineSession, KbSyncCounts};
use notify::event::{CreateKind, ModifyKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default low-frequency reconciliation interval so missed OS watcher events self-heal
/// without burning idle CPU.
pub const DEFAULT_FALLBACK_SYNC_INTERVAL_MS: u64 = 30_000;

const DEFAULT_DEBOUNCE_WINDOW: Duration = Duration::from_millis(80);
const MAX_DEBOUNCE_WAIT: Duration = Duration::from_millis(240);
const SHUTDOWN_POLL_SLICE: Duration = Duration::from_millis(50);
const MAX_DRAIN_PER_TICK: usize = 256;

#[derive(Debug, Clone)]
pub(crate) struct WatchedKbRoot {
    pub kb: String,
    pub canon_root: PathBuf,
}

pub(crate) struct ArmedWatcher {
    watcher: Option<RecommendedWatcher>,
    rx: mpsc::Receiver<notify::Result<Event>>,
    roots: Vec<WatchedKbRoot>,
    leases_dir: Option<PathBuf>,
}

/// Synchronously arms the OS `notify` recursive watcher on all KB root directories (and
/// non-recursively on the shared `leases.db` cache directory when provided) before
/// `start_daemon` returns so external edits and CLI lease mutations are never missed.
pub(crate) fn arm_kb_watcher(
    kb_root_map: &[(String, PathBuf)],
    leases_dir: Option<&Path>,
) -> ArmedWatcher {
    let mut roots: Vec<WatchedKbRoot> = kb_root_map
        .iter()
        .map(|(kb, root)| WatchedKbRoot {
            kb: kb.clone(),
            canon_root: std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()),
        })
        .collect();
    // Match most-specific (longest) root path first if any KB roots share an ancestor.
    roots.sort_by(|a, b| {
        b.canon_root
            .as_os_str()
            .len()
            .cmp(&a.canon_root.as_os_str().len())
            .then_with(|| a.kb.cmp(&b.kb))
    });
    let canon_leases_dir =
        leases_dir.map(|d| std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf()));

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .ok();
    if let Some(w) = watcher.as_mut() {
        for root in &roots {
            let _ = w.watch(&root.canon_root, RecursiveMode::Recursive);
        }
        if let Some(ldir) = canon_leases_dir.as_deref() {
            let _ = w.watch(ldir, RecursiveMode::NonRecursive);
        }
    }
    ArmedWatcher {
        watcher,
        rx,
        roots,
        leases_dir: canon_leases_dir,
    }
}

#[derive(Default)]
struct WatchPending {
    kbs: BTreeSet<String>,
    leases: bool,
    first_at: Option<Instant>,
    deadline: Option<Instant>,
}

impl WatchPending {
    fn is_empty(&self) -> bool {
        self.kbs.is_empty() && !self.leases
    }

    fn arm_debounce(&mut self) {
        let now = Instant::now();
        let first = *self.first_at.get_or_insert(now);
        let max_deadline = first + MAX_DEBOUNCE_WAIT;
        self.deadline = Some((now + DEFAULT_DEBOUNCE_WINDOW).min(max_deadline));
    }

    fn clear(&mut self) {
        self.kbs.clear();
        self.leases = false;
        self.first_at = None;
        self.deadline = None;
    }
}

/// Runs the debounced OS `notify` watch loop with a low-frequency fallback reconciliation sweep,
/// exiting cleanly and dropping the OS watcher when `state.is_shutting_down()` flips.
pub(crate) fn run_watch_loop(
    state: Arc<DaemonState>,
    armed: ArmedWatcher,
    fallback_interval_ms: u64,
) {
    let ArmedWatcher {
        watcher,
        rx,
        roots,
        leases_dir,
    } = armed;
    let effective_fallback_ms = if fallback_interval_ms == 0 {
        DEFAULT_FALLBACK_SYNC_INTERVAL_MS
    } else {
        fallback_interval_ms.max(100)
    };
    let fallback_interval = Duration::from_millis(effective_fallback_ms);
    let mut pending = WatchPending::default();
    let mut next_fallback = Instant::now() + fallback_interval;
    let mut channel_open = true;

    while !state.is_shutting_down() {
        let now = Instant::now();
        let next_wakeup = pending
            .deadline
            .map_or(next_fallback, |d| d.min(next_fallback));
        let wait = next_wakeup
            .saturating_duration_since(now)
            .min(SHUTDOWN_POLL_SLICE);

        if channel_open {
            match rx.recv_timeout(wait) {
                Ok(ev_res) => {
                    ingest_notify_result(ev_res, &roots, leases_dir.as_deref(), &mut pending);
                    for _ in 0..MAX_DRAIN_PER_TICK {
                        match rx.try_recv() {
                            Ok(more) => ingest_notify_result(
                                more,
                                &roots,
                                leases_dir.as_deref(),
                                &mut pending,
                            ),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                channel_open = false;
                                break;
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    channel_open = false;
                }
            }
        } else {
            std::thread::sleep(wait);
        }

        if state.is_shutting_down() {
            break;
        }

        let now = Instant::now();
        if pending.deadline.is_some_and(|d| now >= d) && !pending.is_empty() {
            let kbs: Vec<String> = std::mem::take(&mut pending.kbs).into_iter().collect();
            let check_leases = pending.leases;
            pending.clear();
            if !kbs.is_empty() {
                sync_and_broadcast_kbs(&state, Some(&kbs));
            }
            if check_leases {
                watch_leases::diff_and_broadcast_leases(&state);
            }
        } else if now >= next_fallback {
            next_fallback = now + fallback_interval;
            pending.clear();
            sync_and_broadcast_kbs(&state, None);
            watch_leases::diff_and_broadcast_leases(&state);
        }
    }

    drop(watcher);
}

fn ingest_notify_result(
    ev_res: notify::Result<Event>,
    roots: &[WatchedKbRoot],
    leases_dir: Option<&Path>,
    pending: &mut WatchPending,
) {
    let mut dirty = false;
    match ev_res {
        Ok(event) => {
            if is_leases_db_event(leases_dir, &event) {
                pending.leases = true;
                dirty = true;
            }
            for kb in match_event_to_kbs(roots, &event) {
                pending.kbs.insert(kb);
                dirty = true;
            }
        }
        Err(_) => {
            for r in roots {
                pending.kbs.insert(r.kb.clone());
            }
            pending.leases = leases_dir.is_some();
            dirty = !roots.is_empty() || pending.leases;
        }
    }
    if dirty {
        pending.arm_debounce();
    }
}

fn should_process_event_kind(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(_) => false,
        EventKind::Create(_)
        | EventKind::Modify(_)
        | EventKind::Remove(_)
        | EventKind::Any
        | EventKind::Other => true,
    }
}

fn match_event_to_kbs(roots: &[WatchedKbRoot], event: &Event) -> Vec<String> {
    if !should_process_event_kind(&event.kind) {
        return Vec::new();
    }
    let allow_dir_event = matches!(
        event.kind,
        EventKind::Create(CreateKind::Folder | CreateKind::Any)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
    );
    let mut out = BTreeSet::new();
    for raw_path in &event.paths {
        let Some(root) = find_root_for_path(roots, raw_path) else {
            continue;
        };
        if is_relevant_kb_path(&root.canon_root, raw_path)
            || (allow_dir_event && is_watchable_directory_event(&root.canon_root, raw_path))
        {
            out.insert(root.kb.clone());
        }
    }
    out.into_iter().collect()
}

fn find_root_for_path<'a>(roots: &'a [WatchedKbRoot], path: &Path) -> Option<&'a WatchedKbRoot> {
    roots.iter().find(|r| path.starts_with(&r.canon_root))
}

/// Returns `true` when `event_path` inside `kb_root` is a tracked KB source file
/// (`.md`, `.kb/meta/*.jsonl`, `.kb/artifacts/manifest.jsonl`, or root `kb.yaml`), explicitly
/// ignoring `.kb/cache*`, `.git/`, `.fes2-tmp-*`, and any path traversing or ending at a symlink.
pub fn is_relevant_kb_path(kb_root: &Path, event_path: &Path) -> bool {
    let Some(components) = extract_safe_rel_components(kb_root, event_path) else {
        return false;
    };
    let Some(leaf) = components.last() else {
        return false;
    };

    if components.len() == 1 && leaf == "kb.yaml" {
        return true;
    }

    if components.len() >= 3 && components[0] == ".kb" && components[1] == "meta" {
        return Path::new(leaf)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    }

    if components.len() == 3
        && components[0] == ".kb"
        && components[1] == "artifacts"
        && components[2] == "manifest.jsonl"
    {
        return true;
    }

    if components
        .iter()
        .any(|c| c.starts_with('.') || c.eq_ignore_ascii_case("_templates"))
    {
        return false;
    }

    Path::new(leaf)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

fn is_watchable_directory_event(kb_root: &Path, event_path: &Path) -> bool {
    let Some(components) = extract_safe_rel_components(kb_root, event_path) else {
        return false;
    };
    let Some(leaf) = components.last() else {
        return false;
    };
    if Path::new(leaf).extension().is_some() {
        return false;
    }
    if components[0] == ".kb" {
        return components
            .get(1)
            .is_some_and(|c| c == "meta" || (c == "artifacts" && components.len() == 2));
    }
    !components
        .iter()
        .any(|c| c.starts_with('.') || c.eq_ignore_ascii_case("_templates"))
}

fn extract_safe_rel_components(kb_root: &Path, event_path: &Path) -> Option<Vec<String>> {
    let rel = event_path.strip_prefix(kb_root).ok()?;
    let mut components = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str()?;
                if s == ".git" || s.starts_with(".fes2-tmp-") {
                    return None;
                }
                components.push(s.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if components.is_empty() {
        return None;
    }
    if components[0] == ".kb"
        && components
            .get(1)
            .is_some_and(|c| c.to_ascii_lowercase().starts_with("cache"))
    {
        return None;
    }
    if has_symlink_component(kb_root, &components) {
        return None;
    }
    Some(components)
}

fn has_symlink_component(kb_root: &Path, components: &[String]) -> bool {
    let mut cur = kb_root.to_path_buf();
    for comp in components {
        cur.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return true;
            }
        }
    }
    false
}

/// Maximum number of per-KB `changed_ids`, `removed_ids`, or `changed_paths` entries serialized
/// into a single `fs.synced` SSE frame before capping and setting `"truncated": true`.
pub const MAX_FS_SYNC_DELTA_ITEMS: usize = 500;

/// The `actor` on events for changes the watcher found on disk: an editor, `git`, or an agent
/// writing files directly, rather than a request to this daemon.
pub const EXTERNAL_ACTOR: &str = "external";

fn truncate_delta_list(items: &mut Vec<String>) -> bool {
    if items.len() > MAX_FS_SYNC_DELTA_ITEMS {
        items.truncate(MAX_FS_SYNC_DELTA_ITEMS);
        true
    } else {
        false
    }
}

pub(crate) fn build_fs_synced_payload(mut delta: fes2_engine::KbSyncCounts) -> serde_json::Value {
    let c_trunc = truncate_delta_list(&mut delta.changed_ids);
    let r_trunc = truncate_delta_list(&mut delta.removed_ids);
    let p_trunc = truncate_delta_list(&mut delta.changed_paths);
    let truncated = c_trunc || r_trunc || p_trunc;
    let mut payload = json!({
        "kb": delta.kb,
        "files_indexed": delta.files_indexed,
        "files_removed": delta.files_removed,
        "changed_ids": delta.changed_ids,
        "removed_ids": delta.removed_ids,
        "changed_paths": delta.changed_paths,
    });
    if truncated {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("truncated".to_owned(), json!(true));
        }
    }
    payload
}

fn sync_and_broadcast_kbs(state: &DaemonState, target_kbs: Option<&[String]>) {
    let Ok(mut sess) = state.session.lock() else {
        return;
    };
    watch_leases::diff_and_broadcast_leases_locked(state, &sess, Unlogged::LeaveForWatcher); // older rows first
    let per_kb = match target_kbs {
        Some(kbs) => sess.sync_kbs_per_kb(kbs).ok(),
        None => sess.sync_all_per_kb().ok(),
    };
    if let Some(changes) = per_kb {
        broadcast_external_changes_locked(state, &sess, changes);
    }
}

/// Broadcasts one `fs.synced` event, with actor [`EXTERNAL_ACTOR`] and its change-log `seq`, for
/// each KB in which a sync found changes on disk. Must be called under `state.session` lock so
/// events enter the stream in commit `seq` order.
pub(crate) fn broadcast_external_changes_locked(
    state: &DaemonState,
    session: &EngineSession,
    changes: impl IntoIterator<Item = KbSyncCounts>,
) {
    for delta in changes {
        if delta.files_indexed > 0
            || delta.files_removed > 0
            || !delta.changed_ids.is_empty()
            || !delta.removed_ids.is_empty()
            || !delta.changed_paths.is_empty()
        {
            let kb = delta.kb.clone();
            let span = delta.change_seq_span.or_else(|| {
                session
                    .record_change(&kb, None, None, "fs.synced", EXTERNAL_ACTOR)
                    .ok()
                    .flatten()
                    .map(|s| (s, s))
            });
            let payload = build_fs_synced_payload(delta);
            let mut ev = DaemonEvent::for_kb("fs.synced", kb, payload).with_actor(EXTERNAL_ACTOR);
            if let Some((first, last)) = span {
                ev = ev.with_seq_span(first, last);
            }
            state.broadcast(ev);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_fs_synced_payload, is_relevant_kb_path, is_watchable_directory_event,
        MAX_FS_SYNC_DELTA_ITEMS,
    };
    use fes2_engine::KbSyncCounts;
    use tempfile::TempDir;

    #[test]
    fn fs_synced_payload_caps_large_deltas_and_marks_truncated() {
        let small = build_fs_synced_payload(KbSyncCounts {
            kb: "pub".into(),
            files_indexed: 1,
            files_removed: 0,
            changed_ids: vec!["a".into()],
            removed_ids: Vec::new(),
            changed_paths: vec!["a.md".into()],
            change_seq_span: None,
        });
        assert!(small.get("truncated").is_none());

        let big_ids: Vec<String> = (0..=MAX_FS_SYNC_DELTA_ITEMS + 5)
            .map(|i| format!("id-{i}"))
            .collect();
        let capped = build_fs_synced_payload(KbSyncCounts {
            kb: "pub".into(),
            files_indexed: big_ids.len(),
            files_removed: 0,
            changed_ids: big_ids,
            removed_ids: Vec::new(),
            changed_paths: vec!["kb.yaml".into()],
            change_seq_span: None,
        });
        assert_eq!(capped["truncated"], true);
        assert_eq!(
            capped["changed_ids"].as_array().map(Vec::len),
            Some(MAX_FS_SYNC_DELTA_ITEMS)
        );
    }

    #[test]
    fn filters_relevant_and_ignored_kb_paths() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        assert!(is_relevant_kb_path(root, &root.join("kb.yaml")));
        assert!(is_relevant_kb_path(root, &root.join("notes/a.md")));
        assert!(is_relevant_kb_path(
            root,
            &root.join(".kb/meta/note-1.jsonl")
        ));
        assert!(is_relevant_kb_path(
            root,
            &root.join(".kb/artifacts/manifest.jsonl")
        ));
        assert!(is_watchable_directory_event(
            root,
            &root.join(".kb/artifacts")
        ));
        assert!(!is_watchable_directory_event(
            root,
            &root.join(".kb/artifacts/blobs")
        ));
        assert!(!is_relevant_kb_path(
            root,
            &root.join(".kb/artifacts/blobs/aa/deadbeef")
        ));
        assert!(!is_relevant_kb_path(
            root,
            &root.join(".kb/artifacts/.fes2-tmp-1")
        ));

        assert!(!is_relevant_kb_path(root, &root.join(".git/index")));
        assert!(!is_relevant_kb_path(root, &root.join(".git/notes/a.md")));
        assert!(!is_relevant_kb_path(root, &root.join(".kb/cache/index.db")));
        assert!(!is_relevant_kb_path(
            root,
            &root.join(".kb/cache-wal/foo.md")
        ));
        assert!(!is_relevant_kb_path(
            root,
            &root.join("notes/.fes2-tmp-123.md")
        ));
        assert!(!is_relevant_kb_path(
            root,
            &root.join(".kb/meta/.fes2-tmp-1.jsonl")
        ));
        assert!(!is_relevant_kb_path(root, &root.join("notes/readme.txt")));
        assert!(!is_relevant_kb_path(root, &root.join("_templates/note.md")));
    }

    #[cfg(unix)]
    #[test]
    fn ignores_symlinked_markdown_and_symlinked_dirs() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("kb");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let ext_file = outside.join("secret.md");
        std::fs::write(&ext_file, "# secret\n").unwrap();

        let link_file = root.join("notes/linked.md");
        symlink(&ext_file, &link_file).unwrap();
        assert!(!is_relevant_kb_path(&root, &link_file));

        let link_dir = root.join("linked-dir");
        symlink(&outside, &link_dir).unwrap();
        assert!(!is_relevant_kb_path(&root, &link_dir.join("secret.md")));
    }

    #[test]
    fn dir_create_triggers_sync_for_kb_subdirs_and_ignores_hidden_or_cache_dirs() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("secret");
        std::fs::create_dir_all(&root).unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        let roots = vec![super::WatchedKbRoot {
            kb: "secret".into(),
            canon_root: canon.clone(),
        }];
        let ev_dir = |rel: &str| {
            notify::Event::new(notify::EventKind::Create(notify::event::CreateKind::Folder))
                .add_path(canon.join(rel))
        };
        assert_eq!(
            super::match_event_to_kbs(&roots, &ev_dir("notes")),
            vec!["secret".to_owned()]
        );
        assert!(super::match_event_to_kbs(&roots, &ev_dir(".git/refs")).is_empty());
        assert!(super::match_event_to_kbs(&roots, &ev_dir(".kb/cache")).is_empty());
        assert!(super::match_event_to_kbs(&roots, &ev_dir("_templates")).is_empty());
    }
}
