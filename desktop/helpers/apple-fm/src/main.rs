//! Standalone macOS Apple Silicon helper for Apple's on-device Foundation Models.
//!
//! Speaks the line-oriented `--status` / `--answer` contract expected by
//! `cloak-platform::macos_apple_fm` and `cloak-desktop-service::domains::local_access`.
//! Uses only Apple's public on-device `SystemLanguageModel` with zero external tools,
//! zero Private Cloud Compute, bounded input/output, and zero logging of user input.

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let _bin = args.next();
    let Some(flag) = args.next() else {
        return usage_error();
    };
    if args.next().is_some() {
        return usage_error();
    }
    match flag.to_str() {
        Some("--status") => apple_fm::run_status(),
        Some("--answer") => apple_fm::run_answer(),
        Some("--version" | "-V") => {
            write_stdout_line(&format!("cloak-apple-fm {}", env!("CARGO_PKG_VERSION")))
        }
        Some("--help" | "-h") => {
            write_stdout_line("Usage: cloak-apple-fm [--status | --answer | --version]")
        }
        _ => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    let _ = writeln!(
        io::stderr().lock(),
        "Usage: cloak-apple-fm [--status | --answer | --version]"
    );
    ExitCode::from(64)
}

fn write_stdout_line(line: &str) -> ExitCode {
    let mut stdout = io::stdout().lock();
    if writeln!(stdout, "{line}").is_err() || stdout.flush().is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn emit_frame(tag: &str, text: &str) -> io::Result<()> {
    let encoded = serde_json::to_string(text).map_err(io::Error::other)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{tag}:{encoded}")?;
    stdout.flush()
}

fn emit_error(message: &str) -> ExitCode {
    let _ = emit_frame("ERROR", message);
    ExitCode::FAILURE
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod apple_fm {
    use super::{emit_error, emit_frame, write_stdout_line};
    use fm_rs::{
        Error, GenerationOptions, ModelAvailability, Session, SystemLanguageModel, ToolCallingMode,
    };
    use serde::Deserialize;
    use std::io::{self, Read};
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    const MAX_STDIN_BYTES: usize = 64 * 1024;
    const MAX_INSTRUCTIONS_CHARS: usize = 2_048;
    const MAX_PROMPT_CHARS: usize = 8_192;
    const MAX_RESPONSE_TOKENS: u32 = 1_024;
    const MAX_RESPONSE_BYTES: usize = 32 * 1024;
    const GENERATION_TIMEOUT: Duration = Duration::from_secs(90);

    #[derive(Deserialize)]
    struct AnswerRequest {
        #[serde(default)]
        instructions: String,
        prompt: String,
    }

    pub(super) fn run_status() -> ExitCode {
        let model = match SystemLanguageModel::new() {
            Ok(model) => model,
            Err(err) => {
                return write_stdout_line(&format!("unavailable\t{}", map_fm_error(&err)));
            }
        };
        let line = match model.availability() {
            ModelAvailability::Available => "available",
            ModelAvailability::DeviceNotEligible => "deviceNotEligible",
            ModelAvailability::AppleIntelligenceNotEnabled => "appleIntelligenceNotEnabled",
            ModelAvailability::ModelNotReady => "modelNotReady",
            _ => "unavailable\tApple Intelligence is currently unavailable on this Mac.",
        };
        write_stdout_line(line)
    }

    pub(super) fn run_answer() -> ExitCode {
        let request = match read_answer_request() {
            Ok(req) => req,
            Err(msg) => return emit_error(msg),
        };

        let model = match SystemLanguageModel::new() {
            Ok(model) => model,
            Err(err) => return emit_error(map_fm_error(&err)),
        };
        if let Err(err) = model.ensure_available() {
            return emit_error(map_fm_error(&err));
        }

        let instructions = request.instructions.trim();
        let session = if instructions.is_empty() {
            Session::new(&model)
        } else {
            Session::with_instructions(&model, instructions)
        };
        let session = match session {
            Ok(session) => session,
            Err(err) => return emit_error(map_fm_error(&err)),
        };

        let options = GenerationOptions::builder()
            .max_response_tokens(MAX_RESPONSE_TOKENS)
            .tool_calling_mode(ToolCallingMode::Disallowed)
            .build();

        let cancel_handle = Arc::new(session.cancellation_handle());
        let timed_out = Arc::new(AtomicBool::new(false));
        let done_signal = Arc::new((Mutex::new(false), Condvar::new()));

        let watchdog = {
            let cancel_handle = Arc::clone(&cancel_handle);
            let timed_out = Arc::clone(&timed_out);
            let done_signal = Arc::clone(&done_signal);
            std::thread::spawn(move || {
                let (lock, cv) = &*done_signal;
                let Ok(guard) = lock.lock() else {
                    return;
                };
                let Ok((guard, _)) =
                    cv.wait_timeout_while(guard, GENERATION_TIMEOUT, |done| !*done)
                else {
                    return;
                };
                if !*guard {
                    timed_out.store(true, Ordering::SeqCst);
                    cancel_handle.cancel();
                }
            })
        };

        let mut assembled = String::new();
        let mut truncated = false;
        let mut io_failed = false;

        let stream_result = session.stream_response(request.prompt.trim(), &options, |chunk| {
            if truncated || io_failed || chunk.is_empty() {
                return;
            }
            let remaining = MAX_RESPONSE_BYTES.saturating_sub(assembled.len());
            if remaining == 0 {
                truncated = true;
                cancel_handle.cancel();
                return;
            }
            let emit_slice = if chunk.len() > remaining {
                truncated = true;
                let cut = floor_utf8_boundary(chunk, remaining);
                &chunk[..cut]
            } else {
                chunk
            };
            if !emit_slice.is_empty() {
                assembled.push_str(emit_slice);
                if emit_frame("DELTA", emit_slice).is_err() {
                    io_failed = true;
                    cancel_handle.cancel();
                    return;
                }
            }
            if truncated {
                cancel_handle.cancel();
            }
        });

        if let Ok(mut done) = done_signal.0.lock() {
            *done = true;
            done_signal.1.notify_one();
        }
        let _ = watchdog.join();

        if io_failed {
            return ExitCode::FAILURE;
        }

        match stream_result {
            Ok(()) => {}
            Err(Error::Cancelled(_)) if truncated => {}
            Err(Error::Cancelled(_)) if timed_out.load(Ordering::SeqCst) => {
                return emit_error("Apple Intelligence timed out before finishing the reply.");
            }
            Err(err) => return emit_error(map_fm_error(&err)),
        }

        let final_text = assembled.trim();
        if final_text.is_empty() {
            return emit_error("Apple Intelligence returned an empty reply.");
        }
        if emit_frame("FINAL", final_text).is_err() {
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }

    fn read_answer_request() -> Result<AnswerRequest, &'static str> {
        let mut buf = Vec::new();
        let limit = (MAX_STDIN_BYTES + 1) as u64;
        io::stdin()
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|_| "Could not read request payload.")?;
        if buf.len() > MAX_STDIN_BYTES {
            return Err("Request payload exceeds the on-device Apple Intelligence limit.");
        }
        let request: AnswerRequest =
            serde_json::from_slice(&buf).map_err(|_| "Invalid JSON request payload.")?;
        if request.prompt.contains('\0') || request.instructions.contains('\0') {
            return Err("Request contains an unsupported null character.");
        }
        let prompt_trimmed = request.prompt.trim();
        if prompt_trimmed.is_empty() {
            return Err("Prompt cannot be empty.");
        }
        if prompt_trimmed.chars().count() > MAX_PROMPT_CHARS {
            return Err("Prompt exceeds the on-device Apple Intelligence length limit.");
        }
        if request.instructions.trim().chars().count() > MAX_INSTRUCTIONS_CHARS {
            return Err("Instructions exceed the on-device Apple Intelligence length limit.");
        }
        Ok(request)
    }

    fn floor_utf8_boundary(s: &str, max_bytes: usize) -> usize {
        let mut end = max_bytes.min(s.len());
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        end
    }

    fn map_fm_error(err: &Error) -> &'static str {
        match err {
            Error::ModelNotAvailable => "Apple Intelligence is not available on this Mac.",
            Error::DeviceNotEligible => "This Mac is not eligible for Apple Intelligence.",
            Error::AppleIntelligenceNotEnabled => {
                "Apple Intelligence is turned off in System Settings."
            }
            Error::ModelNotReady => {
                "macOS is still preparing Apple Intelligence on this Mac. Try again shortly."
            }
            Error::AssetsUnavailable(_) => {
                "Apple Intelligence model assets are not ready on this Mac yet."
            }
            Error::ContextSizeExceeded(_) => {
                "The question and local context exceed Apple Intelligence’s on-device limit. \
                 Shorten the prompt or narrow the folder context."
            }
            Error::GuardrailViolation(_) => {
                "Apple Intelligence declined this request under its built-in safety rules."
            }
            Error::Refusal(_) => "Apple Intelligence declined to answer this request.",
            Error::UnsupportedLanguageOrLocale(_) => {
                "Apple Intelligence does not support the language or locale of this request."
            }
            Error::RateLimited(_) => {
                "Apple Intelligence is temporarily busy. Try again in a moment."
            }
            Error::ConcurrentRequests(_) => {
                "Apple Intelligence is already handling another request."
            }
            Error::Cancelled(_) => "Stopped.",
            Error::Timeout(_) => "Apple Intelligence timed out before finishing the reply.",
            Error::UnsupportedPlatform(_) => {
                "Apple Foundation Models requires an Apple Silicon Mac running macOS 26 or later."
            }
            Error::InvalidInput(_) => "Invalid request for Apple Intelligence.",
            Error::UnsupportedCapability(_)
            | Error::UnsupportedTranscriptContent(_)
            | Error::UnsupportedGenerationGuide(_) => {
                "Apple Intelligence could not process this request format on this Mac."
            }
            _ => "Apple Intelligence could not generate a reply on this Mac.",
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
mod apple_fm {
    use super::{emit_error, write_stdout_line};
    use std::process::ExitCode;

    pub(super) fn run_status() -> ExitCode {
        if cfg!(target_os = "macos") {
            write_stdout_line("deviceNotEligible")
        } else {
            write_stdout_line(
                "unavailable\tApple Foundation Models requires an Apple Silicon Mac running \
                 macOS 26 or later.",
            )
        }
    }

    pub(super) fn run_answer() -> ExitCode {
        emit_error(
            "Apple Foundation Models requires an Apple Silicon Mac running macOS 26 or later.",
        )
    }
}
