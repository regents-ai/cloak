param(
    [Parameter(Mandatory)][string]$InstalledExecutable,
    [Parameter(Mandatory)][string]$ProofDirectory
)

$ErrorActionPreference = 'Stop'
$proof = New-Item -ItemType Directory -Force -Path $ProofDirectory
$binaries = Join-Path (Split-Path -Parent $InstalledExecutable) 'binaries'
$cli = Join-Path (Split-Path -Parent $InstalledExecutable) 'cli'
$cloak = Join-Path $cli 'cloak.exe'

# The installer put the folder holding `cloak.exe` alone on the account's PATH, once, so a new
# terminal runs `cloak` by name and no helper with it. This job's own PATH is from before the install; a new terminal gets the PC's
# Path, then the account's.
$accountPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$onPath = @($accountPath -split ';' | Where-Object { $_ -ieq $cli })
if ($onPath.Count -ne 1) {
    throw "Expected $cli once on the account's PATH, found it $($onPath.Count) times: $accountPath"
}
if (@(Get-ChildItem -LiteralPath $cli -Force).Count -ne 1) { throw "$cli holds more than cloak.exe." }
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + $accountPath
$byName = (Get-Command cloak -CommandType Application | Select-Object -First 1).Source
if ($byName -ine $cloak) { throw "cloak runs $byName, not $cloak." }

# The installer carries every helper, and the Tor it carries runs on this PC.
$helpers = [ordered]@{}
foreach ($name in 'tor.exe', 'cloak-sender.exe', 'cloak-near.exe') {
    $helpers[$name] = (Get-FileHash -LiteralPath (Join-Path $binaries $name)).Hash.ToLowerInvariant()
}
$helpers['cloak.exe'] = (Get-FileHash -LiteralPath $cloak).Hash.ToLowerInvariant()
# Every line is read before the first is taken: cutting the output short leaves no exit code.
$torLines = @(& (Join-Path $binaries 'tor.exe') --version)
if ($LASTEXITCODE -ne 0) { throw "tor.exe --version exited with $LASTEXITCODE." }
$torVersion = [string]$torLines[0]

function Invoke-Cloak([string]$command) {
    $text = [string]::Join("`n", @(& cloak $command --json))
    $exit = $LASTEXITCODE
    Set-Content -LiteralPath (Join-Path $proof "cloak-$command.json") -Value $text -Encoding UTF8
    [pscustomobject]@{ exit = $exit; text = $text; answer = ($text | ConvertFrom-Json) }
}

if (Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue) {
    throw 'Cloak is still open from an earlier step.'
}
try {
    # `cloak start` opens the closed app in the tray, starts Tor, then the Sealed VM, and
    # answers once both run and the Sealed VM's sender has answered.
    $started = Invoke-Cloak 'start'
    if (($started.exit -ne 0) -or ($started.answer.status.state -ne 'running')) {
        throw "cloak start did not reach Running: $($started.text)"
    }
    if (-not $started.answer.status.check.passed) {
        throw "cloak start ran without a passed startup check: $($started.text)"
    }
    $running = Invoke-Cloak 'status'
    if (($running.exit -ne 0) -or ($running.answer.status.state -ne 'running')) {
        throw "Cloak did not stay Running: $($running.text)"
    }
    # Every part is the file this build was made with (plan row 144).
    $doctor = Invoke-Cloak 'doctor'
    $parts = @($doctor.answer.findings)
    $expected = 'PC', 'tor', 'kernel', 'initrd', 'near', 'sender', 'worker'
    if (($doctor.exit -ne 0) -or ($parts | Where-Object { -not $_.passed }) -or
        (Compare-Object @($parts | ForEach-Object name) $expected)) {
        throw "cloak doctor did not pass every part: $($doctor.text)"
    }
    $stopped = Invoke-Cloak 'stop'
    if (($stopped.exit -ne 0) -or ($stopped.answer.status.state -ne 'ready')) {
        throw "cloak stop did not reach Ready: $($stopped.text)"
    }
    [ordered]@{
        helpersSha256 = $helpers
        tor = $torVersion
        cloakByName = $byName
        parts = $parts
        running = $running.answer.status.detail
        stopped = $stopped.answer.status.detail
    } | ConvertTo-Json | Set-Content (Join-Path $proof 'installed-run.json')
} finally {
    # No Cloak was open before `cloak start`, so every one open now is the one it opened.
    Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue | Stop-Process -Force
}
