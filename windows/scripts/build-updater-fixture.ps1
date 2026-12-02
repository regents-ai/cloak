# Run on the Windows packaging host, from windows/, after building the real installers.
param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$output = New-Item -ItemType Directory -Force $OutputDirectory
$version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$bundle = 'src-tauri/target/release/bundle/nsis'
$setup = Get-Item "$bundle/Regents Cloak_${version}_x64-setup.exe"
# NSIS and MSI may stamp different bundle markers into the installed executable.
$extracted = Join-Path $env:RUNNER_TEMP 'cloak-setup-contents'
7z x -y "-o$extracted" $setup.FullName '-ir!regents-cloak.exe' | Out-Null
$exe = @(Get-ChildItem -LiteralPath $extracted -Recurse -Filter regents-cloak.exe -File)
if ($exe.Count -ne 1) { throw 'Cannot identify the application inside the tested setup.' }
@{
    version = $version
    installerSha256 = (Get-FileHash $setup.FullName).Hash.ToLowerInvariant()
    executableSha256 = (Get-FileHash $exe[0].FullName).Hash.ToLowerInvariant()
} | ConvertTo-Json | Set-Content "$output/target.json" -Encoding utf8
$key = Join-Path $env:RUNNER_TEMP 'cloak-updater-qa.key'
try {
    pnpm exec tauri signer generate --ci --write-keys $key *> $null
    pnpm exec tauri signer sign --private-key-path $key --app-version $version $setup.FullName
    Copy-Item "$($setup.FullName).sig" "$output/candidate.sig"
    $config = @{
        version = '0.0.1'
        build = @{ beforeBundleCommand = 'node --version' }
        bundle = @{ resources = @() }
        plugins = @{ updater = @{
            pubkey = (Get-Content "$key.pub" -Raw).Trim()
            endpoints = @('http://127.0.0.1:18747/latest.json')
            dangerousInsecureTransportProtocol = $true
        } }
    }
    $configPath = Join-Path $env:RUNNER_TEMP 'cloak-updater-qa.json'
    $config | ConvertTo-Json -Depth 6 | Set-Content $configPath -Encoding utf8
    pnpm exec tauri build --bundles nsis --config $configPath -- --locked
    Copy-Item "$bundle/Regents Cloak_0.0.1_x64-setup.exe" "$output/bootstrap.exe"
} finally {
    Remove-Item -LiteralPath $key -ErrorAction SilentlyContinue
}
