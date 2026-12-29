//! Terminal styling for text output: when to use color (`NO_COLOR`, `CLICOLOR`, `TERM`, TTY),
//! colored badges, relative lease expiry such as `expires in 28m`, and whether the program was
//! started as `fes` or `fes2`.

use chrono::{DateTime, Utc};
use fes2_model::EpistemicState;
use std::ffi::OsString;
use std::path::Path;

/// Resolves whether the current CLI process was invoked as `fes` or `fes2`.
pub(crate) fn invoked_bin_name(raw_args: &[OsString]) -> &'static str {
    let Some(first) = raw_args.first() else {
        return "fes2";
    };
    let stem = Path::new(first)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("fes2");
    if stem.eq_ignore_ascii_case("fes") {
        "fes"
    } else {
        "fes2"
    }
}

/// Detects whether subtle ANSI styling should be enabled on stdout.
///
/// Always `false` on non-TTY pipes, when `NO_COLOR` is set to a non-empty value,
/// when `CLICOLOR=0`, or when `TERM=dumb`.
pub fn should_use_color(is_tty: bool) -> bool {
    let no_color = std::env::var("NO_COLOR").ok();
    let clicolor = std::env::var("CLICOLOR").ok();
    let term = std::env::var("TERM").ok();
    should_use_color_with_env(
        is_tty,
        no_color.as_deref(),
        clicolor.as_deref(),
        term.as_deref(),
    )
}

/// Deterministic helper for testing `NO_COLOR`, `CLICOLOR`, `TERM`, and TTY detection.
pub fn should_use_color_with_env(
    is_tty: bool,
    no_color: Option<&str>,
    clicolor: Option<&str>,
    term: Option<&str>,
) -> bool {
    if !is_tty {
        return false;
    }
    if no_color.is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if clicolor.is_some_and(|v| v.trim() == "0") {
        return false;
    }
    if term.is_some_and(|v| v.trim().eq_ignore_ascii_case("dumb")) {
        return false;
    }
    true
}

/// Formats a lease expiry timestamp relative to `Utc::now()`, e.g.
/// `expires in 28m (14:22Z)` or `expired 5m ago`.
pub fn format_lease_expiry(expires_at: DateTime<Utc>) -> String {
    format_lease_expiry_at(expires_at, Utc::now())
}

/// Deterministic relative lease expiry formatter for unit tests.
pub fn format_lease_expiry_at(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let delta_secs = (expires_at - now).num_seconds();
    let clock = expires_at.format("%H:%MZ");
    if delta_secs > 0 {
        let dur = format_compact_duration(u64::try_from(delta_secs).unwrap_or(0));
        format!("expires in {dur} ({clock})")
    } else if delta_secs == 0 {
        format!("expires now ({clock})")
    } else {
        let dur = format_compact_duration(delta_secs.unsigned_abs());
        format!("expired {dur} ago")
    }
}

fn format_compact_duration(total_secs: u64) -> String {
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    let mins = total_secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    let rem_mins = mins % 60;
    if hours < 24 {
        if rem_mins == 0 {
            return format!("{hours}h");
        }
        return format!("{hours}h{rem_mins}m");
    }
    let days = hours / 24;
    let rem_hours = hours % 24;
    if rem_hours == 0 {
        format!("{days}d")
    } else {
        format!("{days}d{rem_hours}h")
    }
}

pub(crate) fn wrap_sgr(text: &str, code: &str, color: bool) -> String {
    if color {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

pub(crate) fn style_bold(text: &str, color: bool) -> String {
    wrap_sgr(text, "1", color)
}

pub(crate) fn style_dim(text: &str, color: bool) -> String {
    wrap_sgr(text, "2", color)
}

pub(crate) fn style_green(text: &str, color: bool) -> String {
    wrap_sgr(text, "32", color)
}

pub(crate) fn style_yellow(text: &str, color: bool) -> String {
    wrap_sgr(text, "33", color)
}

pub(crate) fn style_red(text: &str, color: bool) -> String {
    wrap_sgr(text, "31", color)
}

pub(crate) fn style_cyan(text: &str, color: bool) -> String {
    wrap_sgr(text, "36", color)
}

/// Renders a canonical epistemic badge with subtle ANSI color when `color` is true.
pub(crate) fn styled_epistemic_badge(state: EpistemicState, color: bool) -> String {
    let label = crate::render::epistemic_badge(state);
    if !color {
        return label.to_owned();
    }
    let code = match state {
        EpistemicState::Verified => "32",
        EpistemicState::Supported => "36",
        EpistemicState::Unverified => "2",
        EpistemicState::Stale => "1;33",
        EpistemicState::Contested => "1;35",
        EpistemicState::Refuted | EpistemicState::Compromised => "1;31",
    };
    format!("\x1b[{code}m{label}\x1b[0m")
}

/// Renders a workflow/status badge with subtle ANSI color when `color` is true.
pub(crate) fn styled_status_label(status: &str, color: bool) -> String {
    let clean = crate::render::sanitize::sanitize_terminal_inline(status);
    if !color {
        return clean;
    }
    let lower = clean.to_ascii_lowercase();
    let code = match lower.as_str() {
        "done" | "closed" | "verified" | "published" | "approved" => "32",
        "in_progress" | "active" | "open" | "accepted" => "36",
        "in_review" | "review" | "parked" | "proposed" | "draft" => "33",
        "blocked" | "cancelled" | "rejected" | "refuted" | "failed" => "31",
        _ => return clean,
    };
    format!("\x1b[{code}m{clean}\x1b[0m")
}

#[cfg(test)]
mod tests {
    use super::{
        format_lease_expiry_at, invoked_bin_name, should_use_color_with_env, styled_epistemic_badge,
    };
    use chrono::{TimeZone, Utc};
    use fes2_model::EpistemicState;
    use std::ffi::OsString;

    #[test]
    fn color_detection_respects_tty_no_color_clicolor_and_dumb_term() {
        assert!(should_use_color_with_env(
            true,
            None,
            None,
            Some("xterm-256color")
        ));
        assert!(!should_use_color_with_env(
            false,
            None,
            None,
            Some("xterm-256color")
        ));
        assert!(!should_use_color_with_env(
            true,
            Some("1"),
            None,
            Some("xterm")
        ));
        assert!(should_use_color_with_env(
            true,
            Some(""),
            None,
            Some("xterm")
        ));
        assert!(!should_use_color_with_env(
            true,
            None,
            Some("0"),
            Some("xterm")
        ));
        assert!(should_use_color_with_env(
            true,
            None,
            Some("1"),
            Some("xterm")
        ));
        assert!(!should_use_color_with_env(true, None, None, Some("dumb")));
    }

    #[test]
    fn lease_expiry_formats_relative_future_and_past() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 13, 54, 0).unwrap();
        let future = Utc.with_ymd_and_hms(2026, 12, 18, 14, 22, 0).unwrap();
        assert_eq!(
            format_lease_expiry_at(future, now),
            "expires in 28m (14:22Z)"
        );

        let past = Utc.with_ymd_and_hms(2026, 12, 18, 13, 49, 0).unwrap();
        assert_eq!(format_lease_expiry_at(past, now), "expired 5m ago");

        let exact = now;
        assert_eq!(format_lease_expiry_at(exact, now), "expires now (13:54Z)");
    }

    #[test]
    fn epistemic_badge_plain_vs_colored() {
        assert_eq!(
            styled_epistemic_badge(EpistemicState::Stale, false),
            "STALE"
        );
        let colored = styled_epistemic_badge(EpistemicState::Stale, true);
        assert!(colored.contains("\x1b[1;33mSTALE\x1b[0m"));
    }

    #[test]
    fn invoked_bin_name_detects_fes_vs_fes2() {
        assert_eq!(
            invoked_bin_name(&[OsString::from("/usr/local/bin/fes")]),
            "fes"
        );
        assert_eq!(invoked_bin_name(&[OsString::from("fes")]), "fes");
        assert_eq!(
            invoked_bin_name(&[OsString::from("/usr/local/bin/fes2")]),
            "fes2"
        );
        assert_eq!(invoked_bin_name(&[]), "fes2");
    }
}
