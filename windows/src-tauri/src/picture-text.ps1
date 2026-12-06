$ErrorActionPreference = 'Stop'
try {
    # The file arrives on input: a photo, or a PDF whose pages CLOAK_PDF_PAGES names, counted from 0.
    $file = New-Object System.IO.MemoryStream
    [Console]::OpenStandardInput().CopyTo($file)
    $file.Position = 0
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Media.Ocr.OcrEngine, Windows.Media.Ocr, ContentType = WindowsRuntime]
    $null = [Windows.Data.Pdf.PdfDocument, Windows.Data.Pdf, ContentType = WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    if (-not $engine) { exit 2 }
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
        Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 }
    $operation = $asTask | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    $action = $asTask | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' } | Select-Object -First 1
    function Wait-Result($call, [type]$type) {
        $task = $operation.MakeGenericMethod($type).Invoke($null, @($call))
        $task.Wait()
        $task.Result
    }
    function Wait-Done($call) {
        $action.Invoke($null, @($call)).Wait()
    }
    $newline = [string][char]10
    function Read-Text($stream) {
        $decoder = Wait-Result ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        # A picture larger than the reader takes is shrunk to fit.
        $scale = [Math]::Min(1.0, [Windows.Media.Ocr.OcrEngine]::MaxImageDimension / [double][Math]::Max($decoder.PixelWidth, $decoder.PixelHeight))
        $transform = New-Object Windows.Graphics.Imaging.BitmapTransform
        $transform.ScaledWidth = [uint32][Math]::Max(1, [Math]::Floor($decoder.PixelWidth * $scale))
        $transform.ScaledHeight = [uint32][Math]::Max(1, [Math]::Floor($decoder.PixelHeight * $scale))
        $transform.InterpolationMode = [Windows.Graphics.Imaging.BitmapInterpolationMode]::Fant
        $format = [Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8
        $alpha = [Windows.Graphics.Imaging.BitmapAlphaMode]::Premultiplied
        $turn = [Windows.Graphics.Imaging.ExifOrientationMode]::IgnoreExifOrientation
        $colour = [Windows.Graphics.Imaging.ColorManagementMode]::DoNotColorManage
        $bitmap = Wait-Result ($decoder.GetSoftwareBitmapAsync($format, $alpha, $transform, $turn, $colour)) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $result = Wait-Result ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
        $bitmap.Dispose()
        ($result.Lines | ForEach-Object { $_.Text }) -join $newline
    }
    $source = [System.IO.WindowsRuntimeStreamExtensions]::AsRandomAccessStream($file)
    $texts = New-Object System.Collections.Generic.List[string]
    if ($env:CLOAK_PDF_PAGES) {
        $pdf = Wait-Result ([Windows.Data.Pdf.PdfDocument]::LoadFromStreamAsync($source)) ([Windows.Data.Pdf.PdfDocument])
        foreach ($index in $env:CLOAK_PDF_PAGES.Split(',')) {
            $page = $pdf.GetPage([uint32]$index)
            # Drawn as the Mac draws a page to read it (LocalContext.swift:696): from its size in
            # points (Windows gives 96ths of an inch), at most 1.5 times, near 1,280 pixels on the
            # longest side, and no larger than its own size when that side is 800 points or more.
            $width = $page.Size.Width * 0.75
            $height = $page.Size.Height * 0.75
            $longest = [Math]::Max($width, $height)
            $most = if ($longest -ge 800) { 1.0 } else { 1.5 }
            $scale = [Math]::Min($most, 1280 / $longest)
            $options = New-Object Windows.Data.Pdf.PdfPageRenderOptions
            $options.DestinationWidth = [uint32][Math]::Max(1, [Math]::Round($width * $scale))
            $options.DestinationHeight = [uint32][Math]::Max(1, [Math]::Round($height * $scale))
            $picture = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
            Wait-Done ($page.RenderToStreamAsync($picture, $options))
            $page.Dispose()
            $picture.Seek(0)
            $texts.Add((Read-Text $picture))
            $picture.Dispose()
        }
    } else {
        $texts.Add((Read-Text $source))
    }
    # One text per picture, as a JSON list of strings in UTF-8.
    $json = ConvertTo-Json -InputObject @($texts) -Compress
    $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes($json)
    $output = [Console]::OpenStandardOutput()
    $output.Write($bytes, 0, $bytes.Length)
    $output.Flush()
} catch { exit 1 }
