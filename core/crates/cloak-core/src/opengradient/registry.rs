//! Pure-Rust on-chain `TEERegistry.getActiveTEEs(uint8)` client & ABI decoder.
//!
//! Fetches active LLM-proxy AWS Nitro TEE enclaves directly from OpenGradient's
//! on-chain registry (`0x703cB174AEadB35D611858369B4b1111dC9Abda6` on Chain ID 10740)
//! so the untrusted OHTTP relay can NEVER substitute HPKE or RSA signing keys.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    OG_DEFAULT_EXCLUDED_TEE_IDS, OG_TEE_TYPE_LLM_PROXY, OpenGradientError, OpenGradientTeeSummary,
    ohttp::{AEAD_ID_CHACHA20_POLY1305, KDF_ID_HKDF_SHA256, KEM_ID_X25519},
    validate_registry_rpc_url,
    verify::tee_id_for_der,
};
use crate::credentials::keccak256;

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

pub struct TeeCache {
    cached: Vec<ResolvedTee>,
    expires_at: Option<Instant>,
}

impl Default for TeeCache {
    fn default() -> Self { Self { cached: Vec::new(), expires_at: None } }
}

impl TeeCache {
    pub fn get_fresh(&self) -> Option<Vec<ResolvedTee>> {
        if self.expires_at.is_some_and(|exp| Instant::now() < exp) && !self.cached.is_empty() {
            Some(self.cached.clone())
        } else {
            None
        }
    }
    pub fn put(&mut self, tees: Vec<ResolvedTee>) {
        self.cached = tees;
        self.expires_at = Some(Instant::now() + DEFAULT_TEE_CACHE_TTL);
    }
    pub fn invalidate(&mut self, tee_id: Option<&str>) {
        match tee_id {
            None => { self.cached.clear(); self.expires_at = None; }
            Some(id) => {
                let norm = id.to_ascii_lowercase();
                self.cached.retain(|t| t.tee_id.to_ascii_lowercase() != norm);
                if self.cached.is_empty() { self.expires_at = None; }
            }
        }
    }
}

/// Builds the JSON-RPC `eth_call` payload for `TEERegistry.getActiveTEEs(uint8)`.
pub fn build_get_active_tees_rpc(registry_address: &str, tee_type: u8) -> Value {
    let sel = &keccak256(b"getActiveTEEs(uint8)")[..4];
    let mut data = Vec::with_capacity(36);
    data.extend_from_slice(sel);
    data.extend_from_slice(&[0u8; 31]);
    data.push(tee_type);
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_call",
        "params": [
            { "to": registry_address, "data": format!("0x{}", hex::encode(data)) },
            "latest"
        ]
    })
}

pub async fn fetch_active_tees(
    client: &reqwest::Client,
    rpc_url: &str,
    registry_address: &str,
    excluded_ids: &[&str],
) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    let valid_url = validate_registry_rpc_url(rpc_url)?;
    let payload = build_get_active_tees_rpc(registry_address, OG_TEE_TYPE_LLM_PROXY);
    let resp = client
        .post(valid_url)
        .json(&payload)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| OpenGradientError::Registry(format!("TEE registry RPC failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(OpenGradientError::Registry(format!("TEE registry HTTP {}", resp.status())));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| OpenGradientError::Registry(format!("invalid JSON from TEE registry: {e}")))?;
    parse_active_tees_rpc(&body, excluded_ids)
}

pub fn parse_active_tees_rpc(rpc_json: &Value, excluded_ids: &[&str]) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    if let Some(err) = rpc_json.get("error") && !err.is_null() {
        return Err(OpenGradientError::Registry(format!("RPC error: {err}")));
    }
    let hex_str = rpc_json
        .get("result")
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("0x"))
        .ok_or_else(|| OpenGradientError::Registry("missing 0x result field".into()))?;
    let bytes = hex::decode(hex_str).map_err(|e| OpenGradientError::Registry(format!("invalid hex: {e}")))?;
    decode_tee_info_array(&bytes, excluded_ids)
}

fn read_word(buf: &[u8], offset: usize) -> Result<&[u8; 32], OpenGradientError> {
    let end = offset.checked_add(32).ok_or_else(|| OpenGradientError::Registry("ABI offset overflow".into()))?;
    let slice = buf.get(offset..end).ok_or_else(|| OpenGradientError::Registry("ABI truncated word".into()))?;
    slice.try_into().map_err(|_| OpenGradientError::Registry("ABI word length".into()))
}

fn read_usize(buf: &[u8], offset: usize) -> Result<usize, OpenGradientError> {
    let w = read_word(buf, offset)?;
    if w[..24].iter().any(|&b| b != 0) {
        return Err(OpenGradientError::Registry("ABI uint256 exceeds usize".into()));
    }
    let mut arr = [0u8; 8];
    arr.copy_from_slice(&w[24..32]);
    usize::try_from(u64::from_be_bytes(arr)).map_err(|_| OpenGradientError::Registry("ABI usize overflow".into()))
}

fn read_bytes<'a>(buf: &'a [u8], base: usize, rel_offset_slot: usize) -> Result<&'a [u8], OpenGradientError> {
    let rel = read_usize(buf, rel_offset_slot)?;
    let start = base.checked_add(rel).ok_or_else(|| OpenGradientError::Registry("ABI bytes offset overflow".into()))?;
    let len = read_usize(buf, start)?;
    let data_start = start.checked_add(32).ok_or_else(|| OpenGradientError::Registry("ABI bytes start overflow".into()))?;
    let data_end = data_start.checked_add(len).ok_or_else(|| OpenGradientError::Registry("ABI bytes end overflow".into()))?;
    buf.get(data_start..data_end).ok_or_else(|| OpenGradientError::Registry("ABI bytes out of bounds".into()))
}

fn read_address(buf: &[u8], offset: usize) -> Result<String, OpenGradientError> {
    let w = read_word(buf, offset)?;
    Ok(format!("0x{}", hex::encode(&w[12..32])))
}

/// Decodes Solidity ABI-encoded `TEEInfo[]` returned by `TEERegistry.getActiveTEEs(uint8)`.
pub fn decode_tee_info_array(bytes: &[u8], excluded_ids: &[&str]) -> Result<Vec<ResolvedTee>, OpenGradientError> {
    if bytes.len() < 64 {
        return Err(OpenGradientError::Registry("ABI payload too short for TEEInfo[]".into()));
    }
    let array_offset = read_usize(bytes, 0)?;
    let count = read_usize(bytes, array_offset)?;
    let elems_base = array_offset.checked_add(32).ok_or_else(|| OpenGradientError::Registry("ABI array base overflow".into()))?;
    if count > 256 {
        return Err(OpenGradientError::Registry("TEEInfo[] exceeds safety cap".into()));
    }
    let mut out = Vec::new();
    for i in 0..count {
        let elem_rel = read_usize(bytes, elems_base + i * 32)?;
        let tbase = elems_base.checked_add(elem_rel).ok_or_else(|| OpenGradientError::Registry("ABI tuple offset overflow".into()))?;
        let owner = read_address(bytes, tbase)?;
        let payment_address = read_address(bytes, tbase + 32)?;
        let endpoint_bytes = read_bytes(bytes, tbase, tbase + 2 * 32)?;
        let endpoint = String::from_utf8(endpoint_bytes.to_vec())
            .map_err(|_| OpenGradientError::Registry("TEE endpoint not valid UTF-8".into()))?;
        let signing_key_der = read_bytes(bytes, tbase, tbase + 3 * 32)?.to_vec();
        let tls_cert_der = read_bytes(bytes, tbase, tbase + 4 * 32)?.to_vec();
        let pcr_word = read_word(bytes, tbase + 5 * 32)?;
        let pcr_hash = format!("0x{}", hex::encode(pcr_word));
        let enabled = read_usize(bytes, tbase + 7 * 32)? != 0;
        if !enabled || signing_key_der.is_empty() {
            continue;
        }

        let tee_id = tee_id_for_der(&signing_key_der);
        if excluded_ids.iter().any(|ex| ex.eq_ignore_ascii_case(&tee_id))
            || OG_DEFAULT_EXCLUDED_TEE_IDS.iter().any(|ex| ex.eq_ignore_ascii_case(&tee_id))
        {
            continue;
        }

        // Slot 10: offset to OhttpConfig dynamic tuple
        let ohttp_rel = read_usize(bytes, tbase + 10 * 32)?;
        let obase = tbase.checked_add(ohttp_rel).ok_or_else(|| OpenGradientError::Registry("ABI ohttp offset overflow".into()))?;
        let key_id = read_usize(bytes, obase)? as u8;
        let kem_id = read_usize(bytes, obase + 32)? as u16;
        let kdf_id = read_usize(bytes, obase + 2 * 32)? as u16;
        let aead_id = read_usize(bytes, obase + 3 * 32)? as u16;
        let hpke_pk = read_bytes(bytes, obase, obase + 4 * 32)?;
        let ohttp_public_key = if hpke_pk.len() == 32
            && kem_id == KEM_ID_X25519
            && kdf_id == KDF_ID_HKDF_SHA256
            && aead_id == AEAD_ID_CHACHA20_POLY1305
        {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(hpke_pk);
            Some(arr)
        } else {
            None
        };

        out.push(ResolvedTee {
            tee_id,
            owner,
            payment_address,
            endpoint,
            signing_key_der,
            tls_cert_der,
            pcr_hash,
            ohttp_key_id: key_id,
            ohttp_public_key,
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
        .map(|s| if s.starts_with("0x") || s.starts_with("0X") { s.to_ascii_lowercase() } else { format!("0x{}", s.to_ascii_lowercase()) });

    let eligible: Vec<&ResolvedTee> = tees
        .iter()
        .filter(|t| (!require_ohttp || t.ohttp_public_key.is_some()) && (!require_tls_pin || !t.tls_cert_der.is_empty()))
        .filter(|t| want_pcr.as_deref().is_none_or(|p| t.pcr_hash.eq_ignore_ascii_case(p)))
        .collect();

    if eligible.is_empty() {
        return Err(if let Some(p) = want_pcr {
            OpenGradientError::Registry(format!("no active registry TEE matches pinned PCR hash {p} (refusing unverified enclave)"))
        } else {
            OpenGradientError::Registry("no eligible active TEE found in OpenGradient registry".into())
        });
    }
    let idx = (rand::random::<usize>()) % eligible.len();
    Ok(eligible[idx].clone())
}
