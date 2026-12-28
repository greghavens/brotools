# Sign one file with Azure Artifact Signing. AZURE_TENANT_ID, AZURE_CLIENT_ID and
# AZURE_CLIENT_SECRET sign in. The other three name the certificate to use.
param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference = 'Stop'
$module = @{ Name = 'ArtifactSigning'; RequiredVersion = '0.1.22' }
if (-not (Get-Module -ListAvailable -FullyQualifiedName @{ ModuleName = $module.Name; RequiredVersion = $module.RequiredVersion })) {
    Install-Module @module -Force -Repository PSGallery -Scope CurrentUser
}
Import-Module @module
$path = (Resolve-Path -LiteralPath $File).Path
Invoke-ArtifactSigning -Endpoint $env:AZURE_SIGNING_ENDPOINT `
    -CodeSigningAccountName $env:AZURE_SIGNING_ACCOUNT `
    -CertificateProfileName $env:AZURE_SIGNING_PROFILE `
    -Files $path -FileDigest SHA256 `
    -TimestampRfc3161 'http://timestamp.acs.microsoft.com' -TimestampDigest SHA256
$status = (Get-AuthenticodeSignature -LiteralPath $path).Status
if ($status -ne 'Valid') { throw "$path is not signed: $status" }
