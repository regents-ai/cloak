//! Reads PDF, rich document (RTF, DOCX, ODT) and image attachments locally on
//! this PC for Local AI chats (`CloakChat/LocalContext.swift`).
//!
//! Nothing here ever contacts the network; extracted text and encoded images
//! stay strictly on this PC and are refused on cloud chat turns.

use std::io::Read;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::read::DeflateDecoder;

/// Maximum decompressed XML size allowed from a DOCX/ODT ZIP entry (guards against zip bombs).
const MAX_DECOMPRESSED_XML_BYTES: u64 = 32 * 1024 * 1024;
/// Largest photo, in pixels, read for local vision models. A small file can claim a huge
/// picture, so Cloak refuses one before the chat window has to draw it.
const MAX_VISION_IMAGE_PIXELS: u64 = 100_000_000;

/// The most pages of one PDF read as pictures (`LocalContext.swift:527`).
const MAX_PDF_PAGES_READ: usize = 12;
/// A page with less text of its own than this is read as a picture too (`LocalContext.swift:536`).
const SPARSE_PAGE_CHARS: usize = 80;
/// Pages stop being joined once the text passes the character cap by this much (`LocalContext.swift:553`).
const PDF_OVERRUN_CHARS: usize = 400;

/// A PDF's pages, read with `lopdf`: each page's own text, trimmed, in order, as far as the
/// page where that text alone passes the cap, and how many pages the PDF has.
pub struct PdfPages {
    pub texts: Vec<String>,
    pub total: usize,
}

impl PdfPages {
    /// The pages, counted from 0, the Mac reads as pictures (`LocalContext.swift:536`): those
    /// with under 80 characters of their own text, the first 12 of them.
    pub fn to_read(&self) -> Vec<usize> {
        self.texts
            .iter()
            .enumerate()
            .filter(|(_, text)| text.chars().count() < SPARSE_PAGE_CHARS)
            .map(|(index, _)| index)
            .take(MAX_PDF_PAGES_READ)
            .collect()
    }

    /// The pages joined as the Mac joins them (`LocalContext.swift:529`–`:557`), each under
    /// `--- Page n of total ---`. `read` pairs pages `to_read` named with the text read from
    /// their pictures; a page keeps that text when it is longer than its own. Joining stops
    /// once the text passes `max_chars` by 400 characters.
    pub fn join(&self, read: &[(usize, String)], max_chars: usize) -> String {
        let stop_after = max_chars.saturating_add(PDF_OVERRUN_CHARS);
        let mut parts = Vec::new();
        let mut total_chars = 0usize;
        for (index, own) in self.texts.iter().enumerate() {
            let body = match read.iter().find(|(page, _)| *page == index) {
                Some((_, seen)) if seen.chars().count() > own.chars().count() => seen,
                _ => own,
            };
            if !body.is_empty() {
                let block = format!("--- Page {} of {} ---\n{body}", index + 1, self.total);
                total_chars += block.chars().count();
                parts.push(block);
                if total_chars >= stop_after {
                    break;
                }
            }
        }
        parts.join("\n\n")
    }
}

/// Each page's own text from a PDF, read as far as the page where that text alone passes
/// `max_chars` by 400 characters: text read from pictures only adds to it, so the Mac never
/// joins a later page (`LocalContext.swift:553`).
pub fn read_pdf_pages(bytes: &[u8], max_chars: usize) -> Result<PdfPages, String> {
    let doc = lopdf::Document::load_mem(bytes).map_err(|err| {
        let lower = err.to_string().to_ascii_lowercase();
        if lower.contains("encrypt") || lower.contains("password") {
            "password-protected PDF".to_string()
        } else {
            "unreadable PDF".to_string()
        }
    })?;
    // A PDF locked only against editing opens with an empty password, which `lopdf` tries on
    // load, as the Mac's PDFKit does. Only one that still needs a password is refused.
    if doc.is_encrypted() && doc.encryption_state.is_none() {
        return Err("password-protected PDF".to_string());
    }
    let pages = doc.get_pages();
    let total = pages.len();
    let stop_after = max_chars.saturating_add(PDF_OVERRUN_CHARS);
    let mut texts = Vec::new();
    let mut total_chars = 0usize;
    for (page_num, _) in pages {
        let text = doc
            .extract_text(&[page_num])
            .map(|raw| raw.trim().to_string())
            .unwrap_or_default();
        if !text.is_empty() {
            total_chars += format!("--- Page {page_num} of {total} ---\n{text}")
                .chars()
                .count();
        }
        texts.push(text);
        if total_chars >= stop_after {
            break;
        }
    }
    Ok(PdfPages { texts, total })
}

/// Extracts plain text from an RTF document, skipping header/destination groups.
pub fn extract_rtf_text(bytes: &[u8]) -> Result<String, String> {
    let input = String::from_utf8_lossy(bytes);
    if !input.trim_start().starts_with("{\\rtf") {
        return Err("unreadable RTF".to_string());
    }
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut out = String::new();
    let mut depth = 0usize;
    let mut skip_depth: Option<usize> = None;
    let mut uc_skip: usize = 1;
    let mut pending_skip: usize = 0;

    let skipped_destinations = [
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "pict",
        "object",
        "header",
        "footer",
        "headerl",
        "headerr",
        "headerf",
        "footerl",
        "footerr",
        "footerf",
        "themedata",
        "colorschememapping",
        "latentstyles",
        "datastore",
        "xmlnstbl",
    ];

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '{' => {
                depth += 1;
                i += 1;
                if skip_depth.is_none()
                    && i + 1 < chars.len()
                    && chars[i] == '\\'
                    && chars[i + 1] == '*'
                {
                    skip_depth = Some(depth);
                    i += 2;
                }
            }
            '}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                match next {
                    '\\' | '{' | '}' => {
                        if skip_depth.is_none() {
                            if pending_skip > 0 {
                                pending_skip -= 1;
                            } else {
                                out.push(next);
                            }
                        }
                        i += 1;
                    }
                    '~' => {
                        if skip_depth.is_none() {
                            out.push(' ');
                        }
                        i += 1;
                    }
                    '-' => {
                        i += 1;
                    }
                    '_' => {
                        if skip_depth.is_none() {
                            out.push('-');
                        }
                        i += 1;
                    }
                    '\n' | '\r' => {
                        if skip_depth.is_none() {
                            out.push('\n');
                        }
                        i += 1;
                    }
                    '\'' => {
                        i += 1;
                        if i + 1 < chars.len() {
                            let hex_str: String = chars[i..i + 2].iter().collect();
                            i += 2;
                            if skip_depth.is_none() {
                                if pending_skip > 0 {
                                    pending_skip -= 1;
                                } else if let Ok(byte) = u8::from_str_radix(&hex_str, 16) {
                                    out.push(char::from(byte));
                                }
                            }
                        }
                    }
                    c if c.is_ascii_alphabetic() => {
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        let word: String = chars[start..i].iter().collect();
                        let num_start = i;
                        if i < chars.len() && chars[i] == '-' {
                            i += 1;
                        }
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                        let param: Option<i32> = if i > num_start {
                            chars[num_start..i].iter().collect::<String>().parse().ok()
                        } else {
                            None
                        };
                        if i < chars.len() && chars[i] == ' ' {
                            i += 1;
                        }
                        if skip_depth.is_none() {
                            if skipped_destinations.contains(&word.as_str()) {
                                skip_depth = Some(depth);
                            } else {
                                match word.as_str() {
                                    "par" | "line" => out.push('\n'),
                                    "tab" => out.push('\t'),
                                    "emdash" => out.push('—'),
                                    "endash" => out.push('–'),
                                    "lquote" => out.push('‘'),
                                    "rquote" => out.push('’'),
                                    "ldblquote" => out.push('“'),
                                    "rdblquote" => out.push('”'),
                                    "bullet" => out.push('•'),
                                    "uc" => {
                                        if let Some(n) = param
                                            && n >= 0
                                        {
                                            uc_skip = n as usize;
                                        }
                                    }
                                    "u" => {
                                        if let Some(code) = param {
                                            let u16_val = if code < 0 {
                                                (code + 65536) as u32
                                            } else {
                                                code as u32
                                            };
                                            if let Some(decoded) = char::from_u32(u16_val) {
                                                out.push(decoded);
                                            }
                                            pending_skip = uc_skip;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            '\r' | '\n' => {
                i += 1;
            }
            other => {
                if skip_depth.is_none() {
                    if pending_skip > 0 {
                        pending_skip -= 1;
                    } else {
                        out.push(other);
                    }
                }
                i += 1;
            }
        }
    }

    let cleaned = normalize_extracted_whitespace(&out);
    if cleaned.is_empty() {
        return Err("no text".to_string());
    }
    Ok(cleaned)
}

/// Extracts plain text from a `.docx` file (`word/document.xml`).
pub fn extract_docx_text(bytes: &[u8]) -> Result<String, String> {
    let xml = extract_zip_member(bytes, "word/document.xml")?;
    let text = extract_xml_document_text(
        &String::from_utf8_lossy(&xml),
        &["w:p", "p"],
        &["w:br", "w:cr", "br"],
        &["w:tab", "tab"],
    );
    if text.is_empty() {
        return Err("no text".to_string());
    }
    Ok(text)
}

/// Extracts plain text from an `.odt` file (`content.xml`).
pub fn extract_odt_text(bytes: &[u8]) -> Result<String, String> {
    let xml = extract_zip_member(bytes, "content.xml")?;
    let text = extract_xml_document_text(
        &String::from_utf8_lossy(&xml),
        &["text:p", "text:h"],
        &["text:line-break"],
        &["text:tab"],
    );
    if text.is_empty() {
        return Err("no text".to_string());
    }
    Ok(text)
}

/// Validated local image metadata: `(mime_type, (width, height), base64_data)`.
pub type InspectedImage = (String, (u32, u32), String);

/// Validates and base64-encodes a local image attachment for local vision models: a known
/// format whose header gives its size, at most `MAX_VISION_IMAGE_PIXELS`. The chat window
/// then redraws it within the Mac's photo limits before any model sees it.
/// Returns `(mime_type, (width, height), base64_data)`.
pub fn inspect_image_attachment(ext: &str, bytes: &[u8]) -> Result<InspectedImage, String> {
    let (mime, dims) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let dims = if bytes.len() >= 24 {
            let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            Some((w, h))
        } else {
            None
        };
        ("image/png", dims)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", parse_jpeg_dimensions(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let dims = if bytes.len() >= 10 {
            let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
            let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
            Some((w, h))
        } else {
            None
        };
        ("image/gif", dims)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ("image/webp", parse_webp_dimensions(bytes))
    } else if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        ("image/bmp", Some((w, h)))
    } else {
        ("", None)
    };
    let (width, height) = dims
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| format!("unreadable {ext} image"))?;
    if u64::from(width) * u64::from(height) > MAX_VISION_IMAGE_PIXELS {
        return Err("over 100 megapixels".to_string());
    }
    Ok((mime.to_string(), (width, height), BASE64.encode(bytes)))
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
        ) && seg_len >= 7
        {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
            let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
            Some((w, h))
        }
        b"VP8 " => {
            if bytes.len() >= 30 && bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A {
                let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
                let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
                Some((w, h))
            } else {
                None
            }
        }
        b"VP8L" => {
            if bytes.len() >= 25 && bytes[20] == 0x2F {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let w = (bits & 0x3FFF) + 1;
                let h = ((bits >> 14) & 0x3FFF) + 1;
                Some((w, h))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Reads a named member from a ZIP archive via its Central Directory, supporting
/// Stored (0) and Deflate (8) entries with a hard decompressed size cap.
fn extract_zip_member(bytes: &[u8], target: &str) -> Result<Vec<u8>, String> {
    if bytes.len() < 22 {
        return Err("unreadable archive".to_string());
    }
    // Locate End of Central Directory record (EOCD signature 0x06054b50).
    let search_start = bytes.len().saturating_sub(65_557);
    let eocd_pos = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&pos| bytes[pos..pos + 4] == [0x50, 0x4B, 0x05, 0x06])
        .ok_or_else(|| "unreadable archive".to_string())?;

    let entry_count = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd_pos + 12],
        bytes[eocd_pos + 13],
        bytes[eocd_pos + 14],
        bytes[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd_pos + 16],
        bytes[eocd_pos + 17],
        bytes[eocd_pos + 18],
        bytes[eocd_pos + 19],
    ]) as usize;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|&end| end <= bytes.len())
        .ok_or_else(|| "unreadable archive".to_string())?;

    let mut pos = cd_offset;
    for _ in 0..entry_count {
        if pos + 46 > cd_end || bytes[pos..pos + 4] != [0x50, 0x4B, 0x01, 0x02] {
            return Err("unreadable archive".to_string());
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        let name_end = pos + 46 + name_len;
        if name_end > cd_end {
            return Err("unreadable archive".to_string());
        }
        let name = std::str::from_utf8(&bytes[pos + 46..name_end]).unwrap_or("");
        pos = name_end + extra_len + comment_len;

        if name != target {
            continue;
        }
        if local_offset + 30 > bytes.len()
            || bytes[local_offset..local_offset + 4] != [0x50, 0x4B, 0x03, 0x04]
        {
            return Err("unreadable archive".to_string());
        }
        let local_name_len =
            u16::from_le_bytes([bytes[local_offset + 26], bytes[local_offset + 27]]) as usize;
        let local_extra_len =
            u16::from_le_bytes([bytes[local_offset + 28], bytes[local_offset + 29]]) as usize;
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| "unreadable archive".to_string())?;
        let compressed = &bytes[data_start..data_end];

        return match method {
            0 => {
                if compressed.len() as u64 > MAX_DECOMPRESSED_XML_BYTES {
                    return Err("archive entry too large".to_string());
                }
                Ok(compressed.to_vec())
            }
            8 => {
                let mut decoder = DeflateDecoder::new(compressed).take(MAX_DECOMPRESSED_XML_BYTES + 1);
                let mut out = Vec::new();
                decoder
                    .read_to_end(&mut out)
                    .map_err(|_| "unreadable archive".to_string())?;
                if out.len() as u64 > MAX_DECOMPRESSED_XML_BYTES {
                    return Err("archive entry too large".to_string());
                }
                Ok(out)
            }
            _ => Err("unsupported archive compression".to_string()),
        };
    }

    Err("missing document body".to_string())
}

fn extract_xml_document_text(
    xml: &str,
    paragraph_tags: &[&str],
    break_tags: &[&str],
    tab_tags: &[&str],
) -> String {
    let mut out = String::new();
    let mut chars = xml.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            for tc in chars.by_ref() {
                if tc == '>' {
                    break;
                }
                tag.push(tc);
            }
            let trimmed = tag.trim();
            if trimmed.starts_with('?') || trimmed.starts_with('!') {
                continue;
            }
            let is_closing = trimmed.starts_with('/');
            let name = trimmed
                .trim_start_matches('/')
                .trim_end_matches('/')
                .split(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("");
            if (is_closing && paragraph_tags.contains(&name))
                || (!is_closing && break_tags.contains(&name))
            {
                out.push('\n');
            } else if !is_closing && tab_tags.contains(&name) {
                out.push('\t');
            }
        } else if ch == '&' {
            let mut entity = String::new();
            for ec in chars.by_ref() {
                if ec == ';' || entity.len() > 12 {
                    break;
                }
                entity.push(ec);
            }
            match entity.as_str() {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                num if num.starts_with("#x") || num.starts_with("#X") => {
                    if let Ok(cp) = u32::from_str_radix(&num[2..], 16)
                        && let Some(c) = char::from_u32(cp)
                    {
                        out.push(c);
                    }
                }
                num if num.starts_with('#') => {
                    if let Ok(cp) = num[1..].parse::<u32>()
                        && let Some(c) = char::from_u32(cp)
                    {
                        out.push(c);
                    }
                }
                _ => {}
            }
        } else {
            out.push(ch);
        }
    }
    normalize_extracted_whitespace(&out)
}

fn normalize_extracted_whitespace(raw: &str) -> String {
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for line in raw.replace("\r\n", "\n").split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            blank_run = 0;
            lines.push(trimmed.to_string());
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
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
        // Local file header
        buf.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&method.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(content.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(&data);

        let cd_offset = buf.len() as u32;
        // Central directory header
        buf.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&method.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(content.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(name.as_bytes());

        let cd_size = (buf.len() as u32) - cd_offset;
        // EOCD
        buf.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf
    }

    #[test]
    fn bare_pdf_header_is_rejected() {
        assert!(read_pdf_pages(b"%PDF-1.7\n", 12_000).is_err());
    }

    #[test]
    fn rtf_extracts_plain_text_and_skips_font_table() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}Hello {\b World}\par Second line &\'26 end.}";
        let text = extract_rtf_text(rtf).unwrap();
        assert_eq!(text, "Hello World\nSecond line && end.");
    }

    #[test]
    fn docx_and_odt_extract_deflated_xml_text() {
        let docx_xml = br#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Alpha &amp; Beta</w:t></w:r></w:p><w:p><w:r><w:t>Gamma</w:t></w:r></w:p></w:body></w:document>"#;
        let docx = make_zip_with_member("word/document.xml", docx_xml, true);
        assert_eq!(extract_docx_text(&docx).unwrap(), "Alpha & Beta\nGamma");

        let odt_xml = br#"<?xml version="1.0"?><office:document-content><office:body><office:text><text:h>Title</text:h><text:p>Body text</text:p></office:text></office:body></office:document-content>"#;
        let odt = make_zip_with_member("content.xml", odt_xml, true);
        assert_eq!(extract_odt_text(&odt).unwrap(), "Title\nBody text");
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
        assert_eq!(mime, "image/png");
        assert_eq!(dims, (640, 480));
        assert!(!b64.is_empty());

        // A few bytes can claim a picture far too large to draw.
        assert!(inspect_image_attachment("png", &png_header(20_000, 20_000)).is_err());
        assert!(inspect_image_attachment("png", &png_header(0, 480)).is_err());
        assert!(inspect_image_attachment("png", &png_header(640, 480)[..20]).is_err());
        assert!(inspect_image_attachment("jpg", &[0xFF, 0xD8, 0xFF, 0xE0, 0x00]).is_err());
        assert!(inspect_image_attachment("png", b"").is_err());
    }
}
