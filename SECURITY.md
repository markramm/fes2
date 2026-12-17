# Security Policy

## Supported Versions

FeS2 is currently in active pre-1.0 (`0.1.x`) development. Security fixes are applied to the `main` branch and the latest `0.1.x` release line.

| Version | Supported |
| :--- | :--- |
| `0.1.x` / `main` | Yes |
| Older snapshots / unmaintained forks | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities in public GitHub issues.**

Report suspected vulnerabilities privately using GitHub Security Advisories:

- <https://github.com/markramm/fes2/security/advisories/new>

To help us reproduce and fix the issue quickly, please include:

1. FeS2 version (`fes --version`), build features (`default` vs `--no-default-features`), and OS/architecture.
2. Affected surface (`fes` CLI, `fes2 serve` HTTP/SSE/Unix daemon, MCP server, `fes migrate`, or `fes2-patch`).
3. Minimal reproduction steps or proof-of-concept command/request.
4. Security impact (for example: path-containment escape, symlink traversal, CSRF/Origin bypass, unauthorized RPC or SSE exposure, or token leakage).

### Response Expectations

- **Acknowledgment:** Within 72 hours of submission.
- **Triage & Remediation:** We will confirm scope, work on a fix with a regression test, and coordinate disclosure timing before publishing an advisory or release notes.

## FeS2 Threat Model & Security Boundaries

FeS2 is a **local-first knowledge substrate** designed for developer workstations and trusted single-user or small-team environments—not an untrusted multi-tenant public cloud service. Within that scope, FeS2 enforces the following security boundaries:

### 1. Local-Only Loopback Daemon (`fes2 serve`)

- The HTTP/SSE/MCP daemon binds exclusively to loopback addresses (`127.0.0.1` / `::1`) and optional Unix domain sockets (`0600` permissions created without a world-accessible TOCTOU race).
- Every HTTP request is validated against loopback `Host` authority rules and explicit `Origin` allow-listing to defend against DNS rebinding and cross-port localhost CSRF from browser tabs.
- `POST /api/v2/rpc` requires `Content-Type: application/json` to block simple cross-origin form/text requests.

### 2. Authentication, Sessions, and Authorization

- Daemon master tokens are stored with `0600` permissions inside user state directories (`FES2_STATE_DIR` / `$XDG_STATE_HOME/fes2/`). Token storage fails closed if `0600` permissions cannot be applied, rejects symlinked parent directories, and never falls back to predictable `/tmp` paths.
- Bearer tokens and session IDs are verified using constant-time comparison (`constant_time_eq`).
- `POST /auth/session` exchanges a bearer token for an ephemeral, TTL-bounded, per-actor-capped `HttpOnly; SameSite=Strict` session cookie (`fes2_session`). The static master token is never placed in a browser cookie or query string.
- RPC dispatch enforces `ScopedLibrary` and `Authorizer` checks across operations (including `Migrate`, `Init`, and `Feedback`), and SSE streams (`commit.created`, `fs.synced`) are scoped strictly to KBs the authenticated principal is authorized to read.

### 3. Filesystem, Symlink, and Path-Containment Boundaries

- `.fes2-library.toml` KB paths are confined to their containing workspace directory unless explicitly trusted in user configuration (`fes library trust`).
- Entry creation (`create` template expansion), moves (`move`), migrations (`migrate` / `--out`), and KB/library names reject `..`, path-separator traversal, and control characters, enforcing canonical root containment before writes.
- Derived SQLite cache databases and `leases.db` are sanitized and confined to `FES2_CACHE_DIR` / `$XDG_CACHE_HOME/fes2/`.
- Atomic file writes use `O_EXCL` (`create_new(true)`) unpredictable temporary filenames under per-KB advisory locks; index sync refuses symlink escapes outside KB roots.
- `fes commit` updates only explicitly named `.md` and `.kb/meta/` paths (`git commit --only` semantics), leaving unrelated staged work untouched.

### 4. Zero Telemetry & Offline-First Posture

- FeS2 collects **zero telemetry, analytics, or crash reports** and makes no background network calls.
- Core CLI, FTS5 search, surgical patching, schema linting, and stdio MCP run 100% offline.
- The optional `semantic` Cargo feature (`fastembed` / `hf-hub`) downloads local ONNX embedding models only when semantic indexing or search is explicitly invoked, and can be omitted completely at compile time with `--no-default-features`.

### 5. Out of Scope

- Exposing `fes2 serve` directly to untrusted networks without an authenticating TLS reverse proxy or private mesh (such as Tailscale).
- Local OS adversaries who already hold read/write privileges to the user's filesystem, Git repositories, or XDG state directories.
