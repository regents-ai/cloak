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
# A connected app of this check's own, kept as the window keeps one it adds (`create_app`): its
# key's SHA-256 alone, and its requests sent to Boundless, whose model list comes through the
# Sealed VM's sender whatever the Tor switch says. The earlier step's run made the folder.
$appKey = 'cloak-' + [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
$app = [ordered]@{
    id = [guid]::NewGuid().ToString()
    name = 'Installed check'
    addedAt = [DateTime]::UtcNow.ToString('o')
    keySha256Hex = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($appKey))).ToLowerInvariant()
    policy = [ordered]@{ route = 'tempo'; isPaused = $false }
}
ConvertTo-Json -InputObject @($app) -Depth 3 |
    Set-Content -LiteralPath (Join-Path $env:LOCALAPPDATA 'Regents\Cloak\connected-apps.json') -Encoding utf8NoBOM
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
    # One request the product already makes, from inside the Sealed VM (plan row 141): the
    # app's Boundless model list goes to the Sealed VM's sender on port 8020, out through the
    # guest's Tor port and tor on this PC, and back. It is free and needs no wallet. Only the
    # count of models is kept.
    $door = [regex]::Match($running.answer.status.detail, 'Cloak Incognito: listening on (127\.0\.0\.1:\d+)')
    if (-not $door.Success) { throw "Cloak Incognito was not open to connected apps while Cloak ran: $($running.text)" }
    $torExit = [ordered]@{}
    try {
        $answer = Invoke-WebRequest -Uri "http://$($door.Groups[1].Value)/v1/models" -NoProxy -SkipHttpErrorCheck -TimeoutSec 240 `
            -Headers @{ Authorization = "Bearer $appKey" }
        $torExit.door = if ($answer.StatusCode -eq 200) { 'HTTP 200' } else {
            "HTTP $($answer.StatusCode) $(($answer.Content | ConvertFrom-Json).error.code)"
        }
    } catch {
        $answer = $null
        $torExit.door = "no answer: $($_.Exception.Message)"
    }
    if ($answer.StatusCode -eq 200) {
        $torExit.outcome = 'proven'
        $torExit.models = @(($answer.Content | ConvertFrom-Json).data).Count
    } elseif ($torExit.door -match '^HTTP 50[23] (tor_down|tor_exit_blocked|sender_failed)$') {
        # Tor, this PC's network or Boundless may have stopped it: the same request through the
        # same tor, from this PC rather than the Sealed VM, says which. Windows' own check of the
        # certificate's revocation would go around Tor, so it is left out.
        $socks = @(Get-NetTCPConnection -State Listen -OwningProcess (Get-Process -Name tor).Id)[0]
        $status = & "$env:SystemRoot\System32\curl.exe" --silent --output NUL --write-out '%{http_code}' --max-time 120 `
            --ssl-no-revoke --socks5-hostname "$($socks.LocalAddress):$($socks.LocalPort)" 'https://api.inference.boundless.network/mpp/v1/models'
        $curl = $LASTEXITCODE
        $torExit.thisPcTor = "curl exit $curl, HTTP $status"
        $torExit.outcome = if (($curl -eq 0) -and ($status -eq '200')) { 'failed in Cloak' } else { 'not proven on this machine' }
    } else {
        $torExit.outcome = 'failed in Cloak'
    }
    $torExit | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $proof 'tor-exit.json') -Encoding UTF8
    switch ($torExit.outcome) {
        'proven' {
            Write-Host "::notice title=Tor exit proven::Boundless's model list came back from inside the Sealed VM through Tor: $($torExit.models) models."
        }
        'not proven on this machine' {
            Write-Host "::warning title=Tor exit NOT PROVEN on this machine::Tor on this PC could not get Boundless's model list either ($($torExit.thisPcTor)), so this machine's network or Boundless stopped it, not Cloak. The door answered $($torExit.door)."
        }
        default {
            $thisPc = if ($torExit.thisPcTor) { ", while Tor on this PC got it ($($torExit.thisPcTor))" } else { '' }
            throw "Cloak's own way out failed: the door answered $($torExit.door) for Boundless's model list from inside the Sealed VM$thisPc."
        }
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
