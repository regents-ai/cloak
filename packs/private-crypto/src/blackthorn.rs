//! Pure Arcium Blackthorn diagnostic redaction, CLI status, and error formatting helpers.

use cloak_core::BlackthornCliInfo;
use cloak_core::diagnostics::redact_diagnostic_text;

pub fn format_stderr_hint(raw_bytes: &[u8], max_bytes: usize) -> String {
    let raw = String::from_utf8_lossy(raw_bytes);
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let mut hint = if ["login", "token", "unauthorized"]
        .iter()
        .any(|s| lower.contains(s))
    {
        "save your API key above or run `blackthorn login`.".into()
    } else {
        redact_diagnostic_text(trimmed)
    };
    hint.truncate(hint.floor_char_boundary(max_bytes));
    hint
}

pub fn first_diagnostic_line(hint: Option<&str>) -> Option<&str> {
    hint.and_then(|t| t.lines().next())
}

pub fn format_bridge_exit_error(hint: Option<&str>) -> String {
    first_diagnostic_line(hint).map_or_else(
        || "Blackthorn bridge exited before it was ready.".into(),
        |line| format!("Blackthorn bridge exited: {line}"),
    )
}

pub fn format_bridge_timeout_error(hint: Option<&str>) -> String {
    let extra = first_diagnostic_line(hint).map_or_else(String::new, |l| format!(" {l}"));
    format!("Blackthorn bridge did not respond within 10 seconds.{extra}")
}

pub fn unchecked_cli_info(is_windows: bool) -> BlackthornCliInfo {
    BlackthornCliInfo {
        installed: false,
        path: None,
        version: None,
        supports_full_attestation: false,
        platform_note: if is_windows {
            "On Windows, run `blackthorn serve` inside WSL2."
        } else {
            "Arcium provides the Blackthorn CLI for macOS and Linux."
        }
        .into(),
    }
}
