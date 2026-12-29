//! `fes kb` and `fes library`: list, add, remove, discover and import registered KBs, and trust
//! or compare library files. Runs the registry call and prints the result in the chosen format.

use crate::cli::args::{KbSubcommand, LibrarySubcommand, OutputFormat};
use crate::cli::library_drift::{
    render_diff_ids, render_diff_markdown, render_diff_text, render_which_ids,
    render_which_markdown, render_which_text,
};
use crate::render::markdown::esc_cell;
use crate::render::render_error;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use fes2_engine::{
    add_registered_kb_with_force, discover_and_register_kbs, import_v1_registry, library_diff,
    library_which, list_registered_kbs, list_registered_libraries, remove_registered_kb,
    trust_library_file, untrust_library_file,
};
use fes2_model::{
    FesError, KbDiscoverOutcome, KbImportV1Outcome, KbListOutcome, KbRegistryWriteOutcome,
    LibraryListOutcome, LibraryTrustOutcome, LibraryUntrustOutcome, RegistryOutcome,
};
use std::path::Path;

pub(crate) fn run_kb_command(action: &KbSubcommand, cwd: &Path, format: OutputFormat) -> i32 {
    let result: Result<RegistryOutcome, FesError> = match action {
        KbSubcommand::List { library } => {
            list_registered_kbs(library.as_deref()).map(RegistryOutcome::List)
        }
        KbSubcommand::Add {
            name,
            path,
            library,
            force,
        } => add_registered_kb_with_force(cwd, name, path, library.as_deref(), *force)
            .map(RegistryOutcome::Write),
        KbSubcommand::Remove { name, library } => {
            remove_registered_kb(name, library.as_deref()).map(RegistryOutcome::Write)
        }
        KbSubcommand::Discover { root, library } => {
            discover_and_register_kbs(cwd, root, library.as_deref()).map(RegistryOutcome::Discover)
        }
        KbSubcommand::ImportV1 {
            path,
            library,
            dry_run,
            skip_missing,
        } => import_v1_registry(cwd, path, library.as_deref(), *dry_run, *skip_missing)
            .map(RegistryOutcome::ImportV1),
    };
    emit_registry_result(result, format)
}

pub(crate) fn run_library_command(
    action: &LibrarySubcommand,
    cwd: &Path,
    explicit_cwd: bool,
    format: OutputFormat,
) -> i32 {
    let result = match action {
        LibrarySubcommand::List => list_registered_libraries(cwd).map(RegistryOutcome::LibraryList),
        LibrarySubcommand::Trust { path } => {
            trust_library_file(cwd, path.as_deref()).map(RegistryOutcome::Trust)
        }
        LibrarySubcommand::Untrust { path } => {
            untrust_library_file(cwd, path.as_deref()).map(RegistryOutcome::Untrust)
        }
        LibrarySubcommand::Which => library_which(cwd, explicit_cwd).map(RegistryOutcome::Which),
        LibrarySubcommand::Diff { other } => {
            library_diff(cwd, explicit_cwd, other.as_deref()).map(RegistryOutcome::Diff)
        }
    };
    emit_registry_result(result, format)
}

fn emit_registry_result(result: Result<RegistryOutcome, FesError>, format: OutputFormat) -> i32 {
    match result {
        Ok(outcome) => {
            let rendered = render_registry_outcome(&outcome, format);
            if !rendered.is_empty() || !matches!(format, OutputFormat::Ids | OutputFormat::Jsonl) {
                let _ = crate::write_stdout_line(&rendered);
            }
            0
        }
        Err(err) => {
            eprintln!("{}", render_error(&err, format));
            err.code.exit_category().exit_code()
        }
    }
}

fn render_registry_outcome(outcome: &RegistryOutcome, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => render_registry_jsonl(outcome),
        OutputFormat::Yaml => {
            fes2_model::yaml::to_string(outcome).unwrap_or_else(|_| "---\n".to_owned())
        }
        OutputFormat::Ids => render_registry_ids(outcome),
        OutputFormat::Text | OutputFormat::Agent => s_ml(&render_registry_text(outcome)),
        OutputFormat::Markdown => s_ml(&render_registry_markdown(outcome)),
    }
}

fn render_registry_jsonl(outcome: &RegistryOutcome) -> String {
    match outcome {
        RegistryOutcome::List(l) => l
            .kbs
            .iter()
            .filter_map(|k| serde_json::to_string(k).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::Discover(d) => d
            .discovered
            .iter()
            .filter_map(|item| serde_json::to_string(item).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::ImportV1(imp) => imp
            .entries
            .iter()
            .filter_map(|item| serde_json::to_string(item).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::LibraryList(ll) => ll
            .libraries
            .iter()
            .filter_map(|item| serde_json::to_string(item).ok())
            .collect::<Vec<_>>()
            .join("\n"),
        other @ (RegistryOutcome::Write(_)
        | RegistryOutcome::Trust(_)
        | RegistryOutcome::Untrust(_)
        | RegistryOutcome::Which(_)
        | RegistryOutcome::Diff(_)) => {
            serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned())
        }
    }
}

fn render_registry_ids(outcome: &RegistryOutcome) -> String {
    match outcome {
        RegistryOutcome::List(l) => l
            .kbs
            .iter()
            .map(|k| format!("{}:{}", s_in(&k.library), s_in(&k.kb)))
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::Write(w) => format!("{}:{}", s_in(&w.library), s_in(&w.kb)),
        RegistryOutcome::Discover(d) => d
            .discovered
            .iter()
            .map(|item| format!("{}:{}", s_in(&d.library), s_in(&item.kb)))
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::ImportV1(imp) => imp
            .entries
            .iter()
            .filter(|item| item.action != "skipped")
            .map(|item| format!("{}:{}", s_in(&imp.library), s_in(&item.kb)))
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::Trust(t) => s_in(&t.trusted_file),
        RegistryOutcome::Untrust(u) => s_in(&u.untrusted_file),
        RegistryOutcome::LibraryList(ll) => ll
            .libraries
            .iter()
            .map(|lib| s_in(&lib.name))
            .collect::<Vec<_>>()
            .join("\n"),
        RegistryOutcome::Which(w) => render_which_ids(w),
        RegistryOutcome::Diff(d) => render_diff_ids(d),
    }
}

fn render_registry_text(outcome: &RegistryOutcome) -> String {
    match outcome {
        RegistryOutcome::List(l) => render_list_text(l),
        RegistryOutcome::Write(w) => render_write_text(w),
        RegistryOutcome::Discover(d) => render_discover_text(d),
        RegistryOutcome::ImportV1(imp) => render_import_v1_text(imp),
        RegistryOutcome::Trust(t) => render_trust_text(t),
        RegistryOutcome::Untrust(u) => render_untrust_text(u),
        RegistryOutcome::LibraryList(ll) => render_library_list_text(ll),
        RegistryOutcome::Which(w) => render_which_text(w),
        RegistryOutcome::Diff(d) => render_diff_text(d),
    }
}

fn render_list_text(l: &KbListOutcome) -> String {
    let mut lines = vec![format!("config: {}", s_in(&l.config_path))];
    if let Some(def) = &l.default_library {
        lines.push(format!("default_library: {}", s_in(def)));
    }
    if l.kbs.is_empty() {
        lines.push("kbs: (none)".to_owned());
    } else {
        for k in &l.kbs {
            let def_tag = if k.is_default_library {
                " [default]"
            } else {
                ""
            };
            let status_tag = if k.exists { "" } else { " [missing]" };
            lines.push(format!(
                "  {}:{}{def_tag}{status_tag} -> {}",
                s_in(&k.library),
                s_in(&k.kb),
                s_in(&k.resolved_path)
            ));
        }
    }
    if !l.trusted_library_files.is_empty() {
        lines.push("trusted_library_files:".to_owned());
        for tf in &l.trusted_library_files {
            lines.push(format!("  - {}", s_in(tf)));
        }
    }
    lines.join("\n")
}

fn render_write_text(w: &KbRegistryWriteOutcome) -> String {
    let base = format!(
        "[{}] {} KB '{}' ({}) in {}",
        s_in(&w.library),
        s_in(&w.action),
        s_in(&w.kb),
        s_in(&w.path),
        s_in(&w.config_path)
    );
    match &w.replaced {
        Some(rep) => format!("{base} (replaced: {})", s_in(rep)),
        None => base,
    }
}

fn render_discover_text(d: &KbDiscoverOutcome) -> String {
    let conflicts = d
        .discovered
        .iter()
        .filter(|i| i.action == "conflict")
        .count();
    let conflict_part = if conflicts > 0 {
        format!(", conflicts={conflicts}")
    } else {
        String::new()
    };
    let mut lines = vec![format!(
        "[{}] discovered {} KB(s) under {} (added={}, existing={}{conflict_part})",
        s_in(&d.library),
        d.discovered.len(),
        s_in(&d.root),
        d.added_count,
        d.existing_count
    )];
    for item in &d.discovered {
        lines.push(format!(
            "  {} [{}] -> {}",
            s_in(&item.kb),
            s_in(&item.action),
            s_in(&item.path)
        ));
    }
    lines.join("\n")
}

fn render_import_v1_text(imp: &KbImportV1Outcome) -> String {
    let dry_tag = if imp.dry_run { " [dry-run]" } else { "" };
    let mut lines = vec![format!(
        "[{}] imported v1 config {}{} -> {} (added={}, existing={}, conflicts={}, skipped={})",
        s_in(&imp.library),
        s_in(&imp.source_config),
        dry_tag,
        s_in(&imp.config_path),
        imp.added_count,
        imp.existing_count,
        imp.conflict_count,
        imp.skipped_count
    )];
    for item in &imp.entries {
        let mut notes = Vec::new();
        if item.read_only == Some(true) {
            notes.push("read_only".to_owned());
        }
        if let Some(desc) = &item.description {
            notes.push(s_in(desc));
        }
        if let Some(reason) = &item.reason {
            notes.push(s_in(reason));
        }
        let suffix = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join("; "))
        };
        lines.push(format!(
            "  {} [{}] -> {}{}",
            s_in(&item.kb),
            s_in(&item.action),
            s_in(&item.path),
            suffix
        ));
    }
    lines.join("\n")
}

fn render_trust_text(t: &LibraryTrustOutcome) -> String {
    let tag = if t.already_trusted {
        "already trusted"
    } else {
        "trusted"
    };
    format!(
        "{tag} library '{}' ({}) in {}",
        s_in(&t.library),
        s_in(&t.trusted_file),
        s_in(&t.config_path)
    )
}

fn render_untrust_text(u: &LibraryUntrustOutcome) -> String {
    let lib_part = u
        .library
        .as_deref()
        .map(|l| format!(" library '{}'", s_in(l)))
        .unwrap_or_default();
    format!(
        "untrusted{lib_part} ({}) in {}",
        s_in(&u.untrusted_file),
        s_in(&u.config_path)
    )
}

fn render_library_list_text(ll: &LibraryListOutcome) -> String {
    let mut lines = vec![format!("config: {}", s_in(&ll.config_path))];
    if let Some(def) = &ll.default_library {
        lines.push(format!("default_library: {}", s_in(def)));
    }
    if ll.libraries.is_empty() {
        lines.push("libraries: (none)".to_owned());
    } else {
        lines.push("libraries:".to_owned());
        for lib in &ll.libraries {
            let def_tag = if lib.is_default { " [default]" } else { "" };
            let kbs: Vec<String> = lib.kbs.iter().map(|k| s_in(k)).collect();
            lines.push(format!(
                "  {}{def_tag} ({} KB(s)): {}",
                s_in(&lib.name),
                lib.kb_count,
                if kbs.is_empty() {
                    "(none)".to_owned()
                } else {
                    kbs.join(", ")
                }
            ));
        }
    }
    if !ll.trusted_library_files.is_empty() {
        lines.push("trusted_library_files:".to_owned());
        for tf in &ll.trusted_library_files {
            let status = if tf.exists { "" } else { " [missing]" };
            let lib_tag = tf
                .library_name
                .as_deref()
                .map(|n| format!(" ({})", s_in(n)))
                .unwrap_or_default();
            lines.push(format!("  - {}{lib_tag}{status}", s_in(&tf.resolved_path)));
        }
    }
    lines.join("\n")
}

fn render_registry_markdown(outcome: &RegistryOutcome) -> String {
    match outcome {
        RegistryOutcome::List(l) => {
            let mut lines = vec![
                "## Registered Knowledge Bases".to_owned(),
                String::new(),
                format!("- Config: `{}`", s_in(&l.config_path)),
            ];
            if let Some(def) = &l.default_library {
                lines.push(format!("- Default library: `{}`", s_in(def)));
            }
            lines.push(String::new());
            if l.kbs.is_empty() {
                lines.push("_No knowledge bases registered._".to_owned());
            } else {
                lines.push("| Library | KB | Default | Exists | Path |".to_owned());
                lines.push("| --- | --- | --- | --- | --- |".to_owned());
                for k in &l.kbs {
                    lines.push(format!(
                        "| `{}` | `{}` | {} | {} | `{}` |",
                        esc_cell(&k.library),
                        esc_cell(&k.kb),
                        k.is_default_library,
                        k.exists,
                        esc_cell(&k.resolved_path)
                    ));
                }
            }
            lines.join("\n")
        }
        RegistryOutcome::Write(w) => {
            let base = format!(
                "- **{}** `{}:{}` (`{}`) in `{}`",
                s_in(&w.action),
                s_in(&w.library),
                s_in(&w.kb),
                s_in(&w.path),
                s_in(&w.config_path)
            );
            match &w.replaced {
                Some(rep) => format!("{base} _(replaced: {})_", s_in(rep)),
                None => base,
            }
        }
        RegistryOutcome::Discover(d) => render_discover_markdown(d),
        RegistryOutcome::ImportV1(imp) => render_import_v1_markdown(imp),
        RegistryOutcome::Trust(t) => format!(
            "- **{}** library `{}` (`{}`) in `{}`",
            if t.already_trusted {
                "already trusted"
            } else {
                "trusted"
            },
            s_in(&t.library),
            s_in(&t.trusted_file),
            s_in(&t.config_path)
        ),
        RegistryOutcome::Untrust(u) => {
            let lib_part = u
                .library
                .as_deref()
                .map(|l| format!(" library `{}`", s_in(l)))
                .unwrap_or_default();
            format!(
                "- **untrusted**{lib_part} (`{}`) in `{}`",
                s_in(&u.untrusted_file),
                s_in(&u.config_path)
            )
        }
        RegistryOutcome::LibraryList(ll) => render_library_list_markdown(ll),
        RegistryOutcome::Which(w) => render_which_markdown(w),
        RegistryOutcome::Diff(d) => render_diff_markdown(d),
    }
}

fn render_discover_markdown(d: &KbDiscoverOutcome) -> String {
    let conflicts = d
        .discovered
        .iter()
        .filter(|i| i.action == "conflict")
        .count();
    let conflict_part = if conflicts > 0 {
        format!(", conflicts: {conflicts}")
    } else {
        String::new()
    };
    let mut lines = vec![
        format!("## Discovered Knowledge Bases (`{}`)", esc_cell(&d.library)),
        String::new(),
        format!(
            "- Root: `{}` (added: {}, existing: {}{conflict_part})",
            esc_cell(&d.root),
            d.added_count,
            d.existing_count
        ),
        String::new(),
    ];
    if d.discovered.is_empty() {
        lines.push("_No `kb.yaml` directories found._".to_owned());
    } else {
        lines.push("| KB | Action | Path |".to_owned());
        lines.push("| --- | --- | --- |".to_owned());
        for item in &d.discovered {
            lines.push(format!(
                "| `{}` | {} | `{}` |",
                esc_cell(&item.kb),
                esc_cell(&item.action),
                esc_cell(&item.path)
            ));
        }
    }
    lines.join("\n")
}

fn render_import_v1_markdown(imp: &KbImportV1Outcome) -> String {
    let dry_tag = if imp.dry_run { " _(dry-run)_" } else { "" };
    let mut lines = vec![
        format!(
            "## Import v1 Registry (`{}`){dry_tag}",
            esc_cell(&imp.library)
        ),
        String::new(),
        format!("- Source: `{}`", esc_cell(&imp.source_config)),
        format!("- Config: `{}`", esc_cell(&imp.config_path)),
        format!(
            "- Summary: added={}, existing={}, conflicts={}, skipped={}",
            imp.added_count, imp.existing_count, imp.conflict_count, imp.skipped_count
        ),
        String::new(),
    ];
    if imp.entries.is_empty() {
        lines.push("_No knowledge bases listed in v1 config._".to_owned());
    } else {
        lines.push("| KB | Action | Path | Notes |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for item in &imp.entries {
            let mut notes = Vec::new();
            if item.read_only == Some(true) {
                notes.push("read_only".to_owned());
            }
            if let Some(desc) = &item.description {
                notes.push(desc.clone());
            }
            if let Some(reason) = &item.reason {
                notes.push(reason.clone());
            }
            lines.push(format!(
                "| `{}` | {} | `{}` | {} |",
                esc_cell(&item.kb),
                esc_cell(&item.action),
                esc_cell(&item.path),
                esc_cell(&notes.join("; "))
            ));
        }
    }
    lines.join("\n")
}

fn render_library_list_markdown(ll: &LibraryListOutcome) -> String {
    let mut lines = vec![
        "## Registered Libraries".to_owned(),
        String::new(),
        format!("- Config: `{}`", s_in(&ll.config_path)),
    ];
    if let Some(def) = &ll.default_library {
        lines.push(format!("- Default library: `{}`", s_in(def)));
    }
    lines.push(String::new());
    if ll.libraries.is_empty() {
        lines.push("_No libraries configured._".to_owned());
    } else {
        lines.push("| Library | Default | KBs | Names |".to_owned());
        lines.push("| --- | --- | ---: | --- |".to_owned());
        for lib in &ll.libraries {
            let names = if lib.kbs.is_empty() {
                "-".to_owned()
            } else {
                lib.kbs.join(", ")
            };
            lines.push(format!(
                "| `{}` | {} | {} | {} |",
                esc_cell(&lib.name),
                lib.is_default,
                lib.kb_count,
                esc_cell(&names)
            ));
        }
    }
    if !ll.trusted_library_files.is_empty() {
        lines.push(String::new());
        lines.push("### Trusted Library Files".to_owned());
        lines.push(String::new());
        lines.push("| Library | Exists | Path |".to_owned());
        lines.push("| --- | --- | --- |".to_owned());
        for tf in &ll.trusted_library_files {
            lines.push(format!(
                "| {} | {} | `{}` |",
                esc_cell(tf.library_name.as_deref().unwrap_or("-")),
                tf.exists,
                esc_cell(&tf.resolved_path)
            ));
        }
    }
    lines.join("\n")
}
