targetScope = 'subscription'

@description('Azure Resource Group name to create or update')
param resourceGroupName string = 'gym-tracker-rg'

@description('Azure region')
param location string = 'westus2'

@description('Base prefix for Container App resources')
param appName string = 'gym-tracker-api'

@description('Container image to deploy (e.g. ghcr.io/josecastillog/gym-tracker-api:latest)')
param containerImage string = 'ghcr.io/josecastillog/gym-tracker-api:latest'

@allowed([
  'external'
  'azure_postgres'
])
@description('Provision Azure PostgreSQL Flexible Server in Bicep (default) or connect to external Neon/Supabase Postgres')
param databaseMode string = 'azure_postgres'

@secure()
@description('External PostgreSQL connection string (required when databaseMode == external)')
param externalDatabaseUrl string = ''

@description('Globally unique PostgreSQL server name (used only when databaseMode == azure_postgres)')
param azurePostgresServerName string = '${appName}-pg-${uniqueString(subscription().subscriptionId, resourceGroupName)}'

@description('Azure PostgreSQL admin login (used only when databaseMode == azure_postgres)')
param azurePostgresAdminLogin string = 'gymadmin'

@secure()
@description('Azure PostgreSQL admin password (required only when databaseMode == azure_postgres)')
param azurePostgresAdminPassword string = ''

@secure()
@description('Optional initial iOS Bearer token hashed into api_tokens on startup')
param bootstrapIosToken string = ''

@secure()
@description('Optional initial MCP Bearer token hashed into api_tokens on startup')
param bootstrapMcpToken string = ''

@description('Optional GHCR username when pulling from a private container registry')
param ghcrUsername string = ''

@secure()
@description('Optional GHCR PAT (read:packages) when pulling from a private container registry')
param ghcrToken string = ''

resource rg 'Microsoft.Resources/resourceGroups@2024-03-01' = {
  name: resourceGroupName
  location: location
}

module postgres 'postgres.bicep' = if (databaseMode == 'azure_postgres') {
  name: 'gym-tracker-postgres'
  scope: rg
  params: {
    location: location
    serverName: azurePostgresServerName
    databaseName: 'gym_tracker'
    administratorLogin: azurePostgresAdminLogin
    administratorPassword: azurePostgresAdminPassword
  }
}

var effectiveDatabaseUrl = databaseMode == 'azure_postgres'
  ? 'postgres://${azurePostgresAdminLogin}:${uriComponent(azurePostgresAdminPassword)}@${postgres.?outputs.fqdn ?? ''}:5432/gym_tracker?sslmode=require'
  : externalDatabaseUrl

module app 'main.bicep' = {
  name: 'gym-tracker-app'
  scope: rg
  params: {
    location: location
    appName: appName
    containerImage: containerImage
    databaseUrl: effectiveDatabaseUrl
    bootstrapIosToken: bootstrapIosToken
    bootstrapMcpToken: bootstrapMcpToken
    ghcrUsername: ghcrUsername
    ghcrToken: ghcrToken
  }
}

output resourceGroupName string = rg.name
output fqdn string = app.outputs.fqdn
output baseUrl string = app.outputs.baseUrl
output mcpUrl string = app.outputs.mcpUrl
output postgresFqdn string = databaseMode == 'azure_postgres' ? (postgres.?outputs.fqdn ?? '') : ''
