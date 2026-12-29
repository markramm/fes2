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

/// Copy the fixture in `from` into the new folder `to`.
///
/// The copy must not lead back out: git would commit to the repository a `.git` file names, and
/// deleting `.kb/meta/` would delete the ledgers a linked `.kb` leads to.
pub(crate) fn copy_fixture(from: &Path, to: &Path) -> io::Result<()> {
    if from.join(".git").symlink_metadata().is_ok() {
        return Err(io::Error::other("a fixture may not hold `.git`"));
    }
    let linked = |path: PathBuf| path.symlink_metadata().is_ok_and(|file| file.is_symlink());
    if linked(from.join(".kb")) {
        return Err(io::Error::other("a fixture's `.kb` may not be a link"));
    }
    copy_files(from, to)
}

/// Copy the files under `from` into the folder `to`. A symbolic link stays one.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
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
/// The user's own git setup must not change what is graded, so none of it is read.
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
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command.env("GIT_CONFIG_GLOBAL", dir.join(".git").join("no-config"));
        for setting in [
            "user.name=conformance",
            "user.email=conformance@invalid",
            "core.hooksPath=.git/no-hooks",
            // These two are read from the user's folder even without a config file.
            "core.attributesFile=.git/no-attributes",
            "core.excludesFile=.git/no-excludes",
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
