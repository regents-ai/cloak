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
use crate::poidh::{PoidhError, PoidhRpcPolicy, preflight_proof_file_bytes, read_poidh_bounded};
use crate::storage::{SecretStore, write_owner_only_atomically};
use crate::taskmarket::{collect_private_corpus_from_data_dir, scan_for_disclosure};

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
    let url_str = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_KUBO_URL);
    let parsed = Url::parse(url_str)
        .map_err(|_| PoidhError::UnsafeProofUrl("Invalid local IPFS (Kubo) URL.".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(PoidhError::UnsafeProofUrl("Local IPFS (Kubo) URL must use http:// or https://.".into()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PoidhError::UnsafeProofUrl("Local IPFS URL must not embed credentials.".into()));
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some() {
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
    let Some(ct) = read_bounded_poidh_file_if_present(&pinning_seal_path(data_dir), MAX_PINNING_SEAL_BYTES, "POIDH pinning config")?
    else { return Ok(None); };
    let pt = Zeroizing::new(
        SecretStore::new(poidh_dir(data_dir))
            .unprotect(&ct, PINNING_SEAL_AAD)
            .map_err(|e| PoidhError::Wallet(format!("Could not unlock POIDH pinning config: {e}")))?,
    );
    serde_json::from_slice(&pt)
        .map(Some)
        .map_err(|e| PoidhError::Journal(format!("POIDH pinning config is unreadable: {e}")))
}

pub fn poidh_pinning_status(data_dir: &Path) -> PoidhPinningStatus {
    let (path, dir) = (pinning_seal_path(data_dir), poidh_dir(data_dir));
    let file_ok = crate::app_platform::reject_symlink_path(&path).is_ok()
        && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file());
    let backing = file_ok.then(|| SecretStore::file_backing(&path)).flatten()
        .unwrap_or_else(|| SecretStore::new(&dir).backing());
    let cfg = file_ok.then(|| unseal_pinning_config(data_dir).ok().flatten()).flatten();
    let (configured, provider, endpoint_display) = match cfg {
        Some(c) => {
            let ep = match c.provider {
                PoidhPinningProvider::PinataJwt => "Pinata IPFS (pinata.cloud)".to_string(),
                PoidhPinningProvider::LocalKubo => c.kubo_url.clone().unwrap_or_else(|| DEFAULT_KUBO_URL.to_string()),
            };
            (true, Some(c.provider), Some(ep))
        }
        None => (false, None, None),
    };
    PoidhPinningStatus {
        configured, provider, endpoint_display,
        secret_backing: backing.label().to_string(), secret_backing_os_managed: backing.is_os_managed(),
    }
}

pub fn save_poidh_pinning_config(
    data_dir: &Path, provider: PoidhPinningProvider, jwt: Option<&str>, kubo_url: Option<&str>,
) -> Result<PoidhPinningStatus, PoidhError> {
    let path = pinning_seal_path(data_dir);
    crate::app_platform::reject_symlink_path(&path)
        .map_err(|e| PoidhError::Journal(format!("Refused symlinked POIDH pinning config: {e}")))?;
    let cfg = match provider {
        PoidhPinningProvider::PinataJwt => {
            let clean = jwt.map(str::trim).unwrap_or("");
            if clean.len() < 16 || clean.len() > 4096 || !clean.chars().all(|c| c.is_ascii_graphic()) {
                return Err(PoidhError::Wallet("Enter a valid Pinata JWT (printable ASCII, no spaces).".into()));
            }
            SealedPinningConfig { provider, jwt: Some(clean.to_string()), kubo_url: None }
        }
        PoidhPinningProvider::LocalKubo => SealedPinningConfig { provider, jwt: None, kubo_url: Some(validate_kubo_url(kubo_url)?) },
    };
    let plain = Zeroizing::new(
        serde_json::to_vec(&cfg).map_err(|e| PoidhError::Journal(format!("Could not encode pinning config: {e}")))?,
    );
    let sealed = SecretStore::new(poidh_dir(data_dir))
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
        Err(e) => return Err(PoidhError::Journal(format!("Could not remove pinning config: {e}"))),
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

async fn read_pin_cid(
    mut resp: reqwest::Response, cid_field: &str, label: &str, reject_hint: &str,
) -> Result<String, PoidhError> {
    if !resp.status().is_success() {
        return Err(PoidhError::RpcUnavailable(format!(
            "{label} rejected with HTTP {}. {reject_hint}", resp.status().as_u16()
        )));
    }
    let raw = read_poidh_bounded(
        &mut resp, MAX_PINNING_RESPONSE_BYTES,
        || PoidhError::RpcDecode(format!("{label} response oversized.")),
        &format!("{label} stream interrupted."),
    )
    .await?;
    let val: Value = serde_json::from_slice(&raw)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid {label} response: {e}")))?;
    validate_cid(
        val.get(cid_field).and_then(Value::as_str)
            .ok_or_else(|| PoidhError::RpcDecode(format!("{label} response missing {cid_field}.")))?,
    )
}

struct PinTarget<'a> {
    url: &'a str,
    bearer: Option<&'a str>,
    cid_field: &'a str,
    label: &'a str,
    reject_hint: &'a str,
}

async fn post_multipart_pin(
    client: &reqwest::Client,
    target: &PinTarget<'_>,
    file_name: &str,
    mime_type: &str,
    payload: &[u8],
) -> Result<String, PoidhError> {
    let boundary = format!("CloakIpfs{}", uuid::Uuid::new_v4().simple());
    let body = build_single_file_multipart(&boundary, "file", file_name, mime_type, payload);
    let mut req = client
        .post(target.url)
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body);
    if let Some(jwt) = target.bearer {
        req = req.header("Authorization", format!("Bearer {jwt}"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("{} failed: {e}", target.label)))?;
    read_pin_cid(resp, target.cid_field, target.label, target.reject_hint).await
}

fn claim_metadata_object(claim_name: &str, claim_desc: &str, media_cid: &str) -> Value {
    json!({
        "name": claim_name,
        "description": claim_desc,
        "image": format!("ipfs://{media_cid}"),
        "external_url": "https://poidh.xyz/"
    })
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
    let safe_name = sanitize_upload_filename(file_name);
    let target = PinTarget {
        url: PINATA_PIN_FILE_URL,
        bearer: Some(jwt),
        cid_field: "IpfsHash",
        label: "Pinata file upload",
        reject_hint: "Check your JWT permissions.",
    };
    let media_cid = post_multipart_pin(client, &target, &safe_name, mime_type, scrubbed_bytes).await?;
    let payload = json!({
        "pinataContent": claim_metadata_object(claim_name, claim_desc, &media_cid),
        "pinataMetadata": { "name": format!("poidh-claim-{safe_name}.json") }
    });
    let meta_resp = client
        .post(PINATA_PIN_JSON_URL)
        .header("Authorization", format!("Bearer {jwt}"))
        .json(&payload)
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("Pinata metadata upload failed: {e}")))?;
    let metadata_cid = read_pin_cid(meta_resp, "IpfsHash", "Pinata metadata upload", "").await?;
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
    let client = crate::integration_kit::IntegrationHttp::loopback(
        None,
        Duration::from_secs(30),
        Some("Regents-Cloak-POIDH/3"),
    )
    .map_err(|e| PoidhError::RpcUnavailable(format!("Could not create local IPFS client: {e}")))?;
    let add_url = format!("{kubo_base}/api/v0/add?pin=true&cid-version=1");
    let safe_name = sanitize_upload_filename(file_name);
    let media_target = PinTarget {
        url: &add_url,
        bearer: None,
        cid_field: "Hash",
        label: "Local IPFS upload",
        reject_hint: "",
    };
    let media_cid =
        post_multipart_pin(&client, &media_target, &safe_name, mime_type, scrubbed_bytes).await?;
    let metadata_bytes = serde_json::to_vec(&claim_metadata_object(claim_name, claim_desc, &media_cid))
        .map_err(|e| PoidhError::Journal(format!("Could not serialize claim metadata: {e}")))?;
    let meta_target = PinTarget {
        label: "Local IPFS metadata pin",
        ..media_target
    };
    let metadata_cid = post_multipart_pin(
        &client,
        &meta_target,
        "claim-metadata.json",
        "application/json",
        &metadata_bytes,
    )
    .await?;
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
