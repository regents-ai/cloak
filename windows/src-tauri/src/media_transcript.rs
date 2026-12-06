//! Transcribes an attached recording on this PC, as the Mac does with SpeechAnalyzer
//! (`CloakChat/LocalContext.swift:822`): Windows' own media stack decodes its sound, a video's
//! sound track alone, to 16 kHz PCM in memory (`Windows.Media.Transcoding`), and Windows Speech
//! (System.Speech, in English) writes down each phrase with where it starts. The recording's
//! path reaches Windows PowerShell only as the value of `CLOAK_MEDIA_PATH`, and the script opens
//! the file itself: never on a command line, and never piped, so a large video is neither held
//! twice nor copied through a pipe. Nothing leaves this PC.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use cloak_core::ProcessJobObject;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// The Mac's limit on one recording (`LocalContext.maxMediaDurationSeconds`).
const MOST_SECONDS: f64 = 4.0 * 3600.0;
/// How long Windows may take to start, find its speech reader and say how long the recording
/// is; the rest of the reading may take twice the recording's length on top of it.
const OPENING: Duration = Duration::from_secs(120);
/// Names the recording for `media-transcript.ps1`.
const RECORDING: &str = "CLOAK_MEDIA_PATH";
const START: &str = "Windows couldn't start its speech reader.";
const STOPPED: &str = "Windows Speech stopped.";

/// What Windows Speech heard in a recording.
pub(crate) struct Transcript {
    /// How long the recording is, in seconds.
    pub(crate) seconds: f64,
    /// The language Windows Speech heard it in, such as `en-US`.
    pub(crate) locale: String,
    /// Each phrase with where it starts, in seconds, in the order heard.
    pub(crate) phrases: Vec<(f64, String)>,
}

/// Why a recording went untranscribed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Untranscribed {
    /// This PC has no English speech reader.
    NoReader,
    /// Windows couldn't decode its sound.
    Undecoded,
    /// Windows couldn't tell how long it is.
    Unmeasured,
    /// Longer than the Mac's 4 hours.
    TooLong,
    /// The reader didn't start or finish.
    Failed(&'static str),
}

impl Untranscribed {
    pub(crate) fn words(&self) -> &'static str {
        match self {
            Self::NoReader => {
                "Windows has no English speech recognition on this PC. Add it in Windows language settings."
            }
            Self::Undecoded => "Windows couldn't read its sound.",
            Self::Unmeasured => "Windows couldn't tell how long it is.",
            Self::TooLong => "It's longer than 4 hours.",
            Self::Failed(words) => words,
        }
    }

    /// Why the reader script ended, from its exit code.
    fn ended(code: Option<i32>) -> Self {
        match code {
            Some(2) => Self::NoReader,
            Some(3) => Self::Undecoded,
            Some(4) => Self::Unmeasured,
            _ => Self::Failed(STOPPED),
        }
    }
}

/// Seconds from the reader's 100-nanosecond units.
fn seconds(ticks: &str) -> Result<f64, Untranscribed> {
    ticks
        .parse::<u64>()
        .map(|ticks| ticks as f64 / 10_000_000.0)
        .map_err(|_| Untranscribed::Failed(STOPPED))
}

/// What Windows Speech heard in the recording at `recording`. `powershell` runs
/// `media-transcript.ps1`, which says the recording's length and the reader's language first,
/// then each phrase as it is heard. A recording over 4 hours stops the reader at once.
pub(crate) async fn read(
    powershell: Option<&Path>,
    recording: &Path,
) -> Result<Transcript, Untranscribed> {
    let mut command =
        tokio::process::Command::new(powershell.ok_or(Untranscribed::Failed(START))?);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("media-transcript.ps1"),
        ])
        .env(RECORDING, recording)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|_| Untranscribed::Failed(START))?;
    // A reading can take hours: it ends with Cloak, even when Cloak ends without stopping it.
    let _ends_with_cloak = child
        .id()
        .and_then(|pid| ProcessJobObject::attach_pid(pid).ok())
        .ok_or(Untranscribed::Failed(START))?;
    let mut said = BufReader::new(child.stdout.take().ok_or(Untranscribed::Failed(STOPPED))?);
    let slow = |_| Untranscribed::Failed("Windows Speech took too long.");

    let mut first = String::new();
    tokio::time::timeout(OPENING, async {
        let read = said
            .read_line(&mut first)
            .await
            .map_err(|_| Untranscribed::Failed(STOPPED))?;
        if read == 0 {
            let status = child
                .wait()
                .await
                .map_err(|_| Untranscribed::Failed(STOPPED))?;
            return Err(Untranscribed::ended(status.code()));
        }
        Ok(())
    })
    .await
    .map_err(slow)??;
    let (length, locale) = first
        .trim_end()
        .split_once(' ')
        .ok_or(Untranscribed::Failed(STOPPED))?;
    let length = seconds(length)?;
    if length > MOST_SECONDS {
        return Err(Untranscribed::TooLong);
    }

    let mut rest = String::new();
    let reading = OPENING + Duration::from_secs_f64(length * 2.0);
    tokio::time::timeout(reading, async {
        said.read_to_string(&mut rest)
            .await
            .map_err(|_| Untranscribed::Failed(STOPPED))?;
        let status = child
            .wait()
            .await
            .map_err(|_| Untranscribed::Failed(STOPPED))?;
        match status.code() {
            Some(0) => Ok(()),
            code => Err(Untranscribed::ended(code)),
        }
    })
    .await
    .map_err(slow)??;
    let mut phrases = Vec::new();
    for line in rest.lines() {
        let (at, words) = line
            .split_once(' ')
            .ok_or(Untranscribed::Failed(STOPPED))?;
        let words = words.trim();
        if !words.is_empty() {
            phrases.push((seconds(at)?, words.to_string()));
        }
    }
    Ok(Transcript {
        seconds: length,
        locale: locale.to_string(),
        phrases,
    })
}
