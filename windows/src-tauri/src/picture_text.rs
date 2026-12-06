//! Reads the text in pictures on this PC with Windows' own text reader (`Windows.Media.Ocr`),
//! as the Mac reads it with Vision (`CloakChat/LocalContext.swift:807`): an attached photo,
//! or the pages of a PDF, which Windows draws first (`Windows.Data.Pdf`). The file goes to
//! Windows PowerShell on its input, never on a command line, and nothing leaves this PC.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

/// How long one reading may take, the limit Windows Speech has (`workspace_voice.rs`).
const LIMIT: Duration = Duration::from_secs(240);
/// Names the PDF pages to read, counted from 0 and joined by commas; unset for a photo.
const PAGES: &str = "CLOAK_PDF_PAGES";
const START: &str = "Windows couldn't start its text reader.";
const STOPPED: &str = "Windows' text reader stopped.";

/// Why the text in a picture went unread.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    /// No language on this PC has Windows' text reader.
    NoReader,
    /// The reader didn't start or finish.
    Failed(&'static str),
}

impl Unread {
    pub(crate) fn words(&self) -> &'static str {
        match self {
            Self::NoReader => {
                "Windows can't read text in pictures in your languages. Add a language in Windows language settings."
            }
            Self::Failed(words) => words,
        }
    }
}

/// Windows PowerShell, which runs the reader.
#[cfg(windows)]
pub(crate) fn powershell() -> Option<PathBuf> {
    crate::workspace_voice::system_powershell().ok()
}

/// Off Windows there is no reader.
#[cfg(not(windows))]
pub(crate) fn powershell() -> Option<PathBuf> {
    None
}

/// The text in each picture in `file`, trimmed: the photo, or the PDF pages `pages` names
/// (counted from 0), in that order. `powershell` runs `picture-text.ps1`, which gets `file` on
/// its input and the page numbers in `CLOAK_PDF_PAGES`.
pub(crate) async fn read(
    powershell: Option<&Path>,
    file: &[u8],
    pages: Option<&[usize]>,
) -> Result<Vec<String>, Unread> {
    let mut command = tokio::process::Command::new(powershell.ok_or(Unread::Failed(START))?);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("picture-text.ps1"),
        ])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match pages {
        Some(pages) => {
            let numbers: Vec<String> = pages.iter().map(usize::to_string).collect();
            command.env(PAGES, numbers.join(","))
        }
        None => command.env_remove(PAGES),
    };
    let mut child = command.spawn().map_err(|_| Unread::Failed(START))?;
    let mut input = child.stdin.take().ok_or(Unread::Failed(STOPPED))?;
    let run = async {
        input
            .write_all(file)
            .await
            .map_err(|_| Unread::Failed(STOPPED))?;
        drop(input);
        let output = child
            .wait_with_output()
            .await
            .map_err(|_| Unread::Failed(STOPPED))?;
        match output.status.code() {
            Some(0) => {}
            Some(2) => return Err(Unread::NoReader),
            _ => return Err(Unread::Failed(STOPPED)),
        }
        let texts: Vec<String> =
            serde_json::from_slice(&output.stdout).map_err(|_| Unread::Failed(STOPPED))?;
        if texts.len() != pages.map_or(1, <[usize]>::len) {
            return Err(Unread::Failed(STOPPED));
        }
        Ok(texts.iter().map(|text| text.trim().to_string()).collect())
    };
    tokio::time::timeout(LIMIT, run)
        .await
        .map_err(|_| Unread::Failed("Windows' text reader took too long."))?
}
