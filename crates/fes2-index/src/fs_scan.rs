use crate::schema_sql::SqliteIndex;
use fes2_model::{
    compute_superseded_layers, parse_artifact_manifest_jsonl, EntryId, ErrorCode, FesError,
    KbSchema, MetaRecord, SupersededLayerIndex,
};
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(crate) fn is_fes2_temp_file(name: &str) -> bool {
    name.starts_with(".fes2-tmp-")
}

#[cfg(unix)]
fn unix_o_nofollow_flag() -> Option<i32> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        Some(0x0100)
    }
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    {
        Some(0x10000)
    }
    #[cfg(all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        Some(0x20000)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            target_os = "linux",
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86_64",
                target_arch = "x86",
                target_arch = "riscv64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        )
    )))]
    {
        None
    }
}

pub(crate) fn read_file_nofollow_to_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(flag) = unix_o_nofollow_flag() {
            opts.custom_flags(flag);
        }
    }
    let mut file = opts.open(path)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

pub(crate) fn read_file_nofollow_to_string(path: &Path) -> std::io::Result<String> {
    let bytes = read_file_nofollow_to_bytes(path)?;
    String::from_utf8(bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub(crate) struct DiskFileStat {
    pub(crate) rel_path: String,
    pub(crate) abs_path: PathBuf,
    pub(crate) mtime_ns: i64,
    pub(crate) size: i64,
}

pub(crate) fn collect_markdown_files(
    root_dir: &Path,
    schema: &KbSchema,
) -> Result<Vec<DiskFileStat>, FesError> {
    let mut out = Vec::new();
    walk_dir_md(root_dir, root_dir, schema, &mut out)?;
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

fn walk_dir_md(
    base: &Path,
    current: &Path,
    schema: &KbSchema,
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
            walk_dir_md(base, &path, schema, out)?;
        } else if meta.is_file()
            && Path::new(name_str)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            if (current == base && name_str.eq_ignore_ascii_case("readme.md"))
                || schema.is_ignored_path(&rel_str)
            {
                continue;
            }
            out.push(stat_for_path(base, path, &meta));
        }
    }
    Ok(())
}

pub(crate) fn collect_meta_files(root_dir: &Path) -> Result<Vec<DiskFileStat>, FesError> {
    let kb_dir = root_dir.join(".kb");
    let meta_dir = kb_dir.join("meta");
    let kb_is_real_dir =
        std::fs::symlink_metadata(&kb_dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
    let meta_is_real_dir = kb_is_real_dir
        && std::fs::symlink_metadata(&meta_dir)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
    if !meta_is_real_dir {
        return Ok(Vec::new());
    }
    let Ok(canon_root) = std::fs::canonicalize(root_dir) else {
        return Ok(Vec::new());
    };
    let Ok(canon_meta) = std::fs::canonicalize(&meta_dir) else {
        return Ok(Vec::new());
    };
    if !canon_meta.starts_with(&canon_root) {
        return Ok(Vec::new());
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
        if is_fes2_temp_file(&name_str) || !name_str.ends_with(".jsonl") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| io_to_fes_error(&err, err.to_string()))?;
        if !meta.file_type().is_symlink()
            && meta.is_file()
            && std::fs::canonicalize(&path).is_ok_and(|c| c.starts_with(&canon_root))
        {
            out.push(stat_for_path(root_dir, path, &meta));
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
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

pub(crate) fn load_artifact_superseded_layers(
    kb: &str,
    manifest_stat: Option<&DiskFileStat>,
    warnings: &mut Vec<String>,
) -> SupersededLayerIndex {
    let Some(stat) = manifest_stat else {
        return SupersededLayerIndex::default();
    };
    let raw = match read_file_nofollow_to_string(&stat.abs_path) {
        Ok(raw) => raw,
        Err(err) => {
            warnings.push(format!(
                "{kb}:{}: unreadable artifact manifest: {err}",
                stat.rel_path
            ));
            return SupersededLayerIndex::default();
        }
    };
    match parse_artifact_manifest_jsonl(&raw) {
        Ok(records) => compute_superseded_layers(&records),
        Err(err) => {
            warnings.push(format!(
                "{kb}:{}: corrupt artifact manifest: {}",
                stat.rel_path, err.message
            ));
            SupersededLayerIndex::default()
        }
    }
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
    DiskFileStat {
        rel_path: rel,
        abs_path,
        mtime_ns,
        size,
    }
}

fn sql_err(err: rusqlite::Error) -> FesError {
    FesError::new(ErrorCode::IndexError, format!("SQLite index error: {err}"))
}

/// Deterministic dump of derived SQLite tables for rebuild-equivalence testing (`val-patch-and-rebuild-oracles`).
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
    crate::protocol_store::append_protocol_dump_lines(conn, &mut lines)?;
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

pub(crate) fn read_entry_meta_records(
    root_dir: &Path,
    eid: &EntryId,
) -> Result<Vec<MetaRecord>, FesError> {
    let kb_dir = root_dir.join(".kb");
    let meta_dir = kb_dir.join("meta");
    let meta_path = meta_dir.join(eid.encoded_meta_filename());
    if is_symlink_or_missing(&kb_dir)
        || is_symlink_or_missing(&meta_dir)
        || is_symlink_or_missing(&meta_path)
    {
        return Ok(Vec::new());
    }
    let (Ok(canon_root), Ok(canon_meta)) = (
        std::fs::canonicalize(root_dir),
        std::fs::canonicalize(&meta_path),
    ) else {
        return Ok(Vec::new());
    };
    if !canon_meta.starts_with(&canon_root) {
        return Ok(Vec::new());
    }
    let raw = read_file_nofollow_to_bytes(&meta_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading meta file '{}': {err}", meta_path.display()),
        )
    })?;
    Ok(fes2_model::parse_meta_jsonl_bytes_tolerant(&raw).active_records)
}
