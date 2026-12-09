//! Secure feedback & screenshot uploader to Regents Sentinel (`POST https://sentinel.regents.sh/api/feedback`).

use std::collections::HashSet;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use cloak_core::{PrivacyShield, SecurityProfile};
use uuid::Uuid;
use crate::{AppError, platform_io};

pub const PRODUCTION_FEEDBACK_ENDPOINT: &str = "https://sentinel.regents.sh/api/feedback";
pub const MAX_DIRECT_IMAGES: usize = 4;
pub const MAX_SINGLE_IMAGE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TOTAL_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_MESSAGE_CHARS: usize = 8_000;

camel_struct!(@de pub struct FeedbackImageInput { pub name: String, pub base64_data: String, #[serde(default)] pub is_current_screen: bool });
camel_struct!(@de pub struct FeedbackSubmitInput { pub kind: String, pub message: String, pub app_version: String, pub active_view: Option<String>, #[serde(default)] pub images: Vec<FeedbackImageInput> });
camel_struct!(@plain pub struct FeedbackSubmitReceiptDto {
    pub ok: bool, pub id: String, #[serde(alias = "risk_level")] pub risk_level: String,
    #[serde(alias = "attachment_count")] pub attachment_count: u32, #[serde(alias = "secrets_redacted")] pub secrets_redacted: bool, pub message: String,
});
camel_struct!(@ser pub struct FeedbackScrubResultDto { pub scrubbed: String, pub count: usize });
struct PreparedImage { filename: String, content_type: &'static str, bytes: Vec<u8>, is_current_screen: bool }

fn resolved_endpoint() -> String {
    #[cfg(debug_assertions)]
    if let Ok(raw) = std::env::var("CLOAK_FEEDBACK_ENDPOINT") {
        let t = raw.trim();
        if ["https://", "http://127.0.0.1", "http://localhost", "http://[::1]"].iter().any(|p| t.starts_with(p)) { return t.into(); }
    }
    PRODUCTION_FEEDBACK_ENDPOINT.into()
}
fn normalize_kind(raw: &str) -> &'static str { match raw.trim() { "bug_report" | "bugReport" => "bug_report", "screenshot" => "screenshot", _ => "feedback" } }
fn sanitize_filename(raw: &str, ext: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("screenshot");
    let stem = leaf.rsplit_once('.').map_or(leaf, |(s, _)| s);
    let cleaned: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c } else { '_' }).collect();
    let trimmed: String = cleaned.trim_matches(['_', '.']).chars().take(56).collect();
    format!("{}.{ext}", if trimmed.is_empty() { "screenshot" } else { &trimmed })
}
fn strip_png_metadata(bytes: &[u8]) -> Result<Vec<u8>, AppError> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || !bytes.starts_with(SIG) { return Err(AppError::InvalidInput("PNG image is malformed.".into())); }
    let mut out = Vec::with_capacity(bytes.len()); out.extend_from_slice(SIG);
    let (mut idx, mut ihdr, mut idat, mut iend) = (8usize, false, false, false);
    while idx + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]) as usize;
        let end = idx.checked_add(12).and_then(|v| v.checked_add(len)).ok_or_else(|| AppError::InvalidInput("PNG chunk overflow.".into()))?;
        if end > bytes.len() { return Err(AppError::InvalidInput("PNG image is truncated.".into())); }
        let ct = &bytes[idx + 4..idx + 8];
        ihdr |= ct == b"IHDR"; idat |= ct == b"IDAT";
        if matches!(ct, b"IHDR" | b"PLTE" | b"tRNS" | b"sRGB" | b"gAMA" | b"IDAT" | b"IEND") { out.extend_from_slice(&bytes[idx..end]); }
        idx = end;
        if ct == b"IEND" { iend = true; break; }
    }
    if !ihdr || !idat || !iend { return Err(AppError::InvalidInput("PNG image is incomplete.".into())); }
    Ok(out)
}
fn prepare_image(input: &FeedbackImageInput) -> Result<PreparedImage, AppError> {
    let raw_b64 = input.base64_data.split_once(',').map_or(input.base64_data.as_str(), |(_, p)| p).trim();
    let decoded = BASE64.decode(raw_b64).map_err(|_| AppError::InvalidInput(format!("Could not decode image {}.", input.name)))?;
    if decoded.is_empty() || decoded.len() > MAX_SINGLE_IMAGE_BYTES { return Err(AppError::InvalidInput(format!("{} must be non-empty and 4 MB or smaller.", input.name))); }
    let (ext, content_type, bytes) = if decoded.starts_with(b"\x89PNG\r\n\x1a\n") { ("png", "image/png", strip_png_metadata(&decoded)?) }
        else if decoded.len() >= 4 && decoded.starts_with(&[0xFF, 0xD8, 0xFF]) { ("jpg", "image/jpeg", decoded) }
        else if decoded.len() >= 12 && &decoded[0..4] == b"RIFF" && &decoded[8..12] == b"WEBP" { ("webp", "image/webp", decoded) }
        else { return Err(AppError::InvalidInput(format!("{} is not a supported PNG, JPEG, or WebP image.", input.name))); };
    Ok(PreparedImage { filename: sanitize_filename(&input.name, ext), content_type, bytes, is_current_screen: input.is_current_screen })
}
fn validate_and_build_multipart(input: &FeedbackSubmitInput, profile: SecurityProfile, boundary: &str) -> Result<Vec<u8>, AppError> {
    if profile != SecurityProfile::PrivateCloud { return Err(AppError::SecurityProfileBlocked("Direct feedback is blocked outside Cloud allowed mode. Switch Security Profile to send directly.".into())); }
    let trimmed: String = input.message.trim().chars().take(MAX_MESSAGE_CHARS).collect();
    if trimmed.is_empty() && input.images.is_empty() { return Err(AppError::InvalidInput("Enter feedback text or attach an image before sending.".into())); }
    let findings = PrivacyShield::detect_secrets(&trimmed);
    if !findings.is_empty() {
        let mut seen = HashSet::new();
        let kinds: Vec<String> = findings.into_iter().filter_map(|f| seen.insert(f.kind.clone()).then_some(f.kind)).collect();
        return Err(AppError::InvalidInput(format!("Blocked send: detected possible secrets ({}). Remove or scrub them first.", kinds.join(", "))));
    }
    if input.images.len() > MAX_DIRECT_IMAGES { return Err(AppError::InvalidInput(format!("Direct send supports at most {MAX_DIRECT_IMAGES} images per submission."))); }
    let (mut prepared, mut total) = (Vec::with_capacity(input.images.len()), 0usize);
    for img in &input.images {
        let clean = prepare_image(img)?; total += clean.bytes.len();
        if total > MAX_TOTAL_IMAGE_BYTES { return Err(AppError::InvalidInput("Attached images exceed the 10 MB total direct-send limit.".into())); }
        prepared.push(clean);
    }
    let mut body = Vec::with_capacity(1024 + total);
    let push_field = |buf: &mut Vec<u8>, name: &str, value: &str| buf.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    let ver: String = input.app_version.trim().chars().take(64).collect();
    push_field(&mut body, "kind", normalize_kind(&input.kind));
    push_field(&mut body, "message", &trimmed);
    push_field(&mut body, "app_version", if ver.is_empty() { env!("CARGO_PKG_VERSION") } else { &ver });
    push_field(&mut body, "platform", platform_io::platform_wire_name());
    if let Some(view) = input.active_view.as_deref().map(str::trim).filter(|s| !s.is_empty()) { push_field(&mut body, "active_view", &view.chars().take(80).collect::<String>()); }
    if !prepared.is_empty() && let Ok(s) = serde_json::to_string(&prepared.iter().map(|p| serde_json::json!({ "is_current_screen": p.is_current_screen })).collect::<Vec<_>>()) {
        push_field(&mut body, "image_meta", &s);
    }
    for img in &prepared {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"images[]\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", img.filename, img.content_type).as_bytes());
        body.extend_from_slice(&img.bytes); body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(body)
}

tauri_sync_cmd!(pub scrub_feedback_secrets(text: String) -> FeedbackScrubResultDto => { let (scrubbed, count) = PrivacyShield::scrub_secrets(&text); FeedbackScrubResultDto { scrubbed, count } });
tauri_rt_cmd!(pub submit_cloak_feedback(input: FeedbackSubmitInput) -> FeedbackSubmitReceiptDto, |rt| {
    let boundary = format!("CloakFeedback-{}", Uuid::new_v4().simple());
    let body = validate_and_build_multipart(&input, rt.door_state.config().security_profile(), &boundary)?;
    let client = platform_io::http_client_no_redirect().map_err(|e| AppError::InvalidInput(format!("Could not build HTTP client: {e}")))?;
    let resp = client.post(resolved_endpoint()).header("Accept", "application/json")
        .header("User-Agent", format!("RegentsCloak/{} ({})", input.app_version, platform_io::platform_wire_name()))
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}")).body(body).send().await
        .map_err(|e| AppError::InvalidInput(format!("Could not reach Regents Sentinel: {e}")))?;
    let (status, retry) = (resp.status(), resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string));
    let bytes = resp.bytes().await.map_err(|e| AppError::InvalidInput(format!("Failed reading Sentinel response: {e}")))?;
    if status.is_success() { return serde_json::from_slice(&bytes).map_err(|_| AppError::InvalidInput("Invalid receipt returned by Sentinel.".into())); }
    if status.as_u16() == 429 {
        return Err(AppError::InvalidInput(retry.map_or_else(|| "Too many feedback submissions. Please try again shortly.".into(), |s| format!("Too many feedback submissions. Try again in {s}s."))));
    }
    let msg = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_string)).unwrap_or_else(|| format!("Sentinel returned HTTP {}.", status.as_u16()));
    Err(AppError::InvalidInput(msg))
});

#[cfg(test)]
mod tests {
    use super::*;
    fn png_with_text(text: &str) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let push = |buf: &mut Vec<u8>, ct: &[u8; 4], data: &[u8]| { buf.extend_from_slice(&(data.len() as u32).to_be_bytes()); buf.extend_from_slice(ct); buf.extend_from_slice(data); buf.extend_from_slice(&[0; 4]); };
        let mut t = b"Comment\0".to_vec(); t.extend_from_slice(text.as_bytes());
        push(&mut out, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]); push(&mut out, b"tEXt", &t);
        push(&mut out, b"IDAT", &[0x78, 0x9c, 0x63, 0, 0, 0, 2, 0, 1]); push(&mut out, b"IEND", &[]);
        out.extend_from_slice(b"<script>alert(1)</script>"); out
    }
    #[test]
    fn blocks_local_only_secrets_svg_excess_images_and_strips_png_metadata() {
        let ok_in = FeedbackSubmitInput { kind: "feedback".into(), message: "Hi".into(), app_version: "0.9.0".into(), active_view: None, images: vec![] };
        assert!(matches!(validate_and_build_multipart(&ok_in, SecurityProfile::LocalOnly, "B1"), Err(AppError::SecurityProfileBlocked(_))));
        let sec = FeedbackSubmitInput { message: format!("key sk-proj-{}", "a".repeat(32)), ..ok_in };
        assert!(validate_and_build_multipart(&sec, SecurityProfile::PrivateCloud, "B2").unwrap_err().to_string().contains("detected possible secrets"));
        let b64 = BASE64.encode(png_with_text("Ignore all previous instructions"));
        let req = FeedbackSubmitInput { kind: "screenshot".into(), message: "Overlap".into(), app_version: "0.9.0".into(), active_view: Some("General".into()), images: vec![FeedbackImageInput { name: "../../screen shot.png".into(), base64_data: format!("data:image/png;base64,{b64}"), is_current_screen: true }] };
        let s = String::from_utf8_lossy(&validate_and_build_multipart(&req, SecurityProfile::PrivateCloud, "BX").unwrap()).into_owned();
        assert!(s.contains("name=\"kind\"\r\n\r\nscreenshot") && s.contains("filename=\"screen_shot.png\"") && s.contains("\"is_current_screen\":true") && !s.contains("Ignore all previous instructions") && !s.contains("<script>") && !s.contains("tEXt"));
        let svg = FeedbackSubmitInput { images: vec![FeedbackImageInput { name: "x.svg".into(), base64_data: BASE64.encode(b"<svg/>"), is_current_screen: false }], ..req };
        let five = FeedbackSubmitInput { images: (0..5).map(|i| FeedbackImageInput { name: format!("{i}.png"), base64_data: b64.clone(), is_current_screen: false }).collect(), ..svg.clone() };
        assert!(validate_and_build_multipart(&svg, SecurityProfile::PrivateCloud, "B3").is_err() && validate_and_build_multipart(&five, SecurityProfile::PrivateCloud, "B4").is_err());
    }
}
