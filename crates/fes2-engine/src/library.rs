use fes2_index::{KbDiskSource, SqliteIndex};
use fes2_model::{EntryId, ErrorCode, FesError, KbSchema, RetentionPolicy, StorageKind};
use fes2_patch::compute_blake3_hex;
use fes2_protocols::validate_schema_protocols;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
        std::fs::read_to_string(&abs).map_err(|err| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading '{}': {err}", abs.display()),
            )
        })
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
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading '{}': {err}", meta_path.display()),
                )
            })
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
}

impl LibraryContext {
    pub fn kb_names(&self) -> Vec<String> {
        self.kbs.keys().cloned().collect()
    }

    pub fn handles(&self) -> impl Iterator<Item = &KbHandle> {
        self.kbs.values()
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
struct UserConfigToml {
    #[serde(default)]
    default_library: Option<String>,
    #[serde(default)]
    trusted_library_files: Vec<String>,
    #[serde(default)]
    libraries: BTreeMap<String, BTreeMap<String, KbPathConfig>>,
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
    let handle = load_kb_handle(
        None,
        kb_dir,
        StorageKind::MarkdownDir,
        RetentionPolicy::Permanent,
    )?;
    let lib_name = format!("local-{}", handle.name());
    let cache_db_path = compute_cache_db_path(&lib_name, kb_dir, cache_dir_override);
    let mut kbs = BTreeMap::new();
    kbs.insert(handle.name().to_owned(), handle);
    Ok(LibraryContext {
        library_name: lib_name,
        cache_db_path,
        kbs,
    })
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

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home_dir().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

pub(crate) fn resolve_user_config_path() -> Option<(PathBuf, bool)> {
    if let Some(raw) = env_non_empty("FES2_CONFIG") {
        return Some((expand_tilde(&raw), true));
    }
    home_dir().map(|h| (h.join(".config").join("fes2").join("config.toml"), false))
}

fn load_user_config() -> Result<UserConfigToml, FesError> {
    let mut cfg = match resolve_user_config_path() {
        Some((path, is_explicit_env)) => {
            if !path.is_file() {
                if is_explicit_env {
                    return Err(FesError::new(
                        ErrorCode::KbNotFound,
                        format!(
                            "config file '{}' (from FES2_CONFIG) does not exist",
                            path.display()
                        ),
                    ));
                }
                UserConfigToml::default()
            } else {
                let raw = std::fs::read_to_string(&path).map_err(|err| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!("failed reading '{}': {err}", path.display()),
                    )
                })?;
                toml::from_str::<UserConfigToml>(&raw).map_err(|err| {
                    FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("invalid config '{}': {err}", path.display()),
                    )
                })?
            }
        }
        None => UserConfigToml::default(),
    };

    if let Some(extra) = std::env::var_os("FES2_TRUSTED_LIBRARY_FILES") {
        for item in std::env::split_paths(&extra) {
            if !item.as_os_str().is_empty() {
                cfg.trusted_library_files
                    .push(item.to_string_lossy().into_owned());
            }
        }
    }
    Ok(cfg)
}

fn load_from_library_toml(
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
    for (kb_name, loc_cfg) in &parsed.kbs {
        let rel_or_abs = loc_cfg.as_path_str();
        let joined = contain_root.join(rel_or_abs);
        let resolved = std::fs::canonicalize(&joined).map_err(|err| {
            FesError::new(
                ErrorCode::KbNotFound,
                format!(
                    "KB '{kb_name}' path '{}' in '{}' does not exist: {err}",
                    rel_or_abs,
                    toml_path.display()
                ),
            )
        })?;
        if !resolved.starts_with(&contain_root) && !is_trusted {
            let cfg_hint = resolve_user_config_path().map_or_else(
                || "~/.config/fes2/config.toml".to_owned(),
                |(p, _)| p.display().to_string(),
            );
            return Err(FesError::new(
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
            )));
        }
        let (storage, retention) = loc_cfg.resolved_storage_and_retention()?;
        let handle = load_kb_handle(Some(kb_name), &resolved, storage, retention)?;
        kbs.insert(kb_name.clone(), handle);
    }

    let cache_db_path = compute_cache_db_path(&parsed.library, &contain_root, cache_dir_override);
    Ok(LibraryContext {
        library_name: parsed.library,
        cache_db_path,
        kbs,
    })
}

fn load_named_user_library(
    lib_name: &str,
    kb_map: &BTreeMap<String, KbPathConfig>,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    let mut kbs = BTreeMap::new();
    for (kb_name, loc_cfg) in kb_map {
        let path_str = loc_cfg.as_path_str();
        let expanded = expand_tilde(path_str);
        let resolved = std::fs::canonicalize(&expanded).map_err(|err| {
            FesError::new(
                ErrorCode::KbNotFound,
                format!("configured KB '{kb_name}' at '{path_str}' could not be opened: {err}"),
            )
        })?;
        let (storage, retention) = loc_cfg.resolved_storage_and_retention()?;
        let handle = load_kb_handle(Some(kb_name), &resolved, storage, retention)?;
        kbs.insert(kb_name.clone(), handle);
    }
    let cache_db_path = compute_cache_db_path(lib_name, Path::new(lib_name), cache_dir_override);
    Ok(LibraryContext {
        library_name: lib_name.to_owned(),
        cache_db_path,
        kbs,
    })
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
            ErrorCode::KbNotFound,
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

fn compute_cache_db_path(
    library_name: &str,
    anchor_path: &Path,
    override_dir: Option<&Path>,
) -> PathBuf {
    let hash_full = compute_blake3_hex(anchor_path.to_string_lossy().as_bytes());
    let short_hash = hash_full
        .strip_prefix("blake3:")
        .unwrap_or(&hash_full)
        .chars()
        .take(8)
        .collect::<String>();
    let db_filename = format!("{library_name}-{short_hash}.db");

    if let Some(dir) = override_dir {
        return dir.join(db_filename);
    }
    if let Ok(env_dir) = std::env::var("FES2_CACHE_DIR") {
        if !env_dir.is_empty() {
            return PathBuf::from(env_dir).join(db_filename);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            let candidate = PathBuf::from(xdg).join("fes2");
            if std::fs::create_dir_all(&candidate).is_ok() {
                return candidate.join(db_filename);
            }
        }
    }
    if let Some(home) = home_dir() {
        let candidate = home.join(".cache").join("fes2");
        if std::fs::create_dir_all(&candidate).is_ok() {
            return candidate.join(db_filename);
        }
    }
    std::env::temp_dir().join("fes2-cache").join(db_filename)
}

pub fn sync_all_kbs(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
) -> Result<(usize, usize), FesError> {
    let mut indexed = 0usize;
    let mut removed = 0usize;
    for handle in ctx.handles() {
        let st = index.sync_kb(&handle.as_disk_source())?;
        indexed += st.files_indexed;
        removed += st.files_removed;
    }
    if indexed + removed >= 250 {
        index.checkpoint_wal();
    }
    Ok((indexed, removed))
}

pub fn sync_specific_kbs(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    kb_names: &[String],
) -> Result<(usize, usize), FesError> {
    let mut indexed = 0usize;
    let mut removed = 0usize;
    for name in kb_names {
        let Ok(handle) = ctx.resolve_kb(Some(name)) else {
            continue;
        };
        let st = index.sync_kb(&handle.as_disk_source())?;
        indexed += st.files_indexed;
        removed += st.files_removed;
    }
    if indexed + removed >= 250 {
        index.checkpoint_wal();
    }
    Ok((indexed, removed))
}
