# A one-off probe: runs media-transcript.ps1 on a Windows machine with its errors shown.
$ErrorActionPreference = 'Stop'
$work = Join-Path $env:RUNNER_TEMP 'transcript-probe'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$script = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\src\media-transcript.ps1')

function Swap([string]$text, [string]$old, [string]$new, [int]$count) {
    $found = ([regex]::Matches($text, [regex]::Escape($old))).Count
    if ($found -ne $count) { throw "Expected $count of '$old', found $found." }
    $text.Replace($old, $new)
}

function Run([string]$label, [string]$text, [string]$recording) {
    Write-Host "===== $label on $(Split-Path -Leaf $recording)"
    $env:CLOAK_MEDIA_PATH = $recording
    & powershell.exe -NoLogo -NoProfile -NonInteractive -Command $text
    Write-Host "exit=$LASTEXITCODE"
}

# The recordings: one from the voice the app reads aloud with, one from System.Speech.
$winrt = Join-Path $work 'spoken.wav'
$classic = Join-Path $work 'classic.wav'
$make = @'
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
Add-Type -AssemblyName System.Speech
$null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
    Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
$voice = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
$task = $asTask.MakeGenericMethod([Windows.Media.SpeechSynthesis.SpeechSynthesisStream]).Invoke($null, @($voice.SynthesizeTextToStreamAsync('The lighthouse keeper counts seven ships tonight.')))
$task.Wait()
$from = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($task.Result)
$to = [System.IO.File]::Create($env:PROBE_WINRT)
$from.CopyTo($to)
$to.Dispose()
$old = New-Object System.Speech.Synthesis.SpeechSynthesizer
$old.SetOutputToWaveFile($env:PROBE_CLASSIC)
$old.Speak('The lighthouse keeper counts seven ships tonight.')
$old.Dispose()
'@
$env:PROBE_WINRT = $winrt
$env:PROBE_CLASSIC = $classic
& powershell.exe -NoLogo -NoProfile -NonInteractive -Command $make
if ($LASTEXITCODE -ne 0) { throw "Could not make the recordings: $LASTEXITCODE" }
foreach ($file in $winrt, $classic) {
    $bytes = [System.IO.File]::ReadAllBytes($file)
    Write-Host "$(Split-Path -Leaf $file): $($bytes.Length) bytes, head $([BitConverter]::ToString($bytes, 0, 64))"
}

# The script as shipped, then the same script saying why it stopped.
$shown = "catch { [Console]::Error.WriteLine(('CAUGHT ' + (`$_ | Out-String))); [Console]::Error.WriteLine(`$_.ScriptStackTrace); exit "
$said = Swap $script 'catch { exit 3 }' ($shown + '3 }') 2
$said = Swap $said 'catch { exit 1 }' ($shown + '1 }') 1
$said = Swap $said 'if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { exit 1 }' `
    'if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { [Console]::Error.WriteLine(''ENDED error='' + $event.SourceEventArgs.Error + '' cancelled='' + $event.SourceEventArgs.Cancelled); exit 1 }' 1
$stream = '    $sound = [System.IO.WindowsRuntimeStreamExtensions]::AsStream($wav)'
$head = '; $head = New-Object byte[] 96; $read = $sound.Read($head, 0, 96); [Console]::Error.WriteLine(''HEAD size='' + $wav.Size + '' '' + [BitConverter]::ToString($head, 0, $read)); $sound.Position = 0'
$direct = Swap $said $stream ($stream + $head) 1
$copied = Swap $said $stream ('    $inner = [System.IO.WindowsRuntimeStreamExtensions]::AsStream($wav); $sound = New-Object System.IO.MemoryStream; $inner.CopyTo($sound); $sound.Position = 0' + $head) 1

foreach ($file in $winrt, $classic) {
    Run 'as shipped' $script $file
    Run 'as shipped, errors shown' $direct $file
    Run 'copied into memory first' $copied $file
}
