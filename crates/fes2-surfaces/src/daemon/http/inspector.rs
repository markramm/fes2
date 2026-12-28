//! `GET /`: a read-only web page for browsing the KBs the daemon serves.
//!
//! The page loads nothing from other hosts, and its `Content-Security-Policy` runs only the
//! script and style that carry the nonce generated for that response.

use crate::daemon::auth::{extract_header_token, generate_random_hex_token};
use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::http::inspector_a11y::INSPECTOR_A11Y_JS;
use crate::daemon::http::inspector_ui::{INSPECTOR_CSS, INSPECTOR_JS};
use crate::daemon::http::wire::{
    write_json_response, write_method_not_allowed, write_unauthorized, HttpRequest, HttpStream,
};
use crate::daemon::DaemonState;
use fes2_model::{HTTP_API_VERSION, HTTP_API_VERSION_HEADER};
use serde_json::json;
use std::io::Write;
use std::net::SocketAddr;

pub(crate) fn handle_inspector_root(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    validated_origin: Option<&str>,
) {
    if req.method != "GET" {
        let msg = format!(
            "{} / is not allowed; use GET / for the read-only web inspector",
            req.method
        );
        write_method_not_allowed(stream, "GET", &msg, validated_origin);
        return;
    }

    // Reject explicit invalid Authorization / X-Fes2-Token headers rather than ignoring them,
    // while allowing standard unauthenticated browser GET / navigation to load the static login shell.
    if req.headers.contains_key("authorization") || req.headers.contains_key("x-fes2-token") {
        let valid = extract_header_token(&req.headers)
            .and_then(|tok| state.auth.verify_bearer(tok))
            .is_some();
        if !valid {
            write_unauthorized(stream, validated_origin);
            return;
        }
    }

    let nonce = match generate_random_hex_token() {
        Ok(hex) => hex,
        Err(err) => {
            write_json_response(
                stream,
                500,
                "Internal Server Error",
                &json!({ "error": format!("failed generating CSP nonce: {}", err.message) }),
                None,
                validated_origin,
            );
            return;
        }
    };

    let bound_origin = canonical_bound_origin(state.http_addr, &state.bind_host_is_localhost);
    let html = render_inspector_html(&nonce, &bound_origin);
    let csp = build_inspector_csp(&nonce);
    let body = html.as_bytes();

    let mut hdr = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Content-Security-Policy: {csp}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\n\
         Referrer-Policy: no-referrer\r\n\
         Cache-Control: no-store\r\n\
         {HTTP_API_VERSION_HEADER}: {HTTP_API_VERSION}\r\n",
        body.len()
    );
    append_cors_headers(&mut hdr, validated_origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn canonical_bound_origin(addr: SocketAddr, bind_host_is_localhost: &bool) -> String {
    if *bind_host_is_localhost {
        format!("http://localhost:{}", addr.port())
    } else {
        format!("http://{addr}")
    }
}

pub(crate) fn build_inspector_csp(nonce: &str) -> String {
    format!(
        "default-src 'self'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; img-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

pub(crate) fn render_inspector_html(nonce: &str, bound_origin: &str) -> String {
    let inspector_js_body = INSPECTOR_JS.replace("/*__A11Y_JS__*/", INSPECTOR_A11Y_JS);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>FeS2 Local Inspector</title>
  <style nonce="{nonce}">{INSPECTOR_CSS}</style>
</head>
<body data-bound-origin="{bound_origin}">
  <div id="origin-banner" class="banner hidden" role="alert"></div>

  <main id="auth-view" class="auth-card">
    <h1>FeS2 Read-Only Local Inspector</h1>
    <p>Exchange your local daemon bearer token (from <code>serve.token</code>) for an ephemeral <code>HttpOnly; SameSite=Strict</code> session cookie. The token is never persisted in browser storage or URLs.</p>
    <form id="login-form" autocomplete="off">
      <div class="auth-row">
        <input id="token-input" type="password" placeholder="Paste bearer token from serve.token" aria-label="Bearer token" required>
        <button type="submit" class="primary">Sign in</button>
      </div>
      <div id="auth-err" class="err-msg" role="status"></div>
    </form>
  </main>

  <div id="app-shell" class="hidden">
    <header>
      <h1 class="brand">FeS2 Inspector</h1>
      <span id="lib-pill" class="pill">library: -</span>
      <span id="actor-pill" class="pill">actor: -</span>
      <select id="kb-select" aria-label="Filter knowledge base"></select>
      <nav role="tablist" aria-label="Inspector views">
        <button id="tab-btn-entries" type="button" role="tab" aria-selected="true" aria-controls="tab-panel-entries" tabindex="0" class="tab-active">Entries</button>
        <button id="tab-btn-queue" type="button" role="tab" aria-selected="false" aria-controls="tab-panel-queue" tabindex="-1">Queue Board</button>
        <button id="tab-btn-lint" type="button" role="tab" aria-selected="false" aria-controls="tab-panel-lint" tabindex="-1">Lint &amp; Epistemics</button>
      </nav>
      <span class="spacer"></span>
      <span id="sse-pill" class="pill" role="status" aria-live="polite">SSE: idle</span>
      <button id="logout-btn" type="button">Sign out</button>
    </header>

    <div id="sr-status" class="sr-only" role="status" aria-live="polite" aria-atomic="true"></div>

    <main class="workspace">
      <section class="pane" aria-label="Navigation list">
        <div id="tab-panel-entries" role="tabpanel" aria-labelledby="tab-btn-entries" tabindex="0">
          <div class="toolbar">
            <input id="search-input" type="search" placeholder="Search entries (FTS5 lexical)..." aria-label="Search entries">
            <select id="type-filter" aria-label="Entry type filter"><option value="">All types</option></select>
            <select id="epistemic-filter" aria-label="Epistemic state filter">
              <option value="">All states</option>
              <option value="verified">verified</option>
              <option value="supported">supported</option>
              <option value="unverified">unverified</option>
              <option value="stale">stale</option>
              <option value="contested">contested</option>
              <option value="compromised">compromised</option>
              <option value="refuted">refuted</option>
            </select>
            <button id="search-btn" type="button" class="primary">Search</button>
          </div>
          <div id="query-meta" class="muted query-meta" role="status" aria-live="polite"></div>
          <div id="entries-list" class="list" role="listbox" aria-label="Entries"></div>
        </div>

        <div id="tab-panel-queue" role="tabpanel" aria-labelledby="tab-btn-queue" tabindex="0" class="hidden">
          <div id="queue-box"></div>
        </div>

        <div id="tab-panel-lint" role="tabpanel" aria-labelledby="tab-btn-lint" tabindex="0" class="hidden">
          <div id="lint-box"></div>
        </div>
      </section>

      <section id="detail-pane" class="pane" aria-label="Entry detail" tabindex="0">
        <p class="muted">Select an entry, queue item, or lint finding to inspect its verified metadata, frontmatter fields, and Markdown source.</p>
      </section>
    </main>
  </div>

  <script nonce="{nonce}">{inspector_js_body}</script>
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::{build_inspector_csp, render_inspector_html};

    #[test]
    fn inspector_html_is_zero_cdn_nonce_locked_and_forbids_inner_html() {
        let nonce = "a1b2c3d4e5f6";
        let html = render_inspector_html(nonce, "http://127.0.0.1:8787");
        let csp = build_inspector_csp(nonce);

        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("script-src 'nonce-a1b2c3d4e5f6'"));
        assert!(csp.contains("style-src 'nonce-a1b2c3d4e5f6'"));
        assert!(!csp.contains("unsafe-inline"));
        assert!(!csp.contains("unsafe-eval"));

        assert!(html.contains("<style nonce=\"a1b2c3d4e5f6\">"));
        assert!(html.contains("<script nonce=\"a1b2c3d4e5f6\">"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("style="));
        assert!(!html.contains("innerHTML"));
        assert!(!html.contains("outerHTML"));
        assert!(!html.contains("insertAdjacentHTML"));
        assert!(!html.contains("document.write"));
        assert!(html.contains("value=\"contested\""));
        assert!(!html.contains("value=\"challenged\""));
        assert!(html.contains("syncSelectedCards"));
        assert!(html.contains("queue-mode"));
        // Accessibility & keyboard navigation checks
        assert!(html.contains("role=\"tablist\""));
        assert!(html.contains("role=\"tab\""));
        assert!(html.contains("role=\"tabpanel\""));
        assert!(html.contains("role=\"listbox\""));
        assert!(html.contains("aria-live=\"polite\""));
        assert!(html.contains("aria-selected=\"true\""));
        assert!(html.contains("aria-controls=\"tab-panel-entries\""));
        assert!(html.contains("aria-labelledby=\"tab-btn-entries\""));
        assert!(html.contains(":focus-visible"));
        assert!(html.contains("sr-only"));
        assert!(html.contains("ArrowRight"));
        assert!(html.contains("ArrowLeft"));
        assert!(html.contains("ArrowDown"));
        assert!(html.contains("ArrowUp"));
        assert!(html.contains("Escape"));
        assert!(html.contains("bindTablistKeyboard"));
        assert!(html.contains("setCardSelectionState"));
        assert!(html.contains("aria-pressed"));
        assert!(html.contains("<main class=\"workspace\">"));
        assert!(html.contains("<h1 class=\"brand\">"));
        // A live update redraws a list: every redraw must hand keyboard focus to the new cards.
        assert_eq!(
            html.matches("    keepCardFocus(box);\n    clear(box);\n")
                .count(),
            3
        );
        assert!(!html.contains("/*__A11Y_JS__*/"));
        // Bug fix: no bare `tab === "queue"` ReferenceError.
        assert!(!html.contains(", tab === \"queue\""));
        assert!(html.contains("state.tab === \"queue\""));
    }
}
