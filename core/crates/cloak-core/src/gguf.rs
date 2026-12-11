//! Single-pass streaming GGUF v2/v3 header parser (skips large arrays without decoding).

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub(crate) const MAX_KV_COUNT: u64 = 16_384;

#[derive(Debug, Error)]
pub enum GgufError {
    #[error("I/O error reading GGUF header: {0}")] Io(#[from] io::Error),
    #[error("Not a GGUF file (bad magic bytes).")] InvalidMagic,
    #[error("Unsupported GGUF version {0} (expected 2 or 3).")] UnsupportedVersion(u32),
    #[error("Malformed GGUF metadata: {0}")] Malformed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GgufMetadata {
    pub version: u32,
    pub tensor_count: u64,
    pub kv_count: u64,
    pub architecture: Option<String>,
    pub name: Option<String>,
    pub context_length: Option<u32>,
    pub block_count: Option<u32>,
    pub embedding_length: Option<u32>,
    pub head_count_kv: Option<u32>,
    pub expert_count: Option<u32>,
    pub expert_used_count: Option<u32>,
    pub file_type: Option<u32>,
    pub has_mtp_head: bool,
    pub pooling_type: Option<u32>,
    pub decision_model_type: Option<String>,
    pub has_vision_projector: bool,
    pub has_audio_projector: bool,
    pub capabilities: Vec<String>,
}

impl GgufMetadata {
    pub fn estimated_kv_bytes_per_token(&self, kv_type: &str) -> u64 {
        let blocks = u64::from(self.block_count.unwrap_or(32).max(1));
        let embed = u64::from(self.embedding_length.unwrap_or(4096).max(256));
        let kv_heads = u64::from(self.head_count_kv.unwrap_or(8).max(1));
        let kv_width = kv_heads.saturating_mul((embed / kv_heads).clamp(64, 256)).min(embed);
        let q16 = match kv_type.trim().to_ascii_lowercase().as_str() {
            "f32" => 64, "f16" | "bf16" => 32, "q5_0" | "q5_1" => 11, "q4_0" | "q4_1" => 9, _ => 17,
        };
        (2u64.saturating_mul(blocks).saturating_mul(kv_width).saturating_mul(q16) / 16).max(1024)
    }

    fn finalize_capabilities(&mut self) {
        let arch = self.architecture.as_deref().unwrap_or("").to_ascii_lowercase();
        let checks = [
            (self.has_vision_projector, "vision"),
            (self.has_audio_projector, "audio"),
            (self.pooling_type.is_some_and(|p| p > 0) || ["bert", "nomic", "embed"].iter().any(|k| arch.contains(k)), "embeddings"),
            (self.decision_model_type.is_some() || ["decision", "systemone", "jev"].iter().any(|k| arch.contains(k)), "decision"),
            (self.has_mtp_head, "speculative"),
            (self.expert_count.is_some_and(|n| n > 0), "moe"),
        ];
        self.capabilities = checks.into_iter().filter(|(on, _)| *on).map(|(_, c)| c.into()).collect();
    }
}

pub fn parse_gguf_header_path(path: &Path) -> Result<GgufMetadata, GgufError> {
    parse_gguf_header_reader(BufReader::with_capacity(64 * 1024, File::open(path)?))
}

pub fn parse_gguf_header_reader<R: Read + Seek>(mut r: R) -> Result<GgufMetadata, GgufError> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" { return Err(GgufError::InvalidMagic); }
    let version = read_u32(&mut r)?;
    if !matches!(version, 2 | 3) { return Err(GgufError::UnsupportedVersion(version)); }
    let (tensor_count, kv_count) = (read_u64(&mut r)?, read_u64(&mut r)?);
    if kv_count > MAX_KV_COUNT { return Err(GgufError::Malformed(format!("excessive kv_count {kv_count}"))); }
    let mut meta = GgufMetadata { version, tensor_count, kv_count, ..Default::default() };
    for _ in 0..kv_count {
        let key = read_bounded_string(&mut r, 512)?;
        let vtype = read_u32(&mut r)?;
        if is_interesting_key(&key) { apply_scalar_kv(&mut meta, &key, vtype, &mut r)?; }
        else { skip_value(&mut r, vtype, 0)?; }
    }
    meta.finalize_capabilities();
    Ok(meta)
}

fn is_interesting_key(k: &str) -> bool {
    matches!(k, "general.architecture" | "general.name" | "general.file_type" | "pooling_type"
        | "clip.has_vision_encoder" | "clip.has_audio_encoder" | "decision.model_type" | "systemone.model_type")
        || [".context_length", ".block_count", ".embedding_length", ".attention.head_count_kv",
            ".expert_count", ".expert_used_count", ".pooling_type", ".decision_model_type",
            ".nextn_predict_layers", ".has_mtp"].iter().any(|s| k.ends_with(s))
        || [".mtp.", "vision.block_count", "audio.block_count"].iter().any(|s| k.contains(s))
}

fn apply_scalar_kv<R: Read + Seek>(m: &mut GgufMetadata, k: &str, vt: u32, r: &mut R) -> Result<(), GgufError> {
    match vt {
        8 => {
            let s = read_bounded_string(r, 4096)?;
            if k == "general.architecture" { m.architecture = Some(s); }
            else if k == "general.name" { m.name = Some(s); }
            else if (k == "decision.model_type" || k == "systemone.model_type" || k.ends_with(".decision_model_type")) && !s.trim().is_empty() {
                m.decision_model_type = Some(s);
            }
        }
        7 => {
            let b = read_u8(r)? != 0;
            if k == "clip.has_vision_encoder" { m.has_vision_projector |= b; }
            else if k == "clip.has_audio_encoder" { m.has_audio_projector |= b; }
            else if k.ends_with(".has_mtp") || k.contains(".mtp.") { m.has_mtp_head |= b; }
        }
        0..=5 | 10 | 11 => {
            let n = read_int_u32(r, vt)?;
            if k == "general.file_type" { m.file_type = Some(n); }
            else if k.ends_with(".context_length") { m.context_length = Some(n); }
            else if k.contains("vision.block_count") { m.has_vision_projector |= n > 0; }
            else if k.contains("audio.block_count") { m.has_audio_projector |= n > 0; }
            else if k.ends_with(".block_count") && !k.contains("vision.") && !k.contains("audio.") { m.block_count = Some(n); }
            else if k.ends_with(".embedding_length") && !k.contains("vision.") && !k.contains("audio.") { m.embedding_length = Some(n); }
            else if k.ends_with(".attention.head_count_kv") { m.head_count_kv = Some(n); }
            else if k.ends_with(".expert_count") { m.expert_count = Some(n); }
            else if k.ends_with(".expert_used_count") { m.expert_used_count = Some(n); }
            else if k == "pooling_type" || k.ends_with(".pooling_type") { m.pooling_type = Some(n); }
            else if k.ends_with(".nextn_predict_layers") || k.contains(".mtp.") { m.has_mtp_head |= n > 0; }
        }
        other => skip_value(r, other, 0)?,
    }
    Ok(())
}

fn scalar_width(vt: u32) -> Option<u64> {
    match vt { 0 | 1 | 7 => Some(1), 2 | 3 => Some(2), 4..=6 => Some(4), 10..=12 => Some(8), _ => None }
}

pub(crate) fn skip_value<R: Read + Seek>(r: &mut R, vt: u32, depth: u8) -> Result<(), GgufError> {
    if depth > 4 { return Err(GgufError::Malformed("nested array depth exceeded".into())); }
    if let Some(w) = scalar_width(vt) { return seek_fwd(r, w); }
    match vt {
        8 => { let len = read_u64(r)?; seek_fwd(r, len) }
        9 => {
            let (et, count) = (read_u32(r)?, read_u64(r)?);
            if let Some(w) = scalar_width(et) {
                seek_fwd(r, count.checked_mul(w).ok_or_else(|| GgufError::Malformed("array overflow".into()))?)
            } else {
                for _ in 0..count { skip_value(r, et, depth + 1)?; }
                Ok(())
            }
        }
        other => Err(GgufError::Malformed(format!("unknown GGUF value type {other}"))),
    }
}

fn seek_fwd<R: Seek>(r: &mut R, n: u64) -> Result<(), GgufError> {
    r.seek(SeekFrom::Current(i64::try_from(n).map_err(|_| GgufError::Malformed("seek overflow".into()))?))?;
    Ok(())
}
fn read_u8<R: Read>(r: &mut R) -> io::Result<u8> { let mut b = [0u8; 1]; r.read_exact(&mut b)?; Ok(b[0]) }
pub(crate) fn read_u32<R: Read>(r: &mut R) -> io::Result<u32> { let mut b = [0u8; 4]; r.read_exact(&mut b)?; Ok(u32::from_le_bytes(b)) }
pub(crate) fn read_u64<R: Read>(r: &mut R) -> io::Result<u64> { let mut b = [0u8; 8]; r.read_exact(&mut b)?; Ok(u64::from_le_bytes(b)) }

fn read_int_u32<R: Read>(r: &mut R, vt: u32) -> Result<u32, GgufError> {
    Ok(match vt {
        0 => u32::from(read_u8(r)?),
        1 => (read_u8(r)? as i8).max(0) as u32,
        2 => { let mut b = [0u8; 2]; r.read_exact(&mut b)?; u32::from(u16::from_le_bytes(b)) }
        3 => { let mut b = [0u8; 2]; r.read_exact(&mut b)?; i16::from_le_bytes(b).max(0) as u32 }
        4 => read_u32(r)?,
        5 => (read_u32(r)? as i32).max(0) as u32,
        10 => read_u64(r)?.min(u64::from(u32::MAX)) as u32,
        11 => (read_u64(r)? as i64).max(0).min(i64::from(u32::MAX)) as u32,
        other => return Err(GgufError::Malformed(format!("non-integer type {other}"))),
    })
}

pub(crate) fn read_bounded_string<R: Read + Seek>(r: &mut R, max_len: usize) -> Result<String, GgufError> {
    let len = read_u64(r)?;
    if len as usize > max_len { seek_fwd(r, len)?; return Ok(String::new()); }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn ps(b: &mut Vec<u8>, s: &str) { b.extend_from_slice(&(s.len() as u64).to_le_bytes()); b.extend_from_slice(s.as_bytes()); }
    fn kv_s(b: &mut Vec<u8>, k: &str, v: &str) { ps(b, k); b.extend_from_slice(&8u32.to_le_bytes()); ps(b, v); }
    fn kv_u(b: &mut Vec<u8>, k: &str, v: u32) { ps(b, k); b.extend_from_slice(&4u32.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes()); }
    fn kv_b(b: &mut Vec<u8>, k: &str, v: bool) { ps(b, k); b.extend_from_slice(&7u32.to_le_bytes()); b.push(u8::from(v)); }

    #[test]
    fn parses_v2_v3_capabilities_skips_arrays_and_rejects_bad_headers() {
        let mut raw = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &128u64.to_le_bytes(), &13u64.to_le_bytes()].concat();
        kv_s(&mut raw, "general.architecture", "qwen3moe");
        kv_u(&mut raw, "general.file_type", 15);
        kv_u(&mut raw, "qwen3moe.context_length", 32_768);
        kv_u(&mut raw, "qwen3moe.block_count", 48);
        kv_u(&mut raw, "qwen3moe.embedding_length", 4096);
        kv_u(&mut raw, "qwen3moe.attention.head_count_kv", 8);
        kv_u(&mut raw, "qwen3moe.expert_count", 64);
        kv_u(&mut raw, "qwen3moe.expert_used_count", 8);
        kv_u(&mut raw, "qwen3moe.nextn_predict_layers", 2);
        kv_b(&mut raw, "clip.has_vision_encoder", true);
        kv_b(&mut raw, "clip.has_audio_encoder", true);
        ps(&mut raw, "tokenizer.ggml.tokens");
        raw.extend_from_slice(&[9u32.to_le_bytes(), 8u32.to_le_bytes()].concat());
        raw.extend_from_slice(&2048u64.to_le_bytes());
        for _ in 0..2048 { ps(&mut raw, "tok"); }
        ps(&mut raw, "tokenizer.ggml.scores");
        raw.extend_from_slice(&[9u32.to_le_bytes(), 6u32.to_le_bytes()].concat());
        raw.extend_from_slice(&2048u64.to_le_bytes());
        raw.resize(raw.len() + 2048 * 4, 0);

        let m = parse_gguf_header_reader(Cursor::new(raw)).unwrap();
        assert_eq!((m.version, m.context_length, m.expert_count, m.file_type), (3, Some(32_768), Some(64), Some(15)));
        assert_eq!(m.capabilities, vec!["vision", "audio", "speculative", "moe"]);
        assert!(m.estimated_kv_bytes_per_token("q8_0") < m.estimated_kv_bytes_per_token("f16"));

        let mut emb = [b"GGUF".as_slice(), &2u32.to_le_bytes(), &12u64.to_le_bytes(), &3u64.to_le_bytes()].concat();
        kv_s(&mut emb, "general.architecture", "nomic-bert");
        kv_u(&mut emb, "nomic-bert.pooling_type", 1);
        kv_s(&mut emb, "decision.model_type", "systemone-v1");
        let em = parse_gguf_header_reader(Cursor::new(emb)).unwrap();
        assert_eq!(em.capabilities, vec!["embeddings", "decision"]);
        assert!(matches!(parse_gguf_header_reader(Cursor::new(b"NOPE\x03\0\0\0")), Err(GgufError::InvalidMagic)));
        assert!(matches!(parse_gguf_header_reader(Cursor::new(b"GGUF\x01\0\0\0")), Err(GgufError::UnsupportedVersion(1))));
    }
}
