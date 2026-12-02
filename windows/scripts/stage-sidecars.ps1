<#
.SYNOPSIS
    Stages Windows release sidecar binaries into windows/src-tauri/binaries/ for Tauri v2 bundling.

.DESCRIPTION
    Builds or copies cloak-near, cloak-sender, optional llama-server/cloak-rewriter-llama,
    and optional Tor Expert Bundle (tor.exe) with the Tauri v2 target triple suffix
    (`-x86_64-pc-windows-msvc.exe`) required by `tauri.windows.release.conf.json`.

.EXAMPLE
    .\windows\scripts\stage-sidecars.ps1
    .\windows\scripts\stage-sidecars.ps1 -LlamaServerPath C:\tools\llama\llama-server.exe -TorPath C:\tools\tor\tor.exe
#>
[CmdletBinding()]
param(
    [string]$TargetTriple = "x86_64-pc-windows-msvc",
    [string]$LlamaServerPath = "",
    [string]$TorPath = "",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$BinDir = Join-Path $RepoRoot "windows\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

function Stage-Binary {
    param(
        [Parameter(Mandatory = $true)][string]$SourcePath,
        [Parameter(Mandatory = $true)][string]$SidecarName
    )
    if (-not (Test-Path -LiteralPath $SourcePath)) {
        throw "Sidecar binary not found at: $SourcePath"
    }
    $DestName = "$SidecarName-$TargetTriple.exe"
    $DestPath = Join-Path $BinDir $DestName
    Copy-Item -LiteralPath $SourcePath -Destination $DestPath -Force
    Write-Host "[staged] $DestPath" -ForegroundColor Green
}

Write-Host "Staging Regents Cloak Windows sidecars into $BinDir ($TargetTriple)..." -ForegroundColor Cyan

# 1. Build and stage cloak-near (guest/near)
$NearManifest = Join-Path $RepoRoot "guest\near\Cargo.toml"
if (-not $SkipBuild) {
    Write-Host "Building cloak-near (release)..."
    & cargo build --release --manifest-path $NearManifest
    if ($LASTEXITCODE -ne 0) { throw "Failed to build cloak-near" }
}
Stage-Binary -SourcePath (Join-Path $RepoRoot "guest\near\target\release\cloak-near.exe") -SidecarName "cloak-near"

# 2. Build and stage cloak-sender (guest/sender)
$SenderManifest = Join-Path $RepoRoot "guest\sender\Cargo.toml"
if (-not $SkipBuild) {
    Write-Host "Building cloak-sender (release)..."
    & cargo build --release --manifest-path $SenderManifest
    if ($LASTEXITCODE -ne 0) { throw "Failed to build cloak-sender" }
}
Stage-Binary -SourcePath (Join-Path $RepoRoot "guest\sender\target\release\cloak-sender.exe") -SidecarName "cloak-sender"

# 3. Optional llama-server / cloak-rewriter-llama
if ([string]::IsNullOrWhiteSpace($LlamaServerPath)) {
    $Candidates = @(
        (Join-Path $RepoRoot "llama-worker\build\bin\Release\llama-server.exe"),
        (Join-Path $RepoRoot "llama-worker\build\Release\llama-server.exe"),
        (Join-Path $env:LOCALAPPDATA "RegentsCloak\bin\llama-server.exe")
    )
    foreach ($c in $Candidates) {
        if (Test-Path -LiteralPath $c) { $LlamaServerPath = $c; break }
    }
}
if (-not [string]::IsNullOrWhiteSpace($LlamaServerPath) -and (Test-Path -LiteralPath $LlamaServerPath)) {
    Stage-Binary -SourcePath $LlamaServerPath -SidecarName "cloak-rewriter-llama"
} else {
    Write-Warning "llama-server.exe not found; pass -LlamaServerPath to bundle cloak-rewriter-llama."
}

# 4. Optional Tor Expert Bundle (tor.exe)
if ([string]::IsNullOrWhiteSpace($TorPath)) {
    $TorCmd = Get-Command tor.exe -ErrorAction SilentlyContinue
    if ($TorCmd) {
        $TorPath = $TorCmd.Source
    } else {
        $DefaultTor = Join-Path $env:LOCALAPPDATA "RegentsCloak\tor\tor.exe"
        if (Test-Path -LiteralPath $DefaultTor) { $TorPath = $DefaultTor }
    }
}
if (-not [string]::IsNullOrWhiteSpace($TorPath) -and (Test-Path -LiteralPath $TorPath)) {
    Stage-Binary -SourcePath $TorPath -SidecarName "tor"
} else {
    Write-Warning "tor.exe not found; pass -TorPath to bundle the Tor Expert Bundle."
}

Write-Host ""
Write-Host "Sidecar staging complete. Build release installer with:" -ForegroundColor Cyan
Write-Host "  pnpm --dir windows tauri build --config src-tauri/tauri.windows.release.conf.json"
