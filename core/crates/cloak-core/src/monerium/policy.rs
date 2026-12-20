//! Single-source Monerium network egress, pinned-origin HTTPS/loopback guard,
//! Tor SOCKS5h enforcement, and Production mainnet safety policy.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::monerium::types::{MoneriumEnvironment, MoneriumError};
use crate::regents_work::validate_tor_socks_proxy;
use crate::security_profile::SecurityProfile;

pub const MONERIUM_API_V2_ACCEPT: &str = "application/vnd.monerium.api-v2+json";
pub const MONERIUM_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const MONERIUM_MAX_URL_LEN: usize = 2_048;

const ALLOWED_MONERIUM_PATHS: &[&str] = &[
    "/auth",
    "/auth/token",
    "/auth/context",
    "/profiles",
    "/addresses",
    "/ibans",
    "/balances",
    "/orders",
    "/tokens",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneriumEgressDecision {
    pub allowed: bool,
    pub use_tor: bool,
    pub environment: MoneriumEnvironment,
    pub production_opt_in_required: bool,
    pub code: String,
    pub reason: Option<String>,
    pub privacy_notice: String,
}

/// Evaluates whether Monerium API v2 traffic may proceed under Cloak's global
/// Security Profile, Strict Offline Session, Tor circuit posture, and Production gate.
///
/// - `Offline Session` -> always blocked (`offline_session_active`).
/// - `LocalOnly` -> always blocked (`local_only_profile`).
/// - `AnonCloud` -> blocked (`anon_profile_kyc_linked`) because Monerium requires a KYC-verified
///   regulated IBAN account that inherently links identity to the linked wallet address.
/// - `PrivateCloud` -> allowed (over Tor `socks5h://` / Unix socket when `prefer_tor == true`,
///   blocking if Tor is requested but not running — zero silent clearnet downgrade!).
/// - `Production` requires `production_opted_in == true` for live API writes/execution.
pub fn evaluate_monerium_egress(
    profile: SecurityProfile,
    offline_enforced: bool,
    prefer_tor: bool,
    tor_socks_proxy: Option<&str>,
    env: MoneriumEnvironment,
    production_opted_in: bool,
    is_consequential_write: bool,
) -> MoneriumEgressDecision {
    let privacy_notice = concat!(
        "Monerium links a KYC-verified SEPA IBAN to your chosen wallet address. ",
        "Cloak keeps your private keys and OAuth tokens sealed locally and routes ",
        "traffic according to your global Security Profile."
    )
    .to_string();
    let deny = |code: &str, msg: &str, prod_req: bool| MoneriumEgressDecision {
        allowed: false,
        use_tor: false,
        environment: env,
        production_opt_in_required: prod_req,
        code: code.to_string(),
        reason: Some(msg.to_string()),
        privacy_notice: privacy_notice.clone(),
    };

    if offline_enforced {
        return deny(
            "offline_session_active",
            "Strict Offline Session is active — all Monerium API requests are paused.",
            env.is_production() && !production_opted_in,
        );
    }
    match profile {
        SecurityProfile::LocalOnly => deny(
            "local_only_profile",
            "Local only blocks Monerium network access. Switch Connections to All modes.",
            env.is_production() && !production_opted_in,
        ),
        SecurityProfile::AnonCloud => deny(
            "anon_profile_kyc_linked",
            concat!(
                "Monerium uses a KYC-verified SEPA IBAN linked to your wallet address, ",
                "so it is paused under Anon only. Switch Connections to All modes to connect."
            ),
            env.is_production() && !production_opted_in,
        ),
        SecurityProfile::PrivateCloud => {
            if env.is_production() && is_consequential_write && !production_opted_in {
                return deny(
                    "production_opt_in_required",
                    "Production moves live EUR on mainnet. Enable Production safety opt-in and confirm with owner verification first.",
                    true,
                );
            }
            if prefer_tor {
                let raw = tor_socks_proxy.map(str::trim).unwrap_or("");
                if raw.is_empty() {
                    return deny(
                        "tor_not_running",
                        "Tor routing is active, but no Tor circuit is running. Start Tor before contacting Monerium.",
                        env.is_production() && !production_opted_in,
                    );
                }
                let lower = raw.to_ascii_lowercase();
                let is_remote_dns = lower.starts_with("socks5h://") || raw.starts_with('/');
                if !is_remote_dns
                    || validate_tor_socks_proxy(true, Some(raw), "invalid_tor_proxy").is_err()
                {
                    return deny(
                        "invalid_tor_proxy",
                        "Tor proxy must use socks5h:// (remote DNS) or a verified local Tor Unix socket.",
                        env.is_production() && !production_opted_in,
                    );
                }
                MoneriumEgressDecision {
                    allowed: true,
                    use_tor: true,
                    environment: env,
                    production_opt_in_required: env.is_production() && !production_opted_in,
                    code: "allowed_tor".into(),
                    reason: None,
                    privacy_notice,
                }
            } else {
                MoneriumEgressDecision {
                    allowed: true,
                    use_tor: false,
                    environment: env,
                    production_opt_in_required: env.is_production() && !production_opted_in,
                    code: "allowed_direct".into(),
                    reason: None,
                    privacy_notice,
                }
            }
        }
    }
}

fn has_path_traversal(raw: &str) -> bool {
    if raw.contains('\0') {
        return true;
    }
    let before_query = raw.split(&['?', '#'][..]).next().unwrap_or(raw);
    let path_part = match before_query.find("://") {
        Some(idx) => {
            let rest = &before_query[idx + 3..];
            rest.find('/').map(|s| &rest[s..]).unwrap_or("")
        }
        None => before_query,
    };
    let lower = path_part.to_ascii_lowercase();
    lower.contains("..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains('\\')
}

fn is_allowed_monerium_path(path: &str) -> bool {
    ALLOWED_MONERIUM_PATHS.iter().any(|prefix| {
        path == *prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Validates a Monerium API v2 URL against pinned HTTPS origins (`api.monerium.dev` for Sandbox,
/// `api.monerium.app` for Production), disallowing userinfo, non-443 ports, path traversal,
/// and cross-environment host swaps. Loopback `http://127.0.0.1:<port>` is permitted ONLY when
/// `loopback_override_origin` explicitly matches in tests.
pub fn validate_monerium_api_url(
    raw_url: &str,
    env: MoneriumEnvironment,
    loopback_override_origin: Option<&str>,
) -> Result<Url, MoneriumError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > MONERIUM_MAX_URL_LEN {
        return Err(MoneriumError::DisallowedUrl(
            "URL is empty or exceeds 2048 bytes".into(),
        ));
    }
    if has_path_traversal(trimmed) {
        return Err(MoneriumError::DisallowedUrl(
            "path traversal sequence rejected".into(),
        ));
    }
    let url =
        Url::parse(trimmed).map_err(|_| MoneriumError::DisallowedUrl("malformed URL".into()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(MoneriumError::DisallowedUrl(
            "embedded URL credentials are forbidden".into(),
        ));
    }
    let path = url.path();
    if !is_allowed_monerium_path(path) {
        return Err(MoneriumError::DisallowedUrl(format!(
            "path '{path}' is outside Monerium API v2 allowlist"
        )));
    }
    if let Some(override_origin) = loopback_override_origin {
        let origin = url.origin().ascii_serialization();
        let host = url.host_str().unwrap_or("");
        if url.scheme() == "http" && host == "127.0.0.1" && origin == override_origin {
            return Ok(url);
        }
    }
    if url.scheme() != "https" {
        return Err(MoneriumError::DisallowedUrl(
            "HTTPS is required for Monerium API endpoints".into(),
        ));
    }
    if url.port().is_some_and(|p| p != 443) {
        return Err(MoneriumError::DisallowedUrl(
            "non-standard HTTPS port rejected".into(),
        ));
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if host != env.host() {
        return Err(MoneriumError::DisallowedUrl(format!(
            "host '{host}' does not match pinned Monerium {} host '{}'",
            env.as_str(),
            env.host()
        )));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn egress_policy_enforces_local_anon_offline_tor_and_production_gate() {
        let offline = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            true,
            false,
            None,
            MoneriumEnvironment::Sandbox,
            false,
            false,
        );
        assert!(!offline.allowed);
        assert_eq!(offline.code, "offline_session_active");

        let local = evaluate_monerium_egress(
            SecurityProfile::LocalOnly,
            false,
            false,
            None,
            MoneriumEnvironment::Sandbox,
            false,
            false,
        );
        assert!(!local.allowed);
        assert_eq!(local.code, "local_only_profile");

        let anon = evaluate_monerium_egress(
            SecurityProfile::AnonCloud,
            false,
            true,
            Some("socks5h://127.0.0.1:9050"),
            MoneriumEnvironment::Sandbox,
            false,
            false,
        );
        assert!(!anon.allowed);
        assert_eq!(anon.code, "anon_profile_kyc_linked");

        let no_tor = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            None,
            MoneriumEnvironment::Sandbox,
            false,
            false,
        );
        assert!(!no_tor.allowed);
        assert_eq!(no_tor.code, "tor_not_running");

        let plain_socks5 = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            Some("socks5://127.0.0.1:9050"),
            MoneriumEnvironment::Sandbox,
            false,
            false,
        );
        assert!(!plain_socks5.allowed);
        assert_eq!(plain_socks5.code, "invalid_tor_proxy");

        let ok_tor = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            true,
            Some("socks5h://127.0.0.1:9050"),
            MoneriumEnvironment::Sandbox,
            false,
            true,
        );
        assert!(ok_tor.allowed);
        assert!(ok_tor.use_tor);

        let prod_blocked = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            false,
            None,
            MoneriumEnvironment::Production,
            false,
            true,
        );
        assert!(!prod_blocked.allowed);
        assert_eq!(prod_blocked.code, "production_opt_in_required");

        let prod_allowed = evaluate_monerium_egress(
            SecurityProfile::PrivateCloud,
            false,
            false,
            None,
            MoneriumEnvironment::Production,
            true,
            true,
        );
        assert!(prod_allowed.allowed);
    }

    #[test]
    fn url_validator_pins_origins_and_blocks_ssrf_and_cross_env_hosts() {
        assert!(
            validate_monerium_api_url(
                "https://api.monerium.dev/ibans",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_ok()
        );
        assert!(
            validate_monerium_api_url(
                "https://api.monerium.app/orders",
                MoneriumEnvironment::Production,
                None,
            )
            .is_ok()
        );
        // Cross-environment host swap must fail!
        assert!(
            validate_monerium_api_url(
                "https://api.monerium.app/orders",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
        // HTTP downgrade, userinfo, non-443 port, path traversal, arbitrary host must fail!
        assert!(
            validate_monerium_api_url(
                "http://api.monerium.dev/ibans",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
        assert!(
            validate_monerium_api_url(
                "https://user:pass@api.monerium.dev/ibans",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
        assert!(
            validate_monerium_api_url(
                "https://api.monerium.dev:8443/ibans",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
        assert!(
            validate_monerium_api_url(
                "https://api.monerium.dev/ibans/../admin",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
        assert!(
            validate_monerium_api_url(
                "https://evil.example/ibans",
                MoneriumEnvironment::Sandbox,
                None,
            )
            .is_err()
        );
    }
}
