//! This session's log (the Mac's `SessionLog`, plan row 56): what Cloak's own parts
//! reported since it opened, kept in memory only and gone when Cloak closes. Lines never
//! hold chat text, keys or addresses, and are redacted again when read.

use std::collections::VecDeque;
use std::sync::Mutex;

use chrono::{DateTime, Local};
use cloak_core::redact_diagnostic_text;

use crate::AppError;

/// The most lines kept; older ones make way for new ones.
const MAX_LINES: usize = 2_000;

struct Line {
    at: DateTime<Local>,
    part: &'static str,
    message: String,
}

static LINES: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());

/// Adds a line from `part` to this session's log, and to the console.
pub fn note(part: &'static str, message: impl Into<String>) {
    let message = message.into();
    eprintln!("Regents Cloak: {part}: {message}");
    let mut lines = LINES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if lines.len() == MAX_LINES {
        lines.pop_front();
    }
    lines.push_back(Line {
        at: Local::now(),
        part,
        message,
    });
}

/// This session's lines, oldest first: the time, the part and the message. The part and
/// the message are redacted as the diagnostic report is; the time is Cloak's own and
/// stays outside, since the redaction reads a clock time as an address.
#[tauri::command]
pub async fn read_session_log() -> Result<Vec<String>, AppError> {
    let lines = LINES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(lines
        .iter()
        .map(|line| {
            format!(
                "{} {}",
                line.at.format("%H:%M:%S"),
                redact_diagnostic_text(&format!("{} {}", line.part, line.message))
            )
        })
        .collect())
}
