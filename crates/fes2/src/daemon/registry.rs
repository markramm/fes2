//! The `daemons.json` file that lists running `fes serve` processes, which is how the CLI finds a
//! daemon's socket for its working directory. Updates hold a file lock and replace the file with
//! a rename.
//!
//! The format matches the `@pyrite-wiki/fes2-launcher` v1 registry schema
//! (`{ "version": 1, "daemons": [...] }`), so `fes serve`, the CLI and the TypeScript companion
//! apps share one table of live daemons.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonRegistryEntry {
    pub library: String,
    pub cwd: String,
    pub pid: u32,
    pub http_addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<String>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fes_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DaemonsRegistryFile {
    version: u32,
    #[serde(default)]
    daemons: Vec<DaemonRegistryEntry>,
}

impl Default for DaemonsRegistryFile {
    fn default() -> Self {
        Self {
            version: 1,
            daemons: Vec::new(),
        }
    }
}

/// RAII handle that unregisters a daemon entry from `daemons.json` on shutdown or drop.
pub(crate) struct DaemonRegistryGuard {
    registry_path: PathBuf,
    pid: u32,
    http_addr: String,
}

impl Drop for DaemonRegistryGuard {
    fn drop(&mut self) {
        let _ = unregister_daemon(&self.registry_path, self.pid, &self.http_addr);
    }
}

/// Resolves the `daemons.json` path adjacent to `token_file` (or the default state dir).
pub(crate) fn registry_path_for_token_file(token_file: &Path) -> PathBuf {
    if let Some(parent) = token_file.parent().filter(|p| !p.as_os_str().is_empty()) {
        return parent.join("daemons.json");
    }
    default_daemons_json_path()
}

pub(crate) fn default_daemons_json_path() -> PathBuf {
    let non_empty_env =
        |key: &str| std::env::var_os(key).filter(|s| !s.to_string_lossy().trim().is_empty());
    if let Some(dir) = non_empty_env("FES2_STATE_DIR") {
        return PathBuf::from(dir).join("daemons.json");
    }
    if let Some(dir) = non_empty_env("XDG_STATE_HOME") {
        return PathBuf::from(dir).join("fes2").join("daemons.json");
    }
    let home = non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local")
        .join("state")
        .join("fes2")
        .join("daemons.json")
}

pub(crate) fn register_daemon_for_handle(
    registry_path: PathBuf,
    library: &str,
    cwd: &Path,
    http_addr: &str,
    socket_path: Option<&Path>,
    token_file: &Path,
) -> Option<DaemonRegistryGuard> {
    let pid = std::process::id();
    let canon_cwd = fs::canonicalize(cwd)
        .unwrap_or_else(|_| cwd.to_path_buf())
        .display()
        .to_string();
    let entry = DaemonRegistryEntry {
        library: library.to_owned(),
        cwd: canon_cwd,
        pid,
        http_addr: http_addr.to_owned(),
        socket_path: socket_path.map(|p| p.display().to_string()),
        token_file: Some(token_file.display().to_string()),
        started_at: Utc::now().to_rfc3339(),
        fes_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
    };
    if register_daemon(&registry_path, entry).is_err() {
        return None;
    }
    Some(DaemonRegistryGuard {
        registry_path,
        pid,
        http_addr: http_addr.to_owned(),
    })
}

pub fn register_daemon(registry_path: &Path, entry: DaemonRegistryEntry) -> std::io::Result<()> {
    with_locked_registry(registry_path, |reg| {
        reg.daemons.retain(|d| {
            is_pid_alive(d.pid)
                && !(d.pid == entry.pid && d.http_addr == entry.http_addr)
                && d.http_addr != entry.http_addr
        });
        reg.daemons.push(entry);
    })
}

pub fn unregister_daemon(registry_path: &Path, pid: u32, http_addr: &str) -> std::io::Result<()> {
    with_locked_registry(registry_path, |reg| {
        reg.daemons
            .retain(|d| is_pid_alive(d.pid) && !(d.pid == pid && d.http_addr == http_addr));
    })
}

/// Finds a live daemon Unix socket in `daemons.json` whose canonical `cwd` matches or contains `cwd`.
#[cfg(unix)]
pub(crate) fn discover_matching_socket(cwd: &Path) -> Option<PathBuf> {
    let reg_path = default_daemons_json_path();
    discover_matching_socket_in(&reg_path, cwd)
}

#[cfg(unix)]
pub(crate) fn discover_matching_socket_in(registry_path: &Path, cwd: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(registry_path).ok()?;
    let reg: DaemonsRegistryFile = serde_json::from_str(&raw).ok()?;
    let canon_cwd = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let expected_lib = std::env::var("FES2_LIBRARY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in reg.daemons {
        if let Some(lib) = expected_lib.as_deref() {
            if entry.library != lib {
                continue;
            }
        }
        let Some(sock_str) = entry.socket_path.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let sock = PathBuf::from(sock_str);
        if !sock.exists() || !is_pid_alive(entry.pid) {
            continue;
        }
        let daemon_cwd = fs::canonicalize(&entry.cwd).unwrap_or_else(|_| PathBuf::from(&entry.cwd));
        if canon_cwd.starts_with(&daemon_cwd) {
            let depth = daemon_cwd.as_os_str().len();
            if best.as_ref().is_none_or(|(d, _)| depth > *d) {
                best = Some((depth, sock));
            }
        }
    }
    best.map(|(_, sock)| sock)
}

fn with_locked_registry<F>(registry_path: &Path, mutate: F) -> std::io::Result<()>
where
    F: FnOnce(&mut DaemonsRegistryFile),
{
    let parent = registry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let lock_path = parent.join("daemons.json.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)?;
    lock_file.lock()?;

    let mut reg = fs::read_to_string(registry_path)
        .ok()
        .and_then(|s| serde_json::from_str::<DaemonsRegistryFile>(&s).ok())
        .unwrap_or_default();
    reg.version = 1;
    mutate(&mut reg);

    let payload = serde_json::to_string_pretty(&reg)
        .map_err(|e| std::io::Error::other(format!("serialize daemons.json: {e}")))?;
    let tmp_name = format!(
        ".daemons.json.tmp.{}.{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let tmp_path = parent.join(tmp_name);
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)?;
    f.write_all(payload.as_bytes())?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp_path, registry_path)?;
    let _ = lock_file.unlock();
    Ok(())
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        true
    }
}
