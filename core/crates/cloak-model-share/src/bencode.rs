//! Strict BitTorrent v1 bencode parser, raw `info` slice extractor (`TRN-01`),
//! path/collision/ceiling validator (`ART-04`), and deterministic test torrent builder.

use std::collections::{BTreeMap, HashSet};
use sha2::{Digest, Sha256};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const MAX_METAINFO_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TORRENT_FILES: usize = 4_096;
pub const MAX_PATH_COMPONENTS: usize = 32;
pub const MAX_PATH_UTF8_BYTES: usize = 1_024;
const MAX_BENCODE_DEPTH: usize = 32;
const MAX_BENCODE_NODES: usize = 500_000;
const MAX_ANNOUNCE_URLS: usize = 256;
const MAX_WEBSEED_URLS: usize = 64;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BencodeError {
    #[error("metainfo exceeds {MAX_METAINFO_BYTES}-byte limit")]
    MetainfoTooLarge,
    #[error("malformed bencode: {0}")]
    Malformed(String),
    #[error("bencode dict keys not strictly sorted or duplicated")]
    UnsortedOrDuplicateKey,
    #[error("missing required torrent field '{0}'")]
    MissingField(&'static str),
    #[error("invalid torrent file entry: {0}")]
    InvalidFile(String),
    #[error("unsafe torrent path '{0}': {1}")]
    UnsafePath(String, &'static str),
    #[error("path normalization/case collision for '{0}'")]
    PathCollision(String),
    #[error("torrent file count exceeds limit ({MAX_TORRENT_FILES})")]
    TooManyFiles,
    #[error("torrent total length overflow")]
    LengthOverflow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentFileInfo {
    /// Raw relative UTF-8 path joined with `/`, preserving exact torrent file order for v1 pieces.
    pub relative_path: String,
    pub length: u64,
    /// BEP-47 virtual alignment padding entry (`attr` contains `'p'`, e.g. `.pad/<length>`).
    pub is_padding: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTorrentV1 {
    pub name: String,
    pub metainfo_sha256: String,
    pub metainfo_length: u64,
    pub raw_info_sha256: String,
    pub raw_info_length: u64,
    pub infohash_v1: String,
    /// BEP-52 SHA-256 infohash when `info["meta version"] == 2` (OpenFace hybrid v1+v2 torrents).
    pub infohash_v2: Option<String>,
    pub v2_pieces_roots: BTreeMap<String, String>,
    pub is_hybrid_v2: bool,
    pub piece_length: u64,
    pub piece_count: usize,
    pub private_flag: bool,
    pub announce_urls: Vec<String>,
    pub webseed_urls: Vec<String>,
    /// Sum of real non-padding payload bytes.
    pub total_length: u64,
    /// Total v1 piece-span bytes including BEP-47 padding files.
    pub total_piece_span_bytes: u64,
    pub padding_file_count: usize,
    pub files: Vec<TorrentFileInfo>,
}

impl ParsedTorrentV1 {
    pub fn real_files(&self) -> Vec<&TorrentFileInfo> {
        self.files.iter().filter(|f| !f.is_padding).collect()
    }
}

/// FIPS 180-4 SHA-1 digest (lowercase 40-char hex) strictly for BitTorrent v1 `infohash_v1`
/// compatibility; never used for artifact content security (full-file SHA-256 is mandatory).
pub fn sha1_hex(data: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, data))
}

/// Compares two `/`-separated relative paths component-by-component in raw UTF-8 byte order,
/// matching BEP-52 `info["file tree"]` traversal and upstream `torrentpack.CompareCanonicalPaths`.
pub fn compare_canonical_paths(a: &str, b: &str) -> std::cmp::Ordering {
    a.split('/').map(str::as_bytes).cmp(b.split('/').map(str::as_bytes))
}

/// Validates a relative path against traversal, absolute paths, Windows reserved names,
/// control characters, trailing dots/spaces, and length/depth ceilings (`ART-04`).
pub fn validate_safe_relative_path(rel: &str) -> Result<Vec<String>, BencodeError> {
    if rel.is_empty() || rel.len() > MAX_PATH_UTF8_BYTES {
        return Err(BencodeError::UnsafePath(rel.into(), "empty or exceeds 1024 UTF-8 bytes"));
    }
    if rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\\') || rel.contains('\0') {
        return Err(BencodeError::UnsafePath(rel.into(), "absolute, backslash, or NUL"));
    }
    let mut parts = Vec::new();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(BencodeError::UnsafePath(rel.into(), "empty or dot traversal segment"));
        }
        if seg.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) {
            return Err(BencodeError::UnsafePath(rel.into(), "control or forbidden filename char"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(BencodeError::UnsafePath(rel.into(), "trailing dot or space"));
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_lowercase();
        if WINDOWS_RESERVED_NAMES.contains(&stem.as_str()) {
            return Err(BencodeError::UnsafePath(rel.into(), "platform reserved device name"));
        }
        parts.push(seg.to_string());
    }
    if parts.len() > MAX_PATH_COMPONENTS {
        return Err(BencodeError::UnsafePath(rel.into(), "exceeds 32 path components"));
    }
    Ok(parts)
}

pub(crate) type BDictEntry<'a> = (&'a [u8], BVal<'a>, (usize, usize));

#[derive(Debug)]
pub(crate) enum BVal<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BVal<'a>>),
    Dict(Vec<BDictEntry<'a>>),
}

struct BDecoder<'a> { raw: &'a [u8], pos: usize, nodes: usize, max_depth: usize }
impl<'a> BDecoder<'a> {
    fn parse(&mut self, depth: usize) -> Result<BVal<'a>, BencodeError> {
        if depth > self.max_depth { return Err(BencodeError::Malformed("nesting depth exceeded".into())); }
        self.nodes += 1;
        if self.nodes > MAX_BENCODE_NODES { return Err(BencodeError::Malformed("bencode element limit exceeded".into())); }
        let b = *self.raw.get(self.pos).ok_or_else(|| BencodeError::Malformed("unexpected EOF".into()))?;
        match b {
            b'i' => {
                self.pos += 1;
                let end = self.raw[self.pos..].iter().position(|&c| c == b'e')
                    .ok_or_else(|| BencodeError::Malformed("unterminated int".into()))?;
                let slice = &self.raw[self.pos..self.pos + end];
                let s = std::str::from_utf8(slice).map_err(|_| BencodeError::Malformed("non-utf8 int".into()))?;
                if s.starts_with('+') || s.starts_with("-0") || (s.starts_with('0') && s.len() > 1) {
                    return Err(BencodeError::Malformed("non-canonical int".into()));
                }
                let n = s.parse::<i64>().map_err(|_| BencodeError::Malformed("invalid i64".into()))?;
                self.pos += end + 1;
                Ok(BVal::Int(n))
            }
            b'0'..=b'9' => Ok(BVal::Bytes(self.parse_bytes()?)),
            b'l' => {
                self.pos += 1;
                let mut items = Vec::new();
                while self.raw.get(self.pos) != Some(&b'e') { items.push(self.parse(depth + 1)?); }
                self.pos += 1;
                Ok(BVal::List(items))
            }
            b'd' => {
                self.pos += 1;
                let mut entries: Vec<(&'a [u8], BVal<'a>, (usize, usize))> = Vec::new();
                let mut prev_key: Option<&'a [u8]> = None;
                while self.raw.get(self.pos) != Some(&b'e') {
                    let key = self.parse_bytes()?;
                    if let Some(prev) = prev_key && key <= prev {
                        return Err(BencodeError::UnsortedOrDuplicateKey);
                    }
                    prev_key = Some(key);
                    let val_start = self.pos;
                    let val = self.parse(depth + 1)?;
                    let val_end = self.pos;
                    entries.push((key, val, (val_start, val_end)));
                }
                self.pos += 1;
                Ok(BVal::Dict(entries))
            }
            _ => Err(BencodeError::Malformed(format!("unexpected tag 0x{b:02x}"))),
        }
    }
    fn parse_bytes(&mut self) -> Result<&'a [u8], BencodeError> {
        let colon = self.raw[self.pos..].iter().position(|&c| c == b':')
            .ok_or_else(|| BencodeError::Malformed("missing byte string ':'".into()))?;
        let len_str = std::str::from_utf8(&self.raw[self.pos..self.pos + colon])
            .map_err(|_| BencodeError::Malformed("non-utf8 length".into()))?;
        if len_str.starts_with('+') || (len_str.starts_with('0') && len_str.len() > 1) {
            return Err(BencodeError::Malformed("non-canonical byte length".into()));
        }
        let len = len_str.parse::<usize>().map_err(|_| BencodeError::Malformed("invalid byte length".into()))?;
        let start = self.pos + colon + 1;
        let end = start.checked_add(len).ok_or_else(|| BencodeError::Malformed("length overflow".into()))?;
        if end > self.raw.len() { return Err(BencodeError::Malformed("truncated byte string".into())); }
        self.pos = end;
        Ok(&self.raw[start..end])
    }
}

pub(crate) fn decode_dict(raw: &[u8], max_depth: usize) -> Result<Vec<BDictEntry<'_>>, BencodeError> {
    let mut dec = BDecoder { raw, pos: 0, nodes: 0, max_depth };
    let root = dec.parse(0)?;
    if dec.pos != raw.len() { return Err(BencodeError::Malformed("trailing bytes after root dict".into())); }
    match root {
        BVal::Dict(entries) => Ok(entries),
        _ => Err(BencodeError::Malformed("root is not a dict".into())),
    }
}

pub(crate) fn dict_get<'a, 'b>(entries: &'b [BDictEntry<'a>], key: &[u8]) -> Option<(&'b BVal<'a>, (usize, usize))> {
    entries.iter().find(|(k, _, _)| *k == key).map(|(_, v, span)| (v, *span))
}
pub(crate) fn as_utf8(v: &BVal<'_>) -> Result<String, BencodeError> {
    match v { BVal::Bytes(b) => std::str::from_utf8(b).map(str::to_string).map_err(|_| BencodeError::Malformed("non-utf8 string".into())), _ => Err(BencodeError::Malformed("expected string".into())) }
}
pub(crate) fn as_u64(v: &BVal<'_>) -> Result<u64, BencodeError> {
    match v { BVal::Int(n) if *n >= 0 => Ok(*n as u64), _ => Err(BencodeError::Malformed("expected non-negative int".into())) }
}

/// Strips any top-level `nodes` entry from a canonical bencoded `.torrent` before handing bytes to
/// `librqbit` (`GHSA-cwwp-h393-7c44`), preserving the raw `info` dictionary byte-for-byte so
/// `infohash_v1` and `infohash_v2` stay invariant.
pub fn strip_top_level_nodes_field(raw: &[u8]) -> Result<Vec<u8>, BencodeError> {
    if raw.is_empty() { return Err(BencodeError::Malformed("empty metainfo".into())); }
    if raw.len() > MAX_METAINFO_BYTES { return Err(BencodeError::MetainfoTooLarge); }
    let root_entries = decode_dict(raw, MAX_BENCODE_DEPTH)?;
    if dict_get(&root_entries, b"nodes").is_none() {
        return Ok(raw.to_vec());
    }
    let mut out = Vec::with_capacity(raw.len());
    out.push(b'd');
    for (key, _, (val_start, val_end)) in root_entries {
        if key == b"nodes" {
            continue;
        }
        out.extend_from_slice(key.len().to_string().as_bytes());
        out.push(b':');
        out.extend_from_slice(key);
        out.extend_from_slice(&raw[val_start..val_end]);
    }
    out.push(b'e');
    Ok(out)
}

/// Parses a BitTorrent v1 `.torrent` strictly without re-encoding the `info` dictionary (`TRN-01`).
pub fn parse_v1_torrent_bytes(raw: &[u8]) -> Result<ParsedTorrentV1, BencodeError> {
    if raw.is_empty() { return Err(BencodeError::Malformed("empty metainfo".into())); }
    if raw.len() > MAX_METAINFO_BYTES { return Err(BencodeError::MetainfoTooLarge); }
    let root_entries = decode_dict(raw, MAX_BENCODE_DEPTH)?;

    let mut announce_urls = Vec::new();
    let mut seen_announce = HashSet::new();
    if let Some((v, _)) = dict_get(&root_entries, b"announce") && let Ok(u) = as_utf8(v) && seen_announce.insert(u.clone()) { announce_urls.push(u); }
    if let Some((BVal::List(tiers), _)) = dict_get(&root_entries, b"announce-list") {
        'tiers: for tier in tiers {
            if let BVal::List(urls) = tier {
                for u in urls {
                    if announce_urls.len() >= MAX_ANNOUNCE_URLS { break 'tiers; }
                    if let Ok(s) = as_utf8(u) && seen_announce.insert(s.clone()) { announce_urls.push(s); }
                }
            }
        }
    }
    let mut webseed_urls = Vec::new();
    if let Some((v, _)) = dict_get(&root_entries, b"url-list") {
        match v {
            BVal::Bytes(_) => { if let Ok(s) = as_utf8(v) { webseed_urls.push(s); } }
            BVal::List(list) => {
                for item in list {
                    if webseed_urls.len() >= MAX_WEBSEED_URLS { break; }
                    if let Ok(s) = as_utf8(item) { webseed_urls.push(s); }
                }
            }
            _ => {}
        }
    }

    let (info_val, (info_start, info_end)) = dict_get(&root_entries, b"info").ok_or(BencodeError::MissingField("info"))?;
    let BVal::Dict(info_entries) = info_val else { return Err(BencodeError::Malformed("info is not a dict".into())); };
    let raw_info_slice = &raw[info_start..info_end];

    let name = as_utf8(dict_get(info_entries, b"name").ok_or(BencodeError::MissingField("info.name"))?.0)?;
    validate_safe_relative_path(&name)?;
    let piece_length = as_u64(dict_get(info_entries, b"piece length").ok_or(BencodeError::MissingField("info.piece length"))?.0)?;
    if piece_length == 0 { return Err(BencodeError::Malformed("piece length must be > 0".into())); }
    let pieces_bytes = match dict_get(info_entries, b"pieces").ok_or(BencodeError::MissingField("info.pieces"))?.0 {
        BVal::Bytes(b) => *b,
        _ => return Err(BencodeError::Malformed("info.pieces must be bytes".into())),
    };
    if pieces_bytes.is_empty() || pieces_bytes.len() % 20 != 0 {
        return Err(BencodeError::Malformed("info.pieces length must be a positive multiple of 20".into()));
    }
    let piece_count = pieces_bytes.len() / 20;
    let private_flag = dict_get(info_entries, b"private").and_then(|(v, _)| as_u64(v).ok()) == Some(1);
    let is_hybrid_v2 = dict_get(info_entries, b"meta version").and_then(|(v, _)| as_u64(v).ok()) == Some(2);

    let mut files = Vec::new();
    let mut total_length: u64 = 0;
    let mut total_piece_span_bytes: u64 = 0;
    let mut padding_file_count: usize = 0;
    let mut seen_norm: HashSet<String> = HashSet::new();

    if let Some((BVal::List(file_list), _)) = dict_get(info_entries, b"files") {
        if file_list.is_empty() { return Err(BencodeError::InvalidFile("multi-file torrent has empty files list".into())); }
        if file_list.len() > MAX_TORRENT_FILES { return Err(BencodeError::TooManyFiles); }
        for entry in file_list {
            let BVal::Dict(fdict) = entry else { return Err(BencodeError::InvalidFile("file entry is not a dict".into())); };
            let attr_str = dict_get(fdict, b"attr").and_then(|(v, _)| as_utf8(v).ok()).unwrap_or_default();
            // Reject symlink attributes (`attr` containing `l` — BEP 47).
            if attr_str.contains('l') {
                return Err(BencodeError::UnsafePath("<symlink>".into(), "symlink attribute rejected"));
            }
            if dict_get(fdict, b"symlink path").is_some() {
                return Err(BencodeError::UnsafePath("<symlink>".into(), "symlink path rejected"));
            }
            let is_padding = attr_str.contains('p');
            let len = as_u64(dict_get(fdict, b"length").ok_or(BencodeError::MissingField("file.length"))?.0)?;
            let BVal::List(path_segs) = dict_get(fdict, b"path").ok_or(BencodeError::MissingField("file.path"))?.0
            else { return Err(BencodeError::InvalidFile("file.path is not a list".into())); };
            if path_segs.is_empty() { return Err(BencodeError::InvalidFile("empty file.path".into())); }
            let mut joined_parts = Vec::with_capacity(path_segs.len());
            for seg in path_segs {
                let s = as_utf8(seg)?;
                if s.contains('/') || s.contains('\\') { return Err(BencodeError::UnsafePath(s, "separator inside path segment")); }
                joined_parts.push(s);
            }
            let rel = joined_parts.join("/");
            validate_safe_relative_path(&rel)?;
            if is_padding {
                padding_file_count += 1;
            } else {
                let norm = rel.nfc().collect::<String>().to_ascii_lowercase();
                if !seen_norm.insert(norm) { return Err(BencodeError::PathCollision(rel)); }
                total_length = total_length.checked_add(len).ok_or(BencodeError::LengthOverflow)?;
            }
            total_piece_span_bytes = total_piece_span_bytes.checked_add(len).ok_or(BencodeError::LengthOverflow)?;
            files.push(TorrentFileInfo { relative_path: rel, length: len, is_padding });
        }
    } else {
        let len = as_u64(dict_get(info_entries, b"length").ok_or(BencodeError::MissingField("info.length"))?.0)?;
        total_length = len;
        total_piece_span_bytes = len;
        files.push(TorrentFileInfo { relative_path: name.clone(), length: len, is_padding: false });
    }

    let expected_pieces = if total_piece_span_bytes == 0 { 0 } else { total_piece_span_bytes.div_ceil(piece_length) as usize };
    if expected_pieces != piece_count {
        return Err(BencodeError::Malformed(format!("piece count {piece_count} != expected {expected_pieces}")));
    }
    let v2_pieces_roots = if is_hybrid_v2 {
        let piece_layers = dict_get(&root_entries, b"piece layers").and_then(|(v, _)| match v { BVal::Dict(d) => Some(d.as_slice()), _ => None });
        validate_hybrid_file_tree(info_entries, piece_layers, piece_length, &files)?
    } else {
        BTreeMap::new()
    };

    let raw_info_sha256 = hex::encode(Sha256::digest(raw_info_slice));
    Ok(ParsedTorrentV1 {
        name,
        metainfo_sha256: hex::encode(Sha256::digest(raw)),
        metainfo_length: raw.len() as u64,
        infohash_v2: is_hybrid_v2.then(|| raw_info_sha256.clone()),
        v2_pieces_roots,
        raw_info_sha256,
        raw_info_length: raw_info_slice.len() as u64,
        infohash_v1: sha1_hex(raw_info_slice),
        is_hybrid_v2,
        piece_length,
        piece_count,
        private_flag,
        announce_urls,
        webseed_urls,
        total_length,
        total_piece_span_bytes,
        padding_file_count,
        files,
    })
}

fn validate_hybrid_file_tree(
    info_entries: &[BDictEntry<'_>],
    piece_layers: Option<&[BDictEntry<'_>]>,
    piece_length: u64,
    v1_files: &[TorrentFileInfo],
) -> Result<BTreeMap<String, String>, BencodeError> {
    let Some((BVal::Dict(tree), _)) = dict_get(info_entries, b"file tree") else {
        return Err(BencodeError::MissingField("info.file tree"));
    };
    fn walk(
        entries: &[BDictEntry<'_>],
        prefix: &mut Vec<String>,
        piece_layers: Option<&[BDictEntry<'_>]>,
        piece_length: u64,
        out: &mut Vec<(String, u64)>,
        roots: &mut BTreeMap<String, String>,
    ) -> Result<(), BencodeError> {
        if entries.is_empty() { return Err(BencodeError::Malformed("empty file tree node".into())); }
        for (key, val, _) in entries {
            let BVal::Dict(sub) = val else { return Err(BencodeError::Malformed("file tree entry is not a dict".into())); };
            if key.is_empty() {
                if prefix.is_empty() || entries.len() != 1 {
                    return Err(BencodeError::Malformed("invalid file leaf in file tree".into()));
                }
                let len = as_u64(dict_get(sub, b"length").ok_or(BencodeError::MissingField("file tree.length"))?.0)?;
                let root_opt = dict_get(sub, b"pieces root").map(|(v, _)| v);
                let rel = prefix.join("/");
                validate_safe_relative_path(&rel)?;
                if len == 0 {
                    if root_opt.is_some() { return Err(BencodeError::Malformed("zero-length file must omit pieces root".into())); }
                } else {
                    let Some(BVal::Bytes(root)) = root_opt else { return Err(BencodeError::MissingField("file tree.pieces root")); };
                    if root.len() != 32 { return Err(BencodeError::Malformed("pieces root must be 32 bytes".into())); }
                    roots.insert(rel.clone(), hex::encode(root));
                    if len > piece_length {
                        let expected_len = (len.div_ceil(piece_length) as usize).saturating_mul(32);
                        let layer_ok = piece_layers.and_then(|pl| dict_get(pl, root))
                            .is_some_and(|(v, _)| matches!(v, BVal::Bytes(b) if b.len() == expected_len));
                        if !layer_ok { return Err(BencodeError::Malformed("missing or invalid piece layers entry".into())); }
                    }
                }
                out.push((rel, len));
            } else {
                let seg = std::str::from_utf8(key).map_err(|_| BencodeError::Malformed("non-utf8 file tree key".into()))?;
                if seg.contains('/') || seg.contains('\\') || prefix.len() >= MAX_PATH_COMPONENTS {
                    return Err(BencodeError::UnsafePath(seg.into(), "invalid file tree segment"));
                }
                prefix.push(seg.to_string());
                walk(sub, prefix, piece_layers, piece_length, out, roots)?;
                prefix.pop();
            }
        }
        Ok(())
    }
    let mut v2_files = Vec::new();
    let mut roots = BTreeMap::new();
    walk(tree, &mut Vec::new(), piece_layers, piece_length, &mut v2_files, &mut roots)?;
    let v1_real: Vec<(&str, u64)> = v1_files.iter().filter(|f| !f.is_padding).map(|f| (f.relative_path.as_str(), f.length)).collect();
    if v2_files.len() != v1_real.len() || v2_files.iter().zip(&v1_real).any(|((p2, l2), (p1, l1))| p2 != p1 || l2 != l1) {
        return Err(BencodeError::Malformed("hybrid v1 files order/lengths disagree with BEP-52 file tree".into()));
    }
    Ok(roots)
}

pub(crate) fn enc_bytes(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(b.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(b);
}
pub(crate) fn enc_int(out: &mut Vec<u8>, n: u64) {
    out.push(b'i');
    out.extend_from_slice(n.to_string().as_bytes());
    out.push(b'e');
}

/// Deterministically builds a valid BitTorrent v1 `.torrent` from in-memory `(relative_path, bytes)` entries.
pub fn build_v1_torrent_bytes(name: &str, files: &[(&str, &[u8])], piece_length: u64, announce: Option<&str>) -> Result<Vec<u8>, BencodeError> {
    validate_safe_relative_path(name)?;
    if files.is_empty() || piece_length == 0 { return Err(BencodeError::Malformed("empty files or zero piece_length".into())); }
    let mut concat = Vec::new();
    for (rel, data) in files { validate_safe_relative_path(rel)?; concat.extend_from_slice(data); }
    let mut pieces = Vec::new();
    for chunk in concat.chunks(piece_length as usize) {
        let hex_h = sha1_hex(chunk);
        pieces.extend_from_slice(&hex::decode(hex_h).expect("valid sha1 hex"));
    }
    let mut info_map: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut name_enc = Vec::new(); enc_bytes(&mut name_enc, name.as_bytes());
    info_map.insert(b"name".to_vec(), name_enc);
    let mut pl_enc = Vec::new(); enc_int(&mut pl_enc, piece_length);
    info_map.insert(b"piece length".to_vec(), pl_enc);
    let mut pc_enc = Vec::new(); enc_bytes(&mut pc_enc, &pieces);
    info_map.insert(b"pieces".to_vec(), pc_enc);
    if files.len() == 1 && files[0].0 == name {
        let mut len_enc = Vec::new(); enc_int(&mut len_enc, files[0].1.len() as u64);
        info_map.insert(b"length".to_vec(), len_enc);
    } else {
        let mut flist = vec![b'l'];
        for (rel, data) in files {
            flist.push(b'd');
            enc_bytes(&mut flist, b"length"); enc_int(&mut flist, data.len() as u64);
            enc_bytes(&mut flist, b"path"); flist.push(b'l');
            for seg in rel.split('/') { enc_bytes(&mut flist, seg.as_bytes()); }
            flist.push(b'e'); flist.push(b'e');
        }
        flist.push(b'e');
        info_map.insert(b"files".to_vec(), flist);
    }
    let mut info_enc = vec![b'd'];
    for (k, v) in info_map { enc_bytes(&mut info_enc, &k); info_enc.extend_from_slice(&v); }
    info_enc.push(b'e');

    let mut root_map: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    if let Some(url) = announce { let mut u = Vec::new(); enc_bytes(&mut u, url.as_bytes()); root_map.insert(b"announce".to_vec(), u); }
    root_map.insert(b"info".to_vec(), info_enc);
    let mut out = vec![b'd'];
    for (k, v) in root_map { enc_bytes(&mut out, &k); out.extend_from_slice(&v); }
    out.push(b'e');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha1_matches_nist_vectors_and_v1_parser_enforces_safety() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let torrent = build_v1_torrent_bytes("demo-bundle", &[("weights.gguf", b"hello-gguf-123456"), ("LICENSE", b"Apache-2.0")], 16_384, Some("https://tracker.example/announce")).unwrap();
        let parsed = parse_v1_torrent_bytes(&torrent).unwrap();
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0].relative_path, "weights.gguf");
        assert_eq!(parsed.total_length, 27);
        assert_eq!(parsed.infohash_v1.len(), 40);
        // Hostile paths rejected: traversal, Windows reserved names, case collisions.
        assert!(validate_safe_relative_path("../escape.gguf").is_err());
        assert!(validate_safe_relative_path("sub/CON.gguf").is_err());
        assert!(validate_safe_relative_path("bad/trailing.").is_err());
        let dup_case = build_v1_torrent_bytes("dup", &[("Model.gguf", b"a"), ("model.gguf", b"b")], 16_384, None).unwrap();
        assert!(matches!(parse_v1_torrent_bytes(&dup_case), Err(BencodeError::PathCollision(_))));
        // Element-bomb bencode (> MAX_BENCODE_NODES) fails closed instead of amplifying heap.
        let mut bomb = Vec::with_capacity(MAX_BENCODE_NODES * 3 + 2);
        bomb.push(b'l');
        for _ in 0..=MAX_BENCODE_NODES { bomb.extend_from_slice(b"i0e"); }
        bomb.push(b'e');
        assert!(matches!(parse_v1_torrent_bytes(&bomb), Err(BencodeError::Malformed(m)) if m.contains("element limit")));
    }
}
