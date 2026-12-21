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
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
            detail: String::new(),
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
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
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "boundless_x402_unavailable",
            "Select Boundless Base in Cloak and request a text chat.")
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request_error", message)
    }

    /// A request Cloak could not read or write out before sending it.
    pub fn unreadable_request(detail: impl Into<String>) -> Self {
        Self::invalid("Cloak couldn't read this request, so nothing was sent. Try again.")
            .with_detail(detail)
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "Use the pass Cloak showed when this app was added, as Authorization: Bearer or x-api-key.",
        )
    }

    pub fn browser_origin_denied() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "browser_origin_denied",
            "Cloak does not answer web pages. Connect from an app on this device.",
        )
    }

    pub fn security_profile_blocked(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "security_profile_blocked", message)
    }

    pub fn connected_apps_paused() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "connected_apps_paused",
            "Connected apps are paused in Cloak. Resume connected apps to allow new requests.",
        )
    }

    pub fn app_paused(app_name: &str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "app_paused",
            format!(
                "Connected app ‘{app_name}’ is paused in Cloak. Resume it in Connected Apps to allow new requests."
            ),
        )
    }

    pub fn request_too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            "The request is over 8 MiB.",
        )
    }

    pub fn unsupported_media_type() -> Self {
        Self::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Send JSON with Content-Type: application/json.",
        )
    }

    pub fn secret_blocked(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "secret_blocked", message)
    }

    pub fn payment_required(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYMENT_REQUIRED, code, message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "request_cancelled", message)
    }

    pub fn invalid_upstream() -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "invalid_upstream_response",
            "Cloak couldn't read the provider's answer. Try again.",
        )
    }

    pub fn into_http_response(self, anthropic: bool) -> Response {
        let body = if anthropic {
            let error_type = match self.status.as_u16() {
                401 => "authentication_error",
                403 => "permission_error",
                404 => "not_found_error",
                413 => "request_too_large",
                429 => "rate_limit_error",
                500..=599 => "api_error",
                _ => "invalid_request_error",
            };
            serde_json::to_vec(&json!({
                "type": "error",
                "error": {
                    "type": error_type,
                    "cloak_code": self.code,
                    "message": self.message,
                }
            }))
            .unwrap_or_default()
        } else {
            serde_json::to_vec(&json!({
                "error": {
                    "message": self.message,
                    "type": self.code,
                    "code": self.code,
                    "param": null,
                }
            }))
            .unwrap_or_default()
        };

        let mut resp = (self.status, body).into_response();
        let headers = resp.headers_mut();
        if let Some(value) = self.retry_after {
            headers.insert(header::RETRY_AFTER, value);
        }
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Ok(code_hdr) = HeaderValue::from_str(self.code) {
            headers.insert(
                header::HeaderName::from_static("x-cloak-error-code"),
                code_hdr,
            );
        }
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer"),
            );
        }
        resp
    }
}
