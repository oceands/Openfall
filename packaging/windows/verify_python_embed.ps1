<#
.SYNOPSIS
    Downloads, SHA-256 verifies, extracts, and Authenticode-verifies the official
    python.org 3.11.x Windows embeddable (amd64) distribution.
#>
[CmdletBinding()]
param(
    [string]$PythonVersion = "3.11.9",
    [string]$ExpectedSha256 = "009d6bf7e3b2ddca3d784fa09f90fe54336d5b60f0e0f305c37f400bf83cfd3b",
    [string]$DownloadUrl = "https://www.python.org/ftp/python/3.11.9/python-3.11.9-embed-amd64.zip",
    [string]$DestinationDir = (Join-Path $PSScriptRoot "staging\resources\python"),
    [string]$CacheDir = (Join-Path $PSScriptRoot "staging\cache"),
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ($DownloadUrl -notmatch '^https://www\.python\.org/ftp/python/3\.11\.\d+/python-3\.11\.\d+-embed-amd64\.zip$') {
    throw "Refusing untrusted Python embeddable URL: $DownloadUrl"
}

if ($ExpectedSha256 -notmatch '^[0-9a-fA-F]{64}$') {
    throw "Invalid SHA-256 expectation: $ExpectedSha256"
}

New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null
$zipName = [System.IO.Path]::GetFileName($DownloadUrl)
$zipPath = Join-Path $CacheDir $zipName

if ($Force -and (Test-Path $zipPath)) {
    Remove-Item -Force $zipPath
}

if (-not (Test-Path $zipPath)) {
    Write-Host "[verify_python_embed] Downloading $DownloadUrl ..."
    $prevProgress = $ProgressPreference
    $ProgressPreference = "SilentlyContinue"
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -Uri $DownloadUrl -OutFile $zipPath -UseBasicParsing
    }
    finally {
        $ProgressPreference = $prevProgress
    }
}
else {
    Write-Host "[verify_python_embed] Using cached archive: $zipPath"
}

$actualHash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$expectedLower = $ExpectedSha256.ToLowerInvariant()
if ($actualHash -ne $expectedLower) {
    Remove-Item -Force -ErrorAction SilentlyContinue $zipPath
    throw "SHA-256 mismatch for $zipName! Expected $expectedLower, got $actualHash"
}
Write-Host "[verify_python_embed] SHA-256 verified: $actualHash"

$tempExtractDir = Join-Path $CacheDir ("extract_" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tempExtractDir | Out-Null

try {
    Write-Host "[verify_python_embed] Extracting $zipName ..."
    Expand-Archive -Path $zipPath -DestinationPath $tempExtractDir -Force

    # Verify required core binaries are Authenticode-signed by Python Software Foundation.
    $requiredPsfFiles = @("python.exe", "python311.dll")
    foreach ($rel in $requiredPsfFiles) {
        $fullPath = Join-Path $tempExtractDir $rel
        if (-not (Test-Path $fullPath)) {
            throw "Missing expected binary in embeddable archive: $rel"
        }
        $sig = Get-AuthenticodeSignature -FilePath $fullPath
        if ($sig.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
            throw "Authenticode signature invalid for ${rel}: $($sig.Status) ($($sig.StatusMessage))"
        }
        $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { "" }
        if ($subject -notmatch 'Python Software Foundation') {
            throw "Unexpected Authenticode signer for ${rel}: $subject"
        }
        Write-Host "[verify_python_embed] Authenticode verified ($rel): $subject"
    }

    # Verify all extracted PE binaries (.exe, .dll, .pyd) have Valid signatures from PSF or Microsoft.
    $peFiles = Get-ChildItem -Path $tempExtractDir -Recurse -File | Where-Object {
        $_.Extension -in @(".exe", ".dll", ".pyd")
    }
    foreach ($pe in $peFiles) {
        $sig = Get-AuthenticodeSignature -FilePath $pe.FullName
        if ($sig.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
            throw "Authenticode signature invalid for $($pe.Name): $($sig.Status) ($($sig.StatusMessage))"
        }
        $subject = if ($sig.SignerCertificate) { $sig.SignerCertificate.Subject } else { "" }
        if ($pe.Name -like "vcruntime140*.dll") {
            if ($subject -notmatch 'Microsoft Corporation') {
                throw "Unexpected Authenticode signer for $($pe.Name): $subject"
            }
        }
        elseif ($subject -notmatch 'Python Software Foundation|Microsoft Corporation') {
            throw "Unexpected Authenticode signer for $($pe.Name): $subject"
        }
    }
    Write-Host "[verify_python_embed] Verified Authenticode signatures on $($peFiles.Count) PE binaries."

    if (Test-Path $DestinationDir) {
        Remove-Item -Recurse -Force $DestinationDir
    }
    $destParent = Split-Path -Parent $DestinationDir
    if ($destParent) {
        New-Item -ItemType Directory -Force -Path $destParent | Out-Null
    }
    Move-Item -Path $tempExtractDir -Destination $DestinationDir
}
catch {
    if (Test-Path $tempExtractDir) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tempExtractDir
    }
    throw
}

$pythonExe = Join-Path $DestinationDir "python.exe"
Write-Host "[verify_python_embed] Ready: $pythonExe"

[PSCustomObject]@{
    PythonVersion  = $PythonVersion
    Sha256         = $actualHash
    DestinationDir = $DestinationDir
    PythonExe      = $pythonExe
    Verified       = $true
}
