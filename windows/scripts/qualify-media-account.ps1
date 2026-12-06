param([switch]$Child,[Parameter(Mandatory)][string]$Work)
$ErrorActionPreference = 'Stop'
$proof=Join-Path $Work 'proof'
if ($Child) {
  $principal=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
  if($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'The worker check requires a regular account.'}
  $identity=[Security.Principal.WindowsIdentity]::GetCurrent()
  $env:USERPROFILE=(Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$($identity.User.Value)").ProfileImagePath
  $env:LOCALAPPDATA=Join-Path $env:USERPROFILE 'AppData\Local'
  $env:APPDATA=Join-Path $env:USERPROFILE 'AppData\Roaming'
  $env:TEMP=$env:TMP=Join-Path $env:LOCALAPPDATA 'Temp'
  New-Item -ItemType Directory -Force $env:TEMP | Out-Null
  @{standardAccount=$true;architecture=$env:PROCESSOR_ARCHITECTURE} | ConvertTo-Json | Set-Content "$proof/principal.json"
  & "$Work/node.exe" "$Work/media-worker-diagnostics.cjs" $Work $proof
  exit $LASTEXITCODE
}
New-Item -ItemType Directory -Force $proof | Out-Null
Copy-Item $PSCommandPath "$Work/qualify-media-account.ps1"
Copy-Item (Get-Command node.exe).Source "$Work/node.exe"
$password=ConvertTo-SecureString (([guid]::NewGuid().ToString())+'aB!7') -AsPlainText -Force
$name='CloakMediaFriend'
$user=New-LocalUser $name -Password $password
$group=Get-LocalGroup -SID S-1-5-32-545
if($user.SID -notin (Get-LocalGroupMember $group).SID){Add-LocalGroupMember $group $user}
icacls $Work /grant "${name}:(OI)(CI)RX" | Out-Null
icacls $proof /grant "${name}:(OI)(CI)M" | Out-Null
Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;using System.Text;
public static class CloakMediaQALogin {
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] public static extern int CreateProfile(string sid,string name,StringBuilder path,uint size);
}
'@
$profile=[Text.StringBuilder]::new(260)
[Runtime.InteropServices.Marshal]::ThrowExceptionForHR([CloakMediaQALogin]::CreateProfile($user.SID.Value,$name,$profile,260))
$cred=[pscredential]::new("$env:COMPUTERNAME\$name",$password)
$cmd=Join-Path $Work 'run.cmd'
('@powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{0}/qualify-media-account.ps1" -Child -Work "{0}" >"{0}/proof/account.log" 2>&1' -f $Work) | Set-Content $cmd -Encoding Ascii
$process=Start-Process "$env:SystemRoot/System32/cmd.exe" -Credential $cred -LoadUserProfile -WorkingDirectory $Work -ArgumentList "/d /c $cmd" -PassThru
if(!$process.WaitForExit(720000)){throw 'The regular-user worker exceeded its test time.'}
if(Test-Path "$proof/media-worker-diagnostic.json"){Get-Content -Raw "$proof/media-worker-diagnostic.json"}
if($process.ExitCode -ne 0 -or !(Test-Path "$proof/media-worker-diagnostic.json")){throw 'The confined public-fixture worker check failed.'}
