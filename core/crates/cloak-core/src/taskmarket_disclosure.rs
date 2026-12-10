//! Wave 1 Disclosure Firewall helpers: Layer 2B RAG/memory corpus collector, Layer 2C deterministic
//! metadata scrubber (PNG, JPEG, WebP, PDF, OOXML/ODT ZIP), and Layer 3 loopback-only local reviewer.

use crate::rag::LocalFolderRagIndex;
use crate::taskmarket::TaskmarketError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, time::Duration};

pub const LOCAL_DISCLOSURE_ADVISORY_DISCLAIMER: &str = "Advisory local second-opinion only — runs on your local model ($0, zero cloud egress), but cannot guarantee zero semantic leakage or hide inherently unique problem structure. Review carefully before publishing.";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct MetadataScrubReport { pub scrubbed: bool, pub format: String, #[serde(default)] pub removed_fields: Vec<String>, #[serde(default)] pub warning: Option<String> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct AdvisoryDisclosureReview { pub flagged: bool, pub concerns: Vec<String>, pub summary: String, pub model_id: String, pub advisory_disclaimer: String }

fn scrub_warn(bytes: &[u8], fmt: &str, msg: &str) -> (Vec<u8>, MetadataScrubReport) {
    (bytes.to_vec(), MetadataScrubReport { scrubbed: false, format: fmt.into(), removed_fields: Vec::new(), warning: Some(msg.into()) })
}
fn scrub_ok(out: Vec<u8>, fmt: &str, removed: BTreeSet<String>) -> (Vec<u8>, MetadataScrubReport) {
    let fields: Vec<String> = removed.into_iter().collect();
    (out, MetadataScrubReport { scrubbed: !fields.is_empty(), format: fmt.into(), removed_fields: fields, warning: None })
}

pub fn scrub_deliverable_metadata(bytes: &[u8], mime_type: &str, file_name: &str) -> (Vec<u8>, MetadataScrubReport) {
    let ext = Path::new(file_name).extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = mime_type.to_ascii_lowercase();
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return scrub_png(bytes); }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 { return scrub_jpeg(bytes); }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" { return scrub_webp(bytes); }
    if bytes.starts_with(b"%PDF-") { return scrub_pdf(bytes); }
    if bytes.starts_with(b"PK\x03\x04") && (matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp") || mime.contains("officedocument") || mime.contains("opendocument")) {
        return scrub_ooxml_zip(bytes);
    }
    (bytes.to_vec(), MetadataScrubReport { scrubbed: false, format: if std::str::from_utf8(bytes).is_ok() { "text" } else { "binary" }.into(), removed_fields: Vec::new(), warning: None })
}

fn scrub_png(bytes: &[u8]) -> (Vec<u8>, MetadataScrubReport) {
    let (mut out, mut pos, mut removed) = (bytes[..8].to_vec(), 8usize, BTreeSet::new());
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let Some(end) = pos.checked_add(12).and_then(|n| n.checked_add(len)).filter(|&e| e <= bytes.len()) else { return scrub_warn(bytes, "png", "Malformed or truncated PNG chunk; left unchanged."); };
        if matches!(ctype, b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt" | b"tIME") { removed.insert(String::from_utf8_lossy(ctype).into_owned()); }
        else { out.extend_from_slice(&bytes[pos..end]); }
        pos = end;
        if ctype == b"IEND" { break; }
    }
    scrub_ok(out, "png", removed)
}

fn scrub_jpeg(bytes: &[u8]) -> (Vec<u8>, MetadataScrubReport) {
    let (mut out, mut pos, mut removed) = (vec![0xFF, 0xD8], 2usize, BTreeSet::new());
    while pos < bytes.len() {
        if bytes[pos] != 0xFF { out.extend_from_slice(&bytes[pos..]); break; }
        while pos < bytes.len() && bytes[pos] == 0xFF { pos += 1; }
        if pos >= bytes.len() { break; }
        let marker = bytes[pos]; pos += 1;
        if marker == 0xDA { out.extend_from_slice(&[0xFF, marker]); out.extend_from_slice(&bytes[pos..]); break; }
        if marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) { out.extend_from_slice(&[0xFF, marker]); if marker == 0xD9 { break; } continue; }
        if pos + 2 > bytes.len() { return scrub_warn(bytes, "jpeg", "Truncated JPEG marker; left unchanged."); }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() { return scrub_warn(bytes, "jpeg", "Invalid JPEG segment length; left unchanged."); }
        match marker {
            0xE1 => { removed.insert("APP1/EXIF-XMP".into()); } 0xEC => { removed.insert("APP12".into()); }
            0xED => { removed.insert("APP13/IPTC".into()); } 0xFE => { removed.insert("COM".into()); }
            _ => { out.extend_from_slice(&[0xFF, marker]); out.extend_from_slice(&bytes[pos..pos + seg_len]); }
        }
        pos += seg_len;
    }
    scrub_ok(out, "jpeg", removed)
}

fn scrub_webp(bytes: &[u8]) -> (Vec<u8>, MetadataScrubReport) {
    let (mut out, mut pos, mut removed) = (bytes[..12].to_vec(), 12usize, BTreeSet::new());
    while pos + 8 <= bytes.len() {
        let tag = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        let Some(end) = pos.checked_add(8).and_then(|n| n.checked_add(sz.saturating_add(sz & 1))).filter(|&e| e <= bytes.len()) else { return scrub_warn(bytes, "webp", "Malformed or truncated WebP chunk; left unchanged."); };
        if tag == b"EXIF" || tag == b"XMP " { removed.insert(String::from_utf8_lossy(tag).trim().into()); }
        else { let start = out.len(); out.extend_from_slice(&bytes[pos..end]); if tag == b"VP8X" && sz >= 10 { out[start + 8] &= !(0x08 | 0x04); } }
        pos = end;
    }
    let sz = (out.len().saturating_sub(8) as u32).to_le_bytes(); out[4..8].copy_from_slice(&sz);
    scrub_ok(out, "webp", removed)
}

fn scrub_pdf(bytes: &[u8]) -> (Vec<u8>, MetadataScrubReport) {
    if bytes.windows(8).any(|w| w == b"/Encrypt") {
        return scrub_warn(bytes, "pdf", "Encrypted PDF — metadata could not be safely auto-scrubbed; inspect or re-export unencrypted before publishing.");
    }
    let (mut out, mut removed) = (bytes.to_vec(), BTreeSet::new());
    for key in [b"/Author".as_slice(), b"/Creator", b"/Producer", b"/Title", b"/Subject", b"/Keywords"] {
        let mut i = 0;
        while i + key.len() < out.len() {
            if &out[i..i + key.len()] == key {
                let mut j = i + key.len();
                while j < out.len() && out[j].is_ascii_whitespace() { j += 1; }
                if j < out.len() && out[j] == b'(' {
                    let (start, mut depth, mut k) = (j + 1, 1usize, j + 1);
                    while k < out.len() && depth > 0 { if out[k] == b'\\' && k + 1 < out.len() { k += 2; continue; } else if out[k] == b'(' { depth += 1; } else if out[k] == b')' { depth -= 1; } k += 1; }
                    if depth == 0 && k > start { let end = k - 1; if end > start && out[start..end].iter().any(|&b| b != b' ') { out[start..end].fill(b' '); removed.insert(String::from_utf8_lossy(&key[1..]).into_owned()); } i = k; continue; }
                } else if j + 1 < out.len() && out[j] == b'<' && out[j + 1] != b'<'
                    && let Some(rel) = out[j + 1..].iter().position(|&b| b == b'>')
                {
                    let (start, end) = (j + 1, j + 1 + rel);
                    if end > start && out[start..end].iter().any(|&b| b != b'0') { out[start..end].fill(b'0'); removed.insert(String::from_utf8_lossy(&key[1..]).into_owned()); }
                    i = end + 1; continue;
                }
            }
            i += 1;
        }
    }
    let (open_tag, close_tag, mut scan) = (b"<x:xmpmeta".as_slice(), b"</x:xmpmeta>".as_slice(), 0);
    while let Some(rel_s) = out[scan..].windows(open_tag.len()).position(|w| w == open_tag) {
        let s = scan + rel_s;
        if let Some(rel_e) = out[s..].windows(close_tag.len()).position(|w| w == close_tag) { let e = s + rel_e + close_tag.len(); out[s..e].fill(b' '); removed.insert("XMP".into()); scan = e; } else { break; }
    }
    scrub_ok(out, "pdf", removed)
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data { crc ^= u32::from(b); for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }; } }
    !crc
}
fn ooxml_replacement_xml(name_lower: &str) -> Option<(&'static str, &'static [u8])> {
    match name_lower {
        "docprops/core.xml" => Some(("docProps/core.xml", br#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"/>"#)),
        "docprops/app.xml" => Some(("docProps/app.xml", br#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"/>"#)),
        "docprops/custom.xml" => Some(("docProps/custom.xml", br#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"/>"#)),
        "meta.xml" => Some(("meta.xml", br#"<?xml version="1.0" encoding="UTF-8"?><office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#)),
        _ => None,
    }
}
fn u16_le(b: &[u8], i: usize) -> usize { u16::from_le_bytes([b[i], b[i + 1]]) as usize }
fn u32_le(b: &[u8], i: usize) -> usize { u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize }

fn scrub_ooxml_zip(bytes: &[u8]) -> (Vec<u8>, MetadataScrubReport) {
    let search_start = bytes.len().saturating_sub(65_557);
    let Some(rel_eocd) = bytes[search_start..].windows(4).rposition(|w| w == b"PK\x05\x06") else { return scrub_warn(bytes, "ooxml", "Could not locate ZIP directory; metadata not auto-scrubbed."); };
    let eocd = search_start + rel_eocd;
    if eocd + 22 > bytes.len() { return scrub_warn(bytes, "ooxml", "Truncated ZIP EOCD; metadata not auto-scrubbed."); }
    let (entry_count, cd_size, cd_off) = (u16_le(bytes, eocd + 10), u32_le(bytes, eocd + 12), u32_le(bytes, eocd + 16));
    if entry_count == 0xFFFF || cd_off == 0xFFFF_FFFF || cd_off + cd_size > bytes.len() { return scrub_warn(bytes, "ooxml", "ZIP64 archive detected; metadata not auto-scrubbed — inspect docProps before publishing."); }
    let (mut out, mut new_cd, mut removed, mut cpos) = (Vec::with_capacity(bytes.len()), Vec::with_capacity(cd_size), BTreeSet::new(), cd_off);
    for _ in 0..entry_count {
        if cpos + 46 > cd_off + cd_size || &bytes[cpos..cpos + 4] != b"PK\x01\x02" { return scrub_warn(bytes, "ooxml", "Malformed ZIP central directory; left unchanged."); }
        let (nlen, xlen, clen) = (u16_le(bytes, cpos + 28), u16_le(bytes, cpos + 30), u16_le(bytes, cpos + 32));
        let cd_end = cpos + 46 + nlen + xlen + clen;
        if cd_end > cd_off + cd_size { return scrub_warn(bytes, "ooxml", "Truncated ZIP central entry; left unchanged."); }
        let (name, comp_sz, l_off) = (String::from_utf8_lossy(&bytes[cpos + 46..cpos + 46 + nlen]).into_owned(), u32_le(bytes, cpos + 20), u32_le(bytes, cpos + 42));
        if l_off + 30 > bytes.len() || &bytes[l_off..l_off + 4] != b"PK\x03\x04" { return scrub_warn(bytes, "ooxml", "Invalid ZIP local header; left unchanged."); }
        let new_l_off = out.len() as u32;
        let mut cd_rec = bytes[cpos..cd_end].to_vec();
        cd_rec[42..46].copy_from_slice(&new_l_off.to_le_bytes());
        if let Some((label, xml)) = ooxml_replacement_xml(&name.to_ascii_lowercase()) {
            let (crc, sz, nb) = (crc32_ieee(xml), xml.len() as u32, name.as_bytes());
            out.extend_from_slice(b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00");
            out.extend_from_slice(&crc.to_le_bytes()); out.extend_from_slice(&sz.to_le_bytes()); out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes()); out.extend_from_slice(&0u16.to_le_bytes()); out.extend_from_slice(nb); out.extend_from_slice(xml);
            cd_rec[8..16].fill(0); cd_rec[16..20].copy_from_slice(&crc.to_le_bytes()); cd_rec[20..24].copy_from_slice(&sz.to_le_bytes()); cd_rec[24..28].copy_from_slice(&sz.to_le_bytes());
            removed.insert(label.into());
        } else {
            let mut l_end = l_off + 30 + u16_le(bytes, l_off + 26) + u16_le(bytes, l_off + 28) + comp_sz;
            if u16_le(bytes, l_off + 6) & 0x08 != 0 { l_end += if l_end + 16 <= bytes.len() && &bytes[l_end..l_end + 4] == b"PK\x07\x08" { 16 } else { 12 }; }
            if l_end > bytes.len() { return scrub_warn(bytes, "ooxml", "ZIP entry overflows file; left unchanged."); }
            out.extend_from_slice(&bytes[l_off..l_end]);
        }
        new_cd.extend_from_slice(&cd_rec); cpos = cd_end;
    }
    let (new_cd_off, new_cd_sz) = (out.len() as u32, new_cd.len() as u32);
    out.extend_from_slice(&new_cd);
    let mut new_eocd = bytes[eocd..eocd + 22].to_vec();
    new_eocd[12..16].copy_from_slice(&new_cd_sz.to_le_bytes()); new_eocd[16..20].copy_from_slice(&new_cd_off.to_le_bytes()); new_eocd[20..22].fill(0);
    out.extend_from_slice(&new_eocd);
    scrub_ok(out, "ooxml", removed)
}

pub fn extract_overlap_probe_query(text: &str) -> String {
    const STOP: &[&str] = &["about", "after", "again", "below", "between", "could", "every", "first", "found", "great", "house", "large", "might", "never", "other", "place", "point", "right", "shall", "should", "small", "sound", "still", "study", "their", "there", "these", "thing", "think", "three", "under", "water", "where", "which", "while", "world", "would", "write", "using", "return", "value", "string", "const", "function", "import", "export"];
    let (mut seen, mut terms) = (BTreeSet::new(), Vec::new());
    for raw in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let low = raw.to_ascii_lowercase();
        if low.len() >= 5 && low.len() <= 40 && !STOP.contains(&low.as_str()) && seen.insert(low.clone()) { terms.push(low); if terms.len() >= 16 { break; } }
    }
    terms.join(" ")
}

pub fn collect_private_corpus_from_data_dir(data_dir: &Path, probe_text: &str, extra_docs: &[(String, String)]) -> Vec<(String, String)> {
    let (mut out, mut seen_labels) = (Vec::new(), BTreeSet::new());
    let mut push_doc = |label: String, body: String| { let t = body.trim(); if !t.is_empty() && seen_labels.insert(label.clone()) { out.push((label, t.to_string())); } };
    for (label, doc) in extra_docs { push_doc(label.clone(), doc.clone()); }
    for sub in ["memory", "local-memory"] {
        for fname in ["USER.md", "MEMORY.md"] {
            let p = data_dir.join(sub).join(fname);
            if let Ok(m) = std::fs::metadata(&p) && m.is_file() && m.len() <= 131_072 && let Ok(txt) = std::fs::read_to_string(&p) { push_doc(fname.into(), txt); }
        }
    }
    let (rag_path, query) = (data_dir.join("local-rag.sqlite3"), extract_overlap_probe_query(probe_text));
    if !query.is_empty() && rag_path.is_file() && let Ok(idx) = LocalFolderRagIndex::open(&rag_path) && let Ok(hits) = idx.search(&query, 12) {
        for hit in hits { push_doc(format!("Library: {}", hit.relative_path), hit.snippet); }
    }
    out
}

pub fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else { return false; };
    matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none() && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

pub fn parse_advisory_disclosure_reply(raw_reply: &str, model_id: &str) -> AdvisoryDisclosureReview {
    let stripped = raw_reply.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    let candidate = if let (Some(s), Some(e)) = (stripped.find('{'), stripped.rfind('}')) && e >= s { &stripped[s..=e] } else { stripped };
    if let Ok(v) = serde_json::from_str::<Value>(candidate) {
        let flagged = v.get("flagged").and_then(Value::as_bool).unwrap_or(true);
        let summary = v.get("summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(if flagged { "Potential disclosure risk flagged by local reviewer." } else { "No rule violations spotted by local reviewer." }).to_string();
        let concerns = v.get("concerns").and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(8).collect()).unwrap_or_default();
        return AdvisoryDisclosureReview { flagged, concerns, summary, model_id: model_id.into(), advisory_disclaimer: LOCAL_DISCLOSURE_ADVISORY_DISCLAIMER.into() };
    }
    let clean: String = stripped.chars().take(280).collect();
    let looks_clean = clean.to_ascii_lowercase().contains("no issues") || clean.to_ascii_lowercase().contains("no violation");
    AdvisoryDisclosureReview { flagged: !looks_clean, concerns: if looks_clean || clean.is_empty() { Vec::new() } else { vec![clean.clone()] }, summary: if clean.is_empty() { "Local reviewer returned an empty response; review manually.".into() } else { clean }, model_id: model_id.into(), advisory_disclaimer: LOCAL_DISCLOSURE_ADVISORY_DISCLAIMER.into() }
}

/// Layer 3 opt-in `$0` local semantic disclosure reviewer (loopback-only, advisory only).
pub async fn run_local_disclosure_review(base_url: &str, model_id: &str, draft_text: &str, user_rule: &str) -> Result<AdvisoryDisclosureReview, TaskmarketError> {
    let base = base_url.trim().trim_end_matches('/');
    if !is_loopback_http_url(base) { return Err(TaskmarketError::AuthorizationDenied("Local disclosure review only allows loopback (127.0.0.1 / localhost) endpoints — never cloud.".into())); }
    let (draft, rule) = (draft_text.trim(), user_rule.trim());
    if draft.is_empty() { return Err(TaskmarketError::InvalidState("No draft or deliverable text available to review.".into())); }
    if rule.is_empty() { return Err(TaskmarketError::InvalidState("Enter a disclosure review rule first.".into())); }
    let endpoint = if base.ends_with("/v1") { format!("{base}/chat/completions") } else { format!("{base}/v1/chat/completions") };
    let body = json!({
        "model": model_id, "temperature": 0.0, "max_tokens": 320,
        "messages": [
            { "role": "system", "content": "You are a strict local privacy disclosure reviewer. Check whether the OUTBOUND DRAFT violates the USER DISCLOSURE RULE. Return ONLY compact JSON: {\"flagged\": true|false, \"summary\": \"1 sentence\", \"concerns\": [\"short quote or reason\"]}. Never invent facts; flag if unsure." },
            { "role": "user", "content": format!("USER DISCLOSURE RULE:\n{}\n\nOUTBOUND DRAFT:\n{}", rule.chars().take(1_500).collect::<String>(), draft.chars().take(12_000).collect::<String>()) }
        ]
    });
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(25)).build().map_err(|e| TaskmarketError::Http(e.to_string()))?;
    let resp = client.post(&endpoint).json(&body).send().await.map_err(|e| TaskmarketError::Http(format!("Local model review failed ({endpoint}): {e}")))?;
    if !resp.status().is_success() { return Err(TaskmarketError::Http(format!("Local model returned HTTP {} for disclosure review.", resp.status().as_u16()))); }
    let v: Value = resp.json().await.map_err(|e| TaskmarketError::Http(format!("Invalid local review JSON: {e}")))?;
    Ok(parse_advisory_disclosure_reply(v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or(""), model_id))
}
