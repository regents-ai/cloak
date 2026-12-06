//! Local-only redacted diagnostic report scrubber (`CloakControl/DiagnosticReport.swift`, plan row 60).
//!
//! Redacts user paths, auth headers, JWTs, API/wallet keys, EVM addresses, emails,
//! and non-loopback IP addresses BEFORE any line is truncated or shown to the user.

use std::sync::OnceLock;

use regex::Regex;

use crate::privacy_shield::PrivacyShield;

struct DiagnosticPatterns {
    unix_home: Regex,
    win_home: Regex,
    auth_header: Regex,
    jwt: Regex,
    cloak_key: Regex,
    venice_key: Regex,
    long_hex_sig: Regex,
    hex_64: Regex,
    evm_addr: Regex,
    email: Regex,
    ipv4: Regex,
}

fn patterns() -> &'static DiagnosticPatterns {
    static PATTERNS: OnceLock<DiagnosticPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| DiagnosticPatterns {
        unix_home: Regex::new(r"/(?:Users|home)/[^/\s:]+").unwrap(),
        win_home: Regex::new(r"(?i)[A-Z]:\\Users\\[^\\\s:]+").unwrap(),
        auth_header: Regex::new(r"(?i)(authorization\s*[:=]\s*)(?:bearer\s+)?[^\s,;]+").unwrap(),
        jwt: Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b").unwrap(),
        cloak_key: Regex::new(r"\bcloak-[0-9a-fA-F]{16,}\b").unwrap(),
        venice_key: Regex::new(r"\bVENICE-INFERENCE-KEY-[A-Za-z0-9_-]{8,}\b").unwrap(),
        long_hex_sig: Regex::new(r"\b(?:0x)?[0-9a-fA-F]{128,132}\b").unwrap(),
        hex_64: Regex::new(r"\b(?:0x)?[0-9a-fA-F]{64}\b").unwrap(),
        evm_addr: Regex::new(r"\b0x[0-9a-fA-F]{40}\b").unwrap(),
        email: Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b").unwrap(),
        ipv4: Regex::new(r"\b(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})\b").unwrap(),
    })
}

/// Redacts sensitive material from a diagnostic line or text block.
pub fn redact_diagnostic_text(raw: &str) -> String {
    let (mut s, _) = PrivacyShield::scrub_secrets(raw);
    let p = patterns();
    s = p.win_home.replace_all(&s, r"C:\Users\<redacted>").into_owned();
    s = p.unix_home.replace_all(&s, "/Users/<redacted>").into_owned();
    s = p.auth_header.replace_all(&s, "${1}<redacted>").into_owned();
    s = p.jwt.replace_all(&s, "<redacted-jwt>").into_owned();
    s = p.cloak_key.replace_all(&s, "<redacted-cloak-key>").into_owned();
    s = p.venice_key.replace_all(&s, "<redacted-venice-key>").into_owned();
    s = p.long_hex_sig.replace_all(&s, "<redacted-sig>").into_owned();
    s = p.hex_64.replace_all(&s, "<redacted-hex64>").into_owned();
    s = p.evm_addr.replace_all(&s, "<redacted-address>").into_owned();
    s = p.email.replace_all(&s, "<redacted-email>").into_owned();
    s = p
        .ipv4
        .replace_all(&s, |caps: &regex::Captures<'_>| {
            let ip = &caps[1];
            if ip.starts_with("127.") || ip == "0.0.0.0" {
                ip.to_string()
            } else {
                "<redacted-ip>".to_string()
            }
        })
        .into_owned();
    s
}

/// Redacts `line` FIRST, then truncates to `max_chars` (preserving redaction guarantees).
pub fn redact_and_truncate_line(line: &str, max_chars: usize) -> String {
    let redacted = redact_diagnostic_text(line);
    let mut chars = redacted.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_redaction_strips_paths_keys_addresses_and_non_loopback_ips() {
        let sample = concat!(
            r"Path C:\Users\alice\AppData and /Users/alice/docs ",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.abcdefghij12345 ",
            "cloak-0123456789abcdef0123456789abcdef ",
            "0x1111111111111111111111111111111111111111 ",
            "alice@example.com 127.0.0.1 203.0.113.42"
        );
        let out = redact_diagnostic_text(sample);
        assert!(!out.contains("alice"));
        assert!(!out.contains("eyJhbGci"));
        assert!(!out.contains("cloak-0123456789abcdef"));
        assert!(!out.contains("0x1111111111111111111111111111111111111111"));
        assert!(!out.contains("alice@example.com"));
        assert!(!out.contains("203.0.113.42"));
        assert!(out.contains("127.0.0.1"));
    }
}
