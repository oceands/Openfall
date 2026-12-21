<#
.SYNOPSIS
    Builds the native Openfall Windows installers using Tauri.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path,
    [string]$Bundles = "msi,nsis",
    [switch]$SkipFrontendBuild
)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $RepoRoot 'desktop')
try {
    if (-not $SkipFrontendBuild) {
        npm ci
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
    }
    npm run tauri -- build --bundles $Bundles
    if ($LASTEXITCODE -ne 0) { throw 'Openfall installer build failed' }
} finally {
    Pop-Location
}
