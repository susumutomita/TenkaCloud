// A TenkaCloud service on Azure Container Apps. Create it in the operator's own subscription, never
// in one of a competitor.

@description('How the names of the resources begin.')
@minLength(4)
@maxLength(20)
param name string = 'tenkacloud'

param location string = resourceGroup().location

@description('Linux x64 image. Override with your own image if needed.')
param image string // release-image

@description('For your own private image, the name of its Azure Container Registry in this resource group.')
param registryName string = ''

// A registry with a domain name label scope can have a hash after its name.
var imageHost = toLower(first(split(image, '/')))
var namedHost = startsWith(imageHost, '${toLower(registryName)}.') || startsWith(imageHost, '${toLower(registryName)}-')
var useRegistry = !empty(registryName) && namedHost && endsWith(imageHost, az.environment().suffixes.acrLoginServer)

@description('The name of the key vault in the resource group that holds the secrets "database-token" and "service-key", and with awsAccessKeyId also "aws-secret-access-key".')
param keyVaultName string

@description('The address of the Turso database, which begins with libsql:// or https://.')
param databaseUrl string

@description('The addresses from which organizers reach their application, such as 203.0.113.0/24. Anybody can try to sign in there if it is empty.')
param organizersFrom array = []

@description('The operator\'s AWS account, which the competitors\' accounts let in. Empty without exercises in AWS.')
param awsAccount string = ''
param awsRegion string = 'ap-northeast-1'

@description('The access key ID of the user that the template of "tenkacloud cloud aws-operator" creates. Needed with awsAccount.')
param awsAccessKeyId string = ''

@description('Whether teams may also bring Google Cloud, Azure or Sakura Cloud. Google Cloud needs awsAccount too.')
param otherClouds bool = false

@description('Lets nobody in with a key: every organization signs in with an identity provider of its own.')
param requireIdentity bool = false

@description('The problem ID of the Battle that people can play alone without an invitation.')
param practiceBattle string = ''

@description('How many of them can play at a time.')
param practiceSeats int = 0

@description('How long each of them can play.')
param practiceMinutes int = 30

var roles = ['admin', 'participant']
var entersAws = awsAccount != ''

// Built-in roles that only read: the content of secrets, and images.
var readers = {
  secrets: '4633458b-17de-408a-b874-0445c86b69e6'
  images: '7f951dda-4ed3-4680-a7ca-43fe172d538d'
}

resource vault 'Microsoft.KeyVault/vaults@2024-11-01' existing = {
  name: keyVaultName
}

resource registry 'Microsoft.ContainerRegistry/registries@2025-04-01' existing = {
  // Keep the conditional dependency ID valid even when no registry is used.
  name: useRegistry ? registryName : 'unused'
}

// As whom the service runs. It may read this vault and these images, and nothing else.
resource identity 'Microsoft.ManagedIdentity/userAssignedIdentities@2024-11-30' = {
  name: name
  location: location
}

resource readSecrets 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(vault.id, identity.id, readers.secrets)
  scope: vault
  properties: {
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', readers.secrets)
  }
}

resource readImages 'Microsoft.Authorization/roleAssignments@2022-04-01' = if (useRegistry) {
  name: guid(registry.id, identity.id, readers.images)
  scope: registry
  properties: {
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', readers.images)
  }
}

resource log 'Microsoft.OperationalInsights/workspaces@2025-02-01' = {
  name: name
  location: location
  properties: {
    sku: { name: 'PerGB2018' }
    retentionInDays: 90
  }
}

resource environment 'Microsoft.App/managedEnvironments@2025-01-01' = {
  name: name
  location: location
  properties: {
    appLogsConfiguration: {
      destination: 'log-analytics'
      logAnalyticsConfiguration: {
        customerId: log.properties.customerId
        sharedKey: log.listKeys().primarySharedKey
      }
    }
  }
}

var origins = {
  admin: 'https://${name}-admin.${environment.properties.defaultDomain}'
  participant: 'https://${name}-participant.${environment.properties.defaultDomain}'
}

var secretNames = concat(
  ['database-token', 'service-key'],
  entersAws ? ['aws-secret-access-key'] : []
)

var settings = concat(
  [
    { name: 'TENKACLOUD_ADMIN_ORIGIN', value: origins.admin }
    { name: 'TENKACLOUD_PARTICIPANT_ORIGIN', value: origins.participant }
    { name: 'TENKACLOUD_OTHER_CLOUDS', value: otherClouds ? 'true' : 'false' }
    { name: 'TENKACLOUD_REQUIRE_IDENTITY', value: requireIdentity ? 'true' : 'false' }
    { name: 'TENKACLOUD_PRACTICE_BATTLE', value: practiceSeats == 0 ? '' : practiceBattle }
    { name: 'TENKACLOUD_PRACTICE_SEATS', value: practiceSeats == 0 ? '' : string(practiceSeats) }
    { name: 'TENKACLOUD_PRACTICE_MINUTES', value: practiceSeats == 0 ? '' : string(practiceMinutes) }
    { name: 'TURSO_DATABASE_URL', value: databaseUrl }
    { name: 'TURSO_AUTH_TOKEN', secretRef: 'database-token' }
    { name: 'TENKACLOUD_SERVICE_KEY', secretRef: 'service-key' }
  ],
  entersAws
    ? [
        { name: 'TENKACLOUD_AWS_ACCOUNT', value: awsAccount }
        { name: 'TENKACLOUD_AWS_REGION', value: awsRegion }
        { name: 'TENKACLOUD_AWS_ACCESS_KEY_ID', value: awsAccessKeyId }
        { name: 'TENKACLOUD_AWS_SECRET_ACCESS_KEY', secretRef: 'aws-secret-access-key' }
      ]
    : []
)

resource service 'Microsoft.App/containerApps@2025-01-01' = [
  for role in roles: {
    name: '${name}-${role}'
    location: location
    identity: {
      type: 'UserAssigned'
      userAssignedIdentities: { '${identity.id}': {} }
    }
    properties: {
      environmentId: environment.id
      configuration: {
        registries: useRegistry ? [{ server: registry.properties.loginServer, identity: identity.id }] : []
        secrets: [
          for secret in secretNames: {
            name: secret
            keyVaultUrl: '${vault.properties.vaultUri}secrets/${secret}'
            identity: identity.id
          }
        ]
        ingress: {
          external: true
          allowInsecure: false
          targetPort: 8080
          ipSecurityRestrictions: role == 'admin'
            ? map(organizersFrom, (range, index) => {
                name: 'organizers-${index}'
                action: 'Allow'
                ipAddressRange: range
              })
            : []
        }
      }
      template: {
        containers: [
          {
            name: 'service'
            image: image
            resources: { cpu: json('0.5'), memory: '1Gi' }
            env: concat(settings, [
              { name: 'TENKACLOUD_ROLE', value: role }
              { name: 'PORT', value: '8080' }
            ])
            probes: [
              { type: 'Startup', httpGet: { path: '/healthz', port: 8080 } }
              { type: 'Liveness', httpGet: { path: '/healthz', port: 8080 } }
            ]
          }
        ]
        scale: {
          // Environments are created and removed after the answer that accepted it, and one
          // organizers' process always looks after what is due by the clock.
          minReplicas: 1
          maxReplicas: 4
        }
      }
    }
    dependsOn: [readSecrets, readImages]
  }
]

@description('Where the organizers sign in.')
output admin string = origins.admin

@description('Where the participants sign in.')
output participant string = origins.participant
