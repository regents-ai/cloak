param(
    [Parameter(Mandatory)][string]$Installation,
    [Parameter(Mandatory)][string]$ProofDirectory
)

# Uninstalls the Cloak `verify-clean-install.ps1` installed and checks that its PATH entry
# went with it and the rest of the account's Path is as it was (plan row 120).
$ErrorActionPreference = 'Stop'
$proof = New-Item -ItemType Directory -Force -Path $ProofDirectory
$install = Get-Content -LiteralPath $Installation -Raw | ConvertFrom-Json
$binaries = Join-Path (Split-Path -Parent $install.installedExecutable) 'binaries'

function Get-AccountPath { [string][Environment]::GetEnvironmentVariable('Path', 'User') }
function Get-CloakEntries { @((Get-AccountPath) -split ';' | Where-Object { $_ -ieq $binaries }) }

$before = Get-AccountPath
if ((Get-CloakEntries).Count -ne 1) { throw "Expected $binaries once on the account's PATH: $before" }
if (Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue) {
    throw 'Cloak is still open from an earlier step.'
}

if ($install.uninstall -match '^MsiExec\.exe\s+/[IX](\{[0-9A-Fa-f-]+\})$') {
    $run = Start-Process msiexec.exe -ArgumentList "/x $($Matches[1]) /qn /norestart" -Wait -PassThru
} else {
    $run = Start-Process $install.uninstall.Trim('"') -ArgumentList '/S' -Wait -PassThru
}
if ($run.ExitCode -ne 0) { throw "Cloak's uninstaller exited with $($run.ExitCode)." }

# The setup's uninstaller finishes from a copy of itself, so its end is seen here.
$deadline = (Get-Date).AddMinutes(2)
while (((Test-Path -LiteralPath $install.registration) -or (Get-CloakEntries)) -and ((Get-Date) -lt $deadline)) {
    Start-Sleep -Seconds 1
}
if (Test-Path -LiteralPath $install.registration) { throw 'Cloak is still installed.' }
$after = Get-AccountPath
if (Get-CloakEntries) { throw "Cloak is still on the account's PATH: $after" }
$rest = @($before -split ';' | Where-Object { $_ -ine $binaries }) -join ';'
if ($after -ne $rest) { throw "The rest of the account's Path changed. Before: $before After: $after" }

[ordered]@{
    pathBefore = $before
    pathAfter = $after
} | ConvertTo-Json | Set-Content (Join-Path $proof 'uninstall.json')
