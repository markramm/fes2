//! Opens files without following symlinks (`O_NOFOLLOW`), for every FeS2 crate.
//!
//! Holds the platform-specific `O_NOFOLLOW` constants (Linux ARM/AArch64 `0x8000`, x86_64
//! `0x20000`, BSD/macOS `0x0100`) and `ELOOP` / `EMLINK` detection in one place, so KB reads,
//! writes, index scans, `.kb/meta/` ledgers and HTTP asset serving all refuse a symlink that
//! was swapped in between a check and the open.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::Path;

/// Returns the platform `O_NOFOLLOW` flag for `OpenOptionsExt::custom_flags` on Unix.
#[cfg(unix)]
#[must_use]
pub const fn unix_o_nofollow_flag() -> Option<i32> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        Some(0x0100)
    }
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    {
        // Linux ARM/AArch64 define O_NOFOLLOW as 0100000 (octal) = 0x8000
        // (0x10000 is O_DIRECT). See arch/arm*/include/uapi/asm/fcntl.h.
        Some(0x8000)
    }
    #[cfg(all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        Some(0x20000)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            target_os = "linux",
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86_64",
                target_arch = "x86",
                target_arch = "riscv64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        )
    )))]
    {
        None
    }
}

/// Applies `O_NOFOLLOW` to `opts` on supported Unix targets.
#[cfg(unix)]
pub fn apply_nofollow(opts: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(flag) = unix_o_nofollow_flag() {
        opts.custom_flags(flag);
    }
}

/// Applies `O_NOFOLLOW` to `opts` (no-op on non-Unix targets).
#[cfg(not(unix))]
pub fn apply_nofollow(_opts: &mut OpenOptions) {}

/// Returns `true` when `err` indicates `O_NOFOLLOW` rejected a symlink (`ELOOP` / FreeBSD `EMLINK`).
#[cfg(unix)]
#[must_use]
pub fn is_symlink_loop_io_error(err: &std::io::Error) -> bool {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        err.raw_os_error() == Some(62)
    }
    #[cfg(target_os = "freebsd")]
    {
        matches!(err.raw_os_error(), Some(62 | 31))
    }
    #[cfg(target_os = "linux")]
    {
        err.raw_os_error() == Some(40)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux"
    )))]
    {
        let _ = err;
        false
    }
}

/// Returns `false` on non-Unix targets where `O_NOFOLLOW` is unavailable.
#[cfg(not(unix))]
#[must_use]
pub fn is_symlink_loop_io_error(_err: &std::io::Error) -> bool {
    false
}

/// Opens a regular file read-only without following a leaf symlink (`O_NOFOLLOW` on Unix).
pub fn open_regular_file_nofollow(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("'{}' is not a regular file", path.display()),
        ));
    }
    Ok(file)
}

/// Reads all bytes of a regular file without following a leaf symlink.
pub fn read_file_nofollow_to_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = open_regular_file_nofollow(path)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

/// Reads a UTF-8 regular file without following a leaf symlink.
pub fn read_file_nofollow_to_string(path: &Path) -> std::io::Result<String> {
    let bytes = read_file_nofollow_to_bytes(path)?;
    String::from_utf8(bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}
