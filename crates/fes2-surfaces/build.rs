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
}

fn resolve_git_sha() -> String {
    if let Ok(raw) = std::env::var("FES2_GIT_SHA") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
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
