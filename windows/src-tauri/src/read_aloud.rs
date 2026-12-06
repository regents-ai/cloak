//! Reads a reply aloud with either the downloaded offline Supertonic 3 ONNX voice
//! (`docs/windows-plan.md` row 36) or the built-in Windows voice.

use std::sync::Arc;

use tauri::{AppHandle, Emitter, State};

use crate::supertonic::{
    EVENT_VOICE_DOWNLOAD_PROGRESS, OfflineVoiceStatusDto, SUPERTONIC_READ_ALOUD_SPEED,
};
use crate::{AppError, CloakRuntime};

/// The Mac's read-aloud speed: about 1.5 times the voice's default (`LocalVoice.speak`).
#[cfg(windows)]
const SPEAKING_RATE: f64 = 1.5;

/// The text spoken on this PC as WAV bytes — uses downloaded Supertonic 3 ONNX when
/// `local_use_downloaded_voice` is enabled, otherwise falls back to Windows' own voice.
#[tauri::command]
pub async fn synthesize_speech(
    text: String,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<tauri::ipc::Response, AppError> {
    if text.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "There is nothing to read aloud.".to_string(),
        ));
    }
    let use_downloaded = runtime.door_state.config().local_use_downloaded_voice;
    if use_downloaded {
        let voice = Arc::clone(&runtime.supertonic_voice);
        let wav = tokio::task::spawn_blocking(move || {
            voice
                .synthesize_wav(&text, SUPERTONIC_READ_ALOUD_SPEED)
                .map_err(AppError::Runtime)
        })
        .await??;
        return Ok(tauri::ipc::Response::new(wav));
    }
    let wav = tokio::task::spawn_blocking(move || speak_system(&text)).await??;
    Ok(tauri::ipc::Response::new(wav))
}

/// Returns the current install/download status of the optional offline Supertonic 3 voice.
#[tauri::command]
pub async fn get_offline_voice_status(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<OfflineVoiceStatusDto, AppError> {
    Ok(runtime.supertonic_voice.status())
}

/// Explicitly starts or resumes downloading the pinned 398.7 MB `Supertone/supertonic-3`
/// ONNX bundle with fail-closed SHA-256 verification (`docs/windows-plan.md` row 36).
#[tauri::command]
pub async fn download_offline_voice(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<OfflineVoiceStatusDto, AppError> {
    let voice = Arc::clone(&runtime.supertonic_voice);
    let app_for_emit = app.clone();
    let status = voice
        .download(None, move |progress| {
            let _ = app_for_emit.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, progress);
        })
        .await
        .map_err(AppError::Model)?;
    let _ = app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, &status);
    Ok(status)
}

/// Pauses an active Supertonic 3 download, preserving `.part` files for later resume.
#[tauri::command]
pub async fn pause_offline_voice_download(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<OfflineVoiceStatusDto, AppError> {
    let status = runtime.supertonic_voice.pause_download();
    let _ = app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, &status);
    Ok(status)
}

/// Cancels an active Supertonic 3 download and deletes partial `.part` files.
#[tauri::command]
pub async fn cancel_offline_voice_download(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<OfflineVoiceStatusDto, AppError> {
    let status = runtime.supertonic_voice.cancel_download();
    let _ = app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, &status);
    Ok(status)
}

/// Unloads and deletes the downloaded Supertonic 3 voice files from disk and turns off
/// `local_use_downloaded_voice`.
#[tauri::command]
pub async fn remove_offline_voice(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<OfflineVoiceStatusDto, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.local_use_downloaded_voice = false;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    let status = runtime.supertonic_voice.remove_voice();
    let _ = app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, &status);
    Ok(status)
}

#[cfg(windows)]
fn speak_system(text: &str) -> Result<Vec<u8>, AppError> {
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
fn speak_system(_text: &str) -> Result<Vec<u8>, AppError> {
    Err(AppError::Runtime(
        "Built-in read-aloud needs Windows, or enable the downloaded Supertonic 3 voice in General → Local Voice."
            .to_string(),
    ))
}
