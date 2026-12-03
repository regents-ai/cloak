$ErrorActionPreference = 'Stop'
try {
    Add-Type -AssemblyName System.Speech
    [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
    $audio = New-Object System.IO.MemoryStream
    [Console]::OpenStandardInput().CopyTo($audio)
    $audio.Position = 0
    $english = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
        Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1
    if (-not $english) { exit 2 }
    $engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($english)
    $engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
    $engine.SetInputToWaveStream($audio)
    while ($null -ne ($line = $engine.Recognize())) {
        if ($line.Text) { [Console]::WriteLine($line.Text) }
    }
    $engine.Dispose()
    $audio.Dispose()
} catch { exit 1 }
