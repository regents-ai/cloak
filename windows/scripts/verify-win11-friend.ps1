param([string]$Installer, [string]$Sha256, [switch]$AsFriend, [switch]$RequireSigned, [switch]$DesktopFeatures, [ValidateSet('desktop','native-x64','hyperv-group','update')][string]$Scenario = 'desktop')

# This QA harness runs on a fresh disposable runner and leaves that account’s files intact for inspection.
$ErrorActionPreference = 'Stop'
$work = 'C:\CloakBetaTest'
$proof = Join-Path $work 'proof'

if (!$AsFriend) {
    if ((Get-FileHash $Installer).Hash -ne $Sha256) { throw 'Installer checksum differs from the requested candidate.' }
    $os = Get-CimInstance Win32_OperatingSystem
    $serverScenario = $Scenario -in 'native-x64','hyperv-group'
    if (!$serverScenario -and ($os.ProductType -ne 1 -or [int]$os.BuildNumber -lt 22000)) { throw "Expected Windows 11 desktop. Found $($os.Caption)." }
    if ($serverScenario -and ($os.ProductType -eq 1 -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64')) { throw "Expected x64 Windows Server. Found $($os.Caption)." }
    New-Item -ItemType Directory $proof -Force | Out-Null
    if ($RequireSigned) {
        $signature = Get-AuthenticodeSignature $Installer
        if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate) { throw 'The draft installer lacks a trusted, timestamped Windows signature.' }
    }
    Copy-Item $Installer "$work\setup.exe"
    Copy-Item $PSCommandPath "$work\check.ps1"
    if ($Scenario -eq 'update') {
        Copy-Item (Resolve-Path update-kit) "$work\update-kit" -Recurse
        Copy-Item "$PSScriptRoot\verify-win11-update.cjs" $work
    } else {
        Copy-Item "$PSScriptRoot\verify-win11-reader.cjs" $work
    }
    if ($DesktopFeatures) {
        Copy-Item "$PSScriptRoot\verify-win11-engine.cjs","$PSScriptRoot\verify-win11-history.cjs" $work
    }
    Copy-Item (Get-Command node.exe).Source "$work\node.exe"
    npm install --prefix $work --ignore-scripts --no-audit --no-fund playwright-core@1.58.2
    if ($LASTEXITCODE) { throw 'Could not stage the browser test driver.' }
    $password = [guid]::NewGuid().ToString() + 'aB!7'
    $friend = New-LocalUser CloakFriend -Password (ConvertTo-SecureString $password -AsPlainText -Force)
    $users = Get-LocalGroup -SID S-1-5-32-545
    if ($friend.SID -notin (Get-LocalGroupMember $users).SID) { Add-LocalGroupMember $users $friend }
    if ($Scenario -eq 'hyperv-group') { Add-LocalGroupMember -SID S-1-5-32-578 -Member $friend }
    icacls $work /grant "$($friend.Name):(OI)(CI)RX" | Out-Null
    icacls $proof /grant "$($friend.Name):(OI)(CI)M" | Out-Null
    # A secondary logon on a fresh runner needs a real first-time Windows user profile.
    Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
using System.Text;
public static class FriendProfile {
    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    public static extern int CreateProfile(string sid, string name, StringBuilder path, uint length);
}
'@
    $profilePath = [Text.StringBuilder]::new(260)
    $profileResult = [FriendProfile]::CreateProfile($friend.SID.Value, $friend.Name, $profilePath, 260)
    if ($profileResult -ne 0) { throw ('Could not initialize the regular user profile. HRESULT {0:X}' -f $profileResult) }
    $creds = [pscredential]::new("$env:COMPUTERNAME\$($friend.Name)", (ConvertTo-SecureString $password -AsPlainText -Force))
    $shell = (Get-Command pwsh.exe).Source
    $featureArgument = if ($DesktopFeatures) { '-DesktopFeatures' } else { '' }
    ('@"{0}" -NoProfile -NonInteractive -File C:\CloakBetaTest\check.ps1 -AsFriend {1} -Scenario {2} >C:\CloakBetaTest\proof\account.log 2>&1' -f $shell,$featureArgument,$Scenario) | Set-Content "$work\run.cmd" -Encoding ascii
    $argsForFriend = '/d /c C:\CloakBetaTest\run.cmd'
    $process = Start-Process "$env:SystemRoot\System32\cmd.exe" -Credential $creds -LoadUserProfile -WorkingDirectory $work -ArgumentList $argsForFriend -PassThru
    if (!$process.WaitForExit(1740000)) { throw 'The standard-account check did not finish.' }
    if (Test-Path "$proof\account.log") { Get-Content "$proof\account.log" -Tail 20 }
    if (Test-Path "$proof\result.json") { Get-Content -Raw "$proof\result.json" }
    if ($process.ExitCode -ne 0 -or !(Test-Path "$proof\result.json")) { throw "The standard-account check exited $($process.ExitCode)." }
    return
}

$env:PSModulePath = "$PSHOME\Modules;$env:ProgramFiles\PowerShell\Modules;$env:SystemRoot\System32\WindowsPowerShell\v1.0\Modules"
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$profileKey = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$($identity.User.Value)"
$env:USERPROFILE = (Get-ItemProperty $profileKey).ProfileImagePath
$env:LOCALAPPDATA = Join-Path $env:USERPROFILE 'AppData\Local'
$env:APPDATA = Join-Path $env:USERPROFILE 'AppData\Roaming'
$env:TEMP = $env:TMP = Join-Path $env:LOCALAPPDATA 'Temp'
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$env:USERNAME = $identity.Name.Split('\')[-1]
$adminGroup = 'S-1-5-32-544'
$os = Get-CimInstance Win32_OperatingSystem
$sig = Get-AuthenticodeSignature "$work\setup.exe"
$r = [ordered]@{
    result = 'failed'; scenario = $Scenario; windows = $os.Caption; build = $os.BuildNumber
    nativeArchitecture = [string][System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture; account = $env:USERNAME
    displayAdapters = @((Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue).Name)
    administratorGroupPresent = ($adminGroup -in $identity.Groups.Value)
    hypervAdministratorsGroupPresent = ('S-1-5-32-578' -in $identity.Groups.Value)
    signature = [string]$sig.Status; publisher = $sig.SignerCertificate.Subject
    timestampIssuer = $sig.TimeStamperCertificate.Subject
    installerSha256 = (Get-FileHash "$work\setup.exe").Hash.ToLowerInvariant()
}
try {
    if ($env:USERNAME -ne 'CloakFriend' -or $r.administratorGroupPresent -or $r.hypervAdministratorsGroupPresent -ne ($Scenario -eq 'hyperv-group')) { throw 'The account group memberships differ from this scenario.' }
    $uninst = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
    if (Get-ItemProperty $uninst -ErrorAction SilentlyContinue | Where-Object DisplayName -eq 'Regents Cloak') { throw 'Cloak already installed' }
    $firstInstall = if ($Scenario -eq 'update') { "$work\update-kit\bootstrap.exe" } else { "$work\setup.exe" }
    $install = Start-Process $firstInstall -ArgumentList '/S' -Wait -PassThru
    if ($install.ExitCode -ne 0) { throw "Installer exited $($install.ExitCode)." }
    $registered = @(Get-ItemProperty $uninst | Where-Object DisplayName -eq 'Regents Cloak')
    if ($registered.Count -ne 1) { throw 'Expected one per-user Cloak registration.' }
    $exe = (Get-Item (Join-Path $registered[0].InstallLocation.Trim('"') 'regents-cloak.exe')).FullName
    if (!$exe.StartsWith($env:LOCALAPPDATA + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected location for a per-user installation.' }
    $r.installedPath = $exe
    $env:CLOAK_QA_DESKTOP_FEATURES = if ($DesktopFeatures) { '1' } else { '0' }
    $env:CLOAK_QA_TEST_HYPERV_GROUP = if ($Scenario -eq 'hyperv-group') { '1' } else { '0' }
    if ($Scenario -eq 'update') {
        & "$work\node.exe" "$work\verify-win11-update.cjs" $exe "$work\setup.exe" "$work\update-kit" $proof *> "$proof\update.log"
    } else {
        & "$work\node.exe" "$work\verify-win11-reader.cjs" $exe $proof *> "$proof\reader.log"
    }
    if ($LASTEXITCODE -ne 0) { throw 'Installed app verification failed. See the scenario log.' }
    $r.result = 'passed'
} catch {
    $r.error = $_.Exception.Message
    throw
} finally {
    $r | ConvertTo-Json | Set-Content "$proof\result.json" -Encoding UTF8
}
