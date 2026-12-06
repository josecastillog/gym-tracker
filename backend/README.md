# PlainSets Backend (`axum` + `rmcp` + `sqlx`)

Portable Rust REST API and stateless Streamable HTTP + OAuth 2.1 MCP server for **PlainSets: Gym Log + MCP**.

## Quick Start (Local Dev)

1. Start local PostgreSQL 16:
   ```bash
   docker compose up -d db
   ```
2. Copy the environment template:
   ```bash
   cp .env.example .env
   ```
3. Run the API + MCP server (auto-runs migrations and seeds dev bootstrap tokens):
   ```bash
   cargo run -- serve
   ```

## Verify Locally

```bash
# Public probes
curl -s http://localhost:8080/healthz
curl -s http://localhost:8080/readyz

# Authenticated iOS REST endpoints
curl -s http://localhost:8080/api/v1/me \
  -H "Authorization: Bearer gt_live_dev_ios_token_replace_me"

curl -s http://localhost:8080/api/v1/plan \
  -H "Authorization: Bearer gt_live_dev_ios_token_replace_me"

# Stateless MCP endpoint (list tools)
curl -s -X POST http://localhost:8080/mcp \
  -H "Authorization: Bearer gt_live_dev_mcp_token_replace_me" \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "MCP-Protocol-Version: 2026-07-28" \
  -H "Mcp-Method: tools/list" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"curl","version":"1.0"},"io.modelcontextprotocol/clientCapabilities":{}}}}'
```

## CLI Subcommands

- `gym-tracker-api serve` (default) — Starts the HTTP + MCP server.
- `gym-tracker-api migrate` — Runs `migrations/` against `DATABASE_URL` and exits (used by CI/CD before rolling out a new revision).
- `gym-tracker-api token create --name iphone --scopes api` — Mints a new scoped Bearer token (`gt_live_...`), stores only its SHA-256 hash in `api_tokens`, and prints the raw token once.

## Running Tests

```bash
# Unit + REST + MCP integration tests (InMemoryRepo, no DB needed)
cargo test --all-targets

# Include real PostgreSQL migration & PostgresRepo integration test
TEST_DATABASE_URL=postgres://gym:gym@localhost:5432/gym_tracker cargo test --all-targets
```
