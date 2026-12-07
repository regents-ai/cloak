//! In-memory redacted session log (never written to disk, cleared on exit).
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use chrono::{DateTime, Local};
use cloak_core::redact_diagnostic_text;
use crate::AppError;

const MAX_LINES: usize = 2_000;
struct Line { at: DateTime<Local>, part: &'static str, message: String }
static LINES: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());

pub fn note(part: &'static str, message: impl Into<String>) {
    let message = message.into();
    eprintln!("Regents Cloak: {part}: {message}");
    let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    if lines.len() == MAX_LINES { lines.pop_front(); }
    lines.push_back(Line { at: Local::now(), part, message });
}

tauri_async_cmd!(pub read_session_log() -> Result<Vec<String>, AppError> => {
    Ok(LINES.lock().unwrap_or_else(PoisonError::into_inner).iter()
        .map(|l| format!("{} {}", l.at.format("%H:%M:%S"), redact_diagnostic_text(&format!("{} {}", l.part, l.message))))
        .collect())
});
