@description('Azure region (co-locate with your Neon/Postgres region for lowest latency)')
param location string = resourceGroup().location

@description('Base prefix for resources')
param appName string = 'gym-tracker-api'

@description('Container image to deploy (e.g. ghcr.io/josecastillog/gym-tracker-api:<sha>)')
param containerImage string

@secure()
@description('PostgreSQL connection string (Neon / Supabase / Azure Postgres with ?sslmode=require)')
param databaseUrl string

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

@description('Run SQLx migrations on startup using PostgreSQL advisory lock (recommended for Azure-only firewall Postgres)')
param runMigrationsOnStartup bool = true

@description('Allowed Host header values for /mcp (comma-separated hostnames, or * during initial bootstrap)')
param allowedHosts string = '*'

@description('Canonical public HTTPS base URL for OAuth 2.1 discovery metadata (e.g. https://api.plainsets.app)')
param publicBaseUrl string = ''

var logAnalyticsName = '${appName}-logs'
var envName = '${appName}-env'
var usePrivateRegistry = !empty(ghcrUsername) && !empty(ghcrToken)

resource logAnalytics 'Microsoft.OperationalInsights/workspaces@2023-09-01' = {
  name: logAnalyticsName
  location: location
  properties: {
    sku: {
      name: 'PerGB2018'
    }
    retentionInDays: 30
  }
}

resource containerAppsEnv 'Microsoft.App/managedEnvironments@2024-03-01' = {
  name: envName
  location: location
  properties: {
    appLogsConfiguration: {
      destination: 'log-analytics'
      logAnalyticsConfiguration: {
        customerId: logAnalytics.properties.customerId
        sharedKey: logAnalytics.listKeys().primarySharedKey
      }
    }
  }
}

var baseSecrets = [
  {
    name: 'database-url'
    value: databaseUrl
  }
  {
    name: 'bootstrap-ios-token'
    value: bootstrapIosToken
  }
  {
    name: 'bootstrap-mcp-token'
    value: bootstrapMcpToken
  }
]

var allSecrets = usePrivateRegistry
  ? concat(baseSecrets, [
      {
        name: 'ghcr-token'
        value: ghcrToken
      }
    ])
  : baseSecrets

resource containerApp 'Microsoft.App/containerApps@2024-03-01' = {
  name: appName
  location: location
  properties: {
    managedEnvironmentId: containerAppsEnv.id
    configuration: {
      activeRevisionsMode: 'Single'
      ingress: {
        external: true
        targetPort: 8080
        transport: 'http'
        allowInsecure: false
      }
      secrets: allSecrets
      registries: usePrivateRegistry
        ? [
            {
              server: 'ghcr.io'
              username: ghcrUsername
              passwordSecretRef: 'ghcr-token'
            }
          ]
        : []
    }
    template: {
      containers: [
        {
          name: appName
          image: containerImage
          resources: {
            cpu: json('0.25')
            memory: '0.5Gi'
          }
          env: [
            {
              name: 'HOST'
              value: '0.0.0.0'
            }
            {
              name: 'PORT'
              value: '8080'
            }
            {
              name: 'LOG_FORMAT'
              value: 'json'
            }
            {
              name: 'ALLOWED_HOSTS'
              value: allowedHosts
            }
            {
              name: 'PUBLIC_BASE_URL'
              value: publicBaseUrl
            }
            {
              name: 'RUN_MIGRATIONS_ON_STARTUP'
              value: string(runMigrationsOnStartup)
            }
            {
              name: 'DATABASE_URL'
              secretRef: 'database-url'
            }
            {
              name: 'BOOTSTRAP_IOS_TOKEN'
              secretRef: 'bootstrap-ios-token'
            }
            {
              name: 'BOOTSTRAP_MCP_TOKEN'
              secretRef: 'bootstrap-mcp-token'
            }
          ]
          probes: [
            {
              type: 'Liveness'
              httpGet: {
                path: '/healthz'
                port: 8080
              }
              initialDelaySeconds: 2
              periodSeconds: 30
            }
            {
              type: 'Readiness'
              httpGet: {
                path: '/readyz'
                port: 8080
              }
              initialDelaySeconds: 2
              periodSeconds: 15
            }
          ]
        }
      ]
      scale: {
        minReplicas: 0
        maxReplicas: 2
        rules: [
          {
            name: 'http-concurrency'
            http: {
              metadata: {
                concurrentRequests: '20'
              }
            }
          }
        ]
      }
    }
  }
}

output fqdn string = containerApp.properties.configuration.ingress.fqdn
output baseUrl string = 'https://${containerApp.properties.configuration.ingress.fqdn}'
output mcpUrl string = 'https://${containerApp.properties.configuration.ingress.fqdn}/mcp'
