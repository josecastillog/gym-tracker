#!/usr/bin/env bash
set -euo pipefail

# One-time setup: configures GitHub Actions OIDC Federated Credentials for Azure
# and sets the required GitHub repository secrets & variables via `gh`.
#
# Optional env vars:
#   AZ_RG         Azure resource group name (default: gym-tracker-rg)
#   APP_NAME      Container App name        (default: gym-tracker-api)
#   GITHUB_REPO   owner/repo                (default: josecastillog/gym-tracker)
#   DATABASE_URL  If set, also stores DATABASE_URL as a GitHub Actions secret

AZ_RG="${AZ_RG:-gym-tracker-rg}"
APP_NAME="${APP_NAME:-gym-tracker-api}"
GITHUB_REPO="${GITHUB_REPO:-josecastillog/gym-tracker}"
DISPLAY_NAME="github-${APP_NAME}-deploy"

SUBSCRIPTION_ID=$(az account show --query id -o tsv)
TENANT_ID=$(az account show --query tenantId -o tsv)

echo "==> Subscription: $SUBSCRIPTION_ID (Tenant: $TENANT_ID)"

APP_ID=$(az ad app list --display-name "$DISPLAY_NAME" --query '[0].appId' -o tsv)
if [[ -z "$APP_ID" ]]; then
  echo "==> Creating Entra ID app registration: $DISPLAY_NAME"
  APP_ID=$(az ad app create --display-name "$DISPLAY_NAME" --query appId -o tsv)
  az ad sp create --id "$APP_ID" >/dev/null
else
  echo "==> Reusing existing Entra ID app registration: $APP_ID"
fi

echo "==> Ensuring Contributor role on resource group $AZ_RG..."
az role assignment create \
  --assignee "$APP_ID" \
  --role Contributor \
  --scope "/subscriptions/$SUBSCRIPTION_ID/resourceGroups/$AZ_RG" >/dev/null

echo "==> Ensuring GitHub OIDC federated credentials for $GITHUB_REPO (main + production environment)..."
if ! az ad app federated-credential show --id "$APP_ID" --federated-credential-id "github-main" >/dev/null 2>&1; then
  az ad app federated-credential create --id "$APP_ID" --parameters "{
    \"name\": \"github-main\",
    \"issuer\": \"https://token.actions.githubusercontent.com\",
    \"subject\": \"repo:${GITHUB_REPO}:ref:refs/heads/main\",
    \"audiences\": [\"api://AzureADTokenExchange\"]
  }" >/dev/null
fi
if ! az ad app federated-credential show --id "$APP_ID" --federated-credential-id "github-production" >/dev/null 2>&1; then
  az ad app federated-credential create --id "$APP_ID" --parameters "{
    \"name\": \"github-production\",
    \"issuer\": \"https://token.actions.githubusercontent.com\",
    \"subject\": \"repo:${GITHUB_REPO}:environment:production\",
    \"audiences\": [\"api://AzureADTokenExchange\"]
  }" >/dev/null
fi
if command -v gh >/dev/null 2>&1; then
  OWNER_LOGIN="${GITHUB_REPO%%/*}"
  REPO_NAME="${GITHUB_REPO##*/}"
  OWNER_ID=$(gh api "repos/${GITHUB_REPO}" --jq '.owner.id')
  REPO_ID=$(gh api "repos/${GITHUB_REPO}" --jq '.id')
  ID_SUBJECT="repo:${OWNER_LOGIN}@${OWNER_ID}/${REPO_NAME}@${REPO_ID}:environment:production"
  if ! az ad app federated-credential show --id "$APP_ID" --federated-credential-id "github-production-id" >/dev/null 2>&1; then
    az ad app federated-credential create --id "$APP_ID" --parameters "{
      \"name\": \"github-production-id\",
      \"issuer\": \"https://token.actions.githubusercontent.com\",
      \"subject\": \"${ID_SUBJECT}\",
      \"audiences\": [\"api://AzureADTokenExchange\"]
    }" >/dev/null
  fi
fi

if command -v gh >/dev/null 2>&1; then
  echo "==> Syncing GitHub Actions secrets & variables to $GITHUB_REPO..."
  gh secret set AZURE_CLIENT_ID --repo "$GITHUB_REPO" --body "$APP_ID"
  gh secret set AZURE_TENANT_ID --repo "$GITHUB_REPO" --body "$TENANT_ID"
  gh secret set AZURE_SUBSCRIPTION_ID --repo "$GITHUB_REPO" --body "$SUBSCRIPTION_ID"
  if [[ -n "${DATABASE_URL:-}" ]]; then
    gh secret set DATABASE_URL --repo "$GITHUB_REPO" --body "$DATABASE_URL"
  fi
  gh variable set AZURE_RESOURCE_GROUP --repo "$GITHUB_REPO" --body "$AZ_RG"
  gh variable set AZURE_CONTAINER_APP_NAME --repo "$GITHUB_REPO" --body "$APP_NAME"
  echo "==> GitHub OIDC setup complete!"
else
  echo "Set these in GitHub -> Settings -> Secrets and variables -> Actions:"
  echo "  Secret AZURE_CLIENT_ID       = $APP_ID"
  echo "  Secret AZURE_TENANT_ID       = $TENANT_ID"
  echo "  Secret AZURE_SUBSCRIPTION_ID = $SUBSCRIPTION_ID"
  echo "  Var    AZURE_RESOURCE_GROUP  = $AZ_RG"
  echo "  Var    AZURE_CONTAINER_APP_NAME = $APP_NAME"
fi
