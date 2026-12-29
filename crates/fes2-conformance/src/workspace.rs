//! Temporary copies of KBs, each committed to a new git repository.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::adapter::KbCopy;
use crate::command::last_words;
use crate::process::{self, Limits};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Create the folders of a copy: `<scratch>/kb`, with nothing in it.
pub(crate) fn empty_copy(scratch: PathBuf, fixture: String) -> io::Result<KbCopy> {
    let dir = scratch.join("kb");
    fs::create_dir_all(&dir)?;
    Ok(KbCopy {
        dir,
        scratch,
        fixture,
    })
}

/// Copy the files under `from` into the folder `to`. A symbolic link stays one.
pub(crate) fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            copy_link(&entry.path(), &target)?;
            continue;
        }
        if kind.is_dir() {
            copy_files(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

#[cfg(windows)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}

/// Commit everything in `dir` to a new repository there, as nobody in particular.
///
/// The user's own git setup must not change what is graded, so no hook, template, signature or
/// background job of theirs runs.
pub(crate) fn commit_all(dir: &Path) -> Result<(), String> {
    for args in [
        &["init", "--quiet", "--template="][..],
        &["add", "--all"],
        &["commit", "--quiet", "--allow-empty", "-m", "fixture"],
    ] {
        let mut command = Command::new("git");
        command.current_dir(dir);
        for (name, _) in std::env::vars_os() {
            // A git hook that runs this sets GIT_DIR, and would have us commit to its repository.
            let text = name.to_string_lossy();
            if text.starts_with("GIT_") && text != "GIT_EXEC_PATH" {
                command.env_remove(name);
            }
        }
        for setting in [
            "user.name=conformance",
            "user.email=conformance@invalid",
            "commit.gpgsign=false",
            "core.hooksPath=.git/no-hooks",
            "core.fsmonitor=false",
            "gc.auto=0",
            "maintenance.auto=false",
        ] {
            command.args(["-c", setting]);
        }
        command.args(args);
        process::run(command, &Limits::time(GIT_TIMEOUT), |ended| {
            if ended.status.success() {
                Ok(())
            } else {
                Err(last_words(ended))
            }
        })
        .map_err(|why| format!("git {}: {why}", args.join(" ")))?;
    }
    Ok(())
}

/// The bytes of every file in the KB but git's own, by path, whether a tool lists it or not.
pub(crate) fn all_bytes(kb: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    collect(kb, "", &mut files)?;
    Ok(files)
}

fn collect(dir: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if prefix.is_empty() && name == ".git" {
            continue;
        }
        let path = format!("{prefix}{name}");
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(io::Error::other(format!(
                "{path}: unexpected symbolic link"
            )));
        }
        if kind.is_dir() {
            collect(&entry.path(), &format!("{path}/"), files)?;
        } else if kind.is_file() {
            // Not a socket or a named pipe: a tool may leave one, and reading a pipe never ends.
            files.insert(path, fs::read(entry.path())?);
        }
    }
    Ok(())
}
