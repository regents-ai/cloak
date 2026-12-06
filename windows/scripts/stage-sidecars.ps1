<#
.SYNOPSIS
    Stages Windows release sidecar binaries into windows/src-tauri/binaries/ for Tauri v2 bundling.

.DESCRIPTION
    Builds or copies cloak-near, cloak-sender, optional llama-server/cloak-rewriter-llama,
    optional Tor Expert Bundle (tor.exe), and (when dev-gated via -IncludeShieldedWallet,
    -WalletPath, or CLOAK_SHIELDED_WALLET_DEV=1) cloak-wallet.exe with the Tauri v2 target
    triple suffix (`-x86_64-pc-windows-msvc.exe`).

    Computes and writes SHA-256 digests into `sidecar-checksums.sha256` (and
    `cloak-wallet.sha256` when `cloak-wallet.exe` is staged) so Regents Cloak verifies
    each sidecar fail-closed before spawning it.

.EXAMPLE
    .\windows\scripts\stage-sidecars.ps1
    .\windows\scripts\stage-sidecars.ps1 -LlamaServerPath C:\tools\llama\llama-server.exe -TorPath C:\tools\tor\tor.exe
    .\windows\scripts\stage-sidecars.ps1 -IncludeShieldedWallet
#>
[CmdletBinding()]
param(
    [string]$TargetTriple = "x86_64-pc-windows-msvc",
    [string]$LlamaServerPath = "",
    [string]$TorPath = "",
    [string]$WalletPath = "",
    [switch]$IncludeShieldedWallet,
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$BinDir = Join-Path $RepoRoot "windows\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$StagedHashes = [System.Collections.Generic.List[string]]::new()

function Stage-Binary {
    param(
        [Parameter(Mandatory = $true)][string]$SourcePath,
        [Parameter(Mandatory = $true)][string]$SidecarName,
        [switch]$WriteDedicatedChecksum
    )
    if (-not (Test-Path -LiteralPath $SourcePath)) {
        throw "Sidecar binary not found at: $SourcePath"
    }
    $Item = Get-Item -LiteralPath $SourcePath -Force
    if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing to stage symlink/reparse-point sidecar: $SourcePath"
    }
    $DestName = "$SidecarName-$TargetTriple.exe"
    $DestPath = Join-Path $BinDir $DestName
    Copy-Item -LiteralPath $SourcePath -Destination $DestPath -Force
    $Hash = (Get-FileHash -LiteralPath $DestPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $StagedHashes.Add("$Hash  $DestName")
    if ($WriteDedicatedChecksum) {
        $ChecksumPath = Join-Path $BinDir "$SidecarName.sha256"
        Set-Content -LiteralPath $ChecksumPath -Value "$Hash  $DestName" -Encoding Ascii -NoNewline
        Write-Host "[checksum] $ChecksumPath ($Hash)" -ForegroundColor DarkCyan
    }
    Write-Host "[staged] $DestPath (sha256:$Hash)" -ForegroundColor Green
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

# 5. Dev-gated Shielded Wallet engine (cloak-wallet.exe)
$WalletDevEnv = $env:CLOAK_SHIELDED_WALLET_DEV
$ShouldStageWallet = $IncludeShieldedWallet.IsPresent -or (-not [string]::IsNullOrWhiteSpace($WalletPath)) -or ($WalletDevEnv -eq "1") -or ($WalletDevEnv -eq "true")
if ($ShouldStageWallet) {
    $WalletManifest = Join-Path $RepoRoot "wallet\engine\Cargo.toml"
    if ([string]::IsNullOrWhiteSpace($WalletPath)) {
        if (-not $SkipBuild) {
            if (-not (Test-Path -LiteralPath $WalletManifest)) {
                throw "cloak-wallet Cargo.toml not found at $WalletManifest; pass -WalletPath to stage a prebuilt cloak-wallet.exe."
            }
            Write-Host "Building cloak-wallet (release)..."
            & cargo build --release --manifest-path $WalletManifest --bin cloak-wallet
            if ($LASTEXITCODE -ne 0) { throw "Failed to build cloak-wallet" }
        }
        $WalletPath = Join-Path $RepoRoot "wallet\engine\target\release\cloak-wallet.exe"
    }
    Stage-Binary -SourcePath $WalletPath -SidecarName "cloak-wallet" -WriteDedicatedChecksum
} else {
    Write-Host "[skipped] cloak-wallet (pass -IncludeShieldedWallet or set CLOAK_SHIELDED_WALLET_DEV=1 to stage)" -ForegroundColor DarkYellow
}

# 6. Write consolidated SHA-256 manifest for fail-closed runtime verification
$ManifestPath = Join-Path $BinDir "sidecar-checksums.sha256"
Set-Content -LiteralPath $ManifestPath -Value ($StagedHashes -join "`n") -Encoding Ascii
Write-Host "[manifest] $ManifestPath ($($StagedHashes.Count) entries)" -ForegroundColor Cyan

Write-Host ""
Write-Host "Sidecar staging complete. Build release installer with:" -ForegroundColor Cyan
Write-Host "  pnpm --dir windows tauri build --config src-tauri/tauri.windows.release.conf.json"
if ($ShouldStageWallet) {
    Write-Host "Or build the dev-gated Shielded Wallet bundle with:" -ForegroundColor Cyan
    Write-Host "  pnpm --dir windows tauri build --config src-tauri/tauri.windows.wallet-dev.conf.json"
}
