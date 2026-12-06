param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$KernelSha256,
    [Parameter(Mandatory)][string]$InitrdSha256,
    [Parameter(Mandatory)][string]$ProofDirectory
)

$ErrorActionPreference = 'Stop'
$setup = Get-Item -LiteralPath $Installer
$proof = New-Item -ItemType Directory -Force -Path $ProofDirectory
$profileDir = Join-Path $env:LOCALAPPDATA 'Regents\Cloak'

function Get-CloakRegistration {
    Get-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -eq 'Regents Cloak' }
}

if ((Get-CloakRegistration) -or (Test-Path $profileDir)) {
    throw 'Cloak or its user data already exists on this test machine.'
}

switch ($setup.Extension) {
    '.msi' {
        $installLog = Join-Path $proof 'msi-install.log'
        $install = Start-Process msiexec.exe -ArgumentList "/i `"$($setup.FullName)`" /qn /norestart /lv `"$installLog`"" -Wait -PassThru
    }
    '.exe' {
        $install = Start-Process $setup.FullName -ArgumentList '/S' -Wait -PassThru
    }
    default { throw "Unexpected installer type: $($setup.Extension)" }
}
if ($install.ExitCode -ne 0) { throw "Cloak installer exited with $($install.ExitCode)." }

$registration = @(Get-CloakRegistration)
if ($registration.Count -ne 1) { throw "Expected one installed Cloak, found $($registration.Count)." }
$directory = $registration[0].InstallLocation.Trim('"')
$exe = Get-Item -LiteralPath (Join-Path $directory 'regents-cloak.exe')
$guestDir = Join-Path $directory 'guest'
$installedKernel = (Get-FileHash -LiteralPath (Join-Path $guestDir 'Image')).Hash
$installedInitrd = (Get-FileHash -LiteralPath (Join-Path $guestDir 'initrd.gz')).Hash
if (($installedKernel -ne $KernelSha256) -or ($installedInitrd -ne $InitrdSha256)) {
    throw 'The installed guest differs from the Linux build.'
}
if (Test-Path (Join-Path $profileDir 'guest\Image')) { throw 'Unexpected per-user kernel.' }
if (Test-Path (Join-Path $profileDir 'guest\initrd.gz')) { throw 'Unexpected per-user initramfs.' }

& uv run (Join-Path $PSScriptRoot 'verify-installed-guest.py') $exe.FullName $proof.FullName
if ($LASTEXITCODE -ne 0) { throw "Installed-app click verification failed ($LASTEXITCODE)." }

[ordered]@{
    buildRun = $env:CLOAK_BUILD_RUN
    installer = $setup.Name
    installerSha256 = (Get-FileHash -LiteralPath $setup.FullName).Hash.ToLowerInvariant()
    installedExecutable = $exe.FullName
    registration = $registration[0].PSPath
    uninstall = $registration[0].UninstallString
    kernelSha256 = $installedKernel.ToLowerInvariant()
    initrdSha256 = $installedInitrd.ToLowerInvariant()
    windows = (Get-CimInstance Win32_OperatingSystem).Caption
    windowsBuild = [Environment]::OSVersion.Version.Build
    administratorToken = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
} | ConvertTo-Json | Set-Content (Join-Path $proof 'installation.json')
