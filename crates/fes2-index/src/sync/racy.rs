//! Change detection for files written too recently for `(mtime, size)` to be reliable.
//!
//! Filesystem clocks tick coarsely (about 16 ms on Windows, up to 10 ms on Linux, 1 to 2 s on some
//! network and removable volumes). A file indexed within the tick it was written in can be
//! rewritten with the same size and the same timestamp, and a stat comparison then misses the edit
//! for good. Git calls such index entries "racily clean". Sync stores a content hash for them and
//! compares it until a later write transaction finds the timestamp old enough to trust.

use crate::fs_scan::{read_file_nofollow_to_bytes, DiskFileStat};
use crate::sync::entry::sql_err;
use crate::sync::StoredFileStat;
use fes2_model::FesError;
use rusqlite::{params, Transaction};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const NS_PER_SEC: i64 = 1_000_000_000;
/// Longer than one clock tick on filesystems with sub-second timestamps.
const FINE_WINDOW_NS: i64 = NS_PER_SEC / 10;
/// Covers filesystems that store whole seconds (or two-second steps).
const COARSE_WINDOW_NS: i64 = 3 * NS_PER_SEC;
const UNREADABLE: &str = "unreadable";

/// Whether a write happening now could still leave a file with this modification time.
pub(crate) fn is_racy(mtime_ns: i64) -> bool {
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0);
    is_racy_at(mtime_ns, now_ns)
}

fn is_racy_at(mtime_ns: i64, now_ns: i64) -> bool {
    let window = if mtime_ns % NS_PER_SEC == 0 {
        COARSE_WINDOW_NS
    } else {
        FINE_WINDOW_NS
    };
    mtime_ns.saturating_add(window) >= now_ns
}

pub(crate) fn hash_file(path: &Path) -> String {
    read_file_nofollow_to_bytes(path).map_or_else(
        |_| UNREADABLE.to_owned(),
        |raw| fes2_patch::compute_blake3_hex(&raw),
    )
}

/// Compares the content of every racy file whose stat matches. A file that changed gets a stored
/// timestamp no file has, so each later stat comparison in this sync sees it as changed. Returns
/// the unchanged files whose timestamp can now be trusted.
pub(crate) fn recheck_racy_files<'a>(
    stored: &mut BTreeMap<String, StoredFileStat>,
    files: impl Iterator<Item = &'a DiskFileStat>,
) -> Vec<&'a str> {
    let mut settled = Vec::new();
    for f in files {
        let Some(st) = stored.get_mut(&f.rel_path) else {
            continue;
        };
        if st.racy_hash.is_empty() || st.mtime_ns != f.mtime_ns || st.size != f.size {
            continue;
        }
        let same = if f.racy_hash.is_empty() {
            hash_file(&f.abs_path) == st.racy_hash
        } else {
            f.racy_hash == st.racy_hash
        };
        if !same {
            st.mtime_ns = i64::MIN;
        } else if f.racy_hash.is_empty() {
            settled.push(f.rel_path.as_str());
        }
    }
    settled
}

/// Drops the hashes of settled files. Only called inside a write transaction that is needed
/// anyway, so an unchanged KB still syncs without a writer lock.
pub(crate) fn clear_settled_hashes(
    tx: &Transaction<'_>,
    kb: &str,
    settled: &[&str],
) -> Result<(), FesError> {
    for rel_path in settled {
        tx.execute(
            "UPDATE idx_file_stat SET racy_hash = '' WHERE kb = ?1 AND rel_path = ?2",
            params![kb, rel_path],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_depends_on_timestamp_precision() {
        let now = 1_000 * NS_PER_SEC + 500;
        assert!(is_racy_at(now, now));
        assert!(is_racy_at(now - FINE_WINDOW_NS, now));
        assert!(!is_racy_at(now - FINE_WINDOW_NS - 1, now));
        assert!(is_racy_at(998 * NS_PER_SEC, now));
        assert!(!is_racy_at(996 * NS_PER_SEC, now));
        assert!(is_racy_at(now + NS_PER_SEC, now));
    }
}
