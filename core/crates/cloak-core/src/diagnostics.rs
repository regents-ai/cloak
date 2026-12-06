//! Local-only redacted diagnostic report scrubber (`CloakControl/DiagnosticReport.swift`, plan row 60).
//!
//! Applies the Mac's rules in the Mac's order, after Cloak's secret scrubber, and before
//! any line is truncated or shown: user folders, auth headers, JWTs, Cloak passes, API
//! keys, signatures and long hex, wallet addresses, emails, IPv4 and IPv6 addresses.
//! Windows adds its own user folder forms (`C:\Users\name`, JSON-escaped or with `/`).

use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::privacy_shield::PrivacyShield;

struct DiagnosticPatterns {
    user_folder: Regex,
    auth_header: Regex,
    bare_credential: Regex,
    jwt: Regex,
    cloak_pass: Regex,
    venice_key: Regex,
    prefixed_key: Regex,
    sk_dash_key: Regex,
    email: Regex,
    ipv4: Regex,
    ipv6_group: Regex,
}

fn patterns() -> &'static DiagnosticPatterns {
    static PATTERNS: OnceLock<DiagnosticPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| DiagnosticPatterns {
        user_folder: Regex::new(r#"(?i)([A-Z]:)?([\\/]+)(Users|home)([\\/]+)[^\\/\s"':;]+"#)
            .unwrap(),
        auth_header: Regex::new(
            r#"(?i)\b(authorization\s*[:=])\s*(?:(?:bearer|basic|token)\s+)?[^\s,;"']+"#,
        )
        .unwrap(),
        bare_credential: Regex::new(
            r"(?i)\b(Bearer|Basic|X-API-Key:|PAYMENT-SIGNATURE:|SIGN-IN-WITH-X:)\s+[A-Za-z0-9._~+/=-]{8,}",
        )
        .unwrap(),
        jwt: Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b").unwrap(),
        cloak_pass: Regex::new(r"\bcloak-[0-9a-fA-F]{16,}\b").unwrap(),
        venice_key: Regex::new(r"\bVENICE-INFERENCE-KEY-[A-Za-z0-9_-]{8,}\b").unwrap(),
        prefixed_key: Regex::new(r"\b(?:sk|vk|nk|ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_-]{8,}\b")
            .unwrap(),
        sk_dash_key: Regex::new(r"\bsk-[A-Za-z0-9_-]{12,}\b").unwrap(),
        email: Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b").unwrap(),
        ipv4: Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap(),
        ipv6_group: Regex::new(r"^(?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}$").unwrap(),
    })
}

/// Redacts sensitive material from a diagnostic line or text block.
pub fn redact_diagnostic_text(raw: &str) -> String {
    let (scrubbed, _) = PrivacyShield::scrub_secrets(raw);
    let p = patterns();
    let mut s = p
        .user_folder
        .replace_all(&scrubbed, "${1}${2}${3}${4}<redacted>")
        .into_owned();
    s = p.auth_header.replace_all(&s, "${1} <redacted-secret>").into_owned();
    s = p.bare_credential.replace_all(&s, "${1} <redacted-secret>").into_owned();
    s = p.jwt.replace_all(&s, "<redacted-jwt>").into_owned();
    s = p.cloak_pass.replace_all(&s, "<redacted-cloak-pass>").into_owned();
    s = p.venice_key.replace_all(&s, "<redacted-key>").into_owned();
    s = p.prefixed_key.replace_all(&s, "<redacted-key>").into_owned();
    s = p.sk_dash_key.replace_all(&s, "<redacted-key>").into_owned();
    s = redact_hex_runs(&s);
    s = p.email.replace_all(&s, "<redacted-email>").into_owned();
    s = p
        .ipv4
        .replace_all(&s, |caps: &Captures<'_>| {
            let ip = &caps[0];
            let valid = ip.split('.').all(|octet| octet.parse::<u16>().is_ok_and(|n| n <= 255));
            if !valid || ip == "127.0.0.1" || ip == "0.0.0.0" {
                ip.to_string()
            } else {
                "<redacted-ip>".to_string()
            }
        })
        .into_owned();
    redact_ipv6_runs(&s, &p.ipv6_group)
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

/// The Mac's three hex rules over whole hex runs, as its look-around patterns read them:
/// 128 to 132 digits are a signature, exactly 64 are a key or hash, and `0x` with exactly
/// 40 is a wallet address. A `0x` counts only when no hex digit comes before its `0`.
fn redact_hex_runs(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_hexdigit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
            i += 1;
        }
        let len = i - start;
        let prefixed = start >= 2
            && &bytes[start - 2..start] == b"0x"
            && (start == 2 || !bytes[start - 3].is_ascii_hexdigit());
        let replacement = match len {
            128..=132 => Some("<redacted-sig>"),
            64 => Some("<redacted-hex>"),
            40 if prefixed => Some("0x<redacted-address>"),
            _ => None,
        };
        if let Some(text) = replacement {
            let from = if prefixed { start - 2 } else { start };
            out.push_str(&s[copied..from]);
            out.push_str(text);
            copied = i;
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// The Mac's IPv6 rule: a whole run of hex digits and colons made of two to eight
/// groups of one to four digits. Clock times such as `21:57:21` match it, as on the Mac.
fn redact_ipv6_runs(s: &str, group: &Regex) -> String {
    let is_part = |b: u8| b.is_ascii_hexdigit() || b == b':';
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !is_part(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_part(bytes[i]) {
            i += 1;
        }
        if group.is_match(&s[start..i]) {
            out.push_str(&s[copied..start]);
            out.push_str("<redacted-ipv6>");
            copied = i;
        }
    }
    out.push_str(&s[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_redaction_leaves_no_secret_behind() {
        let signature = "ab".repeat(65);
        let hash = "cd".repeat(32);
        let address = format!("0x{}", "1f".repeat(20));
        let secrets = [
            "alice".to_string(),
            "bob".to_string(),
            "carol".to_string(),
            "dave".to_string(),
            "eyJhbGciOiJIUzI1NiJ9".to_string(),
            "cloak-0123456789abcdef0123456789abcdef".to_string(),
            "VENICE-INFERENCE-KEY-abcdefgh1234".to_string(),
            "ghp_abcdefgh12345678".to_string(),
            "sk-abcdefghijkl1234".to_string(),
            "dXNlcjpwYXNzd29yZA==".to_string(),
            "paysig123456789".to_string(),
            "apikey12345678".to_string(),
            signature.clone(),
            hash.clone(),
            address.clone(),
            "alice@example.com".to_string(),
            "203.0.113.42".to_string(),
            "2001:db8:85a3:0:0:8a2e:370:7334".to_string(),
        ];
        let sample = format!(
            concat!(
                r"Path C:\Users\alice\AppData, ",
                r#"{{"home":"C:\\Users\\bob\\x"}} C:/Users/carol/y /Users/dave/docs "#,
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.abcdefghij12345 ",
                "authorization=Basic dXNlcjpwYXNzd29yZA== ",
                "PAYMENT-SIGNATURE: paysig123456789 X-API-Key: apikey12345678 ",
                "cloak-0123456789abcdef0123456789abcdef VENICE-INFERENCE-KEY-abcdefgh1234 ",
                "ghp_abcdefgh12345678 sk-abcdefghijkl1234 sig_{sig} hash={hash} to {address} ",
                "alice@example.com 127.0.0.1 203.0.113.42 [2001:db8:85a3:0:0:8a2e:370:7334]"
            ),
            sig = signature,
            hash = hash,
            address = address,
        );
        let out = redact_diagnostic_text(&sample);
        for secret in &secrets {
            assert!(!out.contains(secret.as_str()), "{secret} survived in {out}");
        }
        assert!(out.contains("127.0.0.1"));
        assert!(out.contains("0x<redacted-address>"));

        let cut = redact_and_truncate_line(&format!("{} {}", "x".repeat(230), address), 240);
        assert!(!cut.contains(&address[..12]));
    }
}
