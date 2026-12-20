//! User-owned IPFS pinning for POIDH proof uploads (Pinata JWT or local Kubo node).
//!
//! Security invariants:
//! - Zero hardcoded third-party upload tokens or Railway browser keys.
//! - Credentials are sealed `0600` in `data_dir/poidh/pinning.seal` via Cloak `SecretStore`.
//! - Only EXIF/GPS-scrubbed, disclosure-verified bytes matching `reviewed_sha256` are ever pinned.
//! - Builds standard POIDH ERC-721 claim metadata JSON (`{ name, description, image, external_url }`)
//!   so minted claim NFTs render natively on `poidh.xyz`, explorers, and Cloak.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::SecurityProfile;
use crate::poidh::tx::{poidh_dir, read_bounded_poidh_file_if_present};
use crate::poidh::{PoidhError, PoidhRpcPolicy, preflight_proof_file_bytes};
use crate::storage::{SecretStore, write_owner_only_atomically};
use crate::taskmarket::{collect_private_corpus_from_data_dir, scan_for_disclosure};
use crate::work_http::{BoundedReadError, read_bounded_bytes};

const PINNING_SEAL_FILE: &str = "pinning.seal";
const PINNING_SEAL_AAD: &[u8] = b"regents-cloak-poidh-pinning-v1";
const MAX_PINNING_SEAL_BYTES: u64 = 64 * 1024;
const MAX_PINNING_RESPONSE_BYTES: usize = 256 * 1024;
const PINATA_PIN_FILE_URL: &str = "https://api.pinata.cloud/pinning/pinFileToIPFS";
const PINATA_PIN_JSON_URL: &str = "https://api.pinata.cloud/pinning/pinJSONToIPFS";
const DEFAULT_KUBO_URL: &str = "http://127.0.0.1:5001";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoidhPinningProvider {
    PinataJwt,
    LocalKubo,
}

#[derive(Debug, Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct SealedPinningConfig {
    #[zeroize(skip)]
    provider: PoidhPinningProvider,
    #[serde(default)]
    jwt: Option<String>,
    #[serde(default)]
    kubo_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhPinningStatus {
    pub configured: bool,
    pub provider: Option<PoidhPinningProvider>,
    pub endpoint_display: Option<String>,
    pub secret_backing: String,
    pub secret_backing_os_managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhPinnedClaimArtifact {
    pub provider: PoidhPinningProvider,
    pub media_cid: String,
    pub media_uri: String,
    pub metadata_cid: String,
    pub metadata_uri: String,
    pub gateway_preview_url: String,
    pub scrubbed_sha256: String,
    pub removed_metadata_fields: Vec<String>,
    pub verified_via_tor: bool,
}

fn pinning_seal_path(data_dir: &Path) -> PathBuf {
    poidh_dir(data_dir).join(PINNING_SEAL_FILE)
}

fn validate_kubo_url(raw: Option<&str>) -> Result<String, PoidhError> {
    let url_str = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_KUBO_URL);
    let parsed = Url::parse(url_str)
        .map_err(|_| PoidhError::UnsafeProofUrl("Invalid local IPFS (Kubo) URL.".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(PoidhError::UnsafeProofUrl(
            "Local IPFS (Kubo) URL must use http:// or https://.".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PoidhError::UnsafeProofUrl(
            "Local IPFS URL must not embed credentials.".into(),
        ));
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some()
    {
        return Err(PoidhError::UnsafeProofUrl(
            "Local IPFS (Kubo) URL must be an origin without path, query, or fragment.".into(),
        ));
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1") {
        return Err(PoidhError::UnsafeProofUrl(
            "Local IPFS (Kubo) endpoint must be on loopback (127.0.0.1 or localhost).".into(),
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

fn unseal_pinning_config(data_dir: &Path) -> Result<Option<SealedPinningConfig>, PoidhError> {
    let path = pinning_seal_path(data_dir);
    let Some(ct) =
        read_bounded_poidh_file_if_present(&path, MAX_PINNING_SEAL_BYTES, "POIDH pinning config")?
    else {
        return Ok(None);
    };
    let dir = poidh_dir(data_dir);
    let store = SecretStore::new(&dir);
    let pt =
        Zeroizing::new(store.unprotect(&ct, PINNING_SEAL_AAD).map_err(|e| {
            PoidhError::Wallet(format!("Could not unlock POIDH pinning config: {e}"))
        })?);
    let cfg: SealedPinningConfig = serde_json::from_slice(&pt)
        .map_err(|e| PoidhError::Journal(format!("POIDH pinning config is unreadable: {e}")))?;
    Ok(Some(cfg))
}

pub fn poidh_pinning_status(data_dir: &Path) -> PoidhPinningStatus {
    let path = pinning_seal_path(data_dir);
    let dir = poidh_dir(data_dir);
    let file_ok = crate::app_platform::reject_symlink_path(&path).is_ok()
        && fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
    let backing = file_ok
        .then(|| SecretStore::file_backing(&path))
        .flatten()
        .unwrap_or_else(|| SecretStore::new(&dir).backing());
    let cfg = file_ok
        .then(|| unseal_pinning_config(data_dir).ok().flatten())
        .flatten();
    let (configured, provider, endpoint_display) = match cfg {
        Some(c) => {
            let ep = match c.provider {
                PoidhPinningProvider::PinataJwt => "Pinata IPFS (pinata.cloud)".to_string(),
                PoidhPinningProvider::LocalKubo => c
                    .kubo_url
                    .clone()
                    .unwrap_or_else(|| DEFAULT_KUBO_URL.to_string()),
            };
            (true, Some(c.provider), Some(ep))
        }
        None => (false, None, None),
    };
    PoidhPinningStatus {
        configured,
        provider,
        endpoint_display,
        secret_backing: backing.label().to_string(),
        secret_backing_os_managed: backing.is_os_managed(),
    }
}

pub fn save_poidh_pinning_config(
    data_dir: &Path,
    provider: PoidhPinningProvider,
    jwt: Option<&str>,
    kubo_url: Option<&str>,
) -> Result<PoidhPinningStatus, PoidhError> {
    let path = pinning_seal_path(data_dir);
    crate::app_platform::reject_symlink_path(&path)
        .map_err(|e| PoidhError::Journal(format!("Refused symlinked POIDH pinning config: {e}")))?;
    let cfg = match provider {
        PoidhPinningProvider::PinataJwt => {
            let clean = jwt.map(str::trim).unwrap_or("");
            if clean.len() < 16
                || clean.len() > 4096
                || !clean.chars().all(|c| c.is_ascii_graphic())
            {
                return Err(PoidhError::Wallet(
                    "Enter a valid Pinata JWT (printable ASCII, no spaces).".into(),
                ));
            }
            SealedPinningConfig {
                provider,
                jwt: Some(clean.to_string()),
                kubo_url: None,
            }
        }
        PoidhPinningProvider::LocalKubo => SealedPinningConfig {
            provider,
            jwt: None,
            kubo_url: Some(validate_kubo_url(kubo_url)?),
        },
    };
    let dir = poidh_dir(data_dir);
    let plain = Zeroizing::new(
        serde_json::to_vec(&cfg)
            .map_err(|e| PoidhError::Journal(format!("Could not encode pinning config: {e}")))?,
    );
    let sealed = SecretStore::new(&dir)
        .protect(&plain, PINNING_SEAL_AAD)
        .map_err(|e| PoidhError::Wallet(format!("Could not seal pinning config: {e}")))?;
    write_owner_only_atomically(&path, &sealed)
        .map_err(|e| PoidhError::Journal(format!("Could not save pinning config: {e}")))?;
    Ok(poidh_pinning_status(data_dir))
}

pub fn clear_poidh_pinning_config(data_dir: &Path) -> Result<PoidhPinningStatus, PoidhError> {
    let path = pinning_seal_path(data_dir);
    crate::app_platform::reject_symlink_path(&path)
        .map_err(|e| PoidhError::Journal(format!("Refused symlinked POIDH pinning config: {e}")))?;
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PoidhError::Journal(format!(
                "Could not remove pinning config: {e}"
            )));
        }
    }
    Ok(poidh_pinning_status(data_dir))
}

fn sanitize_upload_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let filtered: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '-' | '_'))
        .collect();
    let clean: String = filtered.trim_start_matches('.').chars().take(96).collect();
    if clean.is_empty() {
        "proof.bin".to_string()
    } else {
        clean
    }
}

fn build_single_file_multipart(
    boundary: &str,
    field_name: &str,
    file_name: &str,
    content_type: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn validate_cid(raw: &str) -> Result<String, PoidhError> {
    let cid = raw.trim();
    if cid.len() < 16 || cid.len() > 128 || !cid.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(PoidhError::RpcDecode(
            "IPFS pinning provider returned an invalid CID.".into(),
        ));
    }
    Ok(cid.to_string())
}

async fn pin_via_pinata(
    client: &reqwest::Client,
    jwt: &str,
    file_name: &str,
    mime_type: &str,
    scrubbed_bytes: &[u8],
    claim_name: &str,
    claim_desc: &str,
) -> Result<(String, String), PoidhError> {
    let boundary = format!("CloakPoidhBoundary{}", uuid::Uuid::new_v4().simple());
    let safe_name = sanitize_upload_filename(file_name);
    let body =
        build_single_file_multipart(&boundary, "file", &safe_name, mime_type, scrubbed_bytes);

    let mut file_resp = client
        .post(PINATA_PIN_FILE_URL)
        .header("Authorization", format!("Bearer {jwt}"))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("Pinata upload failed: {e}")))?;

    if !file_resp.status().is_success() {
        return Err(PoidhError::RpcUnavailable(format!(
            "Pinata rejected file upload with HTTP {}. Check your JWT permissions.",
            file_resp.status().as_u16()
        )));
    }
    let file_raw = read_bounded_bytes(&mut file_resp, MAX_PINNING_RESPONSE_BYTES)
        .await
        .map_err(|e| match e {
            BoundedReadError::Oversized => {
                PoidhError::RpcDecode("Pinata response oversized.".into())
            }
            BoundedReadError::Transport => {
                PoidhError::RpcUnavailable("Pinata upload stream interrupted.".into())
            }
        })?;
    let file_json: Value = serde_json::from_slice(&file_raw)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid Pinata file response: {e}")))?;
    let media_cid = validate_cid(
        file_json
            .get("IpfsHash")
            .and_then(Value::as_str)
            .ok_or_else(|| PoidhError::RpcDecode("Pinata response missing IpfsHash.".into()))?,
    )?;

    let metadata_payload = json!({
        "pinataContent": {
            "name": claim_name,
            "description": claim_desc,
            "image": format!("ipfs://{media_cid}"),
            "external_url": "https://poidh.xyz/"
        },
        "pinataMetadata": {
            "name": format!("poidh-claim-{safe_name}.json")
        }
    });
    let mut meta_resp = client
        .post(PINATA_PIN_JSON_URL)
        .header("Authorization", format!("Bearer {jwt}"))
        .json(&metadata_payload)
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("Pinata metadata upload failed: {e}")))?;
    if !meta_resp.status().is_success() {
        return Err(PoidhError::RpcUnavailable(format!(
            "Pinata rejected metadata upload with HTTP {}.",
            meta_resp.status().as_u16()
        )));
    }
    let meta_raw = read_bounded_bytes(&mut meta_resp, MAX_PINNING_RESPONSE_BYTES)
        .await
        .map_err(|e| match e {
            BoundedReadError::Oversized => {
                PoidhError::RpcDecode("Pinata metadata response oversized.".into())
            }
            BoundedReadError::Transport => {
                PoidhError::RpcUnavailable("Pinata metadata stream interrupted.".into())
            }
        })?;
    let meta_json: Value = serde_json::from_slice(&meta_raw)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid Pinata metadata response: {e}")))?;
    let metadata_cid = validate_cid(
        meta_json
            .get("IpfsHash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                PoidhError::RpcDecode("Pinata metadata response missing IpfsHash.".into())
            })?,
    )?;
    Ok((media_cid, metadata_cid))
}

async fn pin_via_kubo(
    kubo_base: &str,
    file_name: &str,
    mime_type: &str,
    scrubbed_bytes: &[u8],
    claim_name: &str,
    claim_desc: &str,
) -> Result<(String, String), PoidhError> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .user_agent("Regents-Cloak-POIDH/3")
        .build()
        .map_err(|e| {
            PoidhError::RpcUnavailable(format!("Could not create local IPFS client: {e}"))
        })?;
    let add_url = format!("{kubo_base}/api/v0/add?pin=true&cid-version=1");

    let boundary1 = format!("CloakKuboFile{}", uuid::Uuid::new_v4().simple());
    let safe_name = sanitize_upload_filename(file_name);
    let body1 =
        build_single_file_multipart(&boundary1, "file", &safe_name, mime_type, scrubbed_bytes);
    let mut r1 = client
        .post(&add_url)
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary1}"),
        )
        .body(body1)
        .send()
        .await
        .map_err(|e| {
            PoidhError::RpcUnavailable(format!(
                "Could not reach local IPFS node at {kubo_base}: {e}"
            ))
        })?;
    if !r1.status().is_success() {
        return Err(PoidhError::RpcUnavailable(format!(
            "Local IPFS node returned HTTP {}.",
            r1.status().as_u16()
        )));
    }
    let raw1 = read_bounded_bytes(&mut r1, MAX_PINNING_RESPONSE_BYTES)
        .await
        .map_err(|_| {
            PoidhError::RpcUnavailable("Local IPFS response stream interrupted.".into())
        })?;
    let j1: Value = serde_json::from_slice(&raw1)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid local IPFS add response: {e}")))?;
    let media_cid = validate_cid(
        j1.get("Hash")
            .and_then(Value::as_str)
            .ok_or_else(|| PoidhError::RpcDecode("Local IPFS response missing Hash.".into()))?,
    )?;

    let metadata_bytes = serde_json::to_vec(&json!({
        "name": claim_name,
        "description": claim_desc,
        "image": format!("ipfs://{media_cid}"),
        "external_url": "https://poidh.xyz/"
    }))
    .map_err(|e| PoidhError::Journal(format!("Could not serialize claim metadata: {e}")))?;

    let boundary2 = format!("CloakKuboMeta{}", uuid::Uuid::new_v4().simple());
    let body2 = build_single_file_multipart(
        &boundary2,
        "file",
        "claim-metadata.json",
        "application/json",
        &metadata_bytes,
    );
    let mut r2 = client
        .post(&add_url)
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary2}"),
        )
        .body(body2)
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("Local IPFS metadata pin failed: {e}")))?;
    if !r2.status().is_success() {
        return Err(PoidhError::RpcUnavailable(format!(
            "Local IPFS node rejected metadata pin with HTTP {}.",
            r2.status().as_u16()
        )));
    }
    let raw2 = read_bounded_bytes(&mut r2, MAX_PINNING_RESPONSE_BYTES)
        .await
        .map_err(|_| {
            PoidhError::RpcUnavailable("Local IPFS metadata response interrupted.".into())
        })?;
    let j2: Value = serde_json::from_slice(&raw2)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid local IPFS metadata response: {e}")))?;
    let metadata_cid = validate_cid(j2.get("Hash").and_then(Value::as_str).ok_or_else(|| {
        PoidhError::RpcDecode("Local IPFS metadata response missing Hash.".into())
    })?)?;
    Ok((media_cid, metadata_cid))
}

/// Request parameters for pinning a locally-reviewed, EXIF-scrubbed POIDH proof and
/// its ERC-721 claim metadata JSON to the user's configured IPFS provider.
pub struct PoidhPinProofRequest<'a> {
    pub data_dir: &'a Path,
    pub file_path: &'a Path,
    pub reviewed_sha256: &'a str,
    pub claim_name: &'a str,
    pub claim_description: &'a str,
    pub policy: &'a PoidhRpcPolicy,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
}

/// Scrubs, verifies against mandatory `reviewed_sha256` & Privacy Shield, and pins BOTH the
/// scrubbed proof file and its POIDH ERC-721 claim metadata JSON via the user's configured IPFS provider.
pub async fn pin_scrubbed_proof_for_claim(
    req: &PoidhPinProofRequest<'_>,
) -> Result<PoidhPinnedClaimArtifact, PoidhError> {
    let expected_sha = req.reviewed_sha256.trim();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PoidhError::Blocked(
            "Inspect and pass local proof preflight review before pinning to IPFS.".into(),
        ));
    }
    let clean_name = req.claim_name.trim();
    let clean_desc = req.claim_description.trim();
    if clean_name.is_empty() || clean_name.chars().count() > 200 {
        return Err(PoidhError::TxRejected(
            "Claim title must be between 1 and 200 characters.".into(),
        ));
    }
    if clean_desc.is_empty() || clean_desc.chars().count() > 4_000 {
        return Err(PoidhError::TxRejected(
            "Claim description must be between 1 and 4,000 characters.".into(),
        ));
    }
    let cfg = unseal_pinning_config(req.data_dir)?.ok_or_else(|| {
        PoidhError::Wallet(
            "Configure Pinata JWT or a local IPFS (Kubo) node in Wallet settings before pinning."
                .into(),
        )
    })?;

    let (scrubbed, mime_type, report) = preflight_proof_file_bytes(
        req.data_dir,
        req.file_path,
        req.private_terms,
        req.private_corpus,
    )?;
    if !expected_sha.eq_ignore_ascii_case(&report.original_sha256) {
        return Err(PoidhError::Blocked(
            "The proof file changed after review. Inspect it again before pinning.".into(),
        ));
    }
    if !report.ready {
        return Err(PoidhError::Blocked(
            "Cannot pin proof while privacy or metadata blockers remain.".into(),
        ));
    }

    let combined_text = format!("{clean_name}\n{clean_desc}");
    let probe: String = combined_text.chars().take(8_000).collect();
    let enriched = collect_private_corpus_from_data_dir(req.data_dir, &probe, req.private_corpus);
    let leak = scan_for_disclosure(combined_text.as_bytes(), req.private_terms, &enriched);
    if leak.secret_count > 0
        || leak.pii_count > 0
        || !leak.private_term_hits.is_empty()
        || !leak.corpus_overlap_hits.is_empty()
    {
        return Err(PoidhError::Blocked(
            "Claim title or description matched private terms, PII, or secrets.".into(),
        ));
    }

    let (media_cid, metadata_cid, verified_via_tor) = match cfg.provider {
        PoidhPinningProvider::PinataJwt => {
            let use_tor = req.policy.enforce_egress("IPFS upload is blocked by security policy.")?;
            let jwt = Zeroizing::new(cfg.jwt.clone().ok_or_else(|| {
                PoidhError::Wallet("Saved Pinata config is missing a JWT.".into())
            })?);
            let (client, _tor) = req.policy.build_http_client(
                use_tor,
                30,
                "Regents-Cloak-POIDH/3",
                "Start Tor before uploading to Pinata.",
            )?;
            let (m_cid, meta_cid) = pin_via_pinata(
                &client,
                &jwt,
                &report.file_name,
                mime_type,
                &scrubbed,
                clean_name,
                clean_desc,
            )
            .await?;
            (m_cid, meta_cid, use_tor)
        }
        PoidhPinningProvider::LocalKubo => {
            if req.policy.offline || req.policy.profile != SecurityProfile::PrivateCloud {
                return Err(PoidhError::Blocked(
                    "Local IPFS (Kubo) pinning publishes CIDs to the clearnet IPFS network and requires All modes (Private Cloud) with Strict Offline Session off."
                        .into(),
                ));
            }
            let base = validate_kubo_url(cfg.kubo_url.as_deref())?;
            let (m_cid, meta_cid) = pin_via_kubo(
                &base,
                &report.file_name,
                mime_type,
                &scrubbed,
                clean_name,
                clean_desc,
            )
            .await?;
            (m_cid, meta_cid, false)
        }
    };

    Ok(PoidhPinnedClaimArtifact {
        provider: cfg.provider,
        media_uri: format!("ipfs://{media_cid}"),
        gateway_preview_url: format!("https://ipfs.io/ipfs/{media_cid}"),
        media_cid,
        metadata_uri: format!("ipfs://{metadata_cid}"),
        metadata_cid,
        scrubbed_sha256: report.scrubbed_sha256,
        removed_metadata_fields: report.metadata_report.removed_fields,
        verified_via_tor,
    })
}
