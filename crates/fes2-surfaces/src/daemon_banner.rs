//! Startup banner formatting (TTY vs. `--json`/`--jsonl`) and `--open` browser launcher for `fes2 serve`.

use crate::cli_args::OutputFormat;
use crate::daemon::DaemonHandle;
use crate::daemon_http_cors::same_site_cookie_mismatch_note;
use crate::render_sanitize::sanitize_terminal_inline;
use fes2_model::{Principal, HTTP_API_VERSION};
use serde_json::{json, Value};
use std::process::{Command, Stdio};

pub struct ServeRunOptions {
    pub allow_origins: Vec<String>,
    pub format: OutputFormat,
    pub open_browser: bool,
}

pub(crate) fn build_serve_info_json(handle: &DaemonHandle) -> Value {
    let base_url = handle.display_url();
    let kbs: Vec<String> = handle
        .read_session()
        .mounted_kbs_for(&Principal::local_default())
        .into_iter()
        .map(|k| k.kb)
        .collect();
    json!({
        "ok": true,
        "library": handle.library_name(),
        "kbs": kbs,
        "url": base_url,
        "inspector_url": format!("{base_url}/"),
        "socket": handle.socket_path().map(|p| p.display().to_string()),
        "token_file": handle.token_file().display().to_string(),
    })
}

pub(crate) fn format_serve_startup_output(
    handle: &DaemonHandle,
    allow_origins: &[String],
    format: OutputFormat,
) -> String {
    let info = build_serve_info_json(handle);
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(&info).unwrap_or_default(),
        OutputFormat::Jsonl => serde_json::to_string(&info).unwrap_or_default(),
        OutputFormat::Yaml => serde_yaml::to_string(&info).unwrap_or_else(|_| info.to_string()),
        OutputFormat::Ids => handle.display_url(),
        OutputFormat::Text | OutputFormat::Markdown => {
            format_tty_serve_banner(handle, allow_origins)
        }
    }
}

pub(crate) fn format_tty_serve_banner(handle: &DaemonHandle, allow_origins: &[String]) -> String {
    let base_url = handle.display_url();
    let host_authority = base_url.strip_prefix("http://").unwrap_or(&base_url);
    let lib = sanitize_terminal_inline(handle.library_name());
    let kbs: Vec<String> = handle
        .read_session()
        .mounted_kbs_for(&Principal::local_default())
        .into_iter()
        .map(|k| {
            let safe = sanitize_terminal_inline(&k.kb);
            if k.read_only {
                format!("{safe} (ro)")
            } else {
                safe
            }
        })
        .collect();
    let kb_summary = if kbs.is_empty() {
        "0 KBs".to_owned()
    } else {
        format!("{} KB(s): {}", kbs.len(), kbs.join(", "))
    };
    let token_path = sanitize_terminal_inline(&handle.token_file().display().to_string());

    let mut lines = vec![
        format!(
            "FeS2 daemon ready (v{}, api={HTTP_API_VERSION})",
            env!("CARGO_PKG_VERSION")
        ),
        format!("  library:      {lib} ({kb_summary})"),
        format!("  inspector:    {base_url}/"),
        format!("  api / sse:    {base_url}/api/v2  |  {base_url}/api/v2/events"),
        format!("  mcp:          {base_url}/mcp"),
        format!("  token file:   {token_path}  (paste token at {base_url}/ to sign in)"),
    ];
    if let Some(sock) = handle.socket_path() {
        let safe_sock = sanitize_terminal_inline(&sock.display().to_string());
        lines.push(format!("  unix socket:  {safe_sock}"));
    }
    if !allow_origins.is_empty() {
        let safe_origins: Vec<String> = allow_origins
            .iter()
            .map(|o| sanitize_terminal_inline(o))
            .collect();
        lines.push(format!("  cors origins: {}", safe_origins.join(", ")));
        for origin in allow_origins {
            if let Some(note) = same_site_cookie_mismatch_note(origin, host_authority) {
                lines.push(format!(
                    "  cookie note:  {}",
                    sanitize_terminal_inline(&note)
                ));
                break;
            }
        }
    }
    lines.join("\n")
}

pub(crate) fn browser_open_command(url: &str) -> (&'static str, Vec<&str>) {
    if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(target_os = "windows") {
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else {
        ("xdg-open", vec![url])
    }
}

pub(crate) fn launch_browser_best_effort(url: &str) {
    if !url.starts_with("http://127.0.0.1:")
        && !url.starts_with("http://localhost:")
        && !url.starts_with("http://[::1]:")
    {
        return;
    }
    let (program, args) = browser_open_command(url);
    match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("fes2-open-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
        Err(err) => {
            eprintln!(
                "warning: failed opening browser for '{}': {}",
                sanitize_terminal_inline(url),
                sanitize_terminal_inline(&err.to_string())
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::browser_open_command;

    #[test]
    fn browser_open_command_uses_direct_os_launcher_without_shell() {
        let (bin, args) = browser_open_command("http://127.0.0.1:8787/");
        assert!(matches!(bin, "open" | "rundll32" | "xdg-open"));
        assert!(args.contains(&"http://127.0.0.1:8787/"));
    }
}
