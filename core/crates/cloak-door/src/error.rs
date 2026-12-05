use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// CloakDoor HTTP failure matching `Failure.swift` 1:1.
/// Emits either OpenAI's error envelope or Anthropic's error envelope,
/// always with `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorFailure {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl DoorFailure {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request_error", message)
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

    pub fn invalid_upstream() -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "invalid_upstream_response",
            "The provider's answer did not read.",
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
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer"),
            );
        }
        resp
    }
}
