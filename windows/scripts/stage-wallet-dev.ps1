<#
.SYNOPSIS
    Stages the dev-gated Shielded Wallet sidecar (`cloak-wallet.exe`) and its SHA-256 digest
    into `windows/src-tauri/binaries/` for local `CLOAK_SHIELDED_WALLET_DEV=1` testing.

.DESCRIPTION
    Builds (or copies via `-WalletPath`) `cloak-wallet.exe` with the Tauri v2 target triple suffix
    (`-x86_64-pc-windows-msvc.exe`) and writes `cloak-wallet.sha256` so Regents Cloak verifies
    the sidecar fail-closed before spawning it. Production Windows installers never bundle
    `cloak-wallet.exe`; this helper is strictly for dev-gated Shielded Wallet builds.

.EXAMPLE
    .\windows\scripts\stage-wallet-dev.ps1
    .\windows\scripts\stage-wallet-dev.ps1 -WalletPath C:\path\to\cloak-wallet.exe
#>
[CmdletBinding()]
param(
    [string]$TargetTriple = "x86_64-pc-windows-msvc",
    [string]$WalletPath = "",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$BinDir = Join-Path $RepoRoot "windows\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$WalletManifest = Join-Path $RepoRoot "wallet\engine\Cargo.toml"
if ([string]::IsNullOrWhiteSpace($WalletPath)) {
    if (-not $SkipBuild) {
        if (-not (Test-Path -LiteralPath $WalletManifest)) {
            throw "cloak-wallet Cargo.toml not found at $WalletManifest; pass -WalletPath to stage a prebuilt cloak-wallet.exe."
        }
        Write-Host "Building cloak-wallet (release)..." -ForegroundColor Cyan
        & cargo build --release --manifest-path $WalletManifest --bin cloak-wallet
        if ($LASTEXITCODE -ne 0) { throw "Failed to build cloak-wallet" }
    }
    $WalletPath = Join-Path $RepoRoot "wallet\engine\target\release\cloak-wallet.exe"
}

if (-not (Test-Path -LiteralPath $WalletPath)) {
    throw "cloak-wallet binary not found at: $WalletPath"
}
$Item = Get-Item -LiteralPath $WalletPath -Force
if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "Refusing to stage symlink/reparse-point sidecar: $WalletPath"
}

$DestName = "cloak-wallet-$TargetTriple.exe"
$DestPath = Join-Path $BinDir $DestName
Copy-Item -LiteralPath $WalletPath -Destination $DestPath -Force
$Hash = (Get-FileHash -LiteralPath $DestPath -Algorithm SHA256).Hash.ToLowerInvariant()
$ChecksumPath = Join-Path $BinDir "cloak-wallet.sha256"
Set-Content -LiteralPath $ChecksumPath -Value "$Hash  $DestName" -Encoding Ascii -NoNewline

Write-Host "[staged] $DestPath (sha256:$Hash)" -ForegroundColor Green
Write-Host "[checksum] $ChecksumPath" -ForegroundColor DarkCyan
Write-Host ""
Write-Host "Build the dev-gated Shielded Wallet bundle with:" -ForegroundColor Cyan
Write-Host "  pnpm --dir windows tauri build --config src-tauri/tauri.windows.conf.json --config src-tauri/tauri.windows.wallet-dev.conf.json"
