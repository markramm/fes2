use crate::library_cache::{
    compute_cache_db_path, env_non_empty, io_entry_read_error, io_kind_to_error_code,
    is_unreadable_error, load_user_config,
};
pub(crate) use crate::library_cache::{expand_tilde, resolve_user_config_path};
use fes2_index::KbDiskSource;
use fes2_model::{
    EntryId, ErrorCode, FesError, KbSchema, RetentionPolicy, StorageKind, UnreadableKb,
};
use fes2_protocols::validate_schema_protocols;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Opaque compile-time capability token proving library scope, containment, and `kb.yaml` validity (ADR-0006 §1).
#[derive(Debug, Clone)]
pub struct KbHandle {
    name: String,
    root_dir: PathBuf,
    schema: KbSchema,
    schema_raw: String,
    storage: StorageKind,
    retention: RetentionPolicy,
}

impl KbHandle {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn schema(&self) -> &KbSchema {
        &self.schema
    }

    pub fn schema_raw(&self) -> &str {
        &self.schema_raw
    }

    pub fn storage(&self) -> StorageKind {
        self.storage
    }

    pub fn retention(&self) -> RetentionPolicy {
        self.retention
    }

    pub fn read_entry_raw(&self, rel_path: &str) -> Result<String, FesError> {
        let abs = self.root_dir.join(rel_path);
        std::fs::read_to_string(&abs).map_err(|err| io_entry_read_error(&abs, &err))
    }

    pub fn read_meta_raw(&self, eid: &EntryId) -> Result<Option<String>, FesError> {
        let meta_path = self
            .root_dir
            .join(".kb")
            .join("meta")
            .join(eid.encoded_meta_filename());
        if !meta_path.exists() {
            return Ok(None);
        }
        std::fs::read_to_string(&meta_path)
            .map(Some)
            .map_err(|err| io_entry_read_error(&meta_path, &err))
    }

    pub(crate) fn as_disk_source(&self) -> KbDiskSource<'_> {
        KbDiskSource {
            kb_name: &self.name,
            root_dir: &self.root_dir,
            schema: &self.schema,
            schema_raw: &self.schema_raw,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LibraryContext {
    pub library_name: String,
    pub cache_db_path: PathBuf,
    kbs: BTreeMap<String, KbHandle>,
    unreadable_kbs: Vec<UnreadableKb>,
}

impl LibraryContext {
    pub fn kb_names(&self) -> Vec<String> {
        self.kbs.keys().cloned().collect()
    }

    pub fn handles(&self) -> impl Iterator<Item = &KbHandle> {
        self.kbs.values()
    }

    pub fn unreadable_kbs(&self) -> &[UnreadableKb] {
        &self.unreadable_kbs
    }

    pub fn find_unreadable(&self, name: &str) -> Option<&UnreadableKb> {
        self.unreadable_kbs.iter().find(|u| u.kb == name)
    }

    pub(crate) fn mark_kb_unreadable(&mut self, name: &str, err: &FesError) {
        if let Some(handle) = self.kbs.remove(name) {
            if !self.unreadable_kbs.iter().any(|u| u.kb == name) {
                self.unreadable_kbs.push(UnreadableKb {
                    kb: name.to_owned(),
                    path: handle.root_dir().to_string_lossy().into_owned(),
                    error_code: err.code,
                    reason: err.message.clone(),
                });
                self.unreadable_kbs.sort_by(|a, b| a.kb.cmp(&b.kb));
            }
        }
    }

    pub fn resolve_kb(&self, requested: Option<&str>) -> Result<&KbHandle, FesError> {
        if let Some(name) = requested {
            self.kbs.get(name).ok_or_else(|| {
                FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "knowledge base '{name}' not found in library '{}'",
                        self.library_name
                    ),
                )
                .with_candidate_kbs(self.kb_names())
            })
        } else if self.kbs.len() == 1 {
            self.kbs.values().next().ok_or_else(|| {
                FesError::new(ErrorCode::KbNotFound, "no knowledge bases registered")
            })
        } else {
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "library '{}' contains multiple KBs ({}); specify one with -k <kb>",
                    self.library_name,
                    self.kb_names().join(", ")
                ),
            )
            .with_candidate_kbs(self.kb_names()))
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum KbPathConfig {
    Simple(String),
    Table {
        path: String,
        #[serde(default)]
        storage: Option<StorageKind>,
        #[serde(default)]
        retention_ttl_days: Option<u32>,
    },
}

impl KbPathConfig {
    fn as_path_str(&self) -> &str {
        match self {
            Self::Simple(s) => s,
            Self::Table { path, .. } => path,
        }
    }

    fn resolved_storage_and_retention(&self) -> Result<(StorageKind, RetentionPolicy), FesError> {
        let (storage, ttl) = match self {
            Self::Simple(_) => (StorageKind::MarkdownDir, None),
            Self::Table {
                storage,
                retention_ttl_days,
                ..
            } => (
                storage.unwrap_or(StorageKind::MarkdownDir),
                *retention_ttl_days,
            ),
        };
        if matches!(storage, StorageKind::Sqlite | StorageKind::LogStream) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "storage backend '{}' is planned for M2b (ADR-0009); omit storage or use 'markdown_dir'",
                    storage.as_str()
                ),
            ));
        }
        let retention = ttl.map_or(RetentionPolicy::Permanent, RetentionPolicy::TtlDays);
        Ok((storage, retention))
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct LocalLibraryToml {
    pub(crate) library: String,
    #[serde(default)]
    pub(crate) kbs: BTreeMap<String, KbPathConfig>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct UserConfigToml {
    #[serde(default)]
    pub(crate) default_library: Option<String>,
    #[serde(default)]
    pub(crate) trusted_library_files: Vec<String>,
    #[serde(default)]
    pub(crate) libraries: BTreeMap<String, BTreeMap<String, KbPathConfig>>,
}

pub fn discover_library(
    cwd: &Path,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    let canonical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let user_cfg = load_user_config()?;

    if let Some(env_lib) = env_non_empty("FES2_LIBRARY") {
        if let Some(kb_map) = user_cfg.libraries.get(&env_lib) {
            return load_named_user_library(&env_lib, kb_map, cache_dir_override);
        }
        let configured: Vec<String> = user_cfg.libraries.keys().cloned().collect();
        return Err(FesError::new(
            ErrorCode::KbNotFound,
            format!("library '{env_lib}' (from FES2_LIBRARY) not found in user config"),
        )
        .with_did_you_mean(configured));
    }

    if let Some(kb_yaml_path) = find_ancestor_file(&canonical_cwd, "kb.yaml") {
        let kb_dir = kb_yaml_path.parent().unwrap_or(&canonical_cwd);
        let canon_kb_dir = std::fs::canonicalize(kb_dir).unwrap_or_else(|_| kb_dir.to_path_buf());
        if !is_kb_listed_in_ancestor_library_toml(&canon_kb_dir) {
            return load_standalone_kb(&canon_kb_dir, cache_dir_override);
        }
    }

    if let Some(lib_toml_path) = find_ancestor_file(&canonical_cwd, ".fes2-library.toml") {
        return load_from_library_toml(&lib_toml_path, &user_cfg, cache_dir_override);
    }

    if let Some(kb_yaml_path) = find_ancestor_file(&canonical_cwd, "kb.yaml") {
        let kb_dir = kb_yaml_path.parent().unwrap_or(&canonical_cwd);
        return load_standalone_kb(kb_dir, cache_dir_override);
    }

    if let Err(err) = std::fs::metadata(canonical_cwd.join("kb.yaml")) {
        if err.kind() == ErrorKind::PermissionDenied
            && !is_kb_listed_in_ancestor_library_toml(&canonical_cwd)
        {
            return load_standalone_kb(&canonical_cwd, cache_dir_override);
        }
    }

    if let Some(def_lib) = &user_cfg.default_library {
        if let Some(kb_map) = user_cfg.libraries.get(def_lib) {
            return load_named_user_library(def_lib, kb_map, cache_dir_override);
        }
    }

    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!(
            "no kb.yaml or .fes2-library.toml found at or above '{}'",
            canonical_cwd.display()
        ),
    )
    .with_suggestion(
        "Run 'fes2 init' for a standalone KB, cd into a KB folder, or add a .fes2-library.toml (e.g. `library = \"my-lib\"\\n[kbs]\\nnotes = \"notes\"`).",
    ))
}

fn load_standalone_kb(
    kb_dir: &Path,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    match load_kb_handle(
        None,
        kb_dir,
        StorageKind::MarkdownDir,
        RetentionPolicy::Permanent,
    ) {
        Ok(handle) => {
            let lib_name = format!("local-{}", handle.name());
            let cache_db_path = compute_cache_db_path(&lib_name, kb_dir, cache_dir_override);
            let mut kbs = BTreeMap::new();
            kbs.insert(handle.name().to_owned(), handle);
            Ok(LibraryContext {
                library_name: lib_name,
                cache_db_path,
                kbs,
                unreadable_kbs: Vec::new(),
            })
        }
        Err(err) if err.code == ErrorCode::PermissionDenied => {
            let fallback_name = kb_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(EntryId::slugify)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".to_owned());
            let lib_name = format!("local-{fallback_name}");
            let cache_db_path = compute_cache_db_path(&lib_name, kb_dir, cache_dir_override);
            Ok(LibraryContext {
                library_name: lib_name,
                cache_db_path,
                kbs: BTreeMap::new(),
                unreadable_kbs: vec![UnreadableKb {
                    kb: fallback_name,
                    path: kb_dir.to_string_lossy().into_owned(),
                    error_code: err.code,
                    reason: err.message,
                }],
            })
        }
        Err(err) => Err(err),
    }
}

fn is_kb_listed_in_ancestor_library_toml(canon_kb_dir: &Path) -> bool {
    if canon_kb_dir.join(".fes2-library.toml").is_file() {
        return true;
    }
    let mut cur = canon_kb_dir.parent();
    while let Some(dir) = cur {
        let toml_path = dir.join(".fes2-library.toml");
        if toml_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&toml_path) {
                if let Ok(parsed) = toml::from_str::<LocalLibraryToml>(&raw) {
                    let contain_root =
                        std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                    let listed = parsed.kbs.values().any(|cfg| {
                        std::fs::canonicalize(contain_root.join(cfg.as_path_str()))
                            .ok()
                            .as_deref()
                            == Some(canon_kb_dir)
                    });
                    if listed {
                        return true;
                    }
                }
            }
        }
        cur = dir.parent();
    }
    false
}

pub(crate) fn find_ancestor_file(start: &Path, filename: &str) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

fn lexically_clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) => out.push(comp),
        }
    }
    out
}

pub(crate) fn load_from_library_toml(
    toml_path: &Path,
    user_cfg: &UserConfigToml,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    let raw = std::fs::read_to_string(toml_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", toml_path.display()),
        )
    })?;
    let parsed: LocalLibraryToml = toml::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "invalid .fes2-library.toml '{}': {err}",
                toml_path.display()
            ),
        )
    })?;
    let contain_root = std::fs::canonicalize(toml_path.parent().unwrap_or_else(|| Path::new(".")))
        .map_err(|err| FesError::new(ErrorCode::IoError, err.to_string()))?;
    let canonical_toml =
        std::fs::canonicalize(toml_path).unwrap_or_else(|_| toml_path.to_path_buf());
    let is_trusted = user_cfg.trusted_library_files.iter().any(|p| {
        let expanded = expand_tilde(p);
        let cand = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        cand == canonical_toml
    });

    let mut kbs = BTreeMap::new();
    let mut unreadable_kbs = Vec::new();
    for (kb_name, loc_cfg) in &parsed.kbs {
        let (storage, retention) = loc_cfg.resolved_storage_and_retention()?;
        let rel_or_abs = loc_cfg.as_path_str();
        let joined = contain_root.join(rel_or_abs);
        let resolved = match std::fs::canonicalize(&joined) {
            Ok(p) => p,
            Err(err) => {
                if !is_trusted && !lexically_clean_path(&joined).starts_with(&contain_root) {
                    return Err(trust_violation_error(&canonical_toml, &joined, kb_name));
                }
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::NotFound
                ) {
                    unreadable_kbs.push(UnreadableKb {
                        kb: kb_name.clone(),
                        path: joined.to_string_lossy().into_owned(),
                        error_code: io_kind_to_error_code(err.kind()),
                        reason: format!(
                            "KB '{kb_name}' path '{rel_or_abs}' in '{}' could not be opened: {err}",
                            toml_path.display()
                        ),
                    });
                    continue;
                }
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "KB '{kb_name}' path '{rel_or_abs}' in '{}' does not exist: {err}",
                        toml_path.display()
                    ),
                ));
            }
        };
        if !resolved.starts_with(&contain_root) && !is_trusted {
            return Err(trust_violation_error(&canonical_toml, &resolved, kb_name));
        }
        try_insert_kb_handle(
            kb_name,
            &resolved,
            (storage, retention),
            &mut kbs,
            &mut unreadable_kbs,
        )?;
    }

    let cache_db_path = compute_cache_db_path(&parsed.library, &contain_root, cache_dir_override);
    Ok(LibraryContext {
        library_name: parsed.library,
        cache_db_path,
        kbs,
        unreadable_kbs,
    })
}

fn trust_violation_error(canonical_toml: &Path, resolved: &Path, kb_name: &str) -> FesError {
    let cfg_hint = resolve_user_config_path().map_or_else(
        || "~/.config/fes2/config.toml".to_owned(),
        |(p, _)| p.display().to_string(),
    );
    FesError::new(
        ErrorCode::LibraryTrustViolation,
        format!(
            ".fes2-library.toml at '{}' references outside path '{}' for KB '{kb_name}'",
            canonical_toml.display(),
            resolved.display()
        ),
    )
    .with_suggestion(format!(
        "Run `fes library trust '{}'` (or add it to trusted_library_files in {cfg_hint} / set FES2_TRUSTED_LIBRARY_FILES), or run from inside '{}'.",
        canonical_toml.display(),
        resolved.display()
    ))
}

fn load_named_user_library(
    lib_name: &str,
    kb_map: &BTreeMap<String, KbPathConfig>,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    let mut kbs = BTreeMap::new();
    let mut unreadable_kbs = Vec::new();
    for (kb_name, loc_cfg) in kb_map {
        let (storage, retention) = loc_cfg.resolved_storage_and_retention()?;
        let path_str = loc_cfg.as_path_str();
        let expanded = expand_tilde(path_str);
        let resolved = match std::fs::canonicalize(&expanded) {
            Ok(p) => p,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::NotFound
                ) =>
            {
                unreadable_kbs.push(UnreadableKb {
                    kb: kb_name.clone(),
                    path: expanded.to_string_lossy().into_owned(),
                    error_code: io_kind_to_error_code(err.kind()),
                    reason: format!(
                        "configured KB '{kb_name}' at '{path_str}' could not be opened: {err}"
                    ),
                });
                continue;
            }
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!("configured KB '{kb_name}' at '{path_str}' could not be opened: {err}"),
                ));
            }
        };
        try_insert_kb_handle(
            kb_name,
            &resolved,
            (storage, retention),
            &mut kbs,
            &mut unreadable_kbs,
        )?;
    }
    let cache_db_path = compute_cache_db_path(lib_name, Path::new(lib_name), cache_dir_override);
    Ok(LibraryContext {
        library_name: lib_name.to_owned(),
        cache_db_path,
        kbs,
        unreadable_kbs,
    })
}

fn try_insert_kb_handle(
    kb_name: &str,
    resolved: &Path,
    (storage, retention): (StorageKind, RetentionPolicy),
    kbs: &mut BTreeMap<String, KbHandle>,
    unreadable_kbs: &mut Vec<UnreadableKb>,
) -> Result<(), FesError> {
    match load_kb_handle(Some(kb_name), resolved, storage, retention) {
        Ok(handle) => {
            kbs.insert(kb_name.to_owned(), handle);
        }
        Err(err) if is_unreadable_error(&err) => {
            unreadable_kbs.push(UnreadableKb {
                kb: kb_name.to_owned(),
                path: resolved.to_string_lossy().into_owned(),
                error_code: err.code,
                reason: err.message,
            });
        }
        Err(err) => return Err(err),
    }
    Ok(())
}

fn load_kb_handle(
    override_name: Option<&str>,
    kb_dir: &Path,
    storage: StorageKind,
    retention: RetentionPolicy,
) -> Result<KbHandle, FesError> {
    let schema_path = kb_dir.join("kb.yaml");
    let schema_raw = std::fs::read_to_string(&schema_path).map_err(|err| {
        FesError::new(
            io_kind_to_error_code(err.kind()),
            format!("missing or unreadable '{}': {err}", schema_path.display()),
        )
    })?;
    let schema = KbSchema::parse_yaml(&schema_raw)?;
    validate_schema_protocols(&schema)?;
    let name = override_name.unwrap_or(&schema.name).to_owned();
    Ok(KbHandle {
        name,
        root_dir: kb_dir.to_path_buf(),
        schema,
        schema_raw,
        storage,
        retention,
    })
}
