# Infrastructure & On-Demand Deployment (Azure Container Apps + Azure PostgreSQL Flexible Server)

Everything lives declaratively in Bicep (`infra/subscription.bicep` → `infra/postgres.bicep` + `infra/main.bicep`), so you can provision or update the entire stack on demand with one command.

## Files
- `subscription.bicep` — Subscription-scoped entrypoint that creates the Resource Group, Azure PostgreSQL Flexible Server (`Standard_B1ms`), and the Container App stack.
- `postgres.bicep` — Azure Database for PostgreSQL Flexible Server (`Standard_B1ms`, 32 GiB storage, `gym_tracker` DB, Azure-internal firewall rule).
- `main.bicep` — Log Analytics Workspace, Container Apps Managed Environment, and `gym-tracker-api` Container App (`minReplicas: 0`, HTTPS ingress, `/healthz` + `/readyz` probes, SQLx advisory-lock startup migrations, secret refs).
- `deploy.sh` — One-command on-demand deploy script (deploys Bicep and smoke-tests `/healthz` & `/readyz`).
- `oidc.sh` — One-time helper to wire GitHub Actions OIDC federated credentials (`$0` static Azure secrets) and sync GitHub secrets/vars.

---

## 1. Generate Initial Secrets (DB Password + Bearer Tokens)
Generate strong random values for PostgreSQL and your two scoped Bearer tokens (iOS `api` scope + AI/Gemini `@PlainSets` `mcp` scope):

```bash
export AZURE_PG_PASSWORD="$(openssl rand -base64 24 | tr '+/' '-_' | tr -d '=')"
export BOOTSTRAP_IOS_TOKEN="gt_live_$(openssl rand -base64 32 | tr '+/' '-_' | tr -d '=')"
export BOOTSTRAP_MCP_TOKEN="gt_live_$(openssl rand -base64 32 | tr '+/' '-_' | tr -d '=')"
```

On startup, `gym-tracker-api` automatically runs SQLx migrations (protected by a Postgres advisory lock) and upserts the SHA-256 hashes of your bootstrap tokens into `public.api_tokens` (plaintext tokens are never stored in Postgres).

## 2. Deploy Everything On-Demand (Single Command)
First ensure `ghcr.io/josecastillog/gym-tracker-api:latest` has been published (via GitHub Actions `Backend Deploy` or `docker build && docker push`), then run:

```bash
az login
./infra/deploy.sh
```

> **Want Neon Free Tier ($0/mo) instead of Azure PostgreSQL?**
> ```bash
> DATABASE_MODE=external DATABASE_URL="postgres://...neon.tech/neondb?sslmode=require" ./infra/deploy.sh
> ```

## 3. Enable Free GitHub Actions CI/CD (OIDC)
Because this repository is public, GitHub Actions standard Linux runners and public GHCR images are **$0/mo**. After your initial deploy, run once:

```bash
./infra/oidc.sh
```

This creates an Entra ID app registration scoped only to `gym-tracker-rg`, trusts GitHub OIDC tokens from `josecastillog/gym-tracker` (`main` + `production` environment), and sets the required GitHub Actions secrets & variables so `.github/workflows/backend-deploy.yml` can deploy automatically on pushes to `backend/**` or on-demand via **Actions → Backend Deploy → Run workflow**.

## 4. Authentication & Managing Tokens in Production

Phase 1 uses **DB-backed, SHA-256 hashed, scoped Personal Access Tokens** (`gt_live_...`) stored in `public.api_tokens`:
- **`api` scope** (`bootstrap-ios-token`): unlocks `/api/v1/*` for the iOS app.
- **`mcp` scope** (`bootstrap-mcp-token`): unlocks `POST /mcp` and the OAuth 2.1 approval page for Gemini / remote MCP clients (`PlainSets MCP`).
- Tokens are isolated by scope — an `mcp` token returns `403` on `/api/v1/*` and vice versa.

### Retrieve your current bootstrap tokens from Azure
```bash
az containerapp secret show -g gym-tracker-rg -n gym-tracker-api --secret-name bootstrap-ios-token --query value -o tsv
az containerapp secret show -g gym-tracker-rg -n gym-tracker-api --secret-name bootstrap-mcp-token --query value -o tsv
```

### Mint or revoke additional per-device tokens
```bash
# Mint a new token (raw token is shown once; only its SHA-256 hash is stored in Postgres)
curl -X POST "https://<your-fqdn>/api/v1/tokens" \
  -H "Authorization: Bearer <ios-token>" \
  -H "Content-Type: application/json" \
  -d '{"name":"iphone-16","scopes":["api"]}'

# List active/revoked token metadata
curl "https://<your-fqdn>/api/v1/tokens" -H "Authorization: Bearer <ios-token>"

# Revoke a token immediately
curl -X DELETE "https://<your-fqdn>/api/v1/tokens/<token-id>" -H "Authorization: Bearer <ios-token>"
```

