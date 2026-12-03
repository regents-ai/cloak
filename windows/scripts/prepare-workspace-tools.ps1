param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path "$PSScriptRoot/../..").Path
$src = Join-Path $repo 'media-worker'
$dest = New-Item -ItemType Directory -Force $Destination
$temp = New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) ("cloak-qvac-qa-" + [guid]::NewGuid()))
try {
  Copy-Item "$src/package.json","$src/package-lock.json" $temp
  Push-Location $temp
  try { npm ci --ignore-scripts --no-audit --no-fund; if($LASTEXITCODE){throw 'Could not prepare locked Windows dependencies.'} } finally { Pop-Location }
  foreach($name in @('embeddinggemma-2-Q8_0.gguf','mmproj-embeddinggemma-2-Q8_0.gguf')) {
    curl.exe --fail --location --silent --show-error --retry 3 "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/$name" -o "$temp/$name"
    if($LASTEXITCODE){throw "Could not fetch $name."}
  }
  $pack=Join-Path $dest 'qvac-media-v1'
  node "$src/stage-windows.mjs" $temp $temp $pack
  if($LASTEXITCODE){throw 'Windows pack verification failed.'}

  # This dedicated test directory contains only public binaries/model weights.
  # Grant the named AppContainer read/execute before the standard test user opens it.
  Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Security.Principal;
public static class CloakQAFixtureSid {
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)] static extern int DeriveAppContainerSidFromAppContainerName(string name,out IntPtr sid);
  [DllImport("advapi32.dll")] static extern IntPtr FreeSid(IntPtr sid);
  public static string Get(){IntPtr sid;Marshal.ThrowExceptionForHR(DeriveAppContainerSidFromAppContainerName("Regents.Cloak.OfflineMedia.v1",out sid));try{return new SecurityIdentifier(sid).Value;}finally{FreeSid(sid);}}
}
'@
  $sid=New-Object System.Security.Principal.SecurityIdentifier([CloakQAFixtureSid]::Get())
  $rule=New-Object System.Security.AccessControl.FileSystemAccessRule($sid,'ReadAndExecute','ContainerInherit,ObjectInherit','None','Allow')
  $acl=Get-Acl $pack;$acl.AddAccessRule($rule);Set-Acl -LiteralPath $pack -AclObject $acl
  Copy-Item "$PSScriptRoot/fixtures/workspace-media" $dest -Recurse
  Copy-Item "$PSScriptRoot/verify-workspace-tools.cjs" $dest
  Write-Output "Staged $pack"
} finally { Remove-Item -Recurse -Force -LiteralPath $temp }
