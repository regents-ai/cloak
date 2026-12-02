param([string]$Installer, [string]$Sha256, [switch]$AsFriend)

$ErrorActionPreference = 'Stop'
$work = 'C:\CloakBetaTest'
$proof = Join-Path $work 'proof'

if (!$AsFriend) {
    if ((Get-FileHash $Installer).Hash -ne $Sha256) { throw 'Installer checksum differs from the requested candidate.' }
    $os = Get-CimInstance Win32_OperatingSystem
    if ($os.ProductType -ne 1 -or [int]$os.BuildNumber -lt 22000) { throw "Expected Windows 11 desktop. Found $($os.Caption)." }
    New-Item -ItemType Directory $proof -Force | Out-Null
    Copy-Item $Installer "$work\setup.exe"
    Copy-Item $PSCommandPath "$work\check.ps1"
    Copy-Item "$PSScriptRoot\verify-win11-reader.cjs" $work
    Copy-Item (Get-Command node.exe).Source "$work\node.exe"
    npm install --prefix $work --ignore-scripts --no-audit --no-fund playwright-core@1.58.2
    if ($LASTEXITCODE) { throw 'Could not stage the browser test driver.' }
    $password = [guid]::NewGuid().ToString() + 'aB!7'
    $friend = New-LocalUser CloakFriend -Password (ConvertTo-SecureString $password -AsPlainText -Force)
    $users = Get-LocalGroup -SID S-1-5-32-545
    if ($friend.SID -notin (Get-LocalGroupMember $users).SID) { Add-LocalGroupMember $users $friend }
    icacls $work /grant "$($friend.Name):(OI)(CI)RX" | Out-Null
    icacls $proof /grant "$($friend.Name):(OI)(CI)M" | Out-Null
    $task = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\cmd.exe" -Argument '/d /c powershell.exe -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File C:\CloakBetaTest\check.ps1 -AsFriend >C:\CloakBetaTest\proof\account.log 2>&1'  -WorkingDirectory $work
    Register-ScheduledTask -TaskName CloakFriendTest -User $friend.Name -Password $password -RunLevel Limited -Action $task | Out-Null
    wevtutil sl Microsoft-Windows-TaskScheduler/Operational /e:true
    $started = Get-Date
    Start-ScheduledTask CloakFriendTest
    $until = (Get-Date).AddMinutes(12)
    do {
        Start-Sleep 2
        $state = (Get-ScheduledTask CloakFriendTest).State
        $taskResult = (Get-ScheduledTaskInfo CloakFriendTest).LastTaskResult
        if ($taskResult -eq 0x41303 -and (Get-Date) -gt $started.AddSeconds(55)) {
            Get-WinEvent -FilterHashtable @{LogName='Microsoft-Windows-TaskScheduler/Operational'; StartTime=$started} -ErrorAction SilentlyContinue |
                Where-Object Message -Like '*CloakFriendTest*' | Select-Object Id,Message | Format-List
            throw 'Task Scheduler did not launch the standard account.'
        }
    } while (($state -in 'Running','Queued' -or $taskResult -eq 0x41303) -and (Get-Date) -lt $until)
    if (Test-Path "$proof\result.json") { Get-Content -Raw "$proof\result.json" }
    if ($state -eq 'Running') { Stop-ScheduledTask CloakFriendTest; throw 'The standard account did not finish in time.' }
    $taskInfo = Get-ScheduledTaskInfo CloakFriendTest
    "Scheduled task exit {0:X}" -f $taskInfo.LastTaskResult
    if (Test-Path "$proof\account.log") { Get-Content "$proof\account.log" -Tail 16 }
    if ($taskInfo.LastTaskResult -ne 0 -or !(Test-Path "$proof\result.json")) { throw 'The standard-account check failed.' }
    return
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$adminGroup = 'S-1-5-32-544'
$os = Get-CimInstance Win32_OperatingSystem
$sig = Get-AuthenticodeSignature "$work\setup.exe"
$r = [ordered]@{
    result = 'failed'; windows = $os.Caption; build = $os.BuildNumber
    nativeArchitecture = $env:PROCESSOR_ARCHITECTURE; account = $env:USERNAME
    administratorGroupPresent = ($adminGroup -in $identity.Groups.Value)
    hypervAdministratorsGroupPresent = ('S-1-5-32-578' -in $identity.Groups.Value)
    signature = [string]$sig.Status; publisher = $sig.SignerCertificate.Subject
    timestampIssuer = $sig.TimeStamperCertificate.Subject
    installerSha256 = (Get-FileHash "$work\setup.exe").Hash.ToLowerInvariant()
}
try {
    if ($env:USERNAME -ne 'CloakFriend' -or $r.administratorGroupPresent -or $r.hypervAdministratorsGroupPresent) { throw 'Expected a fresh standard account.' }
    $uninst = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
    if (Get-ItemProperty $uninst -ErrorAction SilentlyContinue | Where-Object DisplayName -eq 'Regents Cloak') { throw 'Cloak already installed' }
    $install = Start-Process "$work\setup.exe" -ArgumentList '/S' -Wait -PassThru
    if ($install.ExitCode -ne 0) { throw "Installer exited $($install.ExitCode)." }
    $registered = @(Get-ItemProperty $uninst | Where-Object DisplayName -eq 'Regents Cloak')
    if ($registered.Count -ne 1) { throw 'Expected one per-user Cloak registration.' }
    $exe = (Get-Item (Join-Path $registered[0].InstallLocation.Trim('"') 'regents-cloak.exe')).FullName
    if (!$exe.StartsWith($env:LOCALAPPDATA + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected location for a per-user installation.' }
    $r.installedPath = $exe
    & "$work\node.exe" "$work\verify-win11-reader.cjs" $exe $proof *> "$proof\reader.log"
    if ($LASTEXITCODE -ne 0) { throw 'The installed reader failed. See reader.log.' }
    $r.result = 'passed'
} catch {
    $r.error = $_.Exception.Message
    throw
} finally {
    $r | ConvertTo-Json | Set-Content "$proof\result.json" -Encoding UTF8
}
