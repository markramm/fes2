#![allow(dead_code, clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_surfaces::daemon::DaemonConfig;
use serde_json::Value;
use std::ffi::OsStr;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

/// Isolated temporary cache + state directory for surface/CLI/daemon integration tests.
pub struct TestCache {
    _dir: TempDir,
    cache_path: PathBuf,
    state_path: PathBuf,
}

impl TestCache {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let cache_path = dir.path().join("cache");
        let state_path = dir.path().join("state");
        let _ = std::fs::create_dir_all(&cache_path);
        let _ = std::fs::create_dir_all(&state_path);
        Self {
            _dir: dir,
            cache_path,
            state_path,
        }
    }

    pub fn path(&self) -> &Path {
        &self.cache_path
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    pub fn engine(&self, cwd: impl Into<PathBuf>) -> Engine {
        Engine::new(cwd).with_cache_dir(&self.cache_path)
    }

    pub fn daemon_config(
        &self,
        cwd: impl Into<PathBuf>,
        token_file: Option<PathBuf>,
        authorizer: Option<Arc<dyn Authorizer>>,
    ) -> DaemonConfig {
        DaemonConfig {
            cwd: cwd.into(),
            cache_dir: Some(self.cache_path.clone()),
            bind: "127.0.0.1:0".to_owned(),
            socket: None,
            token_file: token_file.or_else(|| Some(self.state_path.join("serve.token"))),
            sync_interval_ms: 500,
            authorizer,
        }
    }

    pub fn fes_command(&self, bin: &str, cwd: &Path) -> Command {
        let mut cmd = isolated_command(bin);
        cmd.arg("-C")
            .arg(cwd)
            .env("FES2_CACHE_DIR", &self.cache_path)
            .env("FES2_STATE_DIR", &self.state_path)
            .env("FES2_NO_DAEMON", "1");
        set_home(&mut cmd, &self.state_path.join("home"));
        cmd
    }
}

impl Default for TestCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Builds an [`Engine`] explicitly bound to an isolated cache directory.
pub fn isolated_engine(cwd: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Engine {
    Engine::new(cwd).with_cache_dir(cache_dir)
}

/// Operator variables outside the `FES2_*` namespace that change what `fes` reads or prints.
const AMBIENT_VARS: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "NO_COLOR",
    "CLICOLOR",
    "COLUMNS",
    "VISUAL",
    "EDITOR",
];

fn set_home(cmd: &mut Command, home: &Path) {
    cmd.env("HOME", home).env("USERPROFILE", home);
}

/// A `bin` command that cannot see the developer's machine: every `FES2_*` and ambient variable is
/// cleared, and the home directory sits below a regular file, so reads find nothing and an
/// unintended write fails instead of touching (or sharing) real state.
pub fn isolated_command(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(|k| k.starts_with("FES2_")) {
            cmd.env_remove(key);
        }
    }
    for key in AMBIENT_VARS {
        cmd.env_remove(key);
    }
    cmd.env("FES2_DENY_DEFAULT_CACHE", "1");
    set_home(
        &mut cmd,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml/no-home"),
    );
    cmd
}

/// Builder for one isolated `fes` run.
pub struct Fes {
    cmd: Command,
    stdin: Option<String>,
}

impl Fes {
    /// An isolated run of `bin` with no KB or cache directory selected.
    pub fn bin(bin: &str) -> Self {
        Self {
            cmd: isolated_command(bin),
            stdin: None,
        }
    }

    /// `fes -C <kb>` with no cache directory selected.
    pub fn kb(kb: impl AsRef<OsStr>) -> Self {
        Self::bin(env!("CARGO_BIN_EXE_fes")).args([OsStr::new("-C"), kb.as_ref()])
    }

    /// `fes -C <kb>` with its cache, and a private home, in `cache_dir`.
    pub fn at(kb: impl AsRef<OsStr>, cache_dir: impl AsRef<Path>) -> Self {
        Self::kb(kb).cache(cache_dir)
    }

    /// [`Fes::at`] with the cache in `<kb>/../cache`.
    pub fn beside(kb: &Path) -> Self {
        Self::at(kb, kb.parent().unwrap_or(kb).join("cache"))
    }

    pub fn cache(mut self, dir: impl AsRef<Path>) -> Self {
        self.cmd.env("FES2_CACHE_DIR", dir.as_ref());
        set_home(&mut self.cmd, &dir.as_ref().join("test-home"));
        self
    }

    pub fn current_dir(mut self, dir: &Path) -> Self {
        self.cmd.current_dir(dir);
        self
    }

    pub fn args<S: AsRef<OsStr>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.cmd.args(args);
        self
    }

    pub fn env(mut self, key: &str, val: impl AsRef<OsStr>) -> Self {
        self.cmd.env(key, val);
        self
    }

    pub fn env_remove(mut self, key: &str) -> Self {
        self.cmd.env_remove(key);
        self
    }

    /// Applied in call order, so these override the isolation defaults.
    pub fn envs(mut self, envs: &[(&str, &str)]) -> Self {
        self.cmd.envs(envs.iter().copied());
        self
    }

    /// Text piped to the process; without it stdin is closed.
    pub fn stdin(mut self, text: Option<&str>) -> Self {
        self.stdin = text.map(str::to_owned);
        self
    }

    pub fn output(mut self) -> Output {
        self.cmd
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = self.cmd.spawn().unwrap();
        if let Some(text) = self.stdin {
            // A command may exit before reading its input; its own output says why.
            if let Err(err) = child.stdin.take().unwrap().write_all(text.as_bytes()) {
                assert_eq!(err.kind(), ErrorKind::BrokenPipe, "{err}");
            }
        }
        child.wait_with_output().unwrap()
    }

    /// Exit code, stdout and stderr.
    pub fn text(self) -> (i32, String, String) {
        let out = self.output();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Exit code, the JSON document on stdout (else stderr, else `Null`), and raw stderr.
    /// The caller selects JSON output.
    pub fn json(self) -> (i32, Value, String) {
        let (code, stdout, stderr) = self.text();
        let val = serde_json::from_str(&stdout)
            .or_else(|_| serde_json::from_str(&stderr))
            .unwrap_or(Value::Null);
        (code, val, stderr)
    }
}

/// `fes -C <kb> <args>`: exit code, stdout and stderr.
pub fn run_fes(kb: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    Fes::at(kb, cache_dir).args(args).text()
}

/// `fes -C <kb> <args>` with JSON as the default format; see [`Fes::json`].
pub fn run_fes_json(kb: &Path, cache_dir: &Path, args: &[&str]) -> (i32, Value, String) {
    Fes::at(kb, cache_dir)
        .env("FES2_FORMAT", "json")
        .args(args)
        .json()
}

/// `fes -C <kb> <args>` where `envs` selects the cache and configuration.
pub fn run_fes_env(kb: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
    Fes::kb(kb).envs(envs).args(args).text()
}

/// Waits until `want` connections are open. The daemon frees a connection's slot just after the
/// client sees it close, so a test that fills the slots must wait for the last one to be free.
pub fn wait_for_connections(daemon: &fes2_surfaces::daemon::DaemonHandle, want: usize) {
    for _ in 0..200 {
        if daemon.active_connections() == want {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(daemon.active_connections(), want);
}
