# Installer for dnshe-tool on Windows.
# Usage: powershell -ExecutionPolicy Bypass -File install.ps1 [-Prefix DIR] [-Version VERSION] [-Help]

[CmdletBinding()]
param(
    [string]$Prefix = "",
    [string]$Version = "1.0.0",
    [switch]$Help
)

$ErrorActionPreference = "Stop"

$Repo = "jdjdhdh82727/dnshe-tool-rust"
$Bin = "dnshe-tool.exe"
$DefaultVersion = "1.0.0"

function Show-Usage {
    Write-Host @"
Install dnshe-tool for Windows

Usage:
  powershell -ExecutionPolicy Bypass -File install.ps1 [options]

Options:
  -Prefix DIR      Install directory (default: %LOCALAPPDATA%\Programs\dnshe-tool\bin)
  -Version VER     Release version to install (default: $DefaultVersion)
  -Help            Show this help

Examples:
  powershell -ExecutionPolicy Bypass -File install.ps1
  powershell -ExecutionPolicy Bypass -File install.ps1 -Prefix "`$env:USERPROFILE\bin"
  powershell -ExecutionPolicy Bypass -File install.ps1 -Version $DefaultVersion
"@
}

function Write-Info([string]$Message) {
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Write-Warn([string]$Message) {
    Write-Host "WARN: $Message" -ForegroundColor Yellow
}

function Write-Err([string]$Message) {
    Write-Host "ERROR: $Message" -ForegroundColor Red
    exit 1
}

if ($Help) {
    Show-Usage
    exit 0
}

# Strip an optional leading "v" from the version.
$Version = $Version.TrimStart("v", "V")

# ── Preflight ───────────────────────────────────────────────────────────────

$arch = $env:PROCESSOR_ARCHITECTURE
if (-not $arch) {
    try { $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() } catch { $arch = "" }
}
if ($arch -notin @("AMD64", "x86_64", "X64")) {
    if ($arch -in @("ARM64", "arm64")) {
        Write-Err "Windows ARM64 has no prebuilt binary yet. No Windows amd64 binary can run natively on ARM64."
    }
    Write-Err "Unsupported architecture: $arch. This installer supports Windows amd64 (x86_64)."
}

$triple = "x86_64-pc-windows-gnu"
$archiveZip = "dnshe-tool-v$Version-$triple.zip"
$archiveTar = "dnshe-tool-v$Version-$triple.tar.gz"
$baseUrl = "https://github.com/$Repo/releases/download/v$Version"

if (-not $Prefix) {
    $Prefix = Join-Path $env:LOCALAPPDATA "Programs\dnshe-tool\bin"
}

# Older PowerShell versions need TLS 1.2 set explicitly.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch { }

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("dnshe-tool-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $workDir -Force | Out-Null

try {
    # ── Download ────────────────────────────────────────────────────────────

    function Get-File([string]$Url, [string]$OutFile) {
        Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing
    }

    $archivePath = Join-Path $workDir $archiveZip
    Write-Info "Downloading $archiveZip..."
    try {
        Get-File "$baseUrl/$archiveZip" $archivePath
    } catch {
        Write-Warn "Zip download failed, trying $archiveTar..."
        $archiveZip = $archiveTar
        $archivePath = Join-Path $workDir $archiveTar
        try {
            Get-File "$baseUrl/$archiveTar" $archivePath
        } catch {
            Write-Err "Failed to download $archiveZip. Check the version ($Version) and your network connection."
        }
    }

    # ── Verify checksum ─────────────────────────────────────────────────────

    $sumsPath = Join-Path $workDir "SHA256SUMS"
    $haveSums = $false
    Write-Info "Downloading SHA256SUMS..."
    try {
        Get-File "$baseUrl/SHA256SUMS" $sumsPath
        $haveSums = $true
    } catch {
        Write-Warn "Could not download SHA256SUMS - skipping checksum verification."
    }

    if ($haveSums -and (Test-Path $sumsPath)) {
        Write-Info "Verifying checksum..."
        $expected = $null
        foreach ($line in Get-Content $sumsPath) {
            $parts = $line.Trim() -split "\s+"
            if ($parts.Count -ge 2 -and $parts[1] -eq $archiveZip) {
                $expected = $parts[0].ToLowerInvariant()
                break
            }
        }
        if (-not $expected) {
            Write-Warn "No checksum entry found for $archiveZip - skipping checksum verification."
        } else {
            $actual = (Get-FileHash -Path $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actual -ne $expected) {
                Write-Err "Checksum mismatch for $archiveZip. Expected $expected, got $actual. Aborting."
            }
            Write-Info "Checksum OK."
        }
    }

    # ── Extract ─────────────────────────────────────────────────────────────

    $extractDir = Join-Path $workDir "extract"
    New-Item -ItemType Directory -Path $extractDir -Force | Out-Null

    if ($archiveZip.EndsWith(".zip")) {
        Write-Info "Extracting $archiveZip..."
        Expand-Archive -Path $archivePath -DestinationPath $extractDir -Force
    } else {
        $tar = Get-Command tar.exe -ErrorAction SilentlyContinue
        if (-not $tar) { Write-Err "tar.exe is required to extract $archiveTar but was not found." }
        Write-Info "Extracting $archiveTar..."
        & $tar.Source -xzf $archivePath -C $extractDir
        if ($LASTEXITCODE -ne 0) { Write-Err "Failed to extract $archiveTar." }
    }

    $sourceBin = Join-Path $extractDir $Bin
    if (-not (Test-Path $sourceBin)) {
        Write-Err "Unexpected archive layout - expected '$Bin' at the archive root."
    }

    # ── Install ─────────────────────────────────────────────────────────────

    if (-not (Test-Path $Prefix)) {
        New-Item -ItemType Directory -Path $Prefix -Force | Out-Null
    }
    $targetBin = Join-Path $Prefix $Bin
    Copy-Item -Path $sourceBin -Destination $targetBin -Force
    Write-Info "Binary installed to $targetBin"

    # ── Add to user PATH ────────────────────────────────────────────────────

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $userPath) { $userPath = "" }
    $pathEntries = $userPath -split ";" | Where-Object { $_ -ne "" }
    if ($pathEntries -notcontains $Prefix) {
        $newPath = if ($userPath.TrimEnd(";")) { "$($userPath.TrimEnd(';'));$Prefix" } else { $Prefix }
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        $env:Path = "$env:Path;$Prefix"
        Write-Info "Added $Prefix to your user PATH. Open a new terminal to use it."
    }

    # ── Success ─────────────────────────────────────────────────────────────

    Write-Host ""
    Write-Host "==> dnshe-tool (v$Version) installed successfully!" -ForegroundColor Green
    Write-Host ""
    Write-Host "  Binary:    $targetBin"
    Write-Host "  Verify:    dnshe-tool --version"
    Write-Host "  Tip:       run 'dnshe-tool completion --install' for shell tab-completion"
    Write-Host ""
    $currentPath = ($env:Path -split ";")
    if ($currentPath -notcontains $Prefix) {
        Write-Warn "$Prefix is not on your current PATH - open a new terminal to use 'dnshe-tool' directly."
    }
    Write-Host "Share this one-liner with your team:"
    Write-Host ""
    Write-Host "  irm https://raw.githubusercontent.com/$Repo/main/install.ps1 | iex"
    Write-Host ""
}
finally {
    if (Test-Path $workDir) {
        Remove-Item -Path $workDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
