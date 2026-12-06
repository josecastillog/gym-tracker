#!/usr/bin/env bash
set -euo pipefail

# On-demand declarative deployment for Gym Tracker backend on Azure Container Apps.
#
# Required env vars (for Neon / external Postgres mode, default):
#   DATABASE_URL          PostgreSQL connection string (?sslmode=require)
#
# Optional env vars:
#   AZ_RG                 Resource group name       (default: gym-tracker-rg)
#   AZ_LOCATION           Azure region              (default: eastus2)
#   APP_NAME              Container App name        (default: gym-tracker-api)
#   IMAGE_TAG             Container image           (default: ghcr.io/josecastillog/gym-tracker-api:latest)
#   DATABASE_MODE         external | azure_postgres (default: external)
#   AZURE_PG_PASSWORD     Required if DATABASE_MODE=azure_postgres
#   BOOTSTRAP_IOS_TOKEN   Optional initial iOS Bearer token
#   BOOTSTRAP_MCP_TOKEN   Optional initial MCP Bearer token
#   SKIP_MIGRATIONS       Set to "true" to skip pre-deploy migrations

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

AZ_RG="${AZ_RG:-gym-tracker-rg}"
AZ_LOCATION="${AZ_LOCATION:-westus2}"
APP_NAME="${APP_NAME:-gym-tracker-api}"
IMAGE_TAG="${IMAGE_TAG:-ghcr.io/josecastillog/gym-tracker-api:latest}"
DATABASE_MODE="${DATABASE_MODE:-azure_postgres}"
BOOTSTRAP_IOS_TOKEN="${BOOTSTRAP_IOS_TOKEN:-}"
BOOTSTRAP_MCP_TOKEN="${BOOTSTRAP_MCP_TOKEN:-}"
SKIP_MIGRATIONS="${SKIP_MIGRATIONS:-false}"

if ! command -v az >/dev/null 2>&1; then
  echo "Error: Azure CLI (az) is not installed or not on PATH." >&2
  exit 1
fi

if ! az account show >/dev/null 2>&1; then
  echo "Error: Not logged into Azure. Run: az login" >&2
  exit 1
fi

if [[ "$DATABASE_MODE" == "external" && -z "${DATABASE_URL:-}" ]]; then
  echo "Error: DATABASE_URL must be set when DATABASE_MODE=external (e.g. Neon pooled connection string)." >&2
  exit 1
fi

if [[ "$DATABASE_MODE" == "azure_postgres" && -z "${AZURE_PG_PASSWORD:-}" ]]; then
  echo "Error: AZURE_PG_PASSWORD must be set when DATABASE_MODE=azure_postgres." >&2
  exit 1
fi

# Ensure required Azure resource providers are registered (no-op if already registered)
for provider in Microsoft.App Microsoft.OperationalInsights; do
  az provider register --namespace "$provider" --wait >/dev/null
done
if [[ "$DATABASE_MODE" == "azure_postgres" ]]; then
  az provider register --namespace Microsoft.DBforPostgreSQL --wait >/dev/null
fi

# Run migrations against external DB before rollout (Neon Free Tier path)
if [[ "$DATABASE_MODE" == "external" && "$SKIP_MIGRATIONS" != "true" ]]; then
  echo "==> Running SQLx migrations against external PostgreSQL..."
  if command -v cargo >/dev/null 2>&1 && [[ -f "$REPO_ROOT/backend/Cargo.toml" ]]; then
    (cd "$REPO_ROOT/backend" && DATABASE_URL="$DATABASE_URL" LOG_FORMAT=pretty cargo run --quiet -- migrate)
  elif command -v docker >/dev/null 2>&1; then
    docker run --rm -e DATABASE_URL="$DATABASE_URL" -e LOG_FORMAT=pretty "$IMAGE_TAG" migrate
  else
    echo "Warning: Neither cargo nor docker found to run migrations pre-deploy; set RUN_MIGRATIONS_ON_STARTUP or run migrate manually." >&2
  fi
fi

echo "==> Deploying Bicep stack (rg=$AZ_RG, location=$AZ_LOCATION, db=$DATABASE_MODE, image=$IMAGE_TAG)..."
DEPLOY_JSON=$(az deployment sub create \
  --name "gym-tracker-$(date -u +%Y%m%d%H%M%S)" \
  --location "$AZ_LOCATION" \
  --template-file "$SCRIPT_DIR/subscription.bicep" \
  --parameters \
    resourceGroupName="$AZ_RG" \
    location="$AZ_LOCATION" \
    appName="$APP_NAME" \
    containerImage="$IMAGE_TAG" \
    databaseMode="$DATABASE_MODE" \
    externalDatabaseUrl="${DATABASE_URL:-}" \
    azurePostgresAdminPassword="${AZURE_PG_PASSWORD:-}" \
    bootstrapIosToken="$BOOTSTRAP_IOS_TOKEN" \
    bootstrapMcpToken="$BOOTSTRAP_MCP_TOKEN" \
  --query properties.outputs \
  -o json)

BASE_URL=$(echo "$DEPLOY_JSON" | python3 -c "import sys, json; print(json.load(sys.stdin)['baseUrl']['value'])")
MCP_URL=$(echo "$DEPLOY_JSON" | python3 -c "import sys, json; print(json.load(sys.stdin)['mcpUrl']['value'])")

echo ""
echo "==> Deployment complete!"
echo "    API Base URL : $BASE_URL"
echo "    MCP Endpoint : $MCP_URL"

echo "==> Smoke testing /healthz and /readyz..."
curl -fsS --retry 6 --retry-delay 5 "$BASE_URL/healthz" && echo ""
curl -fsS --retry 6 --retry-delay 5 "$BASE_URL/readyz" && echo ""
echo "==> Healthy and ready!"
