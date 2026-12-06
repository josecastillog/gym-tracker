@description('Azure region for PostgreSQL Flexible Server')
param location string = resourceGroup().location

@description('PostgreSQL Flexible Server name (must be globally unique)')
param serverName string

@description('Database name to create')
param databaseName string = 'gym_tracker'

@description('PostgreSQL administrator login')
param administratorLogin string = 'gymadmin'

@secure()
@description('PostgreSQL administrator password')
param administratorPassword string

@description('PostgreSQL major version')
param postgresVersion string = '16'

@description('Allow Azure services (including Azure Container Apps) through the firewall')
param allowAzureServices bool = true

resource postgresServer 'Microsoft.DBforPostgreSQL/flexibleServers@2024-08-01' = {
  name: serverName
  location: location
  sku: {
    name: 'Standard_B1ms'
    tier: 'Burstable'
  }
  properties: {
    version: postgresVersion
    administratorLogin: administratorLogin
    administratorLoginPassword: administratorPassword
    storage: {
      storageSizeGB: 32
      autoGrow: 'Enabled'
    }
    backup: {
      backupRetentionDays: 7
      geoRedundantBackup: 'Disabled'
    }
    highAvailability: {
      mode: 'Disabled'
    }
  }
}

resource database 'Microsoft.DBforPostgreSQL/flexibleServers/databases@2024-08-01' = {
  parent: postgresServer
  name: databaseName
  properties: {
    charset: 'UTF8'
    collation: 'en_US.utf8'
  }
}

resource allowAzureFirewall 'Microsoft.DBforPostgreSQL/flexibleServers/firewallRules@2024-08-01' = if (allowAzureServices) {
  parent: postgresServer
  name: 'AllowAllAzureServicesAndResourcesWithinAzureIps'
  properties: {
    startIpAddress: '0.0.0.0'
    endIpAddress: '0.0.0.0'
  }
}

resource allowPgcrypto 'Microsoft.DBforPostgreSQL/flexibleServers/configurations@2024-08-01' = {
  parent: postgresServer
  name: 'azure.extensions'
  properties: {
    value: 'PGCRYPTO'
    source: 'user-override'
  }
}

output fqdn string = postgresServer.properties.fullyQualifiedDomainName
output databaseName string = database.name
