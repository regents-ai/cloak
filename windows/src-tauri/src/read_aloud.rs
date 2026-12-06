//! Reads a reply aloud with the voice that ships with Windows.

use crate::AppError;

/// The Mac's read-aloud speed: about 1.5 times the voice's default (`LocalVoice.speak`).
#[cfg(windows)]
const SPEAKING_RATE: f64 = 1.5;

/// The text spoken by Windows' own voice on this PC, as WAV bytes.
#[tauri::command]
pub async fn synthesize_speech(text: String) -> Result<tauri::ipc::Response, AppError> {
    if text.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "There is nothing to read aloud.".to_string(),
        ));
    }
    let wav = tokio::task::spawn_blocking(move || speak(&text)).await??;
    Ok(tauri::ipc::Response::new(wav))
}

#[cfg(windows)]
fn speak(text: &str) -> Result<Vec<u8>, AppError> {
    use crate::session_log;
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;
    use windows::core::HSTRING;

    let failed = |e: windows::core::Error| {
        session_log::note(
            "read-aloud",
            format!("Windows couldn't read a reply aloud: {e:?}"),
        );
        AppError::Runtime("Windows couldn't read this reply aloud. Try again.".to_string())
    };
    let synthesizer = SpeechSynthesizer::new().map_err(failed)?;
    synthesizer
        .Options()
        .and_then(|options| options.SetSpeakingRate(SPEAKING_RATE))
        .map_err(failed)?;
    let stream = synthesizer
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))
        .and_then(|operation| operation.get())
        .map_err(failed)?;
    let size = u32::try_from(stream.Size().map_err(failed)?)
        .map_err(|_| AppError::Runtime("This reply is too long to read aloud.".to_string()))?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).map_err(failed)?)
        .map_err(failed)?;
    let loaded = reader
        .LoadAsync(size)
        .and_then(|operation| operation.get())
        .map_err(failed)?;
    let mut wav = vec![0; loaded as usize];
    reader.ReadBytes(&mut wav).map_err(failed)?;
    Ok(wav)
}

#[cfg(not(windows))]
fn speak(_text: &str) -> Result<Vec<u8>, AppError> {
    Err(AppError::Runtime("Read-aloud needs Windows.".to_string()))
}
