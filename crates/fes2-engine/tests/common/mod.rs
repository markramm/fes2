#![allow(dead_code, clippy::unwrap_used)]

use fes2_engine::Engine;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Isolated temporary cache directory for engine integration tests.
pub struct TestCache {
    _dir: TempDir,
    path: PathBuf,
}

impl TestCache {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache");
        let _ = std::fs::create_dir_all(&path);
        Self { _dir: dir, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn engine(&self, cwd: impl Into<PathBuf>) -> Engine {
        Engine::new(cwd).with_cache_dir(&self.path)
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
