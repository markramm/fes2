use clap::Args;
use std::path::PathBuf;

pub const SERVE_HELP: &str = "\
HTTP / SSE / MCP ENDPOINTS (loopback-only, Bearer token or HttpOnly session cookie):
  POST /auth/session            Exchange Bearer header or JSON body for ephemeral fes2_session cookie
  POST /auth/logout             Revoke active fes2_session cookie and clear browser session
  GET  /api/v2                  Route discovery JSON (routes, sse_kb_filter, schema_endpoint, mcp_endpoint)
  GET  /api/v2/whoami           Inspect authenticated principal subject, auth_mode, and active library
  GET  /api/v2/health           Library and SQLite cache health envelope
  GET  /api/v2/schema.json      JSON Schema bundle for Request, Outcome, FesError, PatchOp, RpcEnvelope
  POST /api/v2/rpc              Execute JSON Request envelope against EngineSession
  POST /api/v2/rpc/batch        Execute ordered JSON array of up to 64 Request objects
  GET  /api/v2/events?kb=<name> Stream SSE events (supports Last-Event-ID / ?since_seq=<u64> replay)
  GET  /api/v2/assets/:kb/<path> Fetch a path-contained KB static asset (nosniff + sandbox CSP on active types)
  POST /api/v2/assets/:kb/<path> Upload a path-contained KB static asset (atomic write, up to 4 MiB, emits SSE)
  POST /mcp                     Streamable HTTP MCP JSON-RPC 2.0 endpoint

EXAMPLES:
  fes serve                                       # Loopback HTTP + SSE + /mcp daemon on 127.0.0.1:8787
  fes serve --bind 127.0.0.1:0 --token-file ./serve.token
  fes serve --allow-origin http://localhost:5173  # Permit verified local web UI origin
  fes serve --socket /tmp/fes2.sock               # Also listen on a local Unix domain socket";

#[derive(Debug, Clone, Args)]
#[command(after_long_help = SERVE_HELP)]
pub struct ServeArgs {
    /// Loopback TCP address (`127.0.0.1:8787` or `127.0.0.1:0`)
    #[arg(long, default_value = "127.0.0.1:8787")]
    pub bind: String,

    /// Optional Unix domain socket path for local CLI fast-path RPC (clients connect via `FES2_DAEMON_SOCKET`)
    #[arg(long)]
    pub socket: Option<PathBuf>,

    /// Bearer token file path (defaults to `$XDG_STATE_HOME/fes2/serve.token` with `0600` permissions)
    #[arg(long = "token-file")]
    pub token_file: Option<PathBuf>,

    /// Additional verified loopback CORS origin to permit (repeatable; e.g. `http://localhost:5173`)
    #[arg(long = "allow-origin", value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
}
