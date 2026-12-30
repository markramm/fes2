MCP over HTTP and stdio: a JSON-RPC batch is answered with an array instead of silence, and `initialize` agrees to protocol versions up to `2025-11-25` instead of always `2024-11-05`.
`GET /mcp` returns `405` with `Allow: POST`, and an unsupported `MCP-Protocol-Version` header returns `400`.
The daemon reads `Transfer-Encoding: chunked` request bodies on every HTTP route.
A request body that stops arriving gets `408` with a plain message instead of `400` with a system error.
