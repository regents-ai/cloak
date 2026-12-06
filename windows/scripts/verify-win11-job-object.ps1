param(
    [Parameter(Mandatory)][string]$InstalledExecutable,
    [Parameter(Mandatory)][string]$ProofDirectory
)

# Proves Windows kernel JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE reaping:
# starts Cloak (`cloak start --json`) so real `tor.exe` is spawned and attached
# to `ProcessJobObject`, abruptly hard-kills ONLY `regents-cloak.exe` via
# `Stop-Process -Force` (no graceful stop, no process-tree kill), and asserts
# the Windows kernel reaps all helper processes within 5 seconds.
$ErrorActionPreference = 'Stop'
$proof = New-Item -ItemType Directory -Force -Path $ProofDirectory
$cli = Join-Path (Split-Path -Parent $InstalledExecutable) 'cli'
$accountPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + $accountPath

$helperNames = @('tor', 'cloak-sender', 'cloak-near', 'llama-server')
$result = [ordered]@{
    passed = $false
    cloakPidsBeforeKill = @()
    torPidsBeforeKill = @()
    otherHelperPidsBeforeKill = @()
    reapElapsedMs = $null
    survivingHelpers = @()
}

$existingCloak = @(Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue)
if ($existingCloak.Count -gt 0) {
    throw "Cloak is still running before Job Object verification (PIDs: $($existingCloak.Id -join ', '))."
}
$existingHelpers = @(Get-Process -Name $helperNames -ErrorAction SilentlyContinue)
if ($existingHelpers.Count -gt 0) {
    throw "Helper process(es) already running before Job Object verification: $(($existingHelpers | ForEach-Object { "$($_.ProcessName):$($_.Id)" }) -join ', ')."
}

try {
    $startText = [string]::Join("`n", @(& cloak start --json))
    $startExit = $LASTEXITCODE
    Set-Content -LiteralPath (Join-Path $proof 'cloak-start.json') -Value $startText -Encoding UTF8
    $startJson = $startText | ConvertFrom-Json
    if (($startExit -ne 0) -or ($startJson.status.state -ne 'running')) {
        throw "cloak start did not reach Running before Job Object kill test: $startText"
    }

    $cloakProcs = @(Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue)
    if ($cloakProcs.Count -lt 1) {
        throw 'Expected at least one running regents-cloak process after cloak start.'
    }
    $torProcs = @(Get-Process -Name 'tor' -ErrorAction SilentlyContinue)
    if ($torProcs.Count -lt 1) {
        throw 'Expected at least one running tor.exe child process attached to ProcessJobObject after cloak start.'
    }
    $otherHelpers = @(Get-Process -Name 'cloak-sender','cloak-near','llama-server' -ErrorAction SilentlyContinue)

    $cloakPids = @($cloakProcs | ForEach-Object { [int]$_.Id })
    $torPids = @($torProcs | ForEach-Object { [int]$_.Id })
    $result.cloakPidsBeforeKill = $cloakPids
    $result.torPidsBeforeKill = $torPids
    $result.otherHelperPidsBeforeKill = @($otherHelpers | ForEach-Object { "$($_.ProcessName):$($_.Id)" })

    # Abruptly terminate ONLY regents-cloak.exe (no graceful shutdown, no /T tree kill).
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Stop-Process -Id $cloakPids -Force
    Wait-Process -Id $cloakPids -Timeout 10 -ErrorAction SilentlyContinue

    $deadline = (Get-Date).AddSeconds(5)
    $surviving = @()
    do {
        $byName = @(Get-Process -Name $helperNames -ErrorAction SilentlyContinue)
        $byPid = @()
        foreach ($pidValue in $torPids) {
            $p = Get-Process -Id $pidValue -ErrorAction SilentlyContinue
            if ($null -ne $p) { $byPid += $p }
        }
        $surviving = @(($byName + $byPid) | Sort-Object Id -Unique)
        if ($surviving.Count -eq 0) { break }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $deadline)
    $sw.Stop()

    $result.reapElapsedMs = [int]$sw.ElapsedMilliseconds
    $result.survivingHelpers = @($surviving | ForEach-Object { "$($_.ProcessName):$($_.Id)" })

    if ($surviving.Count -gt 0) {
        throw "Windows Job Object did not reap child helper(s) after hard-killing regents-cloak.exe: $($result.survivingHelpers -join ', ')"
    }

    $result.passed = $true
    Write-Host "::notice title=Windows Job Object proven::Hard-killed regents-cloak.exe (PID $($cloakPids -join ',')) and Windows kernel reaped tor.exe (PID $($torPids -join ',')) + all helpers in $($result.reapElapsedMs) ms (0 orphans)."
} catch {
    $result.error = $_.Exception.Message
    throw
} finally {
    # Ensure a clean process table before verify-uninstall.ps1 runs, without masking test failure.
    Get-Process -Name 'regents-cloak' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Get-Process -Name $helperNames -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    $result | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $proof 'job-object-results.json') -Encoding UTF8
}
