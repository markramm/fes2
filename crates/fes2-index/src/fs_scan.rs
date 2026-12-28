//! Finds a KB's files on disk for sync: entry Markdown files, `.kb/meta/` ledgers and the artifact
//! manifest, each with its size and modification time.
//!
//! Symlinks, dot-files and ignored paths are skipped. `canonical_index_dump` prints the index
//! tables in a fixed order, so that tests can compare two indexes as text.

use crate::schema::sql::SqliteIndex;
pub(crate) use fes2_model::safe_fs::{read_file_nofollow_to_bytes, read_file_nofollow_to_string};
use fes2_model::{EntryId, ErrorCode, FesError, KbSchema, MetaRecord};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(crate) fn is_fes2_temp_file(name: &str) -> bool {
    name.starts_with(".fes2-tmp-")
}

pub(crate) struct DiskFileStat {
    pub(crate) rel_path: String,
    pub(crate) abs_path: PathBuf,
    pub(crate) mtime_ns: i64,
    pub(crate) size: i64,
    /// Content hash, taken before the file is indexed, when `mtime_ns` is too recent to tell this
    /// content from a later write (see [`crate::sync::racy`]). Empty when the timestamp is enough.
    pub(crate) racy_hash: String,
}

pub(crate) fn collect_markdown_files(
    root_dir: &Path,
    schema: &KbSchema,
) -> Result<Vec<DiskFileStat>, FesError> {
    let mut out = Vec::new();
    walk_dir_md(root_dir, root_dir, schema, false, &mut out)?;
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

pub(crate) fn io_to_fes_error(err: &std::io::Error, context: String) -> FesError {
    let code = if err.kind() == std::io::ErrorKind::PermissionDenied {
        ErrorCode::PermissionDenied
    } else if err.kind() == std::io::ErrorKind::NotFound {
        ErrorCode::NotFound
    } else {
        ErrorCode::IoError
    };
    FesError::new(code, context)
}

/// Lists the `README.md` files that would be entries under another name, as `(relative, absolute)`
/// paths in relative-path order.
pub fn readme_files(
    root_dir: &Path,
    schema: &KbSchema,
) -> Result<Vec<(String, std::path::PathBuf)>, FesError> {
    let mut out = Vec::new();
    walk_dir_md(root_dir, root_dir, schema, true, &mut out)?;
    let mut files: Vec<_> = out.into_iter().map(|f| (f.rel_path, f.abs_path)).collect();
    files.sort();
    Ok(files)
}

/// Collects the KB's entry files, or its READMEs when `readmes` is set.
fn walk_dir_md(
    base: &Path,
    current: &Path,
    schema: &KbSchema,
    readmes: bool,
    out: &mut Vec<DiskFileStat>,
) -> Result<(), FesError> {
    let entries = std::fs::read_dir(current).map_err(|err| {
        io_to_fes_error(
            &err,
            format!("failed reading dir '{}': {err}", current.display()),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| io_to_fes_error(&err, err.to_string()))?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if is_fes2_temp_file(name_str) || name_str.starts_with('.') {
            continue;
        }
        let rel_str = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| io_to_fes_error(&err, err.to_string()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if name_str.eq_ignore_ascii_case("_templates")
                || schema.is_ignored_dir(&rel_str)
                || (schema.is_schemaless
                    && (path.join("kb.yaml").is_file()
                        || path.join(".fes2-library.toml").is_file()))
            {
                continue;
            }
            walk_dir_md(base, &path, schema, readmes, out)?;
        } else if meta.is_file()
            && Path::new(name_str)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            if fes2_model::glob::is_readme_path(&rel_str) != readmes
                || schema.is_ignored_path(&rel_str)
            {
                continue;
            }
            out.push(stat_for_path(base, path, &meta));
        }
    }
    Ok(())
}

pub(crate) fn collect_meta_files(root_dir: &Path) -> Result<(Vec<DiskFileStat>, bool), FesError> {
    let kb_dir = root_dir.join(".kb");
    let meta_dir = kb_dir.join("meta");
    let kb_is_real_dir =
        std::fs::symlink_metadata(&kb_dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
    let meta_is_real_dir = kb_is_real_dir
        && std::fs::symlink_metadata(&meta_dir)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
    if !meta_is_real_dir {
        return Ok((Vec::new(), false));
    }
    let Ok(canon_root) = std::fs::canonicalize(root_dir) else {
        return Ok((Vec::new(), false));
    };
    let Ok(canon_meta) = std::fs::canonicalize(&meta_dir) else {
        return Ok((Vec::new(), false));
    };
    if !canon_meta.starts_with(&canon_root) {
        return Ok((Vec::new(), false));
    }
    let mut out = Vec::new();
    let entries = std::fs::read_dir(&meta_dir).map_err(|err| {
        io_to_fes_error(
            &err,
            format!("failed reading meta dir '{}': {err}", meta_dir.display()),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| io_to_fes_error(&err, err.to_string()))?;
        let path = entry.path();
        let Some(name_str) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if is_fes2_temp_file(&name_str)
            || !name_str.ends_with(".jsonl")
            || name_str.contains('/')
            || name_str.contains('\\')
        {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| io_to_fes_error(&err, err.to_string()))?;
        if !meta.file_type().is_symlink() && meta.is_file() {
            out.push(stat_for_path(root_dir, path, &meta));
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok((out, true))
}

pub(crate) fn collect_artifact_manifest_stat(
    root_dir: &Path,
) -> Result<(Option<DiskFileStat>, Option<String>), FesError> {
    let kb_dir = root_dir.join(".kb");
    match std::fs::symlink_metadata(&kb_dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Ok((None, Some("refusing symlinked .kb directory".to_owned())));
        }
        Ok(m) if m.is_dir() => {}
        Ok(_) | Err(_) => return Ok((None, None)),
    }
    let art_dir = kb_dir.join("artifacts");
    match std::fs::symlink_metadata(&art_dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Ok((
                None,
                Some("refusing symlinked .kb/artifacts directory".to_owned()),
            ));
        }
        Ok(m) if m.is_dir() => {}
        Ok(_) | Err(_) => return Ok((None, None)),
    }
    let manifest_path = art_dir.join("manifest.jsonl");
    let meta = match std::fs::symlink_metadata(&manifest_path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => {
            return Ok((
                None,
                Some(format!(
                    "cannot inspect .kb/artifacts/manifest.jsonl: {err}"
                )),
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok((
            None,
            Some("refusing symlinked or non-regular .kb/artifacts/manifest.jsonl".to_owned()),
        ));
    }
    let (Ok(canon_root), Ok(canon_manifest)) = (
        std::fs::canonicalize(root_dir),
        std::fs::canonicalize(&manifest_path),
    ) else {
        return Ok((
            None,
            Some(".kb/artifacts/manifest.jsonl failed canonical containment check".to_owned()),
        ));
    };
    if !canon_manifest.starts_with(&canon_root) {
        return Ok((
            None,
            Some(".kb/artifacts/manifest.jsonl resolves outside KB root".to_owned()),
        ));
    }
    Ok((Some(stat_for_path(root_dir, manifest_path, &meta)), None))
}

fn stat_for_path(base: &Path, abs_path: PathBuf, meta: &std::fs::Metadata) -> DiskFileStat {
    let rel = abs_path
        .strip_prefix(base)
        .unwrap_or(&abs_path)
        .to_string_lossy()
        .replace('\\', "/");
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0);
    let size = i64::try_from(meta.len()).unwrap_or(0);
    let racy_hash = if crate::sync::racy::is_racy(mtime_ns) {
        crate::sync::racy::hash_file(&abs_path)
    } else {
        String::new()
    };
    DiskFileStat {
        rel_path: rel,
        abs_path,
        mtime_ns,
        size,
        racy_hash,
    }
}

fn sql_err(err: rusqlite::Error) -> FesError {
    FesError::new(ErrorCode::IndexError, format!("SQLite index error: {err}"))
}

/// Prints the index tables in a fixed order. Tests compare the dump of an incrementally synced
/// index with the dump of one rebuilt from the files.
pub fn canonical_index_dump(index: &SqliteIndex) -> Result<String, FesError> {
    let conn = index.connection();
    let mut lines = Vec::new();

    let mut s1 = conn
        .prepare("SELECT kb, id, title, entry_type, rel_path, content_hash, verified_anchors, stale_anchors, negative_sweeps, open_challenges FROM idx_entry ORDER BY kb, id")
        .map_err(sql_err)?;
    for item in s1
        .query_map([], |r| {
            Ok(format!(
                "ENTRY|{}|{}|{}|{}|{}|{}|v={}|s={}|sw={}|ch={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }

    let mut s2 = conn
        .prepare("SELECT kb, id, field, val_text FROM idx_field_scalar ORDER BY kb, id, field")
        .map_err(sql_err)?;
    for item in s2
        .query_map([], |r| {
            Ok(format!(
                "SCALAR|{}|{}|{}={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }

    let mut s3 = conn
        .prepare(
            "SELECT kb, id, field, item_text FROM idx_field_list ORDER BY kb, id, field, item_text",
        )
        .map_err(sql_err)?;
    for item in s3
        .query_map([], |r| {
            Ok(format!(
                "LIST|{}|{}|{}+={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }

    append_edge_and_rel_dump(conn, &mut lines)?;
    crate::protocol::store::append_protocol_dump_lines(conn, &mut lines)?;
    let mut s6 = conn
        .prepare(
            "SELECT kb, id, seq, record_id, ts_ns, kind FROM idx_meta_record ORDER BY kb, id, seq",
        )
        .map_err(sql_err)?;
    for item in s6
        .query_map([], |r| {
            Ok(format!(
                "META_REC|{}|{}|{}|{}|{}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }
    crate::durable_claim_store::append_durable_claim_dump_lines(conn, &mut lines)?;
    Ok(lines.join("\n"))
}

fn append_edge_and_rel_dump(
    conn: &rusqlite::Connection,
    lines: &mut Vec<String>,
) -> Result<(), FesError> {
    let mut s4 = conn
        .prepare(
            "SELECT src_kb, src_id, relation, COALESCE(epistemic_role,''), dst_kb, dst_id,
                    COALESCE(via_kb,''), COALESCE(via_id,''), COALESCE(src_role,''),
                    COALESCE(dst_role,''), COALESCE(CAST(weight AS TEXT),''), source_kind
             FROM idx_edge
             ORDER BY src_kb, src_id, relation, dst_kb, dst_id, COALESCE(via_kb,''), COALESCE(via_id,''), source_kind",
        )
        .map_err(sql_err)?;
    for item in s4
        .query_map([], |r| {
            Ok(format!(
                "EDGE|{}:{}--{}[{}]-->{}:{}|via={}:{}|roles={}:{}|w={}|kind={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }

    let mut s5 = conn
        .prepare("SELECT kb, relation, topology, COALESCE(parent,'') FROM idx_relation_meta ORDER BY kb, relation")
        .map_err(sql_err)?;
    for item in s5
        .query_map([], |r| {
            Ok(format!(
                "RELMETA|{}|{}|{}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }
    Ok(())
}

fn is_symlink_or_missing(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type().is_symlink(),
        Err(_) => true,
    }
}

pub(crate) fn read_entry_meta_records_fast(
    root_dir: &Path,
    eid: &EntryId,
    meta_dir_verified: bool,
) -> Result<Vec<MetaRecord>, FesError> {
    let fname = eid.encoded_meta_filename();
    if fname.contains('/') || fname.contains('\\') {
        return Ok(Vec::new());
    }
    let kb_dir = root_dir.join(".kb");
    let meta_dir = kb_dir.join("meta");
    let meta_path = meta_dir.join(fname);
    if !meta_dir_verified && (is_symlink_or_missing(&kb_dir) || is_symlink_or_missing(&meta_dir)) {
        return Ok(Vec::new());
    }
    let Ok(meta) = std::fs::symlink_metadata(&meta_path) else {
        return Ok(Vec::new());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(Vec::new());
    }
    if !meta_dir_verified {
        let (Ok(canon_root), Ok(canon_meta)) = (
            std::fs::canonicalize(root_dir),
            std::fs::canonicalize(&meta_dir),
        ) else {
            return Ok(Vec::new());
        };
        if !canon_meta.starts_with(&canon_root) {
            return Ok(Vec::new());
        }
    }
    let raw = read_file_nofollow_to_bytes(&meta_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading meta file '{}': {err}", meta_path.display()),
        )
    })?;
    Ok(fes2_model::parse_meta_jsonl_bytes_tolerant(&raw).active_records)
}
