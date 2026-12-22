//! Non-destructive `fes adopt` command: inspect an existing Markdown / Obsidian / Pyrite folder
//! and propose a valid starter `kb.yaml` v2 without modifying any `.md` files.

use crate::cli_meta_args::OutputFormat;
use clap::Args;
use fes2_model::{
    EpistemicPolicySpec, ErrorCode, FesError, FieldSpec, FieldType, KbSchema, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_DEPTH: usize = 12;
const MAX_SCAN_FILES: usize = 5_000;

const KNOWN_IGNORE_DIRS: &[&str] = &[
    ".obsidian", ".trash", ".vscode", "_templates", "templates",
    "node_modules", "target", "dist", "build", "__pycache__",
];

#[derive(Debug, Args)]
pub struct AdoptArgs {
    /// Directory to inspect (defaults to `-C` / current working directory)
    pub path: Option<PathBuf>,

    /// Preview proposed `kb.yaml` v2 without writing anything (default behavior)
    #[arg(long = "dry-run")]
    pub dry_run: bool,

    /// Write the proposed `kb.yaml` v2 (never overwrites an existing `kb.yaml` or touches `.md` files)
    #[arg(long = "write", conflicts_with = "dry_run")]
    pub write: bool,

    /// Override the KB name in the proposed `kb.yaml` (defaults to directory name)
    #[arg(long = "name")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AdoptReport {
    pub path: String,
    pub kb_name: String,
    pub vault_kind: String,
    pub existing_kb_yaml: bool,
    pub md_files: usize,
    pub files_with_frontmatter: usize,
    pub plain_md_files: usize,
    pub truncated: bool,
    pub ignore_globs: Vec<String>,
    pub types: BTreeMap<String, AdoptTypeSummary>,
    pub warnings: Vec<String>,
    pub proposed_kb_yaml: String,
    pub wrote_kb_yaml: bool,
    pub modified_md_files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AdoptTypeSummary {
    pub count: usize,
    pub fields: BTreeMap<String, String>,
}

struct ScanAcc {
    md_files: usize,
    files_with_frontmatter: usize,
    plain_md_files: usize,
    truncated: bool,
    ignore_globs: BTreeSet<String>,
    by_type_count: BTreeMap<String, usize>,
    by_type_fields: BTreeMap<String, BTreeMap<String, Vec<Value>>>,
    warnings: Vec<String>,
}

pub(crate) fn run_adopt_command(args: &AdoptArgs, cwd: &Path, format: OutputFormat) -> i32 {
    match execute_adopt(args, cwd, format) {
        Ok(rendered) => {
            let _ = crate::write_stdout_line(&rendered);
            0
        }
        Err(err) => {
            eprintln!("{}", crate::render::render_error(&err, format));
            err.code.exit_category().exit_code()
        }
    }
}

fn execute_adopt(args: &AdoptArgs, cwd: &Path, format: OutputFormat) -> Result<String, FesError> {
    let target = match &args.path {
        Some(p) if p.is_absolute() => p.clone(),
        Some(p) => cwd.join(p),
        None => cwd.to_path_buf(),
    };
    let canonical = fs::canonicalize(&target).map_err(|e| {
        FesError::new(
            ErrorCode::NotFound,
            format!("cannot read directory '{}': {e}", target.display()),
        )
    })?;
    if !canonical.is_dir() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("'{}' is not a directory", canonical.display()),
        ));
    }

    let kb_name = resolve_kb_name(args.name.as_deref(), &canonical);
    let mut report = inspect_vault(&canonical, &kb_name)?;

    if args.write {
        let out_path = canonical.join("kb.yaml");
        if out_path.exists() {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "refusing to overwrite existing '{}' (run `fes adopt --dry-run` to preview)",
                    out_path.display()
                ),
            ));
        }
        write_new_kb_yaml(&out_path, &report.proposed_kb_yaml)?;
        report.wrote_kb_yaml = true;
    }

    render_adopt_report(&report, format)
}

fn resolve_kb_name(override_name: Option<&str>, dir: &Path) -> String {
    if let Some(raw) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        return fes2_model::EntryId::slugify(raw);
    }
    dir.file_name()
        .and_then(|s| s.to_str())
        .map(fes2_model::EntryId::slugify)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "vault".to_owned())
}

fn inspect_vault(root: &Path, kb_name: &str) -> Result<AdoptReport, FesError> {
    let existing_kb_yaml = root.join("kb.yaml").is_file();
    let has_obsidian = root.join(".obsidian").is_dir();
    let has_pyrite = root.join(".pyrite").is_dir() || existing_kb_yaml;
    let vault_kind = if has_obsidian {
        "obsidian"
    } else if has_pyrite {
        "pyrite"
    } else {
        "plain-markdown"
    }
    .to_owned();

    let mut acc = ScanAcc {
        md_files: 0,
        files_with_frontmatter: 0,
        plain_md_files: 0,
        truncated: false,
        ignore_globs: BTreeSet::new(),
        by_type_count: BTreeMap::new(),
        by_type_fields: BTreeMap::new(),
        warnings: Vec::new(),
    };
    scan_dir(root, root, 0, &mut acc);

    if existing_kb_yaml {
        acc.warnings.push(
            "existing kb.yaml detected; `fes adopt --write` refuses to overwrite it".to_owned(),
        );
    }
    if acc.truncated {
        acc.warnings.push(format!(
            "scan capped at {MAX_SCAN_FILES} Markdown files; review inferred types before writing"
        ));
    }

    let ignore_globs: Vec<String> = acc.ignore_globs.iter().cloned().collect();
    fes2_model::glob::validate_ignore_globs(&ignore_globs)?;

    let (schema, types_summary) = build_starter_schema(kb_name, &ignore_globs, &acc);
    let raw_yaml = fes2_model::yaml::to_string(&schema).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed serializing starter kb.yaml: {e}"),
        )
    })?;
    let proposed_kb_yaml = raw_yaml
        .strip_prefix("---\n")
        .unwrap_or(&raw_yaml)
        .to_owned();
    // Validate the emitted YAML round-trips through the strict v2 schema parser.
    let _ = KbSchema::parse_yaml(&proposed_kb_yaml)?;

    Ok(AdoptReport {
        path: root.display().to_string(),
        kb_name: kb_name.to_owned(),
        vault_kind,
        existing_kb_yaml,
        md_files: acc.md_files,
        files_with_frontmatter: acc.files_with_frontmatter,
        plain_md_files: acc.plain_md_files,
        truncated: acc.truncated,
        ignore_globs,
        types: types_summary,
        warnings: acc.warnings,
        proposed_kb_yaml,
        wrote_kb_yaml: false,
        modified_md_files: 0,
    })
}

fn scan_dir(root: &Path, current: &Path, depth: usize, acc: &mut ScanAcc) {
    if depth > MAX_SCAN_DEPTH || acc.truncated {
        return;
    }
    let Ok(rd) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.to_owned(), e.path())))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if name == ".git" || name == ".kb" || name == ".pyrite" {
                continue;
            }
            if KNOWN_IGNORE_DIRS
                .iter()
                .any(|d| name.eq_ignore_ascii_case(d))
            {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel_posix = rel.to_string_lossy().replace('\\', "/");
                    acc.ignore_globs.insert(format!("{rel_posix}/**"));
                }
                continue;
            }
            if name.starts_with('.') {
                continue;
            }
            scan_dir(root, &path, depth + 1, acc);
        } else if meta.is_file()
            && Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            let is_readme = path.strip_prefix(root).ok().is_some_and(|rel| {
                fes2_model::glob::is_readme_path(&rel.to_string_lossy().replace('\\', "/"))
            });
            if is_readme {
                continue;
            }
            if acc.md_files >= MAX_SCAN_FILES {
                acc.truncated = true;
                return;
            }
            inspect_markdown_file(&path, acc);
        }
    }
}

fn inspect_markdown_file(path: &Path, acc: &mut ScanAcc) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    acc.md_files += 1;
    let Some(fm_map) = parse_frontmatter_map(&raw) else {
        acc.plain_md_files += 1;
        *acc.by_type_count.entry("note".to_owned()).or_default() += 1;
        return;
    };
    acc.files_with_frontmatter += 1;
    let entry_type = fm_map
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "note".to_owned());
    *acc.by_type_count.entry(entry_type.clone()).or_default() += 1;
    let bucket = acc.by_type_fields.entry(entry_type).or_default();
    for (k, v) in fm_map {
        if UNIVERSAL_REQUIRED_FIELDS.contains(&k.as_str())
            || UNIVERSAL_OPTIONAL_FIELDS.contains(&k.as_str())
        {
            continue;
        }
        bucket.entry(k).or_default().push(v);
    }
}

fn parse_frontmatter_map(raw: &str) -> Option<serde_json::Map<String, Value>> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = trimmed.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut yaml_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        yaml_lines.push(line);
    }
    if !closed || yaml_lines.iter().all(|l| l.trim().is_empty()) {
        return None;
    }
    let val = fes2_model::yaml::parse_value(&yaml_lines.join("\n")).ok()?;
    val.as_object().cloned()
}

fn build_starter_schema(
    kb_name: &str,
    ignore_globs: &[String],
    acc: &ScanAcc,
) -> (KbSchema, BTreeMap<String, AdoptTypeSummary>) {
    let mut types = BTreeMap::new();
    let mut summary = BTreeMap::new();

    let mut type_names: BTreeSet<String> = acc.by_type_count.keys().cloned().collect();
    if type_names.is_empty() {
        type_names.insert("note".to_owned());
    }
    for etype in type_names {
        let mut fields = BTreeMap::new();
        let mut field_labels = BTreeMap::new();
        if let Some(observed) = acc.by_type_fields.get(&etype) {
            for (fname, vals) in observed {
                let ftype = infer_field_type(vals);
                field_labels.insert(fname.clone(), format!("{ftype:?}").to_lowercase());
                fields.insert(fname.clone(), plain_field(ftype));
            }
        }
        summary.insert(
            etype.clone(),
            AdoptTypeSummary {
                count: acc.by_type_count.get(&etype).copied().unwrap_or(0),
                fields: field_labels,
            },
        );
        types.insert(
            etype,
            TypeSpec {
                fields,
                ..TypeSpec::default()
            },
        );
    }

    let schema = KbSchema {
        version: 2,
        schema_version: None,
        meta_format_version: None,
        meta_fields: None,
        name: kb_name.to_owned(),
        description: Some("Starter schema generated by `fes adopt`.".to_owned()),
        read_only: false,
        strict_fields: None,
        allow_undeclared_fields: Some(true),
        ignore_globs: ignore_globs.to_vec(),
        epistemic: EpistemicPolicySpec::default(),
        context: BTreeMap::new(),
        relations: BTreeMap::new(),
        types,
        orient_profiles: BTreeMap::new(),
        archives: BTreeMap::new(),
        extra: BTreeMap::new(),
        is_schemaless: false,
        unknown_field_types: Vec::new(),
        refused_meta_fields: Vec::new(),
    };
    (schema, summary)
}

fn infer_field_type(vals: &[Value]) -> FieldType {
    let non_null: Vec<&Value> = vals.iter().filter(|v| !v.is_null()).collect();
    if non_null.is_empty() {
        return FieldType::Text;
    }
    if non_null.iter().all(|v| v.is_boolean()) {
        FieldType::Boolean
    } else if non_null.iter().all(|v| v.is_number()) {
        FieldType::Number
    } else if non_null.iter().all(|v| v.is_array()) {
        FieldType::List
    } else if non_null.iter().all(|v| v.is_object()) {
        FieldType::Object
    } else if non_null.iter().all(|v| v.is_string()) {
        FieldType::Text
    } else {
        FieldType::Any
    }
}

fn plain_field(field_type: FieldType) -> FieldSpec {
    FieldSpec {
        field_type,
        required: false,
        detail: false,
        options: Vec::new(),
        default: None,
        format: None,
        items: None,
        properties: BTreeMap::new(),
        target_types: Vec::new(),
        inverse: None,
        extra: BTreeMap::new(),
        unknown_type_name: None,
    }
}

fn write_new_kb_yaml(path: &Path, contents: &str) -> Result<(), FesError> {
    use std::io::Write;
    let io_err = |e| {
        FesError::new(
            ErrorCode::IoError,
            format!("'{path}': {e}", path = path.display()),
        )
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            FesError::new(
                ErrorCode::Conflict,
                format!("cannot create '{}': {e}", path.display()),
            )
        })?;
    file.write_all(contents.as_bytes()).map_err(io_err)?;
    file.sync_all().map_err(io_err)
}

fn render_adopt_report(report: &AdoptReport, format: OutputFormat) -> Result<String, FesError> {
    let io_err = |e: String| FesError::new(ErrorCode::IoError, e);
    match format {
        OutputFormat::Json | OutputFormat::Jsonl => {
            serde_json::to_string_pretty(report).map_err(|e| io_err(e.to_string()))
        }
        OutputFormat::Yaml => {
            fes2_model::yaml::to_string(report).map_err(|e| io_err(e.to_string()))
        }
        OutputFormat::Text | OutputFormat::Agent | OutputFormat::Ids | OutputFormat::Markdown => {
            Ok(render_adopt_text(report))
        }
    }
}

fn render_adopt_text(r: &AdoptReport) -> String {
    use std::fmt::Write as _;
    let mut out = format!(
        "Vault: {} ({})\nName: {}\nMarkdown files: {} ({} with frontmatter, {} plain)\n",
        r.path, r.vault_kind, r.kb_name, r.md_files, r.files_with_frontmatter, r.plain_md_files
    );
    if !r.ignore_globs.is_empty() {
        let _ = writeln!(out, "Suggested ignore_globs: {}", r.ignore_globs.join(", "));
    }
    if !r.types.is_empty() {
        out.push_str("Inferred types:\n");
        for (tname, info) in &r.types {
            let fields = info
                .fields
                .iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect::<Vec<_>>()
                .join(", ");
            let label = if fields.is_empty() { "(none)" } else { &fields };
            let _ = writeln!(out, "  - {tname} ({} files) fields: {label}", info.count);
        }
    }
    for w in &r.warnings {
        let _ = writeln!(out, "Warning: {w}");
    }
    let _ = writeln!(
        out,
        "\n--- Proposed kb.yaml (v2) ---\n{}",
        r.proposed_kb_yaml.trim_end()
    );
    let tail = if r.wrote_kb_yaml {
        "\nWrote kb.yaml. No .md files were modified.\n"
    } else {
        "\nDry run only: no files were written and no .md files were modified. Re-run with `--write` to create kb.yaml.\n"
    };
    out.push_str(tail);
    out
}

#[cfg(test)]
mod tests {
    use super::{execute_adopt, AdoptArgs};
    use crate::cli_meta_args::OutputFormat;
    use fes2_model::{ErrorCode, KbSchema};
    use serde_json::Value;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn adopt_dry_run_obsidian_vault_is_non_destructive_and_valid_v2() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".obsidian")).unwrap();
        fs::write(root.join(".obsidian/app.json"), "{}").unwrap();
        fs::create_dir_all(root.join(".trash")).unwrap();
        fs::write(root.join(".trash/old.md"), "deleted").unwrap();

        let decision_md =
            "---\ntitle: Use Rust\ntype: decision\npriority: 2\nreviewed: true\n---\nFast.\n";
        let empty_fm_md = "---\n---\nBody with horizontal rule.\n---\nMore text.\n";
        let plain_md = "# Scratch Note\n\nPlain markdown body.\n";
        fs::write(root.join("decision.md"), decision_md).unwrap();
        fs::write(root.join("empty-fm.md"), empty_fm_md).unwrap();
        fs::write(root.join("scratch.md"), plain_md).unwrap();

        let args = AdoptArgs {
            path: Some(root.to_path_buf()),
            dry_run: true,
            write: false,
            name: Some("my-vault".to_owned()),
        };
        let rendered = execute_adopt(&args, root, OutputFormat::Json).unwrap();
        let v: Value = serde_json::from_str(&rendered).unwrap();

        assert_eq!(v["vault_kind"], "obsidian");
        assert_eq!(v["kb_name"], "my-vault");
        assert_eq!(v["md_files"], 3);
        assert_eq!(v["files_with_frontmatter"], 1);
        assert_eq!(v["plain_md_files"], 2);
        assert_eq!(v["wrote_kb_yaml"], false);
        assert_eq!(v["modified_md_files"], 0);

        let globs: Vec<&str> = v["ignore_globs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(globs.contains(&".obsidian/**"));
        assert!(globs.contains(&".trash/**"));

        let proposed = v["proposed_kb_yaml"].as_str().unwrap();
        let schema = KbSchema::parse_yaml(proposed).unwrap();
        assert_eq!(schema.version, 2);
        assert!(schema.types.contains_key("decision"));
        assert!(schema.types.contains_key("note"));

        assert!(!root.join("kb.yaml").exists());
        assert_eq!(
            fs::read_to_string(root.join("decision.md")).unwrap(),
            decision_md
        );
        assert_eq!(
            fs::read_to_string(root.join("scratch.md")).unwrap(),
            plain_md
        );
    }

    #[test]
    fn adopt_write_creates_kb_yaml_refuses_overwrite_and_preserves_notes() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let note = "# Hello\n\nBody stays untouched.\n";
        fs::write(root.join("hello.md"), note).unwrap();

        let args = AdoptArgs {
            path: Some(root.to_path_buf()),
            dry_run: false,
            write: true,
            name: None,
        };
        let rendered = execute_adopt(&args, root, OutputFormat::Json).unwrap();
        let v: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(v["vault_kind"], "plain-markdown");
        assert_eq!(v["wrote_kb_yaml"], true);

        let kb_yaml = fs::read_to_string(root.join("kb.yaml")).unwrap();
        let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
        assert_eq!(schema.version, 2);
        assert_eq!(fs::read_to_string(root.join("hello.md")).unwrap(), note);

        let err = execute_adopt(&args, root, OutputFormat::Json).unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
    }
}
