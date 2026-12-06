$ErrorActionPreference = 'Stop'
try {
    # CLOAK_MEDIA_PATH names the recording, which is opened here: its path is never on a command line.
    Add-Type -AssemblyName System.Speech
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $english = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
        Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1
    if (-not $english) { exit 2 }
    $null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
    $null = [Windows.Media.MediaProperties.MediaEncodingProfile, Windows.Media.MediaProperties, ContentType = WindowsRuntime]
    $null = [Windows.Media.Transcoding.MediaTranscoder, Windows.Media.Transcoding, ContentType = WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
        Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 }
    $operation = $asTask | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    $progress = $asTask | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncActionWithProgress`1' } | Select-Object -First 1
    function Wait-Result($call, [type]$type) {
        $task = $operation.MakeGenericMethod($type).Invoke($null, @($call))
        $task.Wait()
        $task.Result
    }
    function Wait-Progress($call, [type]$type) {
        $progress.MakeGenericMethod($type).Invoke($null, @($call)).Wait()
    }
    $output = New-Object System.IO.StreamWriter([Console]::OpenStandardOutput(), (New-Object System.Text.UTF8Encoding($false)))
    $output.NewLine = [string][char]10
    $output.AutoFlush = $true
    try {
        $file = Wait-Result ([Windows.Storage.StorageFile]::GetFileFromPathAsync($env:CLOAK_MEDIA_PATH)) ([Windows.Storage.StorageFile])
        $length = (Wait-Result ($file.Properties.GetMusicPropertiesAsync()) ([Windows.Storage.FileProperties.MusicProperties])).Duration
    } catch { exit 3 }
    if ($length.Ticks -le 0) { exit 4 }
    # First line: how long the recording is, in 100-nanosecond units, and the reader's language.
    $output.WriteLine([string]$length.Ticks + ' ' + $english.Culture.Name)
    # Windows decodes the sound, a video's sound track alone, to 16 kHz mono 16-bit PCM in memory.
    $wav = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
    try {
        $source = Wait-Result ($file.OpenReadAsync()) ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])
        $encoding = [Windows.Media.MediaProperties.MediaEncodingProfile]::CreateWav([Windows.Media.MediaProperties.AudioEncodingQuality]::Low)
        $encoding.Audio = [Windows.Media.MediaProperties.AudioEncodingProperties]::CreatePcm(16000, 1, 16)
        $transcoder = New-Object Windows.Media.Transcoding.MediaTranscoder
        $prepared = Wait-Result ($transcoder.PrepareStreamTranscodeAsync($source, $wav, $encoding)) ([Windows.Media.Transcoding.PrepareTranscodeResult])
        if (-not $prepared.CanTranscode) { exit 3 }
        Wait-Progress ($prepared.TranscodeAsync()) ([double])
        $source.Dispose()
        # Windows writes a filler chunk ahead of the format, which Windows Speech's own WAV reader
        # refuses, so the samples are found here and handed over as the format asked for above.
        $sound = [System.IO.WindowsRuntimeStreamExtensions]::AsStream($wav)
        $chunks = New-Object System.IO.BinaryReader($sound)
        $sound.Position = 12
        while ([System.Text.Encoding]::ASCII.GetString($chunks.ReadBytes(4)) -ne 'data') {
            $skip = [long]$chunks.ReadUInt32()
            $sound.Position += $skip + ($skip % 2)
        }
        $sound.Position += 4
    } catch { exit 3 }
    $pcm = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
    $engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($english)
    $engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
    $engine.SetInputToAudioStream($sound, $pcm)
    # One recognition operation over the whole recording, as voice-transcribe.ps1 runs it.
    Register-ObjectEvent -InputObject $engine -EventName SpeechRecognized -SourceIdentifier 'CloakPhrase' | Out-Null
    Register-ObjectEvent -InputObject $engine -EventName RecognizeCompleted -SourceIdentifier 'CloakFinished' | Out-Null
    $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
    do {
        $event = Wait-Event
        Remove-Event -EventIdentifier $event.EventIdentifier
        if ($event.SourceIdentifier -eq 'CloakPhrase') {
            # Then one line a phrase: where it starts in the recording, in 100-nanosecond units, and its words.
            $phrase = $event.SourceEventArgs.Result
            $output.WriteLine([string]$phrase.Audio.AudioPosition.Ticks + ' ' + ($phrase.Text -replace '\s+', ' '))
        }
    } until ($event.SourceIdentifier -eq 'CloakFinished')
    if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { exit 1 }
    $engine.Dispose()
    $sound.Dispose()
} catch { exit 1 }
