//! Pure-Rust on-chain `TEERegistry.getActiveTEEs(uint8)` client & ABI decoder.
//!
//! Fetches active LLM-proxy AWS Nitro TEE enclaves directly from OpenGradient's
//! on-chain registry (`0x703cB174AEadB35D611858369B4b1111dC9Abda6` on Chain ID 10740)
//! so the untrusted OHTTP relay can NEVER substitute HPKE or RSA signing keys.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{
    OG_DEFAULT_EXCLUDED_TEE_IDS, OG_TEE_TYPE_LLM_PROXY, OpenGradientError, OpenGradientTeeSummary,
    ohttp::{AEAD_ID_CHACHA20_POLY1305, KDF_ID_HKDF_SHA256, KEM_ID_X25519},
    validate_registry_rpc_url,
    verify::tee_id_for_der,
};
use crate::integration_kit::{
    EvmRpcClient, decode_hex_bytes, encode_call_words, encode_hex_0x, extract_single_rpc_str,
    strip_0x, u64_to_word, word_to_addr, word_to_u64,
};

pub const DEFAULT_TEE_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
pub struct ResolvedTee {
    pub tee_id: String,
    pub owner: String,
    pub payment_address: String,
    pub endpoint: String,
    pub signing_key_der: Vec<u8>,
    pub tls_cert_der: Vec<u8>,
    pub pcr_hash: String,
    pub ohttp_key_id: u8,
    pub ohttp_public_key: Option<[u8; 32]>,
}

impl ResolvedTee {
    pub fn summary(&self) -> OpenGradientTeeSummary {
        OpenGradientTeeSummary {
            tee_id: self.tee_id.clone(),
            endpoint: self.endpoint.clone(),
            payment_address: self.payment_address.clone(),
            pcr_hash: self.pcr_hash.clone(),
            ohttp_key_id: self.ohttp_key_id,
            has_ohttp: self.ohttp_public_key.is_some(),
            has_tls_pin: !self.tls_cert_der.is_empty(),
        }
    }
}

#[derive(Default)]
pub struct TeeCache {
    cached: Vec<ResolvedTee>,
    expires_at: Option<Instant>,
}

impl TeeCache {
    pub fn get_fresh(&self) -> Option<Vec<ResolvedTee>> {
        (self.expires_at.is_some_and(|exp| Instant::now() < exp) && !self.cached.is_empty())
            .then(|| self.cached.clone())
    }
    pub fn put(&mut self, tees: Vec<ResolvedTee>) {
        self.cached = tees;
        self.expires_at = Some(Instant::now() + DEFAULT_TEE_CACHE_TTL);
    }
    pub fn invalidate(&mut self, tee_id: Option<&str>) {
        match tee_id {
            None => {
                self.cached.clear();
                self.expires_at = None;
            }
            Some(id) => {
                self.cached.retain(|t| !t.tee_id.eq_ignore_ascii_case(id));
                if self.cached.is_empty() {
                    self.expires_at = None;
                }
            }
        }
    }
}

/// Builds the JSON-RPC `eth_call` payload for `TEERegistry.getActiveTEEs(uint8)`.
pub fn build_get_active_tees_rpc(registry_address: &str, tee_type: u8) -> Value {
    let data = encode_call_words("getActiveTEEs(uint8)", &[u64_to_word(u64::from(tee_type))]);
    EvmRpcClient::eth_call_request(1, registry_address, &data)
}

pub async fn fetch_active_tees(
    client: &reqwest::Client,
    rpc_url: &str,
    registry_address: &str,
    excluded_ids: &[&str],
) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    let valid_url = validate_registry_rpc_url(rpc_url)?;
    let data =
        encode_call_words("getActiveTEEs(uint8)", &[u64_to_word(u64::from(OG_TEE_TYPE_LLM_PROXY))]);
    let (_, bytes) = EvmRpcClient::single(valid_url.as_str(), client.clone(), None)
        .with_max_response_bytes(4 * 1024 * 1024)
        .eth_call(registry_address, &data, None, "TEE registry RPC")
        .await
        .map_err(|e| OpenGradientError::Registry(e.to_string()))?;
    decode_tee_info_array(&bytes, excluded_ids)
}

pub fn parse_active_tees_rpc(
    rpc_json: &Value,
    excluded_ids: &[&str],
) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    let hex_str = extract_single_rpc_str(rpc_json, "TEE registry RPC")
        .map_err(|e| OpenGradientError::Registry(e.to_string()))?;
    let bytes = decode_hex_bytes(hex_str).map_err(OpenGradientError::Registry)?;
    decode_tee_info_array(&bytes, excluded_ids)
}

fn reg_err(msg: &str) -> OpenGradientError {
    OpenGradientError::Registry(msg.into())
}

fn read_word(buf: &[u8], offset: usize) -> Result<&[u8; 32], OpenGradientError> {
    let end = offset.checked_add(32).ok_or_else(|| reg_err("ABI offset overflow"))?;
    buf.get(offset..end)
        .ok_or_else(|| reg_err("ABI truncated word"))?
        .try_into()
        .map_err(|_| reg_err("ABI word length"))
}

fn read_usize(buf: &[u8], offset: usize) -> Result<usize, OpenGradientError> {
    let v = word_to_u64(read_word(buf, offset)?).map_err(OpenGradientError::Registry)?;
    usize::try_from(v).map_err(|_| reg_err("ABI usize overflow"))
}

fn read_bytes(buf: &[u8], base: usize, rel_slot: usize) -> Result<&[u8], OpenGradientError> {
    let start = base.checked_add(read_usize(buf, rel_slot)?).ok_or_else(|| reg_err("ABI overflow"))?;
    let len = read_usize(buf, start)?;
    let data_start = start.checked_add(32).ok_or_else(|| reg_err("ABI start overflow"))?;
    let data_end = data_start.checked_add(len).ok_or_else(|| reg_err("ABI end overflow"))?;
    buf.get(data_start..data_end).ok_or_else(|| reg_err("ABI bytes out of bounds"))
}

/// Decodes Solidity ABI-encoded `TEEInfo[]` returned by `TEERegistry.getActiveTEEs(uint8)`.
pub fn decode_tee_info_array(
    bytes: &[u8],
    excluded_ids: &[&str],
) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    if bytes.len() < 64 {
        return Err(reg_err("ABI payload too short for TEEInfo[]"));
    }
    let array_offset = read_usize(bytes, 0)?;
    let count = read_usize(bytes, array_offset)?;
    let elems_base = array_offset.checked_add(32).ok_or_else(|| reg_err("ABI base overflow"))?;
    if count > 256 {
        return Err(reg_err("TEEInfo[] exceeds safety cap"));
    }
    let mut out = Vec::new();
    for i in 0..count {
        let tbase = elems_base
            .checked_add(read_usize(bytes, elems_base + i * 32)?)
            .ok_or_else(|| reg_err("ABI tuple offset overflow"))?;
        let owner = word_to_addr(read_word(bytes, tbase)?).map_err(OpenGradientError::Registry)?;
        let payment_address =
            word_to_addr(read_word(bytes, tbase + 32)?).map_err(OpenGradientError::Registry)?;
        let endpoint = String::from_utf8(read_bytes(bytes, tbase, tbase + 64)?.to_vec())
            .map_err(|_| reg_err("TEE endpoint not valid UTF-8"))?;
        let signing_key_der = read_bytes(bytes, tbase, tbase + 96)?.to_vec();
        let tls_cert_der = read_bytes(bytes, tbase, tbase + 128)?.to_vec();
        let pcr_hash = encode_hex_0x(read_word(bytes, tbase + 160)?);
        if read_usize(bytes, tbase + 224)? == 0 || signing_key_der.is_empty() {
            continue;
        }
        let tee_id = tee_id_for_der(&signing_key_der);
        if excluded_ids.iter().chain(OG_DEFAULT_EXCLUDED_TEE_IDS).any(|ex| ex.eq_ignore_ascii_case(&tee_id))
        {
            continue;
        }
        let obase = tbase
            .checked_add(read_usize(bytes, tbase + 320)?)
            .ok_or_else(|| reg_err("ABI ohttp offset overflow"))?;
        let (key_id, kem_id, kdf_id, aead_id) = (
            read_usize(bytes, obase)? as u8,
            read_usize(bytes, obase + 32)? as u16,
            read_usize(bytes, obase + 64)? as u16,
            read_usize(bytes, obase + 96)? as u16,
        );
        let hpke_pk = read_bytes(bytes, obase, obase + 128)?;
        let ohttp_public_key = (kem_id == KEM_ID_X25519
            && kdf_id == KDF_ID_HKDF_SHA256
            && aead_id == AEAD_ID_CHACHA20_POLY1305)
            .then(|| <[u8; 32]>::try_from(hpke_pk).ok())
            .flatten();
        out.push(ResolvedTee {
            tee_id, owner, payment_address, endpoint, signing_key_der, tls_cert_der, pcr_hash,
            ohttp_key_id: key_id, ohttp_public_key,
        });
    }
    Ok(out)
}

/// Selects an eligible enclave matching optional PCR pin + mode requirements.
pub fn select_tee(
    tees: &[ResolvedTee],
    require_ohttp: bool,
    require_tls_pin: bool,
    expected_pcr_hash: Option<&str>,
) -> Result<ResolvedTee, OpenGradientError> {
    let want_pcr = expected_pcr_hash
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("0x{}", strip_0x(s).to_ascii_lowercase()));
    let eligible: Vec<&ResolvedTee> = tees
        .iter()
        .filter(|t| {
            (!require_ohttp || t.ohttp_public_key.is_some())
                && (!require_tls_pin || !t.tls_cert_der.is_empty())
                && want_pcr.as_deref().is_none_or(|p| t.pcr_hash.eq_ignore_ascii_case(p))
        })
        .collect();
    if eligible.is_empty() {
        return Err(match want_pcr {
            Some(p) => OpenGradientError::Registry(format!(
                "no active registry TEE matches pinned PCR hash {p} (refusing unverified enclave)"
            )),
            None => reg_err("no eligible active TEE found in OpenGradient registry"),
        });
    }
    Ok(eligible[rand::random::<usize>() % eligible.len()].clone())
}
