use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=FES2_GIT_SHA");
    println!("cargo:rerun-if-env-changed=TARGET");

    let git_sha = resolve_git_sha();
    let build_target = std::env::var("TARGET")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=FES2_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=FES2_BUILD_TARGET={build_target}");

    // Match macOS/Linux 8 MiB main-thread stack on Windows MSVC (default is 1 MiB,
    // which overflows in unoptimized debug builds during CLI/SQLite dispatch).
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        println!("cargo:rustc-link-arg-tests=/STACK:8388608");
    }
}

fn resolve_git_sha() -> String {
    if let Ok(raw) = std::env::var("FES2_GIT_SHA") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        return "unknown".to_owned();
    };
    let Ok(toplevel_out) = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&manifest_dir)
        .output()
    else {
        return "unknown".to_owned();
    };
    if !toplevel_out.status.success() {
        return "unknown".to_owned();
    }
    let toplevel = PathBuf::from(String::from_utf8_lossy(&toplevel_out.stdout).trim());
    // Ensure git didn't walk out of a source tarball into an unrelated parent repository.
    if !toplevel.join("crates").join("fes2-surfaces").is_dir() {
        return "unknown".to_owned();
    }
    if let Ok(head_out) = Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD"])
        .current_dir(&manifest_dir)
        .output()
    {
        if head_out.status.success() {
            let head_path = PathBuf::from(String::from_utf8_lossy(&head_out.stdout).trim());
            let resolved_head = if head_path.is_absolute() {
                head_path
            } else {
                manifest_dir.join(head_path)
            };
            if resolved_head.is_file() {
                println!("cargo:rerun-if-changed={}", resolved_head.display());
                if let Ok(head_text) = std::fs::read_to_string(&resolved_head) {
                    if let Some(ref_rel) = head_text.trim().strip_prefix("ref:") {
                        if let Ok(ref_out) = Command::new("git")
                            .args(["rev-parse", "--git-path", ref_rel.trim()])
                            .current_dir(&manifest_dir)
                            .output()
                        {
                            if ref_out.status.success() {
                                let ref_p =
                                    PathBuf::from(String::from_utf8_lossy(&ref_out.stdout).trim());
                                let full_ref = if ref_p.is_absolute() {
                                    ref_p
                                } else {
                                    manifest_dir.join(ref_p)
                                };
                                if full_ref.is_file() {
                                    println!("cargo:rerun-if-changed={}", full_ref.display());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(&manifest_dir)
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit()) {
                return text;
            }
            "unknown".to_owned()
        }
        Ok(_) | Err(_) => "unknown".to_owned(),
    }
}
