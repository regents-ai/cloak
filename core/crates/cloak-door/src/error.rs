use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Cloak Incognito HTTP failure matching `Failure.swift` 1:1.
/// Emits either OpenAI's error envelope or Anthropic's error envelope,
/// always with `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorFailure {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub retry_after: Option<HeaderValue>,
    /// What went wrong underneath, for this session's log alone; never sent
    /// to an app or shown, and never a key or a message's text.
    pub detail: String,
}

impl DoorFailure {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into(), retry_after: None, detail: String::new() }
    }
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self { self.detail = detail.into(); self }
    pub(crate) fn bad_request(code: &'static str, msg: impl Into<String>) -> Self { Self::new(StatusCode::BAD_REQUEST, code, msg) }
    pub(crate) fn forbidden(code: &'static str, msg: impl Into<String>) -> Self { Self::new(StatusCode::FORBIDDEN, code, msg) }
    pub(crate) fn not_found(code: &'static str, msg: impl Into<String>) -> Self { Self::new(StatusCode::NOT_FOUND, code, msg) }
    pub(crate) fn conflict(code: &'static str, msg: impl Into<String>) -> Self { Self::new(StatusCode::CONFLICT, code, msg) }
    // A client must change its request or settings first. Claude Code 2.1.330 replays 400/422
    // and reports 403 as a login failure, even when a provider has already processed the request.
    pub(crate) fn precondition(code: &'static str, msg: impl Into<String>) -> Self {
        Self::new(StatusCode::PRECONDITION_FAILED, code, msg)
    }
    pub(crate) fn unprocessable(code: &'static str, msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, msg)
    }
    pub(crate) fn bad_gateway(code: &'static str, msg: impl Into<String>) -> Self { Self::new(StatusCode::BAD_GATEWAY, code, msg) }
    pub fn unavailable(code: &'static str, msg: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code, msg)
    }
    pub(crate) fn internal(code: &'static str, msg: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, code, msg)
    }
    pub(crate) fn from_u16(status: u16, fallback: StatusCode, code: &'static str, msg: impl Into<String>) -> Self {
        Self::new(StatusCode::from_u16(status).unwrap_or(fallback), code, msg)
    }

    pub(crate) fn with_retry_after(mut self, value: &str) -> Self {
        let value = value.trim();
        if let Ok(seconds) = value.parse::<u64>() {
            self.retry_after = Some(HeaderValue::from(seconds));
            let unit = if seconds == 1 { "second" } else { "seconds" };
            self.message.push_str(&format!(" Try again in {seconds} {unit}."));
        } else if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
            let time = date.to_utc().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
            self.retry_after = HeaderValue::from_str(&time).ok();
            self.message.push_str(&format!(" Try again after {time}."));
        }
        self
    }

    pub(crate) fn boundless_unavailable() -> Self {
        Self::unavailable("boundless_x402_unavailable", "Select Boundless Base in Cloak and request a text chat.")
    }
    pub fn invalid(message: impl Into<String>) -> Self { Self::bad_request("invalid_request_error", message) }
    /// A request Cloak could not read or write out before sending it.
    pub fn unreadable_request(detail: impl Into<String>) -> Self {
        Self::invalid("Cloak couldn't read this request, so nothing was sent. Try again.").with_detail(detail)
    }
    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "Use the pass Cloak showed when this app was added, as Authorization: Bearer or x-api-key.",
        )
    }
    pub fn browser_origin_denied() -> Self {
        Self::forbidden("browser_origin_denied", "Cloak does not answer web pages. Connect from an app on this device.")
    }
    pub fn security_profile_blocked(message: impl Into<String>) -> Self { Self::forbidden("security_profile_blocked", message) }
    pub fn connected_apps_paused() -> Self {
        Self::unavailable(
            "connected_apps_paused",
            "Connected apps are paused in Cloak. Resume connected apps to allow new requests.",
        )
    }
    pub fn app_paused(app_name: &str) -> Self {
        Self::unavailable(
            "app_paused",
            format!("Connected app ‘{app_name}’ is paused in Cloak. Resume it in Connected Apps to allow new requests."),
        )
    }
    pub fn request_too_large() -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", "The request is over 8 MiB.")
    }
    pub fn unsupported_media_type() -> Self {
        Self::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type", "Send JSON with Content-Type: application/json.")
    }
    pub fn secret_blocked(message: impl Into<String>) -> Self { Self::bad_request("secret_blocked", message) }
    pub fn payment_required(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYMENT_REQUIRED, code, message)
    }
    pub fn cancelled(message: impl Into<String>) -> Self { Self::unavailable("request_cancelled", message) }
    pub fn invalid_upstream() -> Self {
        Self::bad_gateway("invalid_upstream_response", "Cloak couldn't read the provider's answer. Try again.")
    }

    pub fn into_http_response(self, anthropic: bool) -> Response {
        let payload = if anthropic {
            let error_type = match self.status.as_u16() {
                401 => "authentication_error",
                403 => "permission_error",
                404 => "not_found_error",
                413 => "request_too_large",
                429 => "rate_limit_error",
                500..=599 => "api_error",
                _ => "invalid_request_error",
            };
            json!({"type": "error", "error": {"type": error_type, "cloak_code": self.code, "message": self.message}})
        } else {
            json!({"error": {"message": self.message, "type": self.code, "code": self.code, "param": null}})
        };
        let mut resp = (self.status, serde_json::to_vec(&payload).unwrap_or_default()).into_response();
        let headers = resp.headers_mut();
        if let Some(value) = self.retry_after { headers.insert(header::RETRY_AFTER, value); }
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        if let Ok(v) = HeaderValue::from_str(self.code) {
            headers.insert(header::HeaderName::from_static("x-cloak-error-code"), v);
        }
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        resp
    }
}
