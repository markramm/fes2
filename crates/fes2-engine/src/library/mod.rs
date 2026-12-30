//! A library is the set of KBs one command can see. [`KbHandle`] is one mounted KB; [`LibraryContext`] is the set.

pub mod archives;
pub(crate) mod archives_parse;
pub(crate) mod cache;
pub(crate) mod discover;
pub mod drift;
pub(crate) mod drift_shadow;
pub(crate) mod locked;
pub(crate) mod recover;
pub(crate) mod schemaless;

use crate::library::archives::ConfiguredArchiveRoot;
use crate::library::cache::{
    canonical_kb_root_key, io_entry_read_error, io_kind_to_error_code, is_unreadable_error,
};
pub(crate) use crate::library::cache::{
    expand_tilde, resolve_config_kb_path, resolve_user_config_path,
};
pub(crate) use crate::library::discover::find_ancestor_file;
pub use crate::library::discover::{
    discover_library, discover_library_roots, discover_library_with_explicit_cwd,
};
use fes2_index::{KbDiskSource, LeaseKey};
use fes2_model::{
    parse_meta_jsonl_bytes_tolerant, ArchiveRootSpec, EntryId, ErrorCode, FesError, KbSchema,
    MetaRecord, ParsedMetaLedger, RetentionPolicy, StorageKind, UnreadableKb,
};
use fes2_protocols::validate_schema_protocols;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Opaque compile-time capability token proving library scope, containment, and `kb.yaml` validity (ADR-0006 §1).
#[derive(Debug, Clone)]
pub struct KbHandle {
    name: String,
    root_dir: PathBuf,
    root_key: String,
    schema: KbSchema,
    schema_raw: String,
    storage: StorageKind,
    retention: RetentionPolicy,
    mount_read_only: bool,
}

impl KbHandle {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// The same KB read from another checkout of its repository.
    pub(crate) fn at_root(&self, root_dir: PathBuf) -> Self {
        Self {
            root_dir,
            ..self.clone()
        }
    }

    pub fn root_key(&self) -> &str {
        &self.root_key
    }

    pub(crate) fn lease_key<'a>(&'a self, id: &'a str) -> LeaseKey<'a> {
        LeaseKey {
            kb_root_key: &self.root_key,
            kb: &self.name,
            id,
        }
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

    pub fn is_read_only(&self) -> bool {
        self.mount_read_only || self.schema.read_only
    }

    pub fn read_entry_raw(&self, rel_path: &str) -> Result<String, FesError> {
        let abs = self.root_dir.join(rel_path);
        std::fs::read_to_string(&abs).map_err(|err| io_entry_read_error(&abs, &err))
    }

    pub fn read_meta_raw(&self, eid: &EntryId) -> Result<Option<String>, FesError> {
        match crate::write::paths::read_meta_file_bytes_safe(self, eid)? {
            Some(bytes) => String::from_utf8(bytes).map(Some).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "failed reading '.kb/meta/{}': {err}",
                        eid.encoded_meta_filename()
                    ),
                )
            }),
            None => Ok(None),
        }
    }

    /// Tolerantly parses `.kb/meta/<encoded-id>.jsonl` as raw bytes (surviving torn multibyte
    /// UTF-8 lines) and slices `active_records` after the latest `deleted` tombstone boundary.
    pub(crate) fn read_meta_ledger(&self, eid: &EntryId) -> Result<ParsedMetaLedger, FesError> {
        Ok(
            match crate::write::paths::read_meta_file_bytes_safe(self, eid)? {
                Some(bytes) => parse_meta_jsonl_bytes_tolerant(&bytes),
                None => ParsedMetaLedger::default(),
            },
        )
    }

    /// Returns only active `.kb/meta/` records strictly after the latest delete boundary,
    /// tolerantly skipping any malformed or truncated JSONL lines.
    pub(crate) fn read_active_meta_records(
        &self,
        eid: &EntryId,
    ) -> Result<Vec<MetaRecord>, FesError> {
        Ok(self.read_meta_ledger(eid)?.active_records)
    }

    /// Convenience active-record reader by unparsed entry ID string for queue/gate checks.
    pub(crate) fn read_active_meta_records_by_id(&self, clean_id: &str) -> Option<Vec<MetaRecord>> {
        let eid = EntryId::parse_lenient(clean_id).ok()?;
        self.read_active_meta_records(&eid).ok()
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
    /// KBs known to be read-only without their handle, which an unreadable KB does not have.
    read_only_kbs: BTreeSet<String>,
    archives: BTreeMap<String, ConfiguredArchiveRoot>,
    kb_archives: BTreeMap<String, BTreeMap<String, ConfiguredArchiveRoot>>,
}

impl LibraryContext {
    pub(crate) fn new(
        library_name: String,
        cache_db_path: PathBuf,
        kbs: BTreeMap<String, KbHandle>,
        unreadable_kbs: Vec<UnreadableKb>,
    ) -> Self {
        Self {
            library_name,
            cache_db_path,
            kbs,
            unreadable_kbs,
            read_only_kbs: BTreeSet::new(),
            archives: BTreeMap::new(),
            kb_archives: BTreeMap::new(),
        }
    }

    /// Records which KBs in `configured` the library mounts `read_only`.
    pub(crate) fn with_read_only_mounts(
        mut self,
        configured: &BTreeMap<String, KbPathConfig>,
    ) -> Self {
        self.read_only_kbs = configured
            .iter()
            .filter(|(_, cfg)| cfg.is_mount_read_only())
            .map(|(name, _)| name.clone())
            .collect();
        self
    }

    pub(crate) fn with_archives(
        mut self,
        archives: BTreeMap<String, ConfiguredArchiveRoot>,
    ) -> Self {
        self.archives = archives;
        self
    }

    pub(crate) fn with_kb_archives(
        mut self,
        kb_archives: BTreeMap<String, BTreeMap<String, ConfiguredArchiveRoot>>,
    ) -> Self {
        self.kb_archives = kb_archives;
        self
    }

    pub fn archives(&self) -> &BTreeMap<String, ConfiguredArchiveRoot> {
        &self.archives
    }

    pub fn archive(&self, name: &str) -> Option<&ConfiguredArchiveRoot> {
        self.archives.get(name)
    }

    pub(crate) fn kb_archives(
        &self,
        kb_name: &str,
    ) -> Option<&BTreeMap<String, ConfiguredArchiveRoot>> {
        self.kb_archives.get(kb_name)
    }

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

    /// Unreadable KBs that may accept writes once they can be read. One whose `kb.yaml` could not
    /// be read counts, because `read_only` may be unset there.
    pub(crate) fn unreadable_writable_kbs(&self) -> impl Iterator<Item = &UnreadableKb> {
        self.unreadable_kbs
            .iter()
            .filter(|u| !self.read_only_kbs.contains(&u.kb))
    }

    pub(crate) fn refresh_kb_schema(&mut self, kb_name: &str) -> bool {
        let Some(existing) = self.kbs.get(kb_name) else {
            return false;
        };
        let schema_path = existing.root_dir().join("kb.yaml");
        let disk_raw = match std::fs::read_to_string(&schema_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return false,
        };
        if disk_raw == existing.schema_raw() {
            return false;
        }
        let mount = KbMountOptions {
            storage: existing.storage(),
            retention: existing.retention(),
            mount_read_only: existing.mount_read_only,
        };
        let Ok(updated) = load_kb_handle(Some(existing.name()), existing.root_dir(), mount) else {
            return false;
        };
        self.kbs.insert(kb_name.to_owned(), updated);
        true
    }

    pub(crate) fn mark_kb_unreadable(&mut self, name: &str, err: &FesError) {
        if let Some(handle) = self.kbs.remove(name) {
            if handle.is_read_only() {
                self.read_only_kbs.insert(name.to_owned());
            }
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

#[derive(Debug, Clone, Copy)]
pub(crate) struct KbMountOptions {
    pub(crate) storage: StorageKind,
    pub(crate) retention: RetentionPolicy,
    pub(crate) mount_read_only: bool,
}

impl Default for KbMountOptions {
    fn default() -> Self {
        Self {
            storage: StorageKind::MarkdownDir,
            retention: RetentionPolicy::Permanent,
            mount_read_only: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum KbPathConfig {
    Simple(String),
    Table {
        path: String,
        #[serde(default)]
        storage: Option<StorageKind>,
        #[serde(default)]
        retention_ttl_days: Option<u32>,
        #[serde(default)]
        read_only: bool,
    },
}

impl KbPathConfig {
    pub(crate) fn as_path_str(&self) -> &str {
        match self {
            Self::Simple(s) => s,
            Self::Table { path, .. } => path,
        }
    }

    pub(crate) fn is_mount_read_only(&self) -> bool {
        match self {
            Self::Simple(_) => false,
            Self::Table { read_only, .. } => *read_only,
        }
    }

    pub(crate) fn resolved_mount_options(&self) -> Result<KbMountOptions, FesError> {
        let (storage, ttl, mount_read_only) = match self {
            Self::Simple(_) => (StorageKind::MarkdownDir, None, false),
            Self::Table {
                storage,
                retention_ttl_days,
                read_only,
                ..
            } => (
                storage.unwrap_or(StorageKind::MarkdownDir),
                *retention_ttl_days,
                *read_only,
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
        Ok(KbMountOptions {
            storage,
            retention,
            mount_read_only,
        })
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct LocalLibraryToml {
    pub(crate) library: String,
    #[serde(default)]
    pub(crate) kbs: BTreeMap<String, KbPathConfig>,
    #[serde(default)]
    pub(crate) archives: BTreeMap<String, ArchiveRootSpec>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct UserConfigToml {
    #[serde(default)]
    pub(crate) default_library: Option<String>,
    #[serde(default)]
    pub(crate) trusted_library_files: Vec<String>,
    #[serde(default)]
    pub(crate) libraries: BTreeMap<String, BTreeMap<String, KbPathConfig>>,
    #[serde(skip)]
    pub(crate) config_dir: Option<PathBuf>,
}

pub(crate) fn try_insert_kb_handle(
    kb_name: &str,
    resolved: &Path,
    mount: KbMountOptions,
    kbs: &mut BTreeMap<String, KbHandle>,
    unreadable_kbs: &mut Vec<UnreadableKb>,
) -> Result<(), FesError> {
    match load_kb_handle(Some(kb_name), resolved, mount) {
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

pub(crate) fn load_kb_handle(
    override_name: Option<&str>,
    kb_dir: &Path,
    mount: KbMountOptions,
) -> Result<KbHandle, FesError> {
    let schema_path = kb_dir.join("kb.yaml");
    let (schema, schema_raw) = match std::fs::read_to_string(&schema_path) {
        Ok(raw) => {
            let mut parsed = KbSchema::parse_yaml_for_read(&raw)?;
            if parsed.name.is_empty() {
                parsed.name = crate::library::schemaless::derive_kb_name_from_dir(kb_dir);
            }
            validate_schema_protocols(&parsed)?;
            (parsed, raw)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::read_dir(kb_dir).map_err(|dir_err| {
                FesError::new(
                    io_kind_to_error_code(dir_err.kind()),
                    format!("missing or unreadable '{}': {dir_err}", kb_dir.display()),
                )
            })?;
            let derived = override_name
                .map(str::to_owned)
                .unwrap_or_else(|| crate::library::schemaless::derive_kb_name_from_dir(kb_dir));
            (KbSchema::schemaless(derived), String::new())
        }
        Err(err) => {
            return Err(FesError::new(
                io_kind_to_error_code(err.kind()),
                format!("missing or unreadable '{}': {err}", schema_path.display()),
            ));
        }
    };
    let name = override_name.unwrap_or(&schema.name).to_owned();
    let root_key = canonical_kb_root_key(kb_dir);
    Ok(KbHandle {
        name,
        root_dir: kb_dir.to_path_buf(),
        root_key,
        schema,
        schema_raw,
        storage: mount.storage,
        retention: mount.retention,
        mount_read_only: mount.mount_read_only,
    })
}

/// Returns the set of field names that accept repeated `-f key=val` accumulation on `create`
/// (`tags`, `aliases`, plus any `list`/`ref_list` field declared for `entry_type` in `kb.yaml`)
/// without requiring cache directory resolution.
pub fn declared_list_fields_for_create(
    cwd: &Path,
    kb: Option<&str>,
    entry_type: &str,
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::from(["tags".to_owned(), "aliases".to_owned()]);
    let Ok(plan) = crate::library::discover::resolve_discovery_plan(cwd, false) else {
        return out;
    };
    let handle_opt = match plan {
        crate::library::discover::DiscoveryPlan::StandaloneKb { kb_dir } => {
            load_kb_handle(None, &kb_dir, KbMountOptions::default())
                .ok()
                .filter(|h| kb.is_none_or(|req| req == h.name()))
        }
        crate::library::discover::DiscoveryPlan::NamedUserLibrary {
            kb_map, config_dir, ..
        } => resolve_kb_from_map(&kb_map, config_dir.as_deref(), kb, None),
        crate::library::discover::DiscoveryPlan::LocalLibraryToml {
            toml_path,
            user_cfg,
            ..
        } => crate::library::discover::parse_local_library_toml(&toml_path)
            .ok()
            .and_then(|(parsed, contain_root, canonical_toml)| {
                let trusted =
                    crate::library::discover::is_library_toml_trusted(&canonical_toml, &user_cfg);
                let trust_root = (!trusted).then_some(contain_root.as_path());
                resolve_kb_from_map(&parsed.kbs, Some(&contain_root), kb, trust_root)
            }),
    };
    if let Some(handle) = handle_opt {
        let canonical_type = handle
            .schema()
            .resolve_type_name(entry_type)
            .unwrap_or(entry_type);
        if let Some(tspec) = handle.schema().get_type_spec(canonical_type) {
            for (fname, fspec) in &tspec.fields {
                if matches!(
                    fspec.field_type,
                    fes2_model::FieldType::List | fes2_model::FieldType::RefList
                ) {
                    out.insert(fname.clone());
                }
            }
        }
    }
    out
}

fn resolve_kb_from_map(
    kb_map: &BTreeMap<String, KbPathConfig>,
    base_dir: Option<&Path>,
    requested_kb: Option<&str>,
    untrusted_contain_root: Option<&Path>,
) -> Option<KbHandle> {
    if let Some(req) = requested_kb {
        let cfg = kb_map.get(req)?;
        return load_verified_kb_handle(req, cfg, base_dir, untrusted_contain_root);
    }
    if kb_map.len() == 1 {
        let (kb_name, cfg) = kb_map.iter().next()?;
        return load_verified_kb_handle(kb_name, cfg, base_dir, untrusted_contain_root);
    }
    let mut writable = kb_map.iter().filter_map(|(kb_name, cfg)| {
        load_verified_kb_handle(kb_name, cfg, base_dir, untrusted_contain_root)
            .filter(|h| !h.is_read_only())
    });
    let first = writable.next()?;
    writable.next().is_none().then_some(first)
}

fn load_verified_kb_handle(
    kb_name: &str,
    cfg: &KbPathConfig,
    base_dir: Option<&Path>,
    untrusted_contain_root: Option<&Path>,
) -> Option<KbHandle> {
    let mount = cfg.resolved_mount_options().ok()?;
    let joined = resolve_config_kb_path(base_dir, cfg.as_path_str());
    let resolved = std::fs::canonicalize(&joined).ok()?;
    if let Some(contain_root) = untrusted_contain_root {
        if !resolved.starts_with(contain_root) {
            return None;
        }
    }
    load_kb_handle(Some(kb_name), &resolved, mount).ok()
}
