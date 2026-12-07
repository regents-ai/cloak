//! Local-only redacted diagnostic report scrubber (`CloakControl/DiagnosticReport.swift`).

use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::privacy_shield::PrivacyShield;

struct DiagnosticPatterns {
    pre_hex: Vec<(Regex, &'static str)>,
    email: Regex,
    ipv4: Regex,
    ipv6_group: Regex,
}

fn patterns() -> &'static DiagnosticPatterns {
    static PATTERNS: OnceLock<DiagnosticPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| DiagnosticPatterns {
        pre_hex: [
            (r#"(?i)([A-Z]:)?([\\/]+)(Users|home)([\\/]+)[^\\/\s"':;]+"#, "${1}${2}${3}${4}<redacted>"),
            (r#"(?i)\b(authorization\s*[:=])\s*(?:(?:bearer|basic|token)\s+)?[^\s,;"']+"#, "${1} <redacted-secret>"),
            (r"(?i)\b(Bearer|Basic|X-API-Key:|PAYMENT-SIGNATURE:|SIGN-IN-WITH-X:)\s+[A-Za-z0-9._~+/=-]{8,}", "${1} <redacted-secret>"),
            (r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b", "<redacted-jwt>"),
            (r"\bcloak-[0-9a-fA-F]{16,}\b", "<redacted-cloak-pass>"),
            (r"\bVENICE-INFERENCE-KEY-[A-Za-z0-9_-]{8,}\b", "<redacted-key>"),
            (r"\b(?:sk|vk|nk|ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_-]{8,}\b", "<redacted-key>"),
            (r"\bsk-[A-Za-z0-9_-]{12,}\b", "<redacted-key>"),
        ]
        .into_iter()
        .map(|(pat, rep)| (Regex::new(pat).unwrap(), rep))
        .collect(),
        email: Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b").unwrap(),
        ipv4: Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap(),
        ipv6_group: Regex::new(r"^(?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}$").unwrap(),
    })
}

/// Redacts sensitive material from a diagnostic line or text block.
pub fn redact_diagnostic_text(raw: &str) -> String {
    let (mut s, _) = PrivacyShield::scrub_secrets(raw);
    let p = patterns();
    for (re, rep) in &p.pre_hex {
        s = re.replace_all(&s, *rep).into_owned();
    }
    s = redact_hex_runs(&s);
    s = p.email.replace_all(&s, "<redacted-email>").into_owned();
    s = p.ipv4.replace_all(&s, |caps: &Captures<'_>| {
        let ip = &caps[0];
        let valid = ip.split('.').all(|o| o.parse::<u16>().is_ok_and(|n| n <= 255));
        if !valid || ip == "127.0.0.1" || ip == "0.0.0.0" { ip.to_string() } else { "<redacted-ip>".into() }
    }).into_owned();
    redact_ipv6_runs(&s, &p.ipv6_group)
}

/// Redacts `line` FIRST, then truncates to `max_chars`.
pub fn redact_and_truncate_line(line: &str, max_chars: usize) -> String {
    let redacted = redact_diagnostic_text(line);
    let mut chars = redacted.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn redact_hex_runs(s: &str) -> String {
    let bytes = s.as_bytes();
    let (mut out, mut copied, mut i) = (String::with_capacity(s.len()), 0, 0);
    while i < bytes.len() {
        if !bytes[i].is_ascii_hexdigit() { i += 1; continue; }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_hexdigit() { i += 1; }
        let prefixed = start >= 2 && &bytes[start - 2..start] == b"0x" && (start == 2 || !bytes[start - 3].is_ascii_hexdigit());
        let rep = match i - start {
            128..=132 => Some("<redacted-sig>"),
            64 => Some("<redacted-hex>"),
            40 if prefixed => Some("0x<redacted-address>"),
            _ => None,
        };
        if let Some(text) = rep {
            out.push_str(&s[copied..if prefixed { start - 2 } else { start }]);
            out.push_str(text);
            copied = i;
        }
    }
    out.push_str(&s[copied..]);
    out
}

fn redact_ipv6_runs(s: &str, group: &Regex) -> String {
    let is_part = |b: u8| b.is_ascii_hexdigit() || b == b':';
    let bytes = s.as_bytes();
    let (mut out, mut copied, mut i) = (String::with_capacity(s.len()), 0, 0);
    while i < bytes.len() {
        if !is_part(bytes[i]) { i += 1; continue; }
        let start = i;
        while i < bytes.len() && is_part(bytes[i]) { i += 1; }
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
        let (sig, hash, addr) = ("ab".repeat(65), "cd".repeat(32), format!("0x{}", "1f".repeat(20)));
        let secrets = [
            "alice", "bob", "carol", "dave", "eyJhbGciOiJIUzI1NiJ9", "cloak-0123456789abcdef0123456789abcdef",
            "VENICE-INFERENCE-KEY-abcdefgh1234", "ghp_abcdefgh12345678", "sk-abcdefghijkl1234",
            "dXNlcjpwYXNzd29yZA==", "paysig123456789", "apikey12345678", sig.as_str(), hash.as_str(),
            addr.as_str(), "alice@example.com", "203.0.113.42", "2001:db8:85a3:0:0:8a2e:370:7334",
        ];
        let sample = format!(
            concat!(
                r"Path C:\Users\alice\AppData, ",
                r#"{{"home":"C:\\Users\\bob\\x"}} C:/Users/carol/y /Users/dave/docs "#,
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.abcdefghij12345 ",
                "authorization=Basic dXNlcjpwYXNzd29yZA== PAYMENT-SIGNATURE: paysig123456789 X-API-Key: apikey12345678 ",
                "cloak-0123456789abcdef0123456789abcdef VENICE-INFERENCE-KEY-abcdefgh1234 ghp_abcdefgh12345678 sk-abcdefghijkl1234 ",
                "sig_{sig} hash={hash} to {addr} alice@example.com 127.0.0.1 203.0.113.42 [2001:db8:85a3:0:0:8a2e:370:7334]"
            ),
            sig = sig,
            hash = hash,
            addr = addr,
        );
        let out = redact_diagnostic_text(&sample);
        for secret in secrets {
            assert!(!out.contains(secret), "{secret} survived in {out}");
        }
        assert!(out.contains("127.0.0.1") && out.contains("0x<redacted-address>"));
        assert!(!redact_and_truncate_line(&format!("{} {}", "x".repeat(230), addr), 240).contains(&addr[..12]));
    }
}
