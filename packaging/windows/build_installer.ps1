<#
.SYNOPSIS
    Stages verified embedded Python 3.11 + hash-locked wheels + Openfall Brain + Protocol
    and builds Windows Tauri installers (.msi and .exe via NSIS) using a temporary --config overlay.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path,
    [string]$Bundles = "msi,nsis",
    [switch]$SkipFrontendBuild,
    [switch]$SkipPythonVerify,
    [switch]$LegacyBrain
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if (-not $LegacyBrain) {
    Push-Location (Join-Path $RepoRoot "desktop")
    try {
        if (-not $SkipFrontendBuild) {
            npm ci
            if ($LASTEXITCODE -ne 0) { throw "npm ci failed" }
        }
        npm run tauri -- build --bundles $Bundles
        if ($LASTEXITCODE -ne 0) { throw "Native Openfall bundle failed" }
    } finally {
        Pop-Location
    }
    return
}

$stagingRoot = Join-Path $PSScriptRoot "staging"
$resourcesRoot = Join-Path $stagingRoot "resources"
$pythonDir = Join-Path $resourcesRoot "python"
$sitePackagesDir = Join-Path $pythonDir "Lib\site-packages"
$brainDestDir = Join-Path $pythonDir "brain_src\openfall_brain"
$protocolDestFile = Join-Path $resourcesRoot "protocol\openfall-protocol.v1.json"

$reqFile = Join-Path $PSScriptRoot "python-embed-requirements.txt"
$verifyScript = Join-Path $PSScriptRoot "verify_python_embed.ps1"
$brainSrcDir = Join-Path $RepoRoot "brain\src\openfall_brain"
$protocolSrcFile = Join-Path $RepoRoot "protocol\openfall-protocol.v1.json"
$desktopDir = Join-Path $RepoRoot "desktop"

foreach ($requiredPath in @($reqFile, $verifyScript, $brainSrcDir, $protocolSrcFile, $desktopDir)) {
    if (-not (Test-Path $requiredPath)) {
        throw "Required build input missing: $requiredPath"
    }
}

# 1. Download & verify embedded Python 3.11.9 (SHA-256 + Authenticode)
if (-not $SkipPythonVerify -or -not (Test-Path (Join-Path $pythonDir "python.exe"))) {
    & $verifyScript -DestinationDir $pythonDir | Out-Null
}
else {
    Write-Host "[build_installer] Reusing existing staged Python in $pythonDir"
}

# 2. Patch python311._pth to enable site-packages and brain_src
$pthFiles = @(Get-ChildItem -Path $pythonDir -Filter "python311._pth")
if ($pthFiles.Count -ne 1) {
    throw "Expected exactly one python311._pth in $pythonDir, found $($pthFiles.Count)"
}
$pthPath = $pthFiles[0].FullName
$rawLines = Get-Content -Path $pthPath -Encoding UTF8
$patchedLines = New-Object System.Collections.Generic.List[string]
$sawImportSite = $false
$sawSitePackages = $false
$sawBrainSrc = $false

foreach ($line in $rawLines) {
    $trimmed = $line.Trim()
    if ($trimmed -eq "#import site" -or $trimmed -eq "import site") {
        $patchedLines.Add("import site")
        $sawImportSite = $true
    }
    elseif ($trimmed -eq "Lib\site-packages") {
        $patchedLines.Add("Lib\site-packages")
        $sawSitePackages = $true
    }
    elseif ($trimmed -eq "brain_src") {
        $patchedLines.Add("brain_src")
        $sawBrainSrc = $true
    }
    else {
        $patchedLines.Add($line)
    }
}

if (-not $sawSitePackages) { $patchedLines.Add("Lib\site-packages") }
if (-not $sawBrainSrc) { $patchedLines.Add("brain_src") }
if (-not $sawImportSite) { $patchedLines.Add("import site") }

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllLines($pthPath, $patchedLines, $utf8NoBom)
Write-Host "[build_installer] Patched $pthPath"

# 3. Install hash-locked runtime wheels into embedded Lib\site-packages
if (Test-Path $sitePackagesDir) {
    Remove-Item -Recurse -Force $sitePackagesDir
}
New-Item -ItemType Directory -Force -Path $sitePackagesDir | Out-Null

$hostPython = Get-Command python -ErrorAction SilentlyContinue
if (-not $hostPython) {
    throw "Host 'python' (with pip) is required on PATH to install hash-locked wheels into target site-packages."
}

Write-Host "[build_installer] Installing hash-locked Python 3.11 win_amd64 wheels..."
& $hostPython.Source -m pip install `
    --no-deps `
    --require-hashes `
    --only-binary :all: `
    --platform win_amd64 `
    --python-version 3.11 `
    --implementation cp `
    --abi cp311 `
    --target $sitePackagesDir `
    -r $reqFile
if ($LASTEXITCODE -ne 0) {
    throw "pip install --require-hashes failed with exit code $LASTEXITCODE"
}

# 4. Copy openfall_brain source (excluding __pycache__ and *.pyc) and protocol schema
if (Test-Path $brainDestDir) {
    Remove-Item -Recurse -Force $brainDestDir
}
New-Item -ItemType Directory -Force -Path $brainDestDir | Out-Null

$brainSourceRoot = (Resolve-Path $brainSrcDir).Path
Get-ChildItem -Path $brainSourceRoot -Recurse -File | Where-Object {
    $_.Extension -ne ".pyc" -and $_.FullName -notmatch '([\\/])__pycache__([\\/]|$)'
} | ForEach-Object {
    $relPath = $_.FullName.Substring($brainSourceRoot.Length).TrimStart('\', '/')
    $targetPath = Join-Path $brainDestDir $relPath
    $targetParent = Split-Path -Parent $targetPath
    if (-not (Test-Path $targetParent)) {
        New-Item -ItemType Directory -Force -Path $targetParent | Out-Null
    }
    Copy-Item -Path $_.FullName -Destination $targetPath -Force
}

$protocolDestDir = Split-Path -Parent $protocolDestFile
New-Item -ItemType Directory -Force -Path $protocolDestDir | Out-Null
Copy-Item -Path $protocolSrcFile -Destination $protocolDestFile -Force
Write-Host "[build_installer] Staged brain_src and openfall-protocol.v1.json"

# 5. Smoke-check staged embedded Python imports
$embeddedPythonExe = Join-Path $pythonDir "python.exe"
Write-Host "[build_installer] Smoke-checking embedded Python runtime..."
& $embeddedPythonExe -c "import openfall_brain, httpx, websockets, jsonschema, numpy, PIL; print('Openfall embedded Python runtime verified')"
if ($LASTEXITCODE -ne 0) {
    throw "Embedded Python smoke-check failed with exit code $LASTEXITCODE"
}

# 6. Generate temporary Tauri --config JSON overlay injecting bundle.resources
$overlayPath = Join-Path ([System.IO.Path]::GetTempPath()) ("openfall-tauri-win-overlay-" + [Guid]::NewGuid().ToString("N") + ".json")
$overlayObj = @{
    bundle = @{
        resources = @{
            ((($pythonDir -replace '\\', '/').TrimEnd('/')) + "/") = "python/"
            ($protocolDestFile -replace '\\', '/') = "protocol/openfall-protocol.v1.json"
        }
    }
}
$overlayJson = $overlayObj | ConvertTo-Json -Depth 6
[System.IO.File]::WriteAllText($overlayPath, $overlayJson, $utf8NoBom)
Write-Host "[build_installer] Generated temporary Tauri overlay config: $overlayPath"

Push-Location $desktopDir
$env:CARGO_BUILD_JOBS = "1"
try {
    if (-not $SkipFrontendBuild) {
        Write-Host "[build_installer] Building desktop frontend..."
        & npm ci
        if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE" }
        & npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed with exit code $LASTEXITCODE" }
    }

    Write-Host "[build_installer] Building Tauri Windows bundles ($Bundles)..."
    $hasCargoTauri = $false
    try {
        & cargo tauri --version *> $null
        if ($LASTEXITCODE -eq 0) { $hasCargoTauri = $true }
    } catch {}
    if ($hasCargoTauri) {
        & cargo tauri build --bundles $Bundles --config $overlayPath
    } else {
        & npx --no-install tauri build --bundles $Bundles --config $overlayPath
    }
    if ($LASTEXITCODE -ne 0) {
        throw "tauri build failed with exit code $LASTEXITCODE"
    }

    $bundleOut = Join-Path $desktopDir "src-tauri\target\release\bundle"
    if (Test-Path $bundleOut) {
        Write-Host "[build_installer] Generated installer artifacts:"
        Get-ChildItem -Path $bundleOut -Recurse -File -Include *.msi,*.exe | ForEach-Object {
            Write-Host "  - $($_.FullName)"
        }
    }
}
finally {
    Pop-Location
    if (Test-Path $overlayPath) {
        Remove-Item -Force -ErrorAction SilentlyContinue $overlayPath
    }
}
