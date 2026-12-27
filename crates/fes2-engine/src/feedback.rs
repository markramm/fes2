//! `fes feedback`: write a friction note as a Markdown file in a feedback directory.

use crate::library::LibraryContext;
use chrono::Utc;
use fes2_model::{EntryId, ErrorCode, FeedbackOutcome, FeedbackRequest, FesError};
use std::path::{Path, PathBuf};

pub(crate) fn reject_feedback_into_read_only_mount(
    ctx: &LibraryContext,
    dir: &Path,
) -> Result<(), FesError> {
    let resolved = resolve_path_for_containment(dir);
    for handle in ctx.handles() {
        if !handle.is_read_only() {
            continue;
        }
        let canon_root = std::fs::canonicalize(handle.root_dir())
            .unwrap_or_else(|_| handle.root_dir().to_path_buf());
        if resolved == canon_root || resolved.starts_with(&canon_root) {
            return Err(FesError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "knowledge base '{}' is read_only; permission 'write' denied for feedback target '{}'",
                    handle.name(),
                    dir.display()
                ),
            ));
        }
    }
    Ok(())
}

fn resolve_path_for_containment(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(p) => cur.push(p.as_os_str()),
            std::path::Component::RootDir => cur.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if cur.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&cur) {
                        cur = canon;
                    }
                }
                cur.pop();
            }
            std::path::Component::Normal(seg) => {
                cur.push(seg);
                if cur.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&cur) {
                        cur = canon;
                    }
                }
            }
        }
    }
    cur
}

pub fn exec_feedback(req: &FeedbackRequest) -> Result<FeedbackOutcome, FesError> {
    std::fs::create_dir_all(&req.dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let base_slug = EntryId::slugify(&req.slug);
    let date_prefix = Utc::now().format("%Y-%m-%d").to_string();
    let worked = req.worked_well.as_deref().unwrap_or("(none recorded)");
    let mut attempt = 1u32;
    let (slug, path) = loop {
        let slug = if attempt == 1 {
            base_slug.clone()
        } else {
            format!("{base_slug}-{attempt}")
        };
        let filename = format!("{date_prefix}-{slug}.md");
        let path = req.dir.join(&filename);
        let md = format!(
            "---\ndate: \"{date_prefix}\"\nslug: {slug}\npersona: {}\n---\n\n# Usability Feedback: {slug}\n\n## Command / Task Context\n\n{}\n\n## Friction Observed\n\n{}\n\n## What Worked Well\n\n{worked}\n",
            req.persona, req.command_context, req.friction
        );
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(e) = file.write_all(md.as_bytes()).and_then(|()| file.sync_all()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(FesError::new(ErrorCode::IoError, e.to_string()));
                }
                break (slug, path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.checked_add(1).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!(
                            "exhausted feedback filename suffixes for '{date_prefix}-{base_slug}'"
                        ),
                    )
                })?;
            }
            Err(e) => return Err(FesError::new(ErrorCode::IoError, e.to_string())),
        }
    };
    Ok(FeedbackOutcome {
        path: path.to_string_lossy().into_owned(),
        slug,
    })
}
