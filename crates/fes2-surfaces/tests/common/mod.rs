#![allow(dead_code, clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_surfaces::daemon::DaemonConfig;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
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
        let mut cmd = Command::new(bin);
        cmd.arg("-C")
            .arg(cwd)
            .env("FES2_CACHE_DIR", &self.cache_path)
            .env("FES2_STATE_DIR", &self.state_path)
            .env("FES2_NO_DAEMON", "1")
            .env_remove("FES2_CONFIG")
            .env_remove("FES2_LIBRARY")
            .env_remove("FES2_DAEMON_SOCKET")
            .env_remove("FES2_FORMAT");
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
