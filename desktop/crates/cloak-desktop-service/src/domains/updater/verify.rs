//! Cryptographic release verification, URL allowlisting, and appcast/Tauri manifest parsing.

use super::{
    ALLOWED_DOWNLOAD_HOSTS, PINNED_MACOS_SPARKLE_PUBKEY, RELEASE_DOWNLOAD_PREFIX,
    RELEASES_PAGE_URL, SignatureKind, UpdateChannel, UpdateRelease,
};
use cloak_core::trust_bundle::{
    PINNED_TAURI_UPDATER_PUBKEY, decode_standard_base64 as b64_decode_raw,
    encode_standard_base64 as b64_encode, verify_minisign_signature,
    verify_minisign_signature_with_trusted_comment,
};
use serde::Deserialize;
use std::cmp::Ordering as CmpOrdering;
use std::collections::BTreeMap;

pub(super) fn verify_release_signature_for_release(
    release: &UpdateRelease,
    data: &[u8],
    expected_file: &str,
) -> Result<(), String> {
    let signature_b64 = &release.signature;
    if signature_b64.trim().is_empty() {
        return Err("Release entry is missing a cryptographic signature.".into());
    }
    let clean_ver = release.version.trim().trim_start_matches('v');
    if !clean_ver.is_empty()
        && !release.download_url.contains(clean_ver)
        && !expected_file.contains(clean_ver)
    {
        return Err("Release download URL does not match the declared version.".into());
    }
    match release.signature_kind {
        SignatureKind::TauriMinisign => {
            let tc = verify_minisign_signature_with_trusted_comment(
                PINNED_TAURI_UPDATER_PUBKEY,
                signature_b64,
                data,
            )?;
            let (mut saw_file, mut saw_version) = (None, None);
            for tok in tc.split('\t') {
                if let Some(f) = tok.strip_prefix("file:") {
                    saw_file = Some(f.trim());
                } else if let Some(v) = tok.strip_prefix("version:") {
                    saw_version = Some(v.trim().trim_start_matches('v'));
                }
            }
            if saw_file != Some(expected_file) {
                return Err(
                    "Minisign trusted comment filename does not match release file.".into(),
                );
            }
            if let Some(v) = saw_version
                && !clean_ver.is_empty()
                && v != clean_ver
            {
                return Err("Minisign trusted comment version does not match release.".into());
            }
            Ok(())
        }
        SignatureKind::SparkleEd25519 => {
            verify_sparkle_ed25519_with_key(PINNED_MACOS_SPARKLE_PUBKEY, signature_b64, data)
        }
    }
}

pub fn verify_sparkle_ed25519_with_key(
    pubkey_b64: &str,
    signature_b64: &str,
    data: &[u8],
) -> Result<(), String> {
    let pk_raw = b64_decode(pubkey_b64)?;
    if pk_raw.len() != 32 {
        return Err("Pinned Sparkle Ed25519 public key must be 32 bytes.".into());
    }
    let sig_raw = b64_decode(signature_b64)?;
    if sig_raw.len() != 64 {
        return Err("Sparkle Ed25519 signature must be 64 bytes.".into());
    }
    let mut wrapped_pk = [0u8; 42];
    wrapped_pk[..2].copy_from_slice(b"Ed");
    wrapped_pk[10..42].copy_from_slice(&pk_raw);
    let mut wrapped_sig = [0u8; 74];
    wrapped_sig[..2].copy_from_slice(b"Ed");
    wrapped_sig[10..74].copy_from_slice(&sig_raw);
    verify_minisign_signature(&b64_encode(&wrapped_pk), &b64_encode(&wrapped_sig), data)
}

/// Validates an `https://` URL against an exact lowercase host allowlist (and optional prefix).
pub fn validate_https_url(
    raw: &str,
    allowed_hosts: &[&str],
    required_prefix: Option<&str>,
) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || !trimmed.starts_with("https://")
    {
        return Err("Blocked non-HTTPS or malformed update URL.".into());
    }
    let rest = &trimmed["https://".len()..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("Blocked update URL containing userinfo or empty host.".into());
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if authority.contains(':') && !authority.eq_ignore_ascii_case(&format!("{host}:443")) {
        return Err("Blocked update URL using a non-standard port.".into());
    }
    if !allowed_hosts.iter().any(|h| *h == host) {
        return Err(format!("Blocked untrusted update host '{host}'."));
    }
    let path_and_more = &rest[authority_end..];
    let path_only = path_and_more.split(['?', '#']).next().unwrap_or("");
    let lower_path = path_only.to_ascii_lowercase();
    if path_only.split('/').any(|seg| seg == "..")
        || lower_path.contains("%2e%2e")
        || lower_path.contains("%5c")
    {
        return Err("Blocked update URL containing parent path traversal.".into());
    }
    if let Some(prefix) = required_prefix
        && (!trimmed.starts_with(prefix)
            || path_and_more.contains(['?', '#'])
            || path_only.split('/').any(|seg| seg == ".")
            || lower_path.contains("%2e")
            || lower_path.contains("%2f"))
    {
        return Err("Blocked update download URL outside regents-ai/cloak releases.".into());
    }
    Ok(())
}

pub(super) fn validate_release_url(url: &str) -> Result<(), String> {
    validate_https_url(url, ALLOWED_DOWNLOAD_HOSTS, Some(RELEASE_DOWNLOAD_PREFIX))
}

pub(super) fn resolve_redirect_url(base: &str, location: &str) -> Result<String, String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    if location.starts_with("//") {
        return Ok(format!("https:{location}"));
    }
    if location.starts_with('/') {
        let rest = base
            .strip_prefix("https://")
            .ok_or_else(|| "Invalid redirect base URL.".to_owned())?;
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        return Ok(format!("https://{}{location}", &rest[..auth_end]));
    }
    Err("Blocked relative update redirect URL.".into())
}

pub(super) fn safe_release_filename(url: &str) -> Result<String, String> {
    let without_q = url.split(['?', '#']).next().unwrap_or(url);
    let raw = without_q.rsplit('/').next().unwrap_or("");
    let ok = !raw.is_empty()
        && raw.len() <= 160
        && !raw.contains("..")
        && !raw.starts_with('.')
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !ok {
        return Err("Release URL contains an unsafe filename.".into());
    }
    Ok(raw.to_owned())
}

pub fn parse_appcast_xml(xml: &str, channel: UpdateChannel) -> Result<UpdateRelease, String> {
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err("Rejected appcast XML containing DOCTYPE or ENTITY declarations.".into());
    }
    let cleaned = sanitize_xml_comments_and_cdata(xml);
    let mut best: Option<UpdateRelease> = None;
    let mut rest = cleaned.as_str();
    while let Some((_, after_tag)) = rest.split_once("<item") {
        let Some(first_ch) = after_tag.chars().next() else {
            break;
        };
        if first_ch != '>' && !first_ch.is_ascii_whitespace() {
            rest = after_tag;
            continue;
        }
        let Some((_, body)) = after_tag.split_once('>') else {
            break;
        };
        let Some((item_raw, after)) = body.split_once("</item>") else {
            break;
        };
        rest = after;

        let item_no_deltas = strip_xml_block(item_raw, "sparkle:deltas");
        let item = strip_xml_block(&item_no_deltas, "description");
        let item_channel = xml_tag_text(&item, "sparkle:channel").unwrap_or_default();
        if channel == UpdateChannel::Stable && !item_channel.is_empty() {
            continue;
        }
        if !item_channel.is_empty() && !item_channel.eq_ignore_ascii_case("beta") {
            continue;
        }
        let Some(enc_tag) = find_opening_tag(&item, "enclosure") else {
            continue;
        };
        if let Some(os) = xml_attr(enc_tag, "sparkle:os")
            && !os.eq_ignore_ascii_case("macos")
        {
            continue;
        }
        let Some(download_url) = xml_attr(enc_tag, "url") else {
            continue;
        };
        let Some(signature) = xml_attr(enc_tag, "sparkle:edSignature") else {
            continue;
        };
        if validate_release_url(&download_url).is_err() {
            continue;
        }
        let build =
            xml_tag_text(&item, "sparkle:version").or_else(|| xml_attr(enc_tag, "sparkle:version"));
        let version = xml_tag_text(&item, "sparkle:shortVersionString")
            .or_else(|| xml_attr(enc_tag, "sparkle:shortVersionString"))
            .or_else(|| xml_tag_text(&item, "title"))
            .or_else(|| build.clone());
        let Some(version) = version else {
            continue;
        };
        let notes_url = xml_tag_text(&item, "sparkle:fullReleaseNotesLink")
            .or_else(|| xml_tag_text(&item, "link"))
            .filter(|u| validate_https_url(u, &["github.com", "regents.sh"], None).is_ok());
        let expected_bytes = xml_attr(enc_tag, "length").and_then(|s| s.parse::<u64>().ok());
        let candidate = UpdateRelease {
            version,
            build,
            notes_url,
            download_url,
            signature,
            sha256: None,
            expected_bytes,
            signature_kind: SignatureKind::SparkleEd25519,
        };
        if best.as_ref().is_none_or(|cur| {
            is_newer_release(
                &cur.version,
                cur.build.as_deref().unwrap_or(""),
                &candidate.version,
                candidate.build.as_deref(),
            )
        }) {
            best = Some(candidate);
        }
    }
    best.ok_or_else(|| {
        format!(
            "No signed macOS release found in {} appcast.",
            channel.label()
        )
    })
}

#[derive(Deserialize)]
struct TauriManifest {
    version: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    platforms: BTreeMap<String, TauriPlatformEntry>,
}

#[derive(Deserialize)]
struct TauriPlatformEntry {
    url: String,
    signature: String,
    #[serde(default)]
    sha256: Option<String>,
}

pub fn parse_tauri_update_json(raw: &str, os: &str, arch: &str) -> Result<UpdateRelease, String> {
    let manifest: TauriManifest =
        serde_json::from_str(raw).map_err(|_| "Malformed JSON in update manifest.".to_owned())?;
    let keys: &[&str] = match (os, arch) {
        ("windows", "x86_64") => &[
            "windows-x86_64-nsis",
            "windows-x86_64-msi",
            "windows-x86_64",
        ],
        ("windows", "aarch64") => &[
            "windows-aarch64-nsis",
            "windows-aarch64-msi",
            "windows-aarch64",
        ],
        ("linux", "x86_64") => &["linux-x86_64-appimage", "linux-x86_64"],
        ("linux", "aarch64") => &["linux-aarch64-appimage", "linux-aarch64"],
        _ => &[],
    };
    let (download_url, signature, sha256) =
        if let Some(entry) = keys.iter().find_map(|k| manifest.platforms.get(*k)) {
            (
                entry.url.trim().to_owned(),
                entry.signature.trim().to_owned(),
                entry.sha256.clone(),
            )
        } else if manifest.platforms.is_empty()
            && let (Some(u), Some(s)) = (manifest.url, manifest.signature)
        {
            (u.trim().to_owned(), s.trim().to_owned(), manifest.sha256)
        } else {
            return Err(format!("No signed update artifact listed for {os}/{arch}."));
        };
    validate_release_url(&download_url)?;
    if signature.is_empty() {
        return Err("Update manifest entry is missing a Minisign signature.".into());
    }
    let version = manifest.version.trim().to_owned();
    if version.is_empty() {
        return Err("Update manifest is missing a version string.".into());
    }
    Ok(UpdateRelease {
        version,
        build: None,
        notes_url: Some(RELEASES_PAGE_URL.into()),
        download_url,
        signature,
        sha256,
        expected_bytes: None,
        signature_kind: SignatureKind::TauriMinisign,
    })
}

pub fn is_newer_release(
    cur_ver: &str,
    cur_build: &str,
    cand_ver: &str,
    cand_build: Option<&str>,
) -> bool {
    let parse_ver = |raw: &str| -> ([u64; 3], Option<String>) {
        let trimmed = raw.trim().trim_start_matches('v');
        let main = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre) = match main.split_once('-') {
            Some((c, p)) => (c, (!p.is_empty()).then(|| p.to_owned())),
            None => (main, None),
        };
        let mut nums = [0u64; 3];
        for (slot, part) in nums.iter_mut().zip(core.split('.')) {
            *slot = part.parse::<u64>().unwrap_or(0);
        }
        (nums, pre)
    };
    let (cur_n, cur_pre) = parse_ver(cur_ver);
    let (cand_n, cand_pre) = parse_ver(cand_ver);
    match cand_n.cmp(&cur_n) {
        CmpOrdering::Greater => return true,
        CmpOrdering::Less => return false,
        CmpOrdering::Equal => {}
    }
    match (&cur_pre, &cand_pre) {
        (Some(_), None) => return true,
        (None, Some(_)) => return false,
        (Some(a), Some(b)) if a != b => return compare_prerelease(b, a) == CmpOrdering::Greater,
        _ => {}
    }
    if let Some(cb) = cand_build.and_then(|s| s.trim().parse::<u64>().ok())
        && let Ok(cur_b) = cur_build.trim().parse::<u64>()
    {
        return cb > cur_b;
    }
    false
}

fn compare_prerelease(a: &str, b: &str) -> CmpOrdering {
    let (mut ia, mut ib) = (a.split('.'), b.split('.'));
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => CmpOrdering::Less,
                    (Err(_), Ok(_)) => CmpOrdering::Greater,
                    (Err(_), Err(_)) => sa.cmp(sb),
                };
                if ord != CmpOrdering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn sanitize_xml_comments_and_cdata(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while !rest.is_empty() {
        let comment = rest.find("<!--");
        let cdata = rest.find("<![CDATA[");
        if let Some(start) = comment
            && cdata.is_none_or(|pos| start <= pos)
        {
            out.push_str(&rest[..start]);
            rest = rest[start + 4..]
                .split_once("-->")
                .map_or("", |(_, after)| after);
        } else if let Some(start) = cdata {
            out.push_str(&rest[..start]);
            let body = &rest[start + 9..];
            let (inner, after) = body.split_once("]]>").unwrap_or((body, ""));
            for ch in inner.chars() {
                match ch {
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(ch),
                }
            }
            rest = after;
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

fn strip_xml_block(xml: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(idx) = find_tag_start(rest, &open) {
        out.push_str(&rest[..idx]);
        let Some(opening) = opening_tag(&rest[idx..]) else {
            return out;
        };
        rest = &rest[idx + opening.len()..];
        if !opening.ends_with("/>") {
            let Some((_, after)) = rest.split_once(&close) else {
                return out;
            };
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn find_tag_start(xml: &str, needle: &str) -> Option<usize> {
    xml.match_indices(needle).find_map(|(idx, _)| {
        xml.as_bytes()
            .get(idx + needle.len())
            .is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'))
            .then_some(idx)
    })
}

fn opening_tag(xml: &str) -> Option<&str> {
    let mut quote = None;
    for (pos, b) in xml.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(&xml[..=pos]),
            None => {}
        }
    }
    None
}

fn find_opening_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let idx = find_tag_start(xml, &format!("<{tag}"))?;
    opening_tag(&xml[idx..])
}

fn xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = find_opening_tag(xml, tag)?;
    if open.ends_with("/>") {
        return None;
    }
    let (_, body) = xml.split_once(open)?;
    let (text, _) = body.split_once(&format!("</{tag}>"))?;
    let mut inner = text.trim();
    if let Some(stripped) = inner
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        inner = stripped.trim();
    }
    let decoded = decode_xml_entities(inner);
    (!decoded.is_empty()).then_some(decoded)
}

fn xml_attr(tag: &str, attr: &str) -> Option<String> {
    let (bytes, needle) = (tag.as_bytes(), attr.as_bytes());
    let mut i = 1usize;
    while i + needle.len() < bytes.len() {
        if bytes[i - 1].is_ascii_whitespace() && &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let val_start = j + 1;
                    if let Some(rel_end) = bytes[val_start..].iter().position(|b| *b == quote) {
                        let raw = &tag[val_start..val_start + rel_end];
                        let decoded = decode_xml_entities(raw.trim());
                        return (!decoded.is_empty()).then_some(decoded);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn decode_xml_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn b64_decode(raw: &str) -> Result<Vec<u8>, String> {
    b64_decode_raw(raw).map_err(|e| format!("Invalid base64 in release signature: {e}"))
}
