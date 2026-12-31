#requires -Version 5.1
<#
.SYNOPSIS
Create the key that signs Reclip updates.
.DESCRIPTION
Writes the private key outside the repository, readable only by you, and the
public key to packaging\update-key.txt, which is built into Reclip. Installed
copies only accept updates signed with the private key. Back it up. Without it
every user has to install the next version by hand. Run this once.
.PARAMETER Path
Where to keep the private key.
.EXAMPLE
.\tools\New-UpdateKey.ps1
#>
[CmdletBinding()]
param([string]$Path = (Join-Path $env:USERPROFILE '.reclip\update-key.pem'))

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$public = Join-Path $root 'packaging\update-key.txt'
if (Test-Path -LiteralPath $Path) { throw "$Path already exists. Replacing it would strand every installed copy." }

$folder = Split-Path -Parent $Path
[void](New-Item -ItemType Directory -Force -Path $folder)
$options = New-Object System.Security.Cryptography.CngKeyCreationParameters
$options.ExportPolicy = [System.Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
# No name, so Windows keeps no copy of its own. A plain $null becomes an empty name.
$key = [System.Security.Cryptography.CngKey]::Create([System.Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $options)
try {
    $private = [Convert]::ToBase64String($key.Export([System.Security.Cryptography.CngKeyBlobFormat]::Pkcs8PrivateBlob), 'InsertLineBreaks')
    $blob = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
}
finally { $key.Dispose() }

# Restrict the empty file before the key goes in.
[void](New-Item -ItemType File -Path $Path)
$me = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = New-Object System.Security.AccessControl.FileSecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule($me, 'FullControl', 'Allow')))
[System.IO.File]::SetAccessControl($Path, $acl)
[System.IO.File]::WriteAllText($Path, "-----BEGIN PRIVATE KEY-----`r`n$private`r`n-----END PRIVATE KEY-----`r`n")

# The blob is an 8 byte header, then the two halves of the public point.
$hex = -join ($blob[8..71] | ForEach-Object { $_.ToString('x2') })
[System.IO.File]::WriteAllText($public, "$hex`n")
Write-Host "Private key: $Path"
Write-Host "Public key:  $public"
Write-Host 'Back up the private key somewhere safe and never commit it.'
