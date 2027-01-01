//! Reads PDF, rich document (RTF, DOCX, ODT) and image attachments locally on
//! this PC for Local AI chats (`CloakChat/LocalContext.swift`).
//!
//! Nothing here ever contacts the network; extracted text and encoded images
//! stay strictly on this PC and are refused on cloud chat turns.

use std::io::Read;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::read::{DeflateDecoder, ZlibDecoder};

const MAX_DECOMPRESSED_XML_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PDF_BYTES: usize = 25 * 1024 * 1024;
const MAX_PDF_SINGLE_STREAM_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PDF_TOTAL_DECOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PDF_NESTING_DEPTH: usize = 64;
const MAX_PDF_OBJECTS: usize = 20_000;
const MAX_PDF_STREAMS: usize = 4_096;
const MAX_PDF_PAGES_SCAN: usize = 200;
const MAX_PDF_FILTER_LOOKBACK: usize = 4_096;
const MAX_RTF_BYTES: usize = 25 * 1024 * 1024;
const MAX_RTF_DEPTH: usize = 256;
const MAX_EXTRACTED_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_XML_TAG_CHARS: usize = 4_096;
/// Maximum raw encoded byte size accepted for local vision image attachments (25 MiB).
pub const MAX_VISION_IMAGE_BYTES: usize = 25 * 1024 * 1024;
/// Maximum decoded pixel count accepted for local vision images (64 MiP = 256 MiB RGBA,
/// matching `llama.cpp` b13871 `mtmd` bounds as pre-decode defense-in-depth).
pub const MAX_VISION_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
/// Combined encoded media limit enforced by Meta `muse-inference` (`20 MiB` across all attachments).
pub const MUSE_INFERENCE_MAX_MEDIA_BYTES: u64 = 20 * 1024 * 1024;
const MAX_MP4_TOP_LEVEL_BOXES: usize = 4_096;
const MAX_PDF_PAGES_READ: usize = 12;
const SPARSE_PAGE_CHARS: usize = 80;
const PDF_OVERRUN_CHARS: usize = 400;

const RTF_SKIPPED_DESTINATIONS: &[&str] = &[
    "fonttbl", "colortbl", "stylesheet", "info", "pict", "object", "header", "footer", "headerl",
    "headerr", "headerf", "footerl", "footerr", "footerf", "themedata", "colorschememapping",
    "latentstyles", "datastore", "xmlnstbl",
];

fn le16(b: &[u8], i: usize) -> u16 { u16::from_le_bytes([b[i], b[i + 1]]) }
fn be16(b: &[u8], i: usize) -> u16 { u16::from_be_bytes([b[i], b[i + 1]]) }
fn le32(b: &[u8], i: usize) -> u32 { u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) }
fn be32(b: &[u8], i: usize) -> u32 { u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) }

/// A PDF's pages, read with `lopdf`: each page's own text, trimmed, in order, and total page count.
#[derive(Debug)]
pub struct PdfPages {
    pub texts: Vec<String>,
    pub total: usize,
}

/// Structured result from joining embedded PDF page text with optional on-device OCR text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfJoinResult {
    pub text: String,
    /// 1-based page numbers where on-device OCR contributed text.
    pub ocr_pages_used: Vec<usize>,
    /// 1-based page numbers that had no usable text after embedded extraction and OCR.
    pub unreadable_pages: Vec<usize>,
    /// 1-based sparse page numbers skipped because they exceeded the 12-page OCR cap.
    pub skipped_ocr_pages: Vec<usize>,
    pub total_pages: usize,
}

impl PdfPages {
    /// Pages (0-indexed) with under 80 characters of own text, capped at 12.
    pub fn to_read(&self) -> Vec<usize> {
        self.texts
            .iter()
            .enumerate()
            .filter(|(_, t)| t.chars().count() < SPARSE_PAGE_CHARS)
            .map(|(i, _)| i)
            .take(MAX_PDF_PAGES_READ)
            .collect()
    }

    /// Joins pages under `--- Page n of total ---`, preferring longer OCR `read` text, stopping past cap+400.
    pub fn join(&self, read: &[(usize, String)], max_chars: usize) -> String {
        let (stop_after, mut parts, mut total_chars) = (
            max_chars.saturating_add(PDF_OVERRUN_CHARS),
            Vec::new(),
            0usize,
        );
        for (idx, own) in self.texts.iter().enumerate() {
            let body = read
                .iter()
                .find(|(p, _)| *p == idx)
                .map(|(_, s)| s)
                .filter(|s| s.chars().count() > own.chars().count())
                .unwrap_or(own);
            if !body.is_empty() {
                let block = format!("--- Page {} of {} ---\n{body}", idx + 1, self.total);
                total_chars += block.chars().count();
                parts.push(block);
                if total_chars >= stop_after {
                    break;
                }
            }
        }
        parts.join("\n\n")
    }

    /// Joins pages with explicit per-page OCR and unreadable-page accounting so callers can
    /// inspect extracted text and flag unreadable pages clearly before sending.
    pub fn join_with_report(
        &self,
        read: &[(usize, String)],
        ocr_failed_pages: &[usize],
        max_chars: usize,
    ) -> PdfJoinResult {
        let stop_after = max_chars.saturating_add(PDF_OVERRUN_CHARS);
        let sparse_all: Vec<usize> = self
            .texts
            .iter()
            .enumerate()
            .filter(|(_, t)| t.chars().count() < SPARSE_PAGE_CHARS)
            .map(|(i, _)| i)
            .collect();
        let skipped_ocr_pages: Vec<usize> = sparse_all
            .iter()
            .skip(MAX_PDF_PAGES_READ)
            .map(|i| i + 1)
            .collect();
        let mut parts = Vec::new();
        let mut total_chars = 0usize;
        let mut ocr_pages_used = Vec::new();
        let mut unreadable_pages = Vec::new();
        let mut readable_blocks = 0usize;

        for (idx, own) in self.texts.iter().enumerate() {
            let page_no = idx + 1;
            let ocr_candidate = read
                .iter()
                .find(|(p, _)| *p == idx)
                .map(|(_, s)| s.trim())
                .filter(|s| !s.is_empty());
            let (body, used_ocr) = match ocr_candidate {
                Some(ocr) if ocr.chars().count() > own.chars().count() => (ocr, true),
                _ => (own.as_str(), false),
            };
            if used_ocr {
                ocr_pages_used.push(page_no);
            }
            if !body.is_empty() {
                readable_blocks += 1;
                let note = if used_ocr { " (OCR)" } else { "" };
                let block = format!("--- Page {page_no} of {}{note} ---\n{body}", self.total);
                total_chars += block.chars().count();
                parts.push(block);
                if total_chars >= stop_after {
                    break;
                }
            } else if !skipped_ocr_pages.contains(&page_no) {
                unreadable_pages.push(page_no);
                let reason = if ocr_failed_pages.contains(&idx) {
                    "[Unreadable page: on-device OCR could not read this page]"
                } else {
                    "[Unreadable page: no selectable text or OCR text found]"
                };
                let block = format!("--- Page {page_no} of {} ---\n{reason}", self.total);
                total_chars += block.chars().count();
                parts.push(block);
                if total_chars >= stop_after {
                    break;
                }
            }
        }
        let text = if readable_blocks == 0 {
            String::new()
        } else {
            parts.join("\n\n")
        };
        PdfJoinResult {
            text,
            ocr_pages_used,
            unreadable_pages,
            skipped_ocr_pages,
            total_pages: self.total,
        }
    }
}

/// Pre-validates PDF size, nesting depth, object/stream count, chained Flate bombs, and bounded
/// stream decompression BEFORE invoking `lopdf::Document::load_mem` (CRS-5).
pub fn validate_pdf_safety(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_PDF_BYTES { return Err("PDF exceeds 25 MiB limit".into()); }
    if !bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-") { return Err("unreadable PDF".into()); }
    let (mut i, mut depth, mut objects, mut streams, mut in_str, mut total_decomp) = (0usize, 0usize, 0usize, 0usize, 0usize, 0u64);
    while i < bytes.len() {
        if in_str > 0 {
            match bytes[i] {
                b'\\' => i = (i + 2).min(bytes.len()),
                b'(' => {
                    in_str += 1;
                    if in_str > MAX_PDF_NESTING_DEPTH { return Err("PDF nesting too deep".into()); }
                    i += 1;
                }
                b')' => { in_str -= 1; i += 1; }
                _ => i += 1,
            }
            continue;
        }
        if bytes[i] == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' { i += 1; }
            continue;
        }
        if bytes[i..].starts_with(b"stream") && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'>') && bytes.get(i + 6).is_some_and(|&b| b == b'\r' || b == b'\n') {
            streams += 1;
            if streams > MAX_PDF_STREAMS { return Err("PDF exceeds stream limit".into()); }
            let raw_head = &bytes[i.saturating_sub(MAX_PDF_FILTER_LOOKBACK)..i];
            let boundary = raw_head.windows(9).rposition(|w| w == b"endstream")
                .map(|p| p + 9)
                .into_iter()
                .chain(raw_head.windows(6).rposition(|w| w == b"endobj").map(|p| p + 6))
                .max()
                .unwrap_or(0);
            let head = &raw_head[boundary..];
            if head.windows(12).filter(|w| *w == b"/FlateDecode").count() > 1 { return Err("PDF has chained FlateDecode filters".into()); }
            let mut s = i + 6 + usize::from(bytes.get(i + 6) == Some(&b'\r'));
            if bytes.get(s) == Some(&b'\n') { s += 1; }
            let Some(rel_end) = bytes[s..].windows(9).position(|w| w == b"endstream") else { return Err("unreadable PDF".into()); };
            let body = &bytes[s..s + rel_end];
            if (body.len() >= 2 && body[0] == 0x78 && matches!(body[1], 0x01 | 0x5E | 0x9C | 0xDA)) || head.windows(12).any(|w| w == b"/FlateDecode") {
                let (mut dec, mut sink, mut slen) = (ZlibDecoder::new(body).take(MAX_PDF_SINGLE_STREAM_BYTES + 1), [0u8; 8192], 0u64);
                while let Ok(n) = dec.read(&mut sink) {
                    if n == 0 { break; }
                    slen += n as u64; total_decomp = total_decomp.saturating_add(n as u64);
                    if slen > MAX_PDF_SINGLE_STREAM_BYTES || total_decomp > MAX_PDF_TOTAL_DECOMPRESSED_BYTES { return Err("PDF decompressed stream exceeds safety limit".into()); }
                }
            }
            i = s + rel_end + 9; continue;
        }
        if bytes[i..].starts_with(b" obj") && bytes.get(i + 4).is_some_and(u8::is_ascii_whitespace) { objects += 1; if objects > MAX_PDF_OBJECTS { return Err("PDF exceeds object limit".into()); } }
        match bytes[i] {
            b'(' => { in_str = 1; i += 1; }
            b'[' => { depth += 1; if depth > MAX_PDF_NESTING_DEPTH { return Err("PDF nesting too deep".into()); } i += 1; }
            b']' => { depth = depth.saturating_sub(1); i += 1; }
            b'<' if bytes.get(i + 1) == Some(&b'<') => { depth += 1; if depth > MAX_PDF_NESTING_DEPTH { return Err("PDF nesting too deep".into()); } i += 2; }
            b'>' if bytes.get(i + 1) == Some(&b'>') => { depth = depth.saturating_sub(1); i += 2; }
            _ => i += 1,
        }
    }
    Ok(())
}

pub(crate) fn safe_load_pdf(bytes: &[u8]) -> Result<lopdf::Document, String> {
    validate_pdf_safety(bytes)?;
    lopdf::Document::load_mem(bytes).map_err(|e| { let l = e.to_string().to_ascii_lowercase(); if l.contains("encrypt") || l.contains("password") { "password-protected PDF" } else { "unreadable PDF" }.into() })
}

/// Extracts each PDF page's own text up to `max_chars + 400` and at most `MAX_PDF_PAGES_SCAN` pages.
pub fn read_pdf_pages(bytes: &[u8], max_chars: usize) -> Result<PdfPages, String> {
    let doc = safe_load_pdf(bytes)?;
    if doc.is_encrypted() && doc.encryption_state.is_none() { return Err("password-protected PDF".into()); }
    let (pages, stop_after, mut texts, mut total_chars) = (doc.get_pages(), max_chars.saturating_add(PDF_OVERRUN_CHARS), Vec::new(), 0usize);
    let total = pages.len();
    for (page_num, _) in pages.into_iter().take(MAX_PDF_PAGES_SCAN) {
        let text = doc.extract_text(&[page_num]).map(|r| r.trim().to_string()).unwrap_or_default();
        if !text.is_empty() { total_chars += format!("--- Page {page_num} of {total} ---\n{text}").chars().count(); }
        texts.push(text);
        if total_chars >= stop_after { break; }
    }
    Ok(PdfPages { texts, total })
}

/// Extracts plain text from an RTF document, skipping header/destination groups.
pub fn extract_rtf_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_RTF_BYTES {
        return Err("RTF exceeds 25 MiB limit".into());
    }
    let input = String::from_utf8_lossy(bytes);
    if !input.trim_start().starts_with("{\\rtf") {
        return Err("unreadable RTF".into());
    }
    let chars: Vec<char> = input.chars().collect();
    let (mut i, mut depth, mut uc_skip, mut pending_skip) = (0usize, 0usize, 1usize, 0usize);
    let mut skip_depth: Option<usize> = None;
    let mut out = String::new();

    let emit = |out: &mut String, skip_depth: Option<usize>, pending_skip: &mut usize, ch: char| {
        if skip_depth.is_none() && out.len() < MAX_EXTRACTED_TEXT_BYTES {
            if *pending_skip > 0 { *pending_skip -= 1; } else { out.push(ch); }
        }
    };

    while i < chars.len() && out.len() < MAX_EXTRACTED_TEXT_BYTES {
        match chars[i] {
            '{' => {
                depth += 1;
                if depth > MAX_RTF_DEPTH { return Err("RTF nesting too deep".into()); }
                i += 1;
                if skip_depth.is_none() && i + 1 < chars.len() && chars[i] == '\\' && chars[i + 1] == '*' {
                    skip_depth = Some(depth);
                    i += 2;
                }
            }
            '}' => {
                if skip_depth == Some(depth) { skip_depth = None; }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() { break; }
                match chars[i] {
                    next @ ('\\' | '{' | '}') => { emit(&mut out, skip_depth, &mut pending_skip, next); i += 1; }
                    '~' => { if skip_depth.is_none() { out.push(' '); } i += 1; }
                    '-' => { i += 1; }
                    '_' => { if skip_depth.is_none() { out.push('-'); } i += 1; }
                    '\n' | '\r' => { if skip_depth.is_none() { out.push('\n'); } i += 1; }
                    '\'' => {
                        i += 1;
                        if i + 1 < chars.len() {
                            let hex_str: String = chars[i..i + 2].iter().collect();
                            i += 2;
                            if skip_depth.is_none() {
                                if pending_skip > 0 { pending_skip -= 1; }
                                else if let Ok(byte) = u8::from_str_radix(&hex_str, 16) { out.push(char::from(byte)); }
                            }
                        }
                    }
                    c if c.is_ascii_alphabetic() => {
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_alphabetic() { i += 1; }
                        let word: String = chars[start..i].iter().collect();
                        let num_start = i;
                        if i < chars.len() && chars[i] == '-' { i += 1; }
                        while i < chars.len() && chars[i].is_ascii_digit() { i += 1; }
                        let param: Option<i32> = (i > num_start).then(|| chars[num_start..i].iter().collect::<String>().parse().ok()).flatten();
                        if i < chars.len() && chars[i] == ' ' { i += 1; }
                        if skip_depth.is_none() {
                            if RTF_SKIPPED_DESTINATIONS.contains(&word.as_str()) {
                                skip_depth = Some(depth);
                            } else {
                                match word.as_str() {
                                    "par" | "line" => out.push('\n'), "tab" => out.push('\t'), "emdash" => out.push('—'), "endash" => out.push('–'),
                                    "lquote" => out.push('‘'), "rquote" => out.push('’'), "ldblquote" => out.push('“'), "rdblquote" => out.push('”'), "bullet" => out.push('•'),
                                    "uc" => if let Some(n) = param.filter(|&n| n >= 0) { uc_skip = n as usize; },
                                    "u" => if let Some(code) = param {
                                        if let Some(decoded) = char::from_u32(if code < 0 { (code + 65536) as u32 } else { code as u32 }) { out.push(decoded); }
                                        pending_skip = uc_skip;
                                    },
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => { i += 1; }
                }
            }
            '\r' | '\n' => { i += 1; }
            other => { emit(&mut out, skip_depth, &mut pending_skip, other); i += 1; }
        }
    }

    let cleaned = normalize_extracted_whitespace(&out);
    if cleaned.is_empty() { Err("no text".into()) } else { Ok(cleaned) }
}

fn extract_zip_xml_doc(bytes: &[u8], member: &str, para: &[&str], br: &[&str], tab: &[&str]) -> Result<String, String> {
    let xml = extract_zip_member(bytes, member)?;
    let text = extract_xml_document_text(&String::from_utf8_lossy(&xml), para, br, tab);
    if text.is_empty() { Err("no text".into()) } else { Ok(text) }
}

/// Extracts plain text from a `.docx` file (`word/document.xml`).
pub fn extract_docx_text(bytes: &[u8]) -> Result<String, String> {
    extract_zip_xml_doc(bytes, "word/document.xml", &["w:p", "p"], &["w:br", "w:cr", "br"], &["w:tab", "tab"])
}

/// Extracts plain text from an `.odt` file (`content.xml`).
pub fn extract_odt_text(bytes: &[u8]) -> Result<String, String> {
    extract_zip_xml_doc(bytes, "content.xml", &["text:p", "text:h"], &["text:line-break"], &["text:tab"])
}

/// Validated local image metadata: `(mime_type, (width, height), base64_data)`.
pub type InspectedImage = (String, (u32, u32), String);

/// Validated local MP4 video metadata for on-device `muse-inference` decoding (zero cloud upload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedVideo {
    pub mime_type: String,
    pub brand: String,
    pub byte_len: u64,
    pub base64_data: String,
}

/// Validates ISO BMFF (`ftyp` + `moov`) MP4 container safety and caps size to `20 MiB`
/// for local on-device decoding via `muse-inference`.
pub fn inspect_mp4_video_attachment(bytes: &[u8]) -> Result<InspectedVideo, String> {
    let byte_len = bytes.len() as u64;
    if byte_len > MUSE_INFERENCE_MAX_MEDIA_BYTES {
        return Err(
            "Video exceeds the 20 MiB local decoding limit. Trim or compress the MP4 clip.".into(),
        );
    }
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return Err("Unreadable MP4 video (missing ISO BMFF `ftyp` header).".into());
    }
    let ftyp_size = be32(bytes, 0) as usize;
    if ftyp_size < 12 || ftyp_size > bytes.len() {
        return Err("Corrupt MP4 video (`ftyp` box exceeds file bounds).".into());
    }
    let brand: String = bytes[8..12]
        .iter()
        .map(|&b| if b.is_ascii_graphic() { char::from(b) } else { '?' })
        .collect();
    let (mut offset, mut boxes, mut has_moov) = (0usize, 0usize, false);
    while offset + 8 <= bytes.len() {
        boxes += 1;
        if boxes > MAX_MP4_TOP_LEVEL_BOXES {
            return Err("MP4 video exceeds container box safety limit.".into());
        }
        let raw_size = be32(bytes, offset) as u64;
        let box_type = &bytes[offset + 4..offset + 8];
        let (header_len, box_size) = if raw_size == 1 {
            if offset + 16 > bytes.len() {
                return Err("Truncated 64-bit MP4 box header.".into());
            }
            let hi = be32(bytes, offset + 8) as u64;
            let lo = be32(bytes, offset + 12) as u64;
            (16u64, (hi << 32) | lo)
        } else if raw_size == 0 {
            (8u64, (bytes.len() - offset) as u64)
        } else {
            (8u64, raw_size)
        };
        if box_size < header_len || box_size > (bytes.len() - offset) as u64 {
            return Err("Truncated or malformed MP4 container box.".into());
        }
        if box_type == b"moov" {
            has_moov = true;
        }
        offset += box_size as usize;
    }
    if !has_moov {
        return Err("Incomplete MP4 video (missing `moov` metadata box).".into());
    }
    Ok(InspectedVideo {
        mime_type: "video/mp4".into(),
        brand,
        byte_len,
        base64_data: BASE64.encode(bytes),
    })
}

/// Validates and encodes a local MP4 clip as an OpenAI-compatible `data:video/mp4;base64,...` URI.
pub fn encode_mp4_data_uri(bytes: &[u8]) -> Result<String, String> {
    let inspected = inspect_mp4_video_attachment(bytes)?;
    Ok(format!("data:{};base64,{}", inspected.mime_type, inspected.base64_data))
}

/// Returns `true` when `bytes` begins with a valid RIFF/WAVE header.
pub fn has_wav_header(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// Parses approximate duration in seconds from a PCM RIFF/WAVE container without panicking.
pub fn parse_pcm_wav_duration_secs(bytes: &[u8]) -> Option<f64> {
    if !has_wav_header(bytes) {
        return None;
    }
    let (mut offset, mut byte_rate, mut data_bytes) = (12usize, None::<u32>, None::<u32>);
    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = le32(bytes, offset + 4) as usize;
        let body_start = offset + 8;
        let body_end = body_start.saturating_add(chunk_size).min(bytes.len());
        if chunk_id == b"fmt " && body_start + 12 <= body_end {
            let rate = le32(bytes, body_start + 8);
            if rate > 0 {
                byte_rate = Some(rate);
            }
        } else if chunk_id == b"data" {
            data_bytes = Some((body_end - body_start) as u32);
        }
        let padded = chunk_size.saturating_add(chunk_size & 1);
        offset = body_start.checked_add(padded)?;
    }
    let (rate, len) = (byte_rate?, data_bytes?);
    (rate > 0 && len > 0).then(|| f64::from(len) / f64::from(rate))
}

/// Validates basic ISO BMFF / QuickTime container structure (`ftyp`, `moov`, `mdat`, `wide`, `free`)
/// for `.mov`, `.m4v`, `.m4a`, and `.mp4` media attachments before passing to local decoders.
pub fn validate_quicktime_or_isobmff(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 8 {
        return Err("Unreadable media file (truncated container header).".into());
    }
    let (mut offset, mut boxes, mut has_known_atom) = (0usize, 0usize, false);
    while offset + 8 <= bytes.len() {
        boxes += 1;
        if boxes > MAX_MP4_TOP_LEVEL_BOXES {
            return Err("Media file exceeds container box safety limit.".into());
        }
        let raw_size = be32(bytes, offset) as u64;
        let box_type = &bytes[offset + 4..offset + 8];
        if matches!(box_type, b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free") {
            has_known_atom = true;
        }
        let (header_len, box_size) = if raw_size == 1 {
            if offset + 16 > bytes.len() {
                return Err("Truncated 64-bit media box header.".into());
            }
            let hi = be32(bytes, offset + 8) as u64;
            let lo = be32(bytes, offset + 12) as u64;
            (16u64, (hi << 32) | lo)
        } else if raw_size == 0 {
            (8u64, (bytes.len() - offset) as u64)
        } else {
            (8u64, raw_size)
        };
        if box_size < header_len || box_size > (bytes.len() - offset) as u64 {
            return Err("Truncated or malformed media container box.".into());
        }
        offset += box_size as usize;
    }
    if !has_known_atom {
        return Err("Unreadable QuickTime/ISO media container.".into());
    }
    Ok(())
}

/// Validates and encodes a local image as `(mime_type, "data:<mime>;base64,...")`.
pub fn encode_image_data_uri(ext: &str, bytes: &[u8]) -> Result<(String, String), String> {
    let (mime, _, b64) = inspect_image_attachment(ext, bytes)?;
    Ok((mime.clone(), format!("data:{mime};base64,{b64}")))
}

/// Validates positive `int32` image dimensions and the 64 MiP decoded pixel cap.
pub fn validate_vision_image_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err("invalid image dimensions".into());
    }
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_VISION_IMAGE_PIXELS {
        return Err("over 64 megapixels".into());
    }
    Ok(())
}

/// Validates and base64-encodes a local image attachment for local vision models.
pub fn inspect_image_attachment(ext: &str, bytes: &[u8]) -> Result<InspectedImage, String> {
    if bytes.is_empty() {
        return Err(format!("unreadable {ext} image"));
    }
    if bytes.len() > MAX_VISION_IMAGE_BYTES {
        return Err("image exceeds 25 MiB limit".into());
    }
    let (mime, dims) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        ("image/png", (bytes.len() >= 24).then(|| (be32(bytes, 16), be32(bytes, 20))))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", parse_jpeg_dimensions(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ("image/gif", (bytes.len() >= 10).then(|| (le16(bytes, 6) as u32, le16(bytes, 8) as u32)))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ("image/webp", parse_webp_dimensions(bytes))
    } else if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let raw_w = le32(bytes, 18) as i32;
        let raw_h = le32(bytes, 22) as i32;
        let bmp_dims = (raw_w > 0 && raw_h != 0 && raw_h != i32::MIN)
            .then(|| (raw_w as u32, raw_h.unsigned_abs()));
        ("image/bmp", bmp_dims)
    } else {
        ("", None)
    };
    let (w, h) = dims.filter(|&(w, h)| w > 0 && h > 0).ok_or_else(|| format!("unreadable {ext} image"))?;
    validate_vision_image_dimensions(w, h)?;
    Ok((mime.to_string(), (w, h), BASE64.encode(bytes)))
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 <= bytes.len() {
        if bytes[i] != 0xFF { i += 1; continue; }
        while i < bytes.len() && bytes[i] == 0xFF { i += 1; }
        if i >= bytes.len() { break; }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) { continue; }
        if i + 2 > bytes.len() { break; }
        let seg_len = be16(bytes, i) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() { break; }
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) && seg_len >= 7 {
            return Some((be16(bytes, i + 5) as u32, be16(bytes, i + 3) as u32));
        }
        i += seg_len;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 { return None; }
    match &bytes[12..16] {
        b"VP8X" => Some((
            1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16)),
            1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16)),
        )),
        b"VP8 " if bytes[23..26] == [0x9D, 0x01, 0x2A] => Some(((le16(bytes, 26) & 0x3FFF) as u32, (le16(bytes, 28) & 0x3FFF) as u32)),
        b"VP8L" if bytes[20] == 0x2F => {
            let bits = le32(bytes, 21);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
}

/// Reads a named member from a ZIP archive via its Central Directory (Stored/Deflate, capped).
fn extract_zip_member(bytes: &[u8], target: &str) -> Result<Vec<u8>, String> {
    read_zip_member(bytes, MAX_DECOMPRESSED_XML_BYTES, |name| name == target)
}

pub(crate) fn read_zip_member(bytes: &[u8], limit: u64, accepts: impl Fn(&str) -> bool) -> Result<Vec<u8>, String> {
    if bytes.len() < 22 { return Err("unreadable archive".into()); }
    let search_start = bytes.len().saturating_sub(65_557);
    let eocd = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&p| bytes[p..p + 4] == [0x50, 0x4B, 0x05, 0x06])
        .ok_or_else(|| "unreadable archive".to_string())?;
    let entry_count = le16(bytes, eocd + 10) as usize;
    let cd_size = le32(bytes, eocd + 12) as usize;
    let cd_offset = le32(bytes, eocd + 16) as usize;
    let cd_end = cd_offset.checked_add(cd_size).filter(|&e| e <= bytes.len()).ok_or_else(|| "unreadable archive".to_string())?;

    let mut pos = cd_offset;
    for _ in 0..entry_count {
        if pos + 46 > cd_end || bytes[pos..pos + 4] != [0x50, 0x4B, 0x01, 0x02] {
            return Err("unreadable archive".into());
        }
        let method = le16(bytes, pos + 10);
        let comp_size = le32(bytes, pos + 20) as usize;
        let (name_len, extra_len, comment_len) = (le16(bytes, pos + 28) as usize, le16(bytes, pos + 30) as usize, le16(bytes, pos + 32) as usize);
        let local_off = le32(bytes, pos + 42) as usize;
        let name_end = pos + 46 + name_len;
        if name_end > cd_end { return Err("unreadable archive".into()); }
        let name = std::str::from_utf8(&bytes[pos + 46..name_end]).unwrap_or("");
        pos = name_end + extra_len + comment_len;
        if !accepts(name) { continue; }
        if local_off + 30 > bytes.len() || bytes[local_off..local_off + 4] != [0x50, 0x4B, 0x03, 0x04] {
            return Err("unreadable archive".into());
        }
        let start = local_off + 30 + le16(bytes, local_off + 26) as usize + le16(bytes, local_off + 28) as usize;
        let end = start.checked_add(comp_size).filter(|&e| e <= bytes.len()).ok_or_else(|| "unreadable archive".to_string())?;
        let compressed = &bytes[start..end];
        return match method {
            0 if compressed.len() as u64 <= limit => Ok(compressed.to_vec()),
            0 => Err("archive entry too large".into()),
            8 => {
                let mut out = Vec::new();
                DeflateDecoder::new(compressed).take(limit + 1).read_to_end(&mut out).map_err(|_| "unreadable archive".to_string())?;
                if out.len() as u64 > limit { Err("archive entry too large".into()) } else { Ok(out) }
            }
            _ => Err("unsupported archive compression".into()),
        };
    }
    Err("missing document body".into())
}

fn extract_xml_document_text(xml: &str, para: &[&str], br: &[&str], tab: &[&str]) -> String {
    let mut out = String::new();
    let mut chars = xml.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.len() >= MAX_EXTRACTED_TEXT_BYTES { break; }
        match ch {
            '<' => {
                let mut tag = String::new();
                for tc in chars.by_ref() {
                    if tc == '>' { break; }
                    if tag.len() < MAX_XML_TAG_CHARS { tag.push(tc); }
                }
                let trimmed = tag.trim();
                if trimmed.starts_with(['?', '!']) { continue; }
                let closing = trimmed.starts_with('/');
                let name = trimmed.trim_start_matches('/').trim_end_matches('/').split(char::is_whitespace).next().unwrap_or("");
                if (closing && para.contains(&name)) || (!closing && br.contains(&name)) { out.push('\n'); }
                else if !closing && tab.contains(&name) { out.push('\t'); }
            }
            '&' => {
                let mut ent = String::new();
                for ec in chars.by_ref() {
                    if ec == ';' || ent.len() > 12 { break; }
                    ent.push(ec);
                }
                match ent.as_str() {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "apos" => out.push('\''),
                    n if n.starts_with("#x") || n.starts_with("#X") => {
                        if let Ok(cp) = u32::from_str_radix(&n[2..], 16) && let Some(c) = char::from_u32(cp) { out.push(c); }
                    }
                    n if n.starts_with('#') => {
                        if let Ok(cp) = n[1..].parse::<u32>() && let Some(c) = char::from_u32(cp) { out.push(c); }
                    }
                    _ => {}
                }
            }
            _ => out.push(ch),
        }
    }
    normalize_extracted_whitespace(&out)
}

fn normalize_extracted_whitespace(raw: &str) -> String {
    let (mut lines, mut blank_run) = (Vec::new(), 0usize);
    for line in raw.replace("\r\n", "\n").split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !lines.is_empty() { lines.push(String::new()); }
        } else {
            blank_run = 0;
            lines.push(trimmed.to_string());
        }
    }
    while lines.last().is_some_and(String::is_empty) { lines.pop(); }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    fn make_zip_with_member(name: &str, content: &[u8], deflate: bool) -> Vec<u8> {
        let (method, data) = if deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(content).unwrap();
            (8u16, enc.finish().unwrap())
        } else {
            (0u16, content.to_vec())
        };
        let mut buf = Vec::new();
        let (dl, cl, nl) = (data.len() as u32, content.len() as u32, name.len() as u16);
        for slice in [&[0x50, 0x4B, 0x03, 0x04][..], &20u16.to_le_bytes(), &0u16.to_le_bytes(), &method.to_le_bytes(), &0u64.to_le_bytes(), &dl.to_le_bytes(), &cl.to_le_bytes(), &nl.to_le_bytes(), &0u16.to_le_bytes(), name.as_bytes(), &data] {
            buf.extend_from_slice(slice);
        }
        let cd_off = buf.len() as u32;
        for slice in [&[0x50, 0x4B, 0x01, 0x02][..], &20u16.to_le_bytes(), &20u16.to_le_bytes(), &0u16.to_le_bytes(), &method.to_le_bytes(), &0u64.to_le_bytes(), &dl.to_le_bytes(), &cl.to_le_bytes(), &nl.to_le_bytes(), &[0u8; 16], name.as_bytes()] {
            buf.extend_from_slice(slice);
        }
        let cd_sz = (buf.len() as u32) - cd_off;
        for slice in [&[0x50, 0x4B, 0x05, 0x06][..], &0u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &cd_sz.to_le_bytes(), &cd_off.to_le_bytes(), &0u16.to_le_bytes()] {
            buf.extend_from_slice(slice);
        }
        buf
    }

    #[test]
    fn bare_pdf_header_and_bombs_are_rejected() {
        assert!(read_pdf_pages(b"%PDF-1.7\n", 12_000).is_err());
        let nested = format!("%PDF-1.7\n1 0 obj {} {} endobj\n", "[".repeat(100), "]".repeat(100));
        assert!(read_pdf_pages(nested.as_bytes(), 12_000).is_err());
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&vec![b'A'; 9 * 1024 * 1024]).unwrap();
        let mut bomb = b"%PDF-1.7\n1 0 obj << /Filter /FlateDecode >>\nstream\n".to_vec();
        bomb.extend_from_slice(&enc.finish().unwrap());
        bomb.extend_from_slice(b"\nendstream\nendobj\n");
        assert!(read_pdf_pages(&bomb, 12_000).unwrap_err().contains("safety limit"));
    }

    #[test]
    fn rtf_extracts_plain_text_and_skips_font_table() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}Hello {\b World}\par Second line &\'26 end.}";
        assert_eq!(extract_rtf_text(rtf).unwrap(), "Hello World\nSecond line && end.");
    }

    #[test]
    fn docx_and_odt_extract_deflated_xml_text() {
        let docx_xml = br#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Alpha &amp; Beta</w:t></w:r></w:p><w:p><w:r><w:t>Gamma</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(extract_docx_text(&make_zip_with_member("word/document.xml", docx_xml, true)).unwrap(), "Alpha & Beta\nGamma");
        let odt_xml = br#"<?xml version="1.0"?><office:document-content><office:body><office:text><text:h>Title</text:h><text:p>Body text</text:p></office:text></office:body></office:document-content>"#;
        assert_eq!(extract_odt_text(&make_zip_with_member("content.xml", odt_xml, true)).unwrap(), "Title\nBody text");
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png
    }

    #[test]
    fn photos_claiming_a_huge_or_unknown_size_are_refused() {
        let (mime, dims, b64) = inspect_image_attachment("png", &png_header(640, 480)).unwrap();
        assert_eq!((mime.as_str(), dims, !b64.is_empty()), ("image/png", (640, 480), true));
        assert!(inspect_image_attachment("png", &png_header(20_000, 20_000)).is_err());
        assert!(inspect_image_attachment("png", &png_header(0, 480)).is_err());
        assert!(inspect_image_attachment("png", &png_header(640, 480)[..20]).is_err());
        assert!(inspect_image_attachment("jpg", &[0xFF, 0xD8, 0xFF, 0xE0, 0x00]).is_err());
        assert!(inspect_image_attachment("png", b"").is_err());
    }

    #[test]
    fn pdf_long_dict_chained_flate_stream_cap_and_rtf_limits_hold() {
        // Chained /FlateDecode hidden behind a >512-byte stream dictionary is caught.
        let pad = " ".repeat(700);
        let chained = format!("%PDF-1.7\n1 0 obj << /Filter [/FlateDecode {pad} /FlateDecode] >>\nstream\n\nendstream\nendobj\n");
        assert!(validate_pdf_safety(chained.as_bytes()).unwrap_err().contains("chained FlateDecode"));

        // Excessive stream count fails before lopdf parses.
        let mut many_streams = b"%PDF-1.7\n".to_vec();
        for idx in 0..=MAX_PDF_STREAMS {
            many_streams.extend_from_slice(format!("{idx} 0 obj <<>>\nstream\nx\nendstream\nendobj\n").as_bytes());
        }
        assert!(validate_pdf_safety(&many_streams).unwrap_err().contains("stream limit"));

        // Deeply nested or oversized RTF is rejected cleanly.
        let deep_rtf = format!("{{\\rtf1{}{}}}", "{".repeat(MAX_RTF_DEPTH + 10), "}".repeat(MAX_RTF_DEPTH + 10));
        assert!(extract_rtf_text(deep_rtf.as_bytes()).unwrap_err().contains("nesting too deep"));
    }
}
