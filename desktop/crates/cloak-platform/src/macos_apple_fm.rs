//! macOS Apple Foundation Models (Apple Intelligence on-device) availability probe and
//! bounded prompt contract matching `0.11.12` `AppleFoundationEngine.swift`.
//!
//! Apple's `FoundationModels.framework` on macOS 26+ exposes a Swift-only ABI (no C or ObjC
//! headers/classes). This module checks real Apple Silicon + macOS 26+ eligibility and speaks
//! to a signed bundled `cloak-apple-fm` helper when present; when no helper is bundled, it
//! reports honest `Unavailable` status rather than faking readiness or silently falling back.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};

/// Display name matching `0.11.12` `AppleFoundationEngine.displayLabel`.
pub const APPLE_FOUNDATION_DISPLAY_LABEL: &str = "Apple Intelligence (on-device)";
/// Context character cap matching `0.11.12` `AppleFoundationEngine.maxGroundedCharacters`.
pub const APPLE_FOUNDATION_MAX_PROMPT_CHARS: usize = 4_600;
/// Deep link to Apple Intelligence & Siri in macOS System Settings.
pub const APPLE_INTELLIGENCE_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Siri-Settings.extension";

/// Availability state for Apple's built-in on-device Foundation Models runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppleFoundationStatus {
    Available,
    DeviceNotEligible,
    AppleIntelligenceNotEnabled,
    ModelNotReady,
    Unavailable { detail: String },
}

impl AppleFoundationStatus {
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    pub const fn pill_label(&self) -> &'static str {
        match self {
            Self::Available => "Ready",
            Self::DeviceNotEligible => "Not eligible",
            Self::AppleIntelligenceNotEnabled => "Turned off",
            Self::ModelNotReady => "Preparing",
            Self::Unavailable { .. } => "Unavailable",
        }
    }

    pub fn explanation(&self) -> &str {
        match self {
            Self::Available => {
                "Apple’s built-in on-device language model is ready on this Mac \
                 (zero download required)."
            }
            Self::DeviceNotEligible => {
                "This Mac is not eligible for Apple Intelligence. Use Cloak’s built-in \
                 local models instead."
            }
            Self::AppleIntelligenceNotEnabled => {
                "Apple Intelligence is turned off. Turn it on in System Settings → \
                 Apple Intelligence & Siri, or use a Cloak local model."
            }
            Self::ModelNotReady => {
                "macOS is still preparing or downloading Apple Intelligence on this Mac. \
                 Try again once it finishes, or use a Cloak local model."
            }
            Self::Unavailable { detail } => detail.as_str(),
        }
    }

    pub const fn can_open_system_settings(&self) -> bool {
        matches!(
            self,
            Self::AppleIntelligenceNotEnabled | Self::ModelNotReady
        )
    }
}

/// Bounds a local prompt + optional folder excerpts to `max_chars` without breaking UTF-8,
/// matching `0.11.12` `AppleFoundationEngine.boundedPrompt`.
pub fn bound_apple_foundation_prompt(
    user_prompt: &str,
    folder_context: Option<&str>,
    max_chars: usize,
) -> String {
    let cap = max_chars.max(128);
    let trimmed = user_prompt.trim();
    let take_chars = |s: &str, limit: usize| -> String { s.chars().take(limit).collect() };
    let primary_len = trimmed.chars().count();
    if primary_len >= cap {
        return take_chars(trimmed, cap);
    }
    let Some(folder) = folder_context.map(str::trim).filter(|s| !s.is_empty()) else {
        return trimmed.to_owned();
    };
    let open = "[Local Folder Context (RAG)]\n";
    let close = "\n[/Local Folder Context]\n\n";
    let overhead = open.chars().count() + close.chars().count();
    let avail = cap.saturating_sub(primary_len + overhead);
    if avail < 40 {
        return trimmed.to_owned();
    }
    let folder_chars = folder.chars().count();
    let body = if folder_chars <= avail {
        folder.to_owned()
    } else {
        let cut = "\n… [truncated]";
        let keep = avail.saturating_sub(cut.chars().count());
        if keep < 20 {
            return trimmed.to_owned();
        }
        format!("{}{cut}", take_chars(folder, keep))
    };
    format!("{open}{body}{close}{trimmed}")
}

/// Probes real macOS eligibility and, if a verified `cloak-apple-fm` helper path is supplied,
/// queries `cloak-apple-fm --status`. Never reports `Available` unless the helper confirms
/// `SystemLanguageModel.default.availability == .available`.
pub fn probe_apple_foundation_status(verified_helper: Option<&Path>) -> AppleFoundationStatus {
    if !cfg!(target_os = "macos") {
        return AppleFoundationStatus::Unavailable {
            detail: "Apple Foundation Models is available only on Apple Silicon Macs running \
                     macOS 26 or later."
                .into(),
        };
    }
    if !cfg!(target_arch = "aarch64") {
        return AppleFoundationStatus::DeviceNotEligible;
    }
    #[cfg(target_os = "macos")]
    {
        if macos_major_version().is_some_and(|major| major < 26) {
            return AppleFoundationStatus::DeviceNotEligible;
        }
    }
    let Some(helper_path) = verified_helper.filter(|p| p.is_file()) else {
        return AppleFoundationStatus::Unavailable {
            detail: "Apple’s FoundationModels framework is Swift-only and requires a signed \
                     cloak-apple-fm helper binary that is not bundled in this build yet. \
                     Install a Cloak local model in Local → Models to answer locally."
                .into(),
        };
    };
    let output = match Command::new(helper_path)
        .arg("--status")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            crate::wait_child_bounded(
                &mut child,
                std::time::Duration::from_secs(5),
                20,
                || crate::PlatformError::Unavailable("Apple Intelligence did not respond.".into()),
                |err| crate::PlatformError::Unavailable(err.to_string()),
            )
            .map_err(std::io::Error::other)?;
            child.wait_with_output()
        }) {
        Ok(out) => out,
        Err(err) => {
            return AppleFoundationStatus::Unavailable {
                detail: format!("Could not check Apple Foundation Models status: {err}"),
            };
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return AppleFoundationStatus::Unavailable {
            detail: if stderr.is_empty() {
                "Apple Foundation Models helper could not verify on-device readiness.".into()
            } else {
                stderr
            },
        };
    }
    parse_helper_status_line(&String::from_utf8_lossy(&output.stdout))
}

fn parse_helper_status_line(raw: &str) -> AppleFoundationStatus {
    let trimmed = raw.trim();
    let (code, detail) = trimmed
        .split_once('\t')
        .map_or((trimmed, ""), |(c, d)| (c.trim(), d.trim()));
    match code {
        "available" => AppleFoundationStatus::Available,
        "deviceNotEligible" => AppleFoundationStatus::DeviceNotEligible,
        "appleIntelligenceNotEnabled" => AppleFoundationStatus::AppleIntelligenceNotEnabled,
        "modelNotReady" => AppleFoundationStatus::ModelNotReady,
        _ => AppleFoundationStatus::Unavailable {
            detail: if detail.is_empty() {
                "Apple Intelligence is currently unavailable on this Mac.".into()
            } else {
                detail.to_owned()
            },
        },
    }
}

#[cfg(target_os = "macos")]
pub fn macos_major_version() -> Option<u32> {
    use crate::macos::objc::{PoolGuard, cls, ns_string_to_rust, send_ptr};

    let _pool = PoolGuard::push();
    let info_cls = cls(c"NSProcessInfo");
    if info_cls.is_null() {
        return None;
    }
    let info = unsafe { send_ptr(info_cls, c"processInfo") };
    if info.is_null() {
        return None;
    }
    let ver_str = unsafe { ns_string_to_rust(send_ptr(info, c"operatingSystemVersionString")) }?;
    // Format: "Version 26.2.1 (Build ...)" or "Version 15.4 ..."
    let after_ver = ver_str.trim().strip_prefix("Version ").unwrap_or(&ver_str);
    let major_str = after_ver.split('.').next()?.trim();
    major_str.parse::<u32>().ok()
}
