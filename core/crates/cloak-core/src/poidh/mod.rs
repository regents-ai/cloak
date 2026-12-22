//! Shared cross-platform POIDH v3 core: canonical v3 contract registry (Ethereum, Base, Arbitrum),
//! live `eth_call` on-chain verification & read-only `pendingWithdrawals` lookup (`rpc`),
//! local EXIF/metadata & disclosure preflight for proof artifacts, strictly read-only
//! `cloak_poidh_*` MCP (`mcp`), and human-supervised EOA wallet + transaction prepare/sign/reconcile (`tx`).
//!
//! Security boundary: MCP remains strictly read-only (`canSign: false`, `canSubmit: false`);
//! on-chain signing is restricted to explicit human-approved foreground flows with EOA checks,
//! simulation, JCS intent binding, and `0600` pre-dispatch op journaling.

pub mod feed;
pub mod mcp;
pub mod media;
pub mod pinning;
pub mod rpc;
pub mod tx;

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::app_platform::reject_symlink_path;
use crate::storage::set_owner_only_file_permissions;
use crate::taskmarket::{
    ArtifactLeakScan, MetadataScrubReport, TaskmarketError, collect_private_corpus_from_data_dir,
    is_blocked_sensitive_path, read_safe_mcp_staging_bytes, scan_for_disclosure,
    scrub_deliverable_metadata, sha256_hex_bytes,
};

pub use feed::{
    MAX_FEED_RESPONSE_BYTES, PoidhFeedFilter, PoidhFeedItem, PoidhFeedResult, PoidhFeedSort,
    fetch_poidh_account, fetch_poidh_bounties_feed, fetch_poidh_bounty_detail,
};
pub use mcp::{
    PoidhMcpContext, REMOTE_MCP_POIDH_PROPOSE_TOOLS, REMOTE_MCP_POIDH_READ_TOOLS,
    dispatch_poidh_mcp_tool, poidh_mcp_tool_definitions,
};
pub use media::{
    MAX_CLAIM_IMAGE_BYTES, MAX_CLAIM_METADATA_BYTES, PoidhClaimMedia, fetch_poidh_claim_media,
    sniff_safe_raster_mime, validate_resolved_media_addrs,
};
pub use pinning::{
    PoidhPinProofRequest, PoidhPinnedClaimArtifact, PoidhPinningProvider, PoidhPinningStatus,
    clear_poidh_pinning_config, pin_scrubbed_proof_for_claim, poidh_pinning_status,
    save_poidh_pinning_config,
};
pub use rpc::{
    OnChainBounty, OnChainBountyStage, OnChainClaim, OnChainVoteTracker, PoidhChainVerification,
    PoidhEthUsdQuote, PoidhExpectedSnapshot, PoidhPendingWithdrawal, PoidhRpcPolicy,
    PoidhVerificationStatus, decode_bool_word, decode_bounty_tuple, decode_chainlink_eth_usd_round,
    decode_claim_tuple, decode_claims_array, decode_uint256_word, decode_voting_tracker,
    encode_address_call, encode_empty_call, encode_uint256_call, encode_uint256_uint256_call,
    evaluate_poidh_egress, format_wei_exact, function_selector, query_bounty_claims_on_chain,
    query_eth_usd_price, query_pending_withdrawals, verify_bounty_on_chain,
};
pub use tx::{
    PoidhChainBalance, PoidhExecuteTxRequest, PoidhLocalDraft, PoidhOpRecord, PoidhOpStatus,
    PoidhPrepareTxRequest, PoidhShieldTransferReceipt, PoidhTxAction, PoidhWalletStatus,
    SIG_ACCEPT_CLAIM, SIG_CANCEL_OPEN_BOUNTY, SIG_CANCEL_SOLO_BOUNTY, SIG_CLAIM_REFUND_CANCELLED,
    SIG_CREATE_CLAIM, SIG_CREATE_OPEN_BOUNTY, SIG_CREATE_SOLO_BOUNTY, SIG_JOIN_OPEN_BOUNTY,
    SIG_RESOLVE_VOTE, SIG_SUBMIT_CLAIM_FOR_VOTE, SIG_VOTE_CLAIM, SIG_WITHDRAW,
    SIG_WITHDRAW_FROM_OPEN_BOUNTY, create_poidh_wallet, delete_poidh_draft,
    dismiss_prepared_poidh_op, encode_create_bounty_calldata, encode_create_claim_calldata,
    encode_join_open_bounty_calldata, encode_single_uint256_calldata, encode_two_uint256_calldata,
    encode_vote_claim_calldata, encode_withdraw_calldata, execute_prepared_poidh_tx,
    export_poidh_wallet_entry, import_poidh_wallet, import_poidh_wallet_entry,
    is_allowed_m3_selector, is_allowed_v3_selector, list_poidh_drafts, list_poidh_ops,
    poidh_wallet_status, prepare_poidh_tx, prepare_poidh_tx_proposal, query_poidh_wallet_balance,
    reconcile_poidh_op, save_poidh_draft, shield_step1_transfer_base_eth_tor,
};

pub const MAX_PROOF_PREFLIGHT_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_PROOF_URL_CHARS: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoidhNetwork {
    #[serde(alias = "mainnet", alias = "eth")]
    Ethereum,
    Base,
    #[serde(alias = "arb")]
    Arbitrum,
}

type NetworkMeta = (
    u64,
    &'static str,
    &'static str,
    u64,
    &'static str,
    &'static str,
    &'static str,
);

impl PoidhNetwork {
    pub const ALL: [Self; 3] = [Self::Ethereum, Self::Base, Self::Arbitrum];

    const fn meta(self) -> NetworkMeta {
        match self {
            Self::Ethereum => (
                1,
                "mainnet",
                "Ethereum",
                0,
                "0xE731dFadBFf20542E10D09D26Fc71445C70d4232",
                "0x9c5f45d5e1382e4058d334d93c6c01442012a4d9",
                "https://ethereum-rpc.publicnode.com",
            ),
            Self::Base => (
                8453,
                "base",
                "Base",
                986,
                "0x5555Fa783936C260f77385b4E153B9725feF1719",
                "0x27e117cc9a8da363442e7bd0618939e3eeeacf6a",
                "https://base-rpc.publicnode.com",
            ),
            Self::Arbitrum => (
                42161,
                "arbitrum",
                "Arbitrum",
                180,
                "0x5555Fa783936C260f77385b4E153B9725feF1719",
                "0x27e117cc9a8da363442e7bd0618939e3eeeacf6a",
                "https://arbitrum-one-rpc.publicnode.com",
            ),
        }
    }

    pub fn parse_slug(raw: &str) -> Result<Self, PoidhError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mainnet" | "ethereum" | "eth" => Ok(Self::Ethereum),
            "base" => Ok(Self::Base),
            "arbitrum" | "arb" => Ok(Self::Arbitrum),
            "degen" => Err(PoidhError::RetiredNetwork),
            _ => Err(PoidhError::UnsupportedNetwork),
        }
    }

    pub const fn chain_id(self) -> u64 {
        self.meta().0
    }
    pub const fn slug(self) -> &'static str {
        self.meta().1
    }
    pub const fn display_name(self) -> &'static str {
        self.meta().2
    }
    pub const fn legacy_v2_offset(self) -> u64 {
        self.meta().3
    }
    pub const fn v3_core_contract(self) -> &'static str {
        self.meta().4
    }
    pub const fn v3_nft_contract(self) -> &'static str {
        self.meta().5
    }
    pub const fn default_rpc_url(self) -> &'static str {
        self.meta().6
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhCanonicalId {
    pub network: PoidhNetwork,
    pub chain_id: u64,
    pub number: u64,
    pub contract_id: u64,
    pub canonical_url: String,
    pub contract_address: String,
}

impl PoidhCanonicalId {
    pub fn parse_link(raw: &str) -> Result<Self, PoidhError> {
        let rest = raw
            .trim()
            .trim_end_matches('/')
            .strip_prefix("https://poidh.xyz/")
            .ok_or(PoidhError::InvalidLink)?;
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() != 3 || parts[1] != "bounty" {
            return Err(PoidhError::InvalidLink);
        }
        let (slug, num_str) = (parts[0], parts[2]);
        if slug.is_empty()
            || !slug.bytes().all(|b| b.is_ascii_lowercase())
            || num_str.is_empty()
            || num_str.starts_with('0')
            || !num_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(PoidhError::InvalidLink);
        }
        let number = num_str
            .parse::<u64>()
            .map_err(|_| PoidhError::InvalidLink)?;
        let network = match slug {
            "mainnet" => PoidhNetwork::Ethereum,
            "base" => PoidhNetwork::Base,
            "arbitrum" => PoidhNetwork::Arbitrum,
            "degen" => return Err(PoidhError::RetiredNetwork),
            _ => return Err(PoidhError::UnsupportedNetwork),
        };
        if number <= network.legacy_v2_offset() {
            return Err(PoidhError::LegacyV2);
        }
        Ok(Self {
            network,
            chain_id: network.chain_id(),
            number,
            contract_id: number - network.legacy_v2_offset(),
            canonical_url: format!("https://poidh.xyz/{}/bounty/{number}", network.slug()),
            contract_address: network.v3_core_contract().to_string(),
        })
    }
}

#[derive(Debug, Error)]
pub enum PoidhError {
    #[error("{0}")]
    Blocked(String),
    #[error("Use a canonical POIDH bounty link like https://poidh.xyz/base/bounty/1271.")]
    InvalidLink,
    #[error("Degen is retired. Choose an Ethereum, Base, or Arbitrum v3 bounty.")]
    RetiredNetwork,
    #[error("This is a legacy v2 bounty. Choose a POIDH v3 bounty.")]
    LegacyV2,
    #[error("Unsupported network. Choose Ethereum, Base, or Arbitrum.")]
    UnsupportedNetwork,
    #[error("Invalid EVM address. Expected 0x followed by 40 hex characters.")]
    InvalidAddress,
    #[error("{0}")]
    UnsafeProofUrl(String),
    #[error("{0}")]
    UnsafePath(String),
    #[error("Proof file exceeds the 25 MiB local preflight limit.")]
    OversizedFile,
    #[error("{0}")]
    RpcUnavailable(String),
    #[error("{0}")]
    RpcDecode(String),
    #[error("{0}")]
    Wallet(String),
    #[error("{0}")]
    TxRejected(String),
    #[error("{0}")]
    IntentMismatch(String),
    #[error("{0}")]
    Journal(String),
}

impl PoidhError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Blocked(_) => "poidh_blocked",
            Self::InvalidLink => "poidh_invalid_link",
            Self::RetiredNetwork => "poidh_retired_network",
            Self::LegacyV2 => "poidh_legacy_v2",
            Self::UnsupportedNetwork => "poidh_unsupported_network",
            Self::InvalidAddress => "poidh_invalid_address",
            Self::UnsafeProofUrl(_) => "poidh_unsafe_proof_url",
            Self::UnsafePath(_) => "unsafe_path",
            Self::OversizedFile => "poidh_oversized_file",
            Self::RpcUnavailable(_) => "poidh_rpc_unavailable",
            Self::RpcDecode(_) => "poidh_rpc_decode",
            Self::Wallet(_) => "poidh_wallet",
            Self::TxRejected(_) => "poidh_tx_rejected",
            Self::IntentMismatch(_) => "poidh_intent_mismatch",
            Self::Journal(_) => "poidh_journal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhContractDescriptor {
    pub network: PoidhNetwork,
    pub display_name: String,
    pub chain_id: u64,
    pub v3_core_contract: String,
    pub v3_nft_contract: String,
    pub default_rpc_url: String,
    pub legacy_v2_offset: u64,
}

pub fn poidh_v3_contract_registry() -> Vec<PoidhContractDescriptor> {
    PoidhNetwork::ALL
        .iter()
        .map(|n| PoidhContractDescriptor {
            network: *n,
            display_name: n.display_name().to_string(),
            chain_id: n.chain_id(),
            v3_core_contract: n.v3_core_contract().to_string(),
            v3_nft_contract: n.v3_nft_contract().to_string(),
            default_rpc_url: n.default_rpc_url().to_string(),
            legacy_v2_offset: n.legacy_v2_offset(),
        })
        .collect()
}

pub(crate) fn is_private_or_loopback_host(host: &str) -> bool {
    crate::integration_kit::IntegrationHttp::is_private_or_local_host(host)
}

pub(crate) async fn read_poidh_bounded(
    resp: &mut reqwest::Response,
    limit: usize,
    oversized: impl FnOnce() -> PoidhError,
    interrupted_msg: &str,
) -> Result<Vec<u8>, PoidhError> {
    use crate::integration_kit::{BoundedHttpError, IntegrationHttp};
    IntegrationHttp::read_bounded(resp, limit).await.map_err(|e| match e {
        BoundedHttpError::Oversized => oversized(),
        BoundedHttpError::Transport => PoidhError::RpcUnavailable(interrupted_msg.into()),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhProofUrlReport {
    pub allowed: bool,
    pub scheme: String,
    pub normalized_url: String,
    pub warnings: Vec<String>,
}

/// Validates a claimant proof URI strictly against `https://` or `ipfs://` (no inline scripts,
/// no embedded credentials, no private/loopback SSRF hosts, no bundled Railway upload secrets).
pub fn validate_proof_url(raw: &str) -> Result<PoidhProofUrlReport, PoidhError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PROOF_URL_CHARS {
        return Err(PoidhError::UnsafeProofUrl("Proof URL must be between 1 and 2,048 characters.".into()));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(PoidhError::UnsafeProofUrl("Proof URL must not contain whitespace or control characters.".into()));
    }
    if let Some(rest) = trimmed.strip_prefix("ipfs://") {
        let cid = rest.split('/').next().unwrap_or("");
        if cid.len() < 16 || !cid.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(PoidhError::UnsafeProofUrl("IPFS proof URI must start with ipfs://<CID>.".into()));
        }
        return Ok(PoidhProofUrlReport {
            allowed: true, scheme: "ipfs".into(), normalized_url: trimmed.to_string(),
            warnings: vec!["Public IPFS CIDs are permanent and publicly readable; scrub metadata before pinning.".into()],
        });
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| PoidhError::UnsafeProofUrl("Proof URL must be a valid https:// or ipfs:// URI.".into()))?;
    if parsed.scheme() != "https" {
        return Err(PoidhError::UnsafeProofUrl(format!(
            "Unsupported proof URI scheme '{}'. Use https:// or ipfs://.", parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PoidhError::UnsafeProofUrl("Proof URL must not embed credentials.".into()));
    }
    if is_private_or_loopback_host(parsed.host_str().unwrap_or("")) {
        return Err(PoidhError::UnsafeProofUrl("Proof URL cannot target loopback or private network hosts.".into()));
    }
    Ok(PoidhProofUrlReport {
        allowed: true, scheme: "https".into(), normalized_url: parsed.as_str().to_string(),
        warnings: vec!["External HTTPS proof links are public once submitted and treated as untrusted.".into()],
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhProofPreflightReport {
    pub ready: bool,
    pub file_name: String,
    pub format: String,
    pub original_size_bytes: usize,
    pub scrubbed_size_bytes: usize,
    pub original_sha256: String,
    pub scrubbed_sha256: String,
    pub metadata_report: MetadataScrubReport,
    pub leak_scan: ArtifactLeakScan,
    pub exported_path: Option<String>,
    pub blockers: Vec<String>,
}

/// Runs 100% local EXIF/metadata scrubbing and disclosure scanning on in-memory proof bytes.
pub fn preflight_proof_bytes(
    bytes: &[u8],
    mime_type: &str,
    file_name: &str,
    private_terms: &[String],
    private_corpus: &[(String, String)],
) -> Result<(Vec<u8>, PoidhProofPreflightReport), PoidhError> {
    if bytes.is_empty() {
        return Err(PoidhError::UnsafePath("Proof file is empty.".into()));
    }
    if bytes.len() > MAX_PROOF_PREFLIGHT_BYTES {
        return Err(PoidhError::OversizedFile);
    }
    let original_sha256 = sha256_hex_bytes(bytes);
    let (scrubbed, metadata_report) = scrub_deliverable_metadata(bytes, mime_type, file_name);
    let scrubbed_sha256 = sha256_hex_bytes(&scrubbed);
    let leak_scan = scan_for_disclosure(&scrubbed, private_terms, private_corpus);
    let mut blockers = Vec::new();
    let checks = [
        (leak_scan.secret_count, "secret finding", "secret findings", "detected"),
        (leak_scan.pii_count, "PII finding", "PII findings", "detected"),
        (
            leak_scan.private_term_hits.len(),
            "private project term",
            "private project terms",
            "matched",
        ),
        (
            leak_scan.corpus_overlap_hits.len(),
            "verbatim overlap",
            "verbatim overlaps",
            "with local private context",
        ),
    ];
    for (n, one, many, verb) in checks {
        if n > 0 {
            let num = rpc::group_thousands(&n.to_string());
            blockers.push(format!(
                "Blocked: {num} {} {verb}.",
                if n == 1 { one } else { many }
            ));
        }
    }
    if let Some(ref warn) = metadata_report.warning {
        blockers.push(format!("Metadata scrub warning: {warn}"));
    }
    let scrubbed_size_bytes = scrubbed.len();
    Ok((
        scrubbed,
        PoidhProofPreflightReport {
            ready: blockers.is_empty(),
            file_name: file_name.to_string(),
            format: metadata_report.format.clone(),
            original_size_bytes: bytes.len(),
            scrubbed_size_bytes,
            original_sha256,
            scrubbed_sha256,
            metadata_report,
            leak_scan,
            exported_path: None,
            blockers,
        },
    ))
}

fn infer_mime(file_name: &str) -> &'static str {
    match Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn validate_export_destination(data_dir: &Path, dest: &Path) -> Result<PathBuf, PoidhError> {
    reject_symlink_path(dest).map_err(|e| PoidhError::UnsafePath(e.to_string()))?;
    let file_name = dest
        .file_name()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| PoidhError::UnsafePath("Export path must include a file name.".into()))?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canon_parent = std::fs::canonicalize(parent).map_err(|e| {
        PoidhError::UnsafePath(format!("Export destination parent unavailable: {e}"))
    })?;
    let resolved = canon_parent.join(file_name);
    if is_blocked_sensitive_path(data_dir, &resolved) {
        return Err(PoidhError::UnsafePath(
            "Refused export destination targeting sensitive credential, key, or vault path.".into(),
        ));
    }
    if let Ok(canon_data) = std::fs::canonicalize(data_dir)
        && resolved.starts_with(&canon_data)
    {
        return Err(PoidhError::UnsafePath(
            "Refused export destination inside Cloak internal data directory.".into(),
        ));
    }
    Ok(resolved)
}

// Unlike internal storage, a user-selected folder must retain its permissions.
fn save_proof_copy(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut copy = tempfile::NamedTempFile::new_in(folder)?;
    set_owner_only_file_permissions(copy.path())?;
    copy.write_all(bytes)?;
    copy.as_file().sync_all()?;
    copy.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(())
}

/// Safely reads a local proof file via Cloak's staging guard (`reject_symlink_path` +
/// `read_safe_mcp_staging_bytes` with `O_NOFOLLOW | O_NONBLOCK` + `fstat` regular-file check,
/// refusing `~/.ssh`, `~/.aws`, `~/.gnupg`, `*.seal`, `data_dir/taskmarket/`, and >25 MiB),
/// runs EXIF/metadata scrubbing + disclosure scanning, and optionally saves a `0600` scrubbed copy.
pub fn preflight_proof_file(
    data_dir: &Path,
    source_path: &Path,
    private_terms: &[String],
    private_corpus: &[(String, String)],
    export_path: Option<&Path>,
) -> Result<PoidhProofPreflightReport, PoidhError> {
    preflight_proof_file_with_review(
        data_dir,
        source_path,
        private_terms,
        private_corpus,
        export_path,
        None,
    )
}

fn preflight_proof_file_canonical(
    data_dir: &Path,
    source_path: &Path,
    private_terms: &[String],
    private_corpus: &[(String, String)],
) -> Result<(PathBuf, Vec<u8>, &'static str, PoidhProofPreflightReport), PoidhError> {
    reject_symlink_path(source_path).map_err(|e| PoidhError::UnsafePath(e.to_string()))?;
    let (canon, buf) =
        read_safe_mcp_staging_bytes(data_dir, source_path, MAX_PROOF_PREFLIGHT_BYTES, false)
            .map_err(|e| match e {
                TaskmarketError::InvalidState(m) if m.contains("exceeds maximum") => {
                    PoidhError::OversizedFile
                }
                other => PoidhError::UnsafePath(other.to_string()),
            })?;
    let file_name = canon
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("proof")
        .to_string();
    let mime = infer_mime(&file_name);
    let enriched_corpus = if let Ok(text) = std::str::from_utf8(&buf) {
        let probe: String = text.chars().take(8_000).collect();
        collect_private_corpus_from_data_dir(data_dir, &probe, private_corpus)
    } else {
        private_corpus.to_vec()
    };
    let (scrubbed, report) =
        preflight_proof_bytes(&buf, mime, &file_name, private_terms, &enriched_corpus)?;
    Ok((canon, scrubbed, mime, report))
}

pub(crate) fn preflight_proof_file_bytes(
    data_dir: &Path,
    source_path: &Path,
    private_terms: &[String],
    private_corpus: &[(String, String)],
) -> Result<(Vec<u8>, &'static str, PoidhProofPreflightReport), PoidhError> {
    let (_, scrubbed, mime, report) =
        preflight_proof_file_canonical(data_dir, source_path, private_terms, private_corpus)?;
    Ok((scrubbed, mime, report))
}

/// A reviewed export compares the digest of the same buffer used to create the copy.
pub fn preflight_proof_file_with_review(
    data_dir: &Path,
    source_path: &Path,
    private_terms: &[String],
    private_corpus: &[(String, String)],
    export_path: Option<&Path>,
    reviewed_sha256: Option<&str>,
) -> Result<PoidhProofPreflightReport, PoidhError> {
    let (canon, scrubbed, _, mut report) =
        preflight_proof_file_canonical(data_dir, source_path, private_terms, private_corpus)?;
    if let Some(dest) = export_path {
        if reviewed_sha256.is_some_and(|digest| digest != report.original_sha256) {
            return Err(PoidhError::Blocked(
                "The original changed. Check the file again before saving.".into(),
            ));
        }
        if !report.ready {
            return Err(PoidhError::Blocked(
                "Refused to export proof copy while disclosure blockers remain.".into(),
            ));
        }
        let resolved_dest = validate_export_destination(data_dir, dest)?;
        if resolved_dest == canon {
            return Err(PoidhError::UnsafePath("That is the original. Use Check Proof File again, then choose a new name in Save Copy.".into()));
        }
        save_proof_copy(&resolved_dest, &scrubbed).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                PoidhError::UnsafePath("A file already exists there. Use Check Proof File again, then choose a new name in Save Copy.".into())
            } else {
                PoidhError::UnsafePath(format!("Could not save the copy: {e}"))
            }
        })?;
        report.exported_path = Some(resolved_dest.display().to_string());
    }
    Ok(report)
}
