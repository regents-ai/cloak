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
    # Run one recognition operation over the entire stream. Starting a second
    # operation after the end of a WAV can discard the valid transcript as an error.
    Register-ObjectEvent -InputObject $engine -EventName SpeechRecognized -SourceIdentifier 'CloakPhrase' | Out-Null
    Register-ObjectEvent -InputObject $engine -EventName RecognizeCompleted -SourceIdentifier 'CloakFinished' | Out-Null
    $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
    do {
        $event = Wait-Event
        Remove-Event -EventIdentifier $event.EventIdentifier
        if ($event.SourceIdentifier -eq 'CloakPhrase') {
            [Console]::WriteLine($event.SourceEventArgs.Result.Text)
        }
    } until ($event.SourceIdentifier -eq 'CloakFinished')
    if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { exit 1 }
    $engine.Dispose()
    $audio.Dispose()
} catch { exit 1 }
