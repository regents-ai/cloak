param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path "$PSScriptRoot/../..").Path
$src = Join-Path $repo 'media-worker'
$dest = New-Item -ItemType Directory -Force $Destination
Copy-Item "$PSScriptRoot/fixtures/workspace-media" $dest -Recurse -Force
Copy-Item "$PSScriptRoot/verify-workspace-tools.cjs","$PSScriptRoot/verify-win11-history.cjs","$PSScriptRoot/verify-win11-runtime-subsystems.cjs","$PSScriptRoot/media-worker-diagnostics.cjs","$repo/windows/src-tauri/src/media-appcontainer.ps1","$repo/windows/src-tauri/src/expiry_care.rs" $dest -Force
Copy-Item "$repo/windows/src-tauri/src/voice-transcribe.ps1" $dest -Force
$issue = Join-Path $dest 'media-staging-error.json'
$temp = New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) ("cloak-qvac-qa-" + [guid]::NewGuid()))
try {
  Copy-Item "$src/package.json","$src/package-lock.json" $temp
  Push-Location $temp
  try { npm ci --os=win32 --cpu=x64 --ignore-scripts --no-audit --no-fund; if($LASTEXITCODE){throw 'Could not prepare locked Windows dependencies.'} } finally { Pop-Location }
  foreach($name in @('embeddinggemma-2-Q8_0.gguf','mmproj-embeddinggemma-2-Q8_0.gguf')) {
    curl.exe --fail --location --silent --show-error --retry 3 "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/$name" -o "$temp/$name"
    if($LASTEXITCODE){throw "Could not fetch $name."}
  }
  $pack=Join-Path $dest 'qvac-media-v1'
  node "$src/stage-windows.mjs" $temp $temp $pack
  if($LASTEXITCODE){throw 'Windows pack verification failed.'}

  Write-Output "Staged $pack"
} catch {
  @{issue='The optional Windows QVAC pack could not be staged.'; detail=$_.Exception.Message} | ConvertTo-Json | Set-Content -Encoding UTF8 -LiteralPath $issue
  Write-Warning "QVAC staging failed. Voice, translation, and the other installer checks will continue. The media scenario will report this failure."
} finally { Remove-Item -Recurse -Force -LiteralPath $temp }
exit 0
