<#
.SYNOPSIS
Builds, stages, pins (SHA-256 manifest.json), probes, and optionally packages (NSIS)
a channel-isolated Windows GPUI desktop build (`dev` or `prod`).

.EXAMPLE
.\desktop\scripts\build_windows_dev.ps1 -Channel dev -NoInstall
.\desktop\scripts\build_windows_dev.ps1 -Channel dev -PackageNsis
#>
[CmdletBinding()]
param(
    [ValidateSet("dev", "prod")]
    [string]$Channel = "dev",

    [ValidateSet("release", "debug")]
    [string]$Profile = "release",

    [switch]$NoInstall,
    [switch]$NoHelpers,
    [switch]$SkipLlama,
    [switch]$WithWallet,
    [switch]$NoWallet,
    [switch]$PackageNsis,

    [string]$DevLabel = "",
    [string]$OutputDir = "",
    [string]$TorDir = "",
    [string]$RuntimePacksManifest = ""
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Root = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path

if ($DevLabel -ne "") {
    $DevLabel = $DevLabel.Trim().ToUpperInvariant()
    if ($DevLabel -notmatch '^[A-Z]$') {
        throw "DevLabel must be a single uppercase letter A-Z (got '$DevLabel')."
    }
    if ($Channel -eq "prod") {
        throw "DevLabel '$DevLabel' cannot be combined with -Channel prod."
    }
}

$IconSrc = Join-Path $Root "desktop\packaging\assets\icons\icon.ico"
$ManifestTemplate = Join-Path $Root "desktop\packaging\windows\cloak-desktop.manifest"
$NsisTemplate = Join-Path $Root "desktop\packaging\windows\cloak-gpui-installer.nsi.template"

foreach ($req in @($IconSrc, $ManifestTemplate, $NsisTemplate)) {
    if (-not (Test-Path -LiteralPath $req)) {
        throw "Missing required Windows packaging asset: $req"
    }
}

$ShortVersion = if ($Channel -eq "dev") { "0.12.0-dev" } else { "0.12.0-beta.2" }
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "desktop\target" }
$ProfileArgs = if ($Profile -eq "release") { @("--release") } else { @() }
$DesktopToolchain = "1.100.1"
$ToolchainToml = Join-Path $Root "desktop\rust-toolchain.toml"
if (Test-Path -LiteralPath $ToolchainToml) {
    $m = Select-String -LiteralPath $ToolchainToml -Pattern 'channel\s*=\s*"([^"]+)"' | Select-Object -First 1
    if ($m) { $DesktopToolchain = $m.Matches[0].Groups[1].Value }
}

function Get-SourceSnapshot {
    try {
        $commit = (git -C $Root rev-parse --verify HEAD).Trim()
        $tree = (git -C $Root rev-parse --verify "$commit^{tree}").Trim()
        $status = git -C $Root status --porcelain=v1 -unormal
        $state = if ([string]::IsNullOrWhiteSpace(($status -join ""))) { "clean" } else { "dirty" }
        return @{ Commit = $commit; Tree = $tree; State = $state }
    } catch {
        return @{ Commit = "unknown"; Tree = "unknown"; State = "unknown" }
    }
}

$SourceBefore = Get-SourceSnapshot
$BuildNumber = try { (git -C $Root rev-list --count $SourceBefore.Commit).Trim() } catch { "1" }

Write-Host "==> Building cloak-desktop.exe ($Profile, channel=$Channel)"
$PreviousAppVersion = $env:CLOAK_APP_VERSION
Push-Location (Join-Path $Root "desktop")
try {
    $env:CLOAK_APP_VERSION = $ShortVersion
    $env:CARGO_TARGET_DIR = $TargetDir
    & cargo build --locked @ProfileArgs -p cloak-desktop --bin cloak-desktop
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
} finally {
    $env:CLOAK_APP_VERSION = $PreviousAppVersion
    Pop-Location
}

$BinDir = Join-Path $TargetDir $Profile
$DesktopExe = Join-Path $BinDir "cloak-desktop.exe"
if (-not (Test-Path -LiteralPath $DesktopExe)) {
    throw "Expected cloak-desktop.exe at '$DesktopExe'"
}

$StageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("cloak-gpui-win-stage-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
$StageDir = Join-Path $StageRoot "windows-x64"
$StageBins = Join-Path $StageDir "binaries"
New-Item -ItemType Directory -Force -Path $StageBins | Out-Null

try {
    Copy-Item -LiteralPath $DesktopExe -Destination (Join-Path $StageDir "cloak-desktop.exe")
    Copy-Item -LiteralPath $IconSrc -Destination (Join-Path $StageDir "icon.ico")
    Copy-Item -LiteralPath $ManifestTemplate -Destination (Join-Path $StageDir "cloak-desktop.exe.manifest")

    $TorStatus = "skipped (-NoHelpers)"
    $NanocodeLicDir = Join-Path $Root "agent-worker\THIRD_PARTY_LICENSES\nanocode"
    if (Test-Path -LiteralPath $NanocodeLicDir) {
        $StageLic = Join-Path $StageDir "Nanocode-Licenses"
        New-Item -ItemType Directory -Force -Path $StageLic | Out-Null
        foreach ($lic in @("LICENSE-APACHE", "LICENSE-MIT")) {
            $srcLic = Join-Path $NanocodeLicDir $lic
            if (Test-Path -LiteralPath $srcLic) {
                Copy-Item -LiteralPath $srcLic -Destination (Join-Path $StageLic $lic)
            }
        }
    }

    $StagedLlamaServer = $false
    $BundleLlama = (-not $SkipLlama) -and ($env:CLOAK_SKIP_LLAMA_SERVER -ne "1")
    if (-not $NoHelpers) {
        Write-Host "==> Building cloak.exe, cloak-share-worker.exe, cloak-agent.exe, cloak-near.exe & cloak-sender.exe ($Profile)"
        Push-Location (Join-Path $Root "core")
        try {
            & cargo build --locked @ProfileArgs -p cloak-cli --bin cloak -p cloak-model-share --bin cloak-share-worker
            if ($LASTEXITCODE) { exit $LASTEXITCODE }
        } finally { Pop-Location }

        Push-Location (Join-Path $Root "agent-worker")
        try {
            & cargo build --locked @ProfileArgs --bin cloak-agent
            if ($LASTEXITCODE) { exit $LASTEXITCODE }
        } finally { Pop-Location }

        if ($env:CLOAK_NEAR_BIN -and (Test-Path -LiteralPath $env:CLOAK_NEAR_BIN)) {
            Copy-Item -LiteralPath $env:CLOAK_NEAR_BIN -Destination (Join-Path $StageBins "cloak-near.exe")
        } else {
            Push-Location (Join-Path $Root "guest\near")
            try {
                & cargo "+$DesktopToolchain" build --locked @ProfileArgs --bin cloak-near
                if ($LASTEXITCODE) { exit $LASTEXITCODE }
            } finally { Pop-Location }
            Copy-Item -LiteralPath (Join-Path $BinDir "cloak-near.exe") -Destination (Join-Path $StageBins "cloak-near.exe")
        }

        if ($env:CLOAK_SENDER_BIN -and (Test-Path -LiteralPath $env:CLOAK_SENDER_BIN)) {
            Copy-Item -LiteralPath $env:CLOAK_SENDER_BIN -Destination (Join-Path $StageBins "cloak-sender.exe")
        } else {
            Push-Location (Join-Path $Root "guest\sender")
            try {
                & cargo "+$DesktopToolchain" build --locked @ProfileArgs --bin cloak-sender
                if ($LASTEXITCODE) { exit $LASTEXITCODE }
            } finally { Pop-Location }
            Copy-Item -LiteralPath (Join-Path $BinDir "cloak-sender.exe") -Destination (Join-Path $StageBins "cloak-sender.exe")
        }

        Copy-Item -LiteralPath (Join-Path $BinDir "cloak.exe") -Destination (Join-Path $StageBins "cloak.exe")
        Copy-Item -LiteralPath (Join-Path $BinDir "cloak-share-worker.exe") -Destination (Join-Path $StageBins "cloak-share-worker.exe")
        Copy-Item -LiteralPath (Join-Path $BinDir "cloak-agent.exe") -Destination (Join-Path $StageBins "cloak-agent.exe")

        $TorStatus = "skipped (local tor.exe not found)"
        $TorDirs = @(
            $TorDir
            $env:CLOAK_TOR_DIR
            (Join-Path $Root "desktop\packaging\assets\tor")
            (Join-Path $Root "host\.build\tor")
        )
        foreach ($CandidateTorDir in $TorDirs) {
            if ([string]::IsNullOrWhiteSpace($CandidateTorDir)) { continue }
            $CandidateTorDir = $CandidateTorDir.Trim()
            $TorSrc = Join-Path $CandidateTorDir "tor.exe"
            if (-not (Test-Path -LiteralPath $TorSrc -PathType Leaf)) {
                $TorSrc = Join-Path $CandidateTorDir "tor-x86_64-pc-windows-msvc.exe"
            }
            if (-not (Test-Path -LiteralPath $TorSrc -PathType Leaf)) { continue }

            Copy-Item -LiteralPath $TorSrc -Destination (Join-Path $StageBins "tor.exe")
            foreach ($pattern in "libevent*.dll", "libssl*.dll", "libcrypto*.dll", "zlib1.dll", "libgcc_s_*.dll", "libwinpthread-*.dll") {
                Get-ChildItem -LiteralPath $CandidateTorDir -File -Filter $pattern -ErrorAction SilentlyContinue | ForEach-Object {
                    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $StageBins $_.Name)
                }
            }
            $StageTor = Join-Path $StageDir "tor"
            New-Item -ItemType Directory -Force -Path $StageTor | Out-Null
            Copy-Item -LiteralPath $TorSrc -Destination (Join-Path $StageTor "tor.exe")
            Get-ChildItem -LiteralPath $CandidateTorDir -Filter "*.dll" -File -ErrorAction SilentlyContinue | ForEach-Object {
                Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $StageTor $_.Name)
            }
            $TorStatus = "staged from $TorSrc -> binaries\tor.exe, tor\tor.exe"
            break
        }

        if ($BundleLlama) {
            $StageLlamaDir = Join-Path $StageDir "llama-runtime"
            if ($env:CLOAK_LLAMA_SERVER_DIR -and (Test-Path -LiteralPath (Join-Path $env:CLOAK_LLAMA_SERVER_DIR "llama-server.exe"))) {
                Write-Host "==> Staging llama-server.exe from CLOAK_LLAMA_SERVER_DIR -> llama-runtime\"
                New-Item -ItemType Directory -Force -Path $StageLlamaDir | Out-Null
                Copy-Item -Path (Join-Path $env:CLOAK_LLAMA_SERVER_DIR "*") -Destination $StageLlamaDir -Recurse -Force
                $StagedLlamaServer = $true
            } else {
                $StageLlamaScript = @(
                    (Join-Path $Root "scripts\windows\stage-llama.py"),
                    (Join-Path $Root "windows\scripts\stage-llama.py")
                ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
                if ($StageLlamaScript) {
                    Write-Host "==> Staging pinned llama-server.exe b13595 (Vulkan + CPU + CRT) -> llama-runtime\"
                    & python $StageLlamaScript $StageLlamaDir
                    if ($LASTEXITCODE) { exit $LASTEXITCODE }
                    $StagedLlamaServer = Test-Path -LiteralPath (Join-Path $StageLlamaDir "llama-server.exe")
                }
            }
        }

        if ($env:CLOAK_HANDOFF_BIN -and (Test-Path -LiteralPath $env:CLOAK_HANDOFF_BIN)) {
            Copy-Item -LiteralPath $env:CLOAK_HANDOFF_BIN -Destination (Join-Path $StageBins "cloak-handoff.exe")
        } elseif ((Get-Command go -ErrorAction SilentlyContinue) -and (Test-Path -LiteralPath (Join-Path $Root "handoff\go.mod"))) {
            Write-Host "==> Building cloak-handoff.exe (Go static sidecar)"
            Push-Location (Join-Path $Root "handoff")
            try {
                $env:CGO_ENABLED = "0"
                $env:GOOS = "windows"
                $env:GOARCH = "amd64"
                & go build -trimpath -ldflags="-s -w" -o (Join-Path $StageBins "cloak-handoff.exe") .
                if ($LASTEXITCODE) { exit $LASTEXITCODE }
            } finally { Pop-Location }
        }

        if ($env:CLOAK_WEB_TOOLS_DIR -and
            (Test-Path -LiteralPath (Join-Path $env:CLOAK_WEB_TOOLS_DIR "cloak-web.exe")) -and
            (Test-Path -LiteralPath (Join-Path $env:CLOAK_WEB_TOOLS_DIR "firecrawl-local.exe"))) {
            $StageWeb = Join-Path $StageDir "web-tools"
            New-Item -ItemType Directory -Force -Path $StageWeb | Out-Null
            Copy-Item -LiteralPath (Join-Path $env:CLOAK_WEB_TOOLS_DIR "cloak-web.exe") -Destination (Join-Path $StageWeb "cloak-web.exe")
            Copy-Item -LiteralPath (Join-Path $env:CLOAK_WEB_TOOLS_DIR "firecrawl-local.exe") -Destination (Join-Path $StageWeb "firecrawl-local.exe")
        }

        $BundleWallet = $false
        $WalletRequired = $false
        if ($NoWallet) {
            $BundleWallet = $false
        } elseif (-not $WithWallet -and $env:CLOAK_SKIP_WALLET -eq "1") {
            $BundleWallet = $false
        } elseif ($env:CLOAK_WALLET_BIN -or $WithWallet) {
            $BundleWallet = $true
            $WalletRequired = $true
        } elseif ($Profile -eq "release") {
            $BundleWallet = $true
        }

        if ($BundleWallet) {
            if ($env:CLOAK_WALLET_BIN) {
                if (-not (Test-Path -LiteralPath $env:CLOAK_WALLET_BIN)) {
                    throw "CLOAK_WALLET_BIN points to missing file '$($env:CLOAK_WALLET_BIN)'."
                }
                Copy-Item -LiteralPath $env:CLOAK_WALLET_BIN -Destination (Join-Path $StageBins "cloak-wallet.exe")
            } elseif (Test-Path -LiteralPath (Join-Path $Root "wallet\Cargo.toml")) {
                $WalletTargetDir = if ($env:CLOAK_WALLET_TARGET_DIR) { $env:CLOAK_WALLET_TARGET_DIR } else { "${TargetDir}-wallet" }
                Write-Host "==> Building cloak-wallet.exe ($Profile)"
                $PrevTarget = $env:CARGO_TARGET_DIR
                Push-Location (Join-Path $Root "wallet")
                try {
                    $env:CARGO_TARGET_DIR = $WalletTargetDir
                    & cargo build --locked @ProfileArgs --bin cloak-wallet
                    $WalletExit = $LASTEXITCODE
                } finally {
                    $env:CARGO_TARGET_DIR = $PrevTarget
                    Pop-Location
                }
                $BuiltWallet = Join-Path (Join-Path $WalletTargetDir $Profile) "cloak-wallet.exe"
                if ($WalletExit -eq 0 -and (Test-Path -LiteralPath $BuiltWallet)) {
                    Copy-Item -LiteralPath $BuiltWallet -Destination (Join-Path $StageBins "cloak-wallet.exe")
                } elseif ($WalletRequired) {
                    throw "Required cloak-wallet.exe build failed (exit $WalletExit)."
                } else {
                    Write-Warning "Optional cloak-wallet.exe build failed; continuing without bundled wallet sidecar."
                }
            }
        }
    }

    Write-Host "    tor : $TorStatus"
    $SourceAfter = Get-SourceSnapshot
    $SourceVerified = ($SourceBefore.State -eq "clean") -and
        ($SourceBefore.Commit -eq $SourceAfter.Commit) -and
        ($SourceBefore.Tree -eq $SourceAfter.Tree) -and
        ($SourceBefore.State -eq $SourceAfter.State)

    # Pin every staged helper binary by SHA-256 in manifest.json.
    $PinCandidates = @(
        "binaries\cloak.exe",
        "binaries\cloak-agent.exe",
        "binaries\cloak-share-worker.exe",
        "binaries\tor.exe",
        "binaries\cloak-near.exe",
        "binaries\cloak-sender.exe",
        "binaries\cloak-handoff.exe",
        "binaries\cloak-dictate.exe",
        "binaries\cloak-wallet.exe",
        "web-tools\cloak-web.exe",
        "web-tools\firecrawl-local.exe",
        "llama-runtime\llama-server.exe",
        "tor\tor.exe"
    )
    $LlamaStage = Join-Path $StageDir "llama-runtime"
    if (Test-Path -LiteralPath $LlamaStage) {
        foreach ($dll in (Get-ChildItem -LiteralPath $LlamaStage -Recurse -File -Filter "*.dll" | Sort-Object FullName)) {
            $relDll = $dll.FullName.Substring($StageDir.Length + 1)
            $PinCandidates += $relDll
        }
    }
    $Pins = @()
    $SeenParts = @{}
    foreach ($rel in $PinCandidates) {
        $full = Join-Path $StageDir $rel
        if (Test-Path -LiteralPath $full) {
            $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $full).Hash.ToLowerInvariant()
            $part = ([System.IO.Path]::GetFileNameWithoutExtension($full)).Replace("-", "_")
            $Pins += [ordered]@{
                part = $part
                path = $rel.Replace("\", "/")
                sha256 = $hash
            }
            $SeenParts[$part] = $true
        }
    }

    $RuntimePacks = @()
    $EffectivePacksManifest = if ($RuntimePacksManifest -ne "") {
        $RuntimePacksManifest
    } elseif ($env:CLOAK_RUNTIME_PACKS_MANIFEST) {
        $env:CLOAK_RUNTIME_PACKS_MANIFEST
    } else {
        $DefaultWinPacks = Join-Path $Root "desktop\packaging\runtime-packs-windows.json"
        if (Test-Path -LiteralPath $DefaultWinPacks) { $DefaultWinPacks } else { "" }
    }
    if ($EffectivePacksManifest -ne "") {
        if (-not (Test-Path -LiteralPath $EffectivePacksManifest)) {
            throw "Missing RuntimePacksManifest file: $EffectivePacksManifest"
        }
        $PmDoc = Get-Content -LiteralPath $EffectivePacksManifest -Raw | ConvertFrom-Json
        if ($PmDoc.pins) {
            foreach ($ep in $PmDoc.pins) {
                if ($ep.part -and -not $SeenParts.ContainsKey($ep.part)) {
                    $Pins += [ordered]@{ part = $ep.part; path = $ep.path; sha256 = $ep.sha256 }
                    $SeenParts[$ep.part] = $true
                }
            }
        }
        $PacksList = if ($PmDoc.runtimePacks) { $PmDoc.runtimePacks } elseif ($PmDoc.runtime_packs) { $PmDoc.runtime_packs } else { @() }
        foreach ($rp in $PacksList) { $RuntimePacks += $rp }
    }

    $ManifestObj = [ordered]@{
        channel = $Channel
        release = $ShortVersion
        build = $BuildNumber
        targetOs = "windows"
        targetArch = "x86_64"
        buildIdentity = [ordered]@{
            commit = $SourceBefore.Commit
            tree = $SourceBefore.Tree
            sourceState = $SourceBefore.State
            sourceVerified = $SourceVerified
            profile = $Profile
            version = $ShortVersion
            build = $BuildNumber
        }
        pins = $Pins
        runtimePacks = $RuntimePacks
    }
    if ($DevLabel) { $ManifestObj["devLabel"] = $DevLabel }
    $ManifestPath = Join-Path $StageDir "manifest.json"
    # Windows PowerShell 5.1 adds a BOM with Set-Content -Encoding utf8.
    $ManifestJson = ($ManifestObj | ConvertTo-Json -Depth 6) + "`n"
    [System.IO.File]::WriteAllText($ManifestPath, $ManifestJson, [System.Text.UTF8Encoding]::new($false))

    Write-Host "==> Probing staged Windows bundle"
    Remove-Item Env:CLOAK_HANDOFF_BIN -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_WEB_HELPER_BIN -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_NEAR_BIN -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_SENDER_BIN -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_WALLET_BIN -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_CHANNEL -ErrorAction SilentlyContinue
    Remove-Item Env:CLOAK_DEV_LABEL -ErrorAction SilentlyContinue
    $ProbeJson = & (Join-Path $StageDir "cloak-desktop.exe") --bundle-probe-json -
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Write-Output $ProbeJson

    $ProbeArgs = @("scripts/gpui/check_bundle_probe.py", "--platform", "windows", "--channel", $Channel)
    if (-not $NoHelpers) {
        $ProbeArgs += @(
            "--require-verified-helper", "cloak-agent",
            "--require-verified-helper", "cloak-share-worker",
            "--require-verified-helper", "cloak-near",
            "--require-verified-helper", "cloak-sender"
        )
        if (Test-Path -LiteralPath (Join-Path $StageBins "cloak-handoff.exe")) {
            $ProbeArgs += @("--require-verified-helper", "cloak-handoff")
        }
        if ($StagedLlamaServer) {
            $ProbeArgs += @("--require-verified-helper", "llama-server")
        }
    }
    Push-Location $Root
    try {
        $ProbeJson | & python @ProbeArgs
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    } finally { Pop-Location }

    if ($PackageNsis) {
        $Makensis = Get-Command makensis -ErrorAction SilentlyContinue
        if (-not $Makensis) {
            throw "-PackageNsis requested, but 'makensis' was not found on PATH."
        }
        Write-Host "==> Packaging NSIS installer ($Channel, $ShortVersion)"
        $NsisArgs = @("/DCLOAK_CHANNEL=$Channel", "/DCLOAK_VERSION=$ShortVersion", "/DCLOAK_STAGE_DIR=$StageDir")
        if ($Channel -eq "dev") {
            $Suffix = ""
            if ($DevLabel) {
                $Suffix = "-$DevLabel"
                $NsisArgs += @("/DCLOAK_DEV_LABEL=$DevLabel", "/DCLOAK_DEV_LOWER=$($DevLabel.ToLowerInvariant())")
            }
            $Setup = Join-Path $TargetDir "RegentsCloak-GPUI-Dev$Suffix-$ShortVersion-x64-setup.exe"
            $NsisArgs += "/DCLOAK_OUT_FILE=$Setup"
        }
        & $Makensis.Source @NsisArgs $NsisTemplate
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    }

    if (-not $NoInstall) {
        $DefaultDir = if ($Channel -eq "dev") {
            $suffix = if ($DevLabel -ne "") { " $DevLabel" } else { "" }
            Join-Path $env:LOCALAPPDATA "Programs\Regents Cloak Dev$suffix"
        } else {
            Join-Path $env:LOCALAPPDATA "Programs\Regents Cloak"
        }
        $InstallDir = if ($OutputDir -ne "") { $OutputDir } else { $DefaultDir }
        if ($Channel -eq "dev" -and $InstallDir -eq (Join-Path $env:LOCALAPPDATA "Programs\Regents Cloak")) {
            throw "Refusing to overwrite production install directory during dev build."
        }
        Write-Host "==> Installing staged Windows build to $InstallDir"
        if (Test-Path -LiteralPath $InstallDir) {
            Remove-Item -LiteralPath $InstallDir -Recurse -Force
        }
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $InstallDir) | Out-Null
        Copy-Item -LiteralPath $StageDir -Destination $InstallDir -Recurse -Force
        Write-Host "==> Installed and verified: $InstallDir (channel=$Channel)"
    } else {
        Write-Host "==> Verified staged Windows build (-NoInstall, channel=$Channel)"
    }
} finally {
    if (Test-Path -LiteralPath $StageRoot) {
        Remove-Item -LiteralPath $StageRoot -Recurse -Force
    }
}
