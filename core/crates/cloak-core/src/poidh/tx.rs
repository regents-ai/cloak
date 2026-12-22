//! Supervised POIDH v3 EOA wallet, transaction preparation, simulation, JCS intent binding,
//! pre-dispatch atomic op journaling (`0600`), and read-only receipt reconciliation.
//!
//! Security invariants:
//! - Dedicated recoverable EOA (`WalletKind::Poidh`, sealed at `data_dir/poidh/wallet.seal`),
//!   never overwriting an existing sealed wallet.
//! - Strict v3 contract & M3 ABI selector allowlist (`createClaim`, `joinOpenBounty`, `withdraw`).
//! - EOA-only enforcement (`eth_getCode == "0x"`) and live on-chain precondition & `eth_call`
//!   simulation before any signature is produced.
//! - RFC 8785 JCS `reviewedIntentHash` must match between human review and signing.
//! - Atomic `0600` pre-dispatch op journal (`Prepared -> Dispatching -> Submitted -> Confirmed/Reverted`)
//!   persisted before `eth_sendRawTransaction` so recovery never re-signs or double-submits.
//! - Zero MCP signing: invoked strictly from foreground human UI after biometric/owner auth.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::credentials::{SealedEvmWalletSpec, SealedWalletError, keccak256};
use crate::integration_kit::{
    EvmRpcClient, TypedStore, abi_encode_dynamic_bytes, classify_tx_receipt_status, encode_hex_0x,
    is_tx_hash_hex, parse_hex_u64, parse_hex_u128, u64_to_word,
};
use crate::jcs::canonical_jcs_bytes;
use crate::poidh::rpc::{
    ZERO_ADDRESS, decode_bool_word, decode_claim_tuple, decode_hex_result,
    decode_participants_count_abi, decode_voting_tracker, extract_result_hex, send_rpc_batch,
    verify_rpc_chain_id, word_to_u64,
};
use crate::poidh::{
    PoidhCanonicalId, PoidhError, PoidhNetwork, PoidhRpcPolicy, decode_bounty_tuple,
    decode_uint256_word, encode_address_call, encode_empty_call, encode_uint256_call,
    evaluate_poidh_egress, format_wei_exact, function_selector, validate_proof_url,
};
use crate::storage::{self, SecretStore};
use crate::surplus::parse_decimal_uint256_be;
use crate::taskmarket::{
    EvmSecp256k1Signer, PaymentSigner, collect_private_corpus_from_data_dir,
    encode_signed_eip1559_tx, scan_for_disclosure,
};
use crate::vault::{VaultEntry, WalletKind, is_valid_evm_address};

const POIDH_DIR: &str = "poidh";
const WALLET_SEAL_FILE: &str = "wallet.seal";
const OPS_JOURNAL_FILE: &str = "ops.json";
const DRAFTS_FILE: &str = "drafts.json";
const WALLET_SEAL_AAD: &[u8] = b"regents-cloak-poidh-wallet-v1";
const PREPARED_TTL_MINUTES: i64 = 15;
const MAX_JOURNAL_ENTRIES: usize = 200;
const MAX_DRAFTS: usize = 50;
const MAX_CLAIM_NAME_CHARS: usize = 200;
const MAX_CLAIM_DESC_CHARS: usize = 4_000;
const MAX_WALLET_SEAL_BYTES: u64 = 64 * 1024;
const MAX_DRAFTS_FILE_BYTES: u64 = 1024 * 1024;
const MAX_JOURNAL_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PRIVATE_KEY_HEX_LEN: usize = 128;
const MIN_GAS_LIMIT: u64 = 21_000;
const MAX_GAS_LIMIT: u64 = 5_000_000;
const MIN_PRIORITY_FEE_WEI: u128 = 100_000;

static POIDH_STATE_LOCKS: storage::PathKeyedCache<Mutex<()>> = storage::PathKeyedCache::new();
static POIDH_SHIELD_TX_LOCKS: storage::PathKeyedCache<tokio::sync::Mutex<()>> =
    storage::PathKeyedCache::new();

pub const SIG_CREATE_CLAIM: &str = "createClaim(uint256,string,string,string)";
pub const SIG_JOIN_OPEN_BOUNTY: &str = "joinOpenBounty(uint256)";
pub const SIG_WITHDRAW: &str = "withdraw()";
pub const SIG_CREATE_SOLO_BOUNTY: &str = "createSoloBounty(string,string)";
pub const SIG_CREATE_OPEN_BOUNTY: &str = "createOpenBounty(string,string)";
pub const SIG_WITHDRAW_FROM_OPEN_BOUNTY: &str = "withdrawFromOpenBounty(uint256)";
pub const SIG_CANCEL_SOLO_BOUNTY: &str = "cancelSoloBounty(uint256)";
pub const SIG_CANCEL_OPEN_BOUNTY: &str = "cancelOpenBounty(uint256)";
pub const SIG_CLAIM_REFUND_CANCELLED: &str = "claimRefundFromCancelledOpenBounty(uint256)";
pub const SIG_ACCEPT_CLAIM: &str = "acceptClaim(uint256,uint256)";
pub const SIG_SUBMIT_CLAIM_FOR_VOTE: &str = "submitClaimForVote(uint256,uint256)";
pub const SIG_VOTE_CLAIM: &str = "voteClaim(uint256,bool)";
pub const SIG_RESOLVE_VOTE: &str = "resolveVote(uint256)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhWalletStatus {
    pub configured: bool,
    pub wallet_address: Option<String>,
    pub key_stored_in_vault: bool,
    pub secret_backing: String,
    pub secret_backing_os_managed: bool,
    #[serde(default)]
    pub live_policy_epoch: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhChainBalance {
    pub network: PoidhNetwork,
    pub chain_id: u64,
    pub address: String,
    pub balance_wei: String,
    pub balance_eth: String,
    pub pending_withdrawal_wei: String,
    pub pending_withdrawal_eth: String,
    pub has_withdrawable: bool,
    pub is_eoa: bool,
    pub rpc_endpoint: String,
    pub verified_via_tor: bool,
    pub checked_at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhLocalDraft {
    pub draft_id: String,
    pub network: PoidhNetwork,
    pub is_open: bool,
    pub name: String,
    pub description: String,
    pub amount_wei: String,
    pub amount_eth: String,
    pub created_at_utc: String,
    pub updated_at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PoidhTxAction {
    CreateClaim {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
        name: String,
        description: String,
        #[serde(rename = "proofUrl")]
        proof_url: String,
    },
    JoinOpenBounty {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
        #[serde(rename = "amountWei")]
        amount_wei: String,
    },
    Withdraw {
        network: PoidhNetwork,
    },
    CreateSoloBounty {
        network: PoidhNetwork,
        name: String,
        description: String,
        #[serde(rename = "amountWei")]
        amount_wei: String,
    },
    CreateOpenBounty {
        network: PoidhNetwork,
        name: String,
        description: String,
        #[serde(rename = "amountWei")]
        amount_wei: String,
    },
    WithdrawFromOpenBounty {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
    },
    CancelSoloBounty {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
    },
    CancelOpenBounty {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
    },
    ClaimRefundFromCancelledOpenBounty {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
    },
    AcceptClaim {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
        #[serde(rename = "claimId")]
        claim_id: u64,
    },
    SubmitClaimForVote {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
        #[serde(rename = "claimId")]
        claim_id: u64,
    },
    VoteClaim {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
        #[serde(rename = "voteYes")]
        vote_yes: bool,
    },
    ResolveVote {
        #[serde(rename = "bountyUrl")]
        bounty_url: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoidhOpStatus {
    Prepared,
    Dispatching,
    Submitted,
    Confirmed,
    Reverted,
    FailedPreSend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhOpRecord {
    pub op_id: String,
    pub status: PoidhOpStatus,
    pub action_kind: String,
    pub action_label: String,
    pub network: PoidhNetwork,
    pub chain_id: u64,
    pub contract_address: String,
    pub payer_address: String,
    pub canonical_bounty_url: Option<String>,
    pub selector: String,
    pub calldata_hex: String,
    pub value_wei: String,
    pub value_eth: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub max_priority_fee_per_gas_wei: String,
    pub max_fee_per_gas_wei: String,
    pub estimated_max_fee_wei: String,
    pub estimated_max_fee_eth: String,
    pub summary_lines: Vec<String>,
    pub reviewed_intent_hash: String,
    pub rpc_endpoint: String,
    pub verified_via_tor: bool,
    pub created_at_utc: String,
    pub expires_at_utc: String,
    pub updated_at_utc: String,
    pub tx_hash: Option<String>,
    pub block_number: Option<u64>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub proposed_by: Option<String>,
    #[serde(default)]
    pub proposal_rationale: Option<String>,
    #[serde(default)]
    pub policy_epoch: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhShieldTransferReceipt {
    pub tx_hash: String,
    pub from_address: String,
    pub to_address: String,
    pub amount_wei: String,
    pub amount_eth: String,
    pub verified_via_tor: bool,
}

#[derive(Debug, Clone)]
pub struct PoidhPrepareTxRequest<'a> {
    pub data_dir: &'a Path,
    pub action: PoidhTxAction,
    pub policy: &'a PoidhRpcPolicy,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
}

#[derive(Debug, Clone)]
pub struct PoidhExecuteTxRequest<'a> {
    pub data_dir: &'a Path,
    pub op_id: &'a str,
    pub reviewed_intent_hash: &'a str,
    pub human_approved: bool,
    pub policy: &'a PoidhRpcPolicy,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CanonicalPoidhIntent<'a> {
    version: &'static str,
    action_kind: &'a str,
    chain_id: u64,
    contract_address: String,
    payer_address: String,
    selector: String,
    calldata_keccak256: String,
    canonical_bounty_url: Option<&'a str>,
    value_wei: &'a str,
    nonce: String,
    gas_limit: String,
    max_fee_per_gas_wei: &'a str,
    max_priority_fee_per_gas_wei: &'a str,
}

struct PreparedAction {
    network: PoidhNetwork,
    canonical_id: Option<PoidhCanonicalId>,
    action_kind: &'static str,
    action_label: &'static str,
    calldata: Vec<u8>,
    value_wei: u128,
    summary_lines: Vec<String>,
}

fn with_poidh_lock<T>(data_dir: &Path, f: impl FnOnce() -> T) -> T {
    let lock = POIDH_STATE_LOCKS.get_or_init(&poidh_dir(data_dir), || Mutex::new(()));
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

pub(crate) fn poidh_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(POIDH_DIR)
}

fn wallet_seal_path(data_dir: &Path) -> PathBuf {
    poidh_dir(data_dir).join(WALLET_SEAL_FILE)
}

fn ops_journal_path(data_dir: &Path) -> PathBuf {
    poidh_dir(data_dir).join(OPS_JOURNAL_FILE)
}

fn drafts_path(data_dir: &Path) -> PathBuf {
    poidh_dir(data_dir).join(DRAFTS_FILE)
}

pub(crate) fn read_bounded_poidh_file_if_present(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, PoidhError> {
    storage::read_bounded_regular_file_if_present(path, max_bytes, label)
        .map_err(|e| PoidhError::Journal(format!("Could not read {label}: {e}")))
}

fn load_poidh_json_vec<T: serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
    label: &'static str,
    quarantine_stem: &str,
) -> Result<Vec<T>, PoidhError> {
    TypedStore::<Vec<T>>::with_options(path, max_bytes, label)
        .load_or_quarantine(quarantine_stem)
        .map(Option::unwrap_or_default)
        .map_err(PoidhError::Journal)
}

fn save_poidh_json<T: Serialize + serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
    value: &Vec<T>,
    label: &'static str,
) -> Result<(), PoidhError> {
    TypedStore::<Vec<T>>::with_options(path, max_bytes, label)
        .save_atomic(value)
        .map_err(|e| PoidhError::Journal(format!("Could not persist {label}: {e}")))
}

fn load_drafts(data_dir: &Path) -> Result<Vec<PoidhLocalDraft>, PoidhError> {
    load_poidh_json_vec(
        &drafts_path(data_dir),
        MAX_DRAFTS_FILE_BYTES,
        "POIDH local drafts",
        "poidh-drafts",
    )
}

pub fn list_poidh_drafts(data_dir: &Path) -> Result<Vec<PoidhLocalDraft>, PoidhError> {
    let mut drafts = with_poidh_lock(data_dir, || load_drafts(data_dir))?;
    drafts.reverse();
    Ok(drafts)
}

/// Saves or updates a private local POIDH bounty draft (`0600` on disk, zero network traffic).
pub fn save_poidh_draft(
    data_dir: &Path,
    draft_id: Option<&str>,
    network: PoidhNetwork,
    is_open: bool,
    name: &str,
    description: &str,
    amount_wei: &str,
) -> Result<PoidhLocalDraft, PoidhError> {
    let (clean_name, clean_desc) = validate_title_and_desc(name, description, "Bounty")?;
    let wei = parse_decimal_u128(amount_wei, "Bounty reward")?;
    if wei == 0 {
        return Err(PoidhError::TxRejected(
            "Bounty reward must be positive.".into(),
        ));
    }
    let wei_str = wei.to_string();
    let now = Utc::now().to_rfc3339();
    with_poidh_lock(data_dir, || {
        let mut drafts = load_drafts(data_dir)?;
        let saved = if let Some(id) = draft_id.map(str::trim).filter(|s| !s.is_empty())
            && let Some(existing) = drafts.iter_mut().find(|d| d.draft_id == id)
        {
            existing.network = network;
            existing.is_open = is_open;
            existing.name = clean_name.to_string();
            existing.description = clean_desc.to_string();
            existing.amount_eth = format_wei_exact(&wei_str);
            existing.amount_wei = wei_str;
            existing.updated_at_utc = now;
            existing.clone()
        } else {
            let item = PoidhLocalDraft {
                draft_id: Uuid::new_v4().to_string(),
                network,
                is_open,
                name: clean_name.to_string(),
                description: clean_desc.to_string(),
                amount_eth: format_wei_exact(&wei_str),
                amount_wei: wei_str,
                created_at_utc: now.clone(),
                updated_at_utc: now,
            };
            drafts.push(item.clone());
            if drafts.len() > MAX_DRAFTS {
                drafts = drafts.split_off(drafts.len() - MAX_DRAFTS);
            }
            item
        };
        save_poidh_json(&drafts_path(data_dir), MAX_DRAFTS_FILE_BYTES, &drafts, "POIDH drafts")?;
        Ok(saved)
    })
}

pub fn delete_poidh_draft(data_dir: &Path, draft_id: &str) -> Result<bool, PoidhError> {
    with_poidh_lock(data_dir, || {
        let mut drafts = load_drafts(data_dir)?;
        let before = drafts.len();
        drafts.retain(|d| d.draft_id != draft_id);
        let removed = drafts.len() != before;
        if removed {
            save_poidh_json(&drafts_path(data_dir), MAX_DRAFTS_FILE_BYTES, &drafts, "POIDH drafts")?;
        }
        Ok(removed)
    })
}

fn map_poidh_wallet_err(e: SealedWalletError) -> PoidhError {
    match e {
        SealedWalletError::AlreadyExists | SealedWalletError::DifferentWalletExists => {
            PoidhError::Wallet(
                "A different POIDH Work Wallet already exists on this Mac; refusing to replace it."
                    .into(),
            )
        }
        SealedWalletError::Corrupted(m) => PoidhError::Wallet(format!(
            "An unreadable sealed POIDH wallet already exists; refusing to overwrite ({m})."
        )),
        SealedWalletError::InvalidKey(m) => {
            PoidhError::Wallet(format!("Invalid POIDH EVM private key: {m}"))
        }
        SealedWalletError::Storage(m) => {
            PoidhError::Wallet(format!("POIDH sealed wallet storage error: {m}"))
        }
    }
}

fn poidh_wallet_spec<'a>(seal_path: &'a Path, store: &'a SecretStore) -> SealedEvmWalletSpec<'a> {
    SealedEvmWalletSpec {
        seal_path,
        store,
        aad: WALLET_SEAL_AAD,
        max_bytes: MAX_WALLET_SEAL_BYTES,
    }
}

fn load_poidh_signer(data_dir: &Path) -> Result<Option<EvmSecp256k1Signer>, PoidhError> {
    let seal_path = wallet_seal_path(data_dir);
    let store = SecretStore::new(poidh_dir(data_dir));
    let Some((key_hex, _, _)) = poidh_wallet_spec(&seal_path, &store)
        .unseal(true)
        .map_err(map_poidh_wallet_err)?
    else {
        return Ok(None);
    };
    EvmSecp256k1Signer::from_private_key_hex(key_hex.to_string())
        .map(Some)
        .map_err(|e| PoidhError::Wallet(format!("Invalid sealed POIDH wallet key: {e}")))
}

fn live_policy_epoch(data_dir: &Path) -> Result<Option<u64>, PoidhError> {
    crate::agent_home::PolicyEpochStore::open(data_dir)
        .current(Utc::now())
        .map(|s| s.map(|v| v.policy_epoch).filter(|&e| e > 0))
        .map_err(|e| PoidhError::TxRejected(format!("Could not verify current security policy epoch: {e}")))
}

pub fn poidh_wallet_status(data_dir: &Path) -> PoidhWalletStatus {
    let seal_path = wallet_seal_path(data_dir);
    let key_stored = crate::app_platform::reject_symlink_path(&seal_path).is_ok()
        && fs::symlink_metadata(&seal_path).is_ok_and(|m| m.file_type().is_file());
    let wallet_address = key_stored
        .then(|| load_poidh_signer(data_dir).ok().flatten())
        .flatten()
        .map(|s| s.payer_address().to_string());
    let dir = poidh_dir(data_dir);
    let backing = key_stored
        .then(|| SecretStore::file_backing(&seal_path))
        .flatten()
        .unwrap_or_else(|| SecretStore::new(&dir).backing());
    PoidhWalletStatus {
        configured: wallet_address.is_some(),
        wallet_address,
        key_stored_in_vault: key_stored,
        secret_backing: backing.label().to_string(),
        secret_backing_os_managed: backing.is_os_managed(),
        live_policy_epoch: live_policy_epoch(data_dir).ok().flatten(),
    }
}

/// Creates a dedicated recoverable POIDH EOA wallet idempotently.
/// Stops without overwriting if `wallet.seal` exists and cannot be unlocked.
pub fn create_poidh_wallet(data_dir: &Path) -> Result<PoidhWalletStatus, PoidhError> {
    with_poidh_lock(data_dir, || {
        let seal_path = wallet_seal_path(data_dir);
        let store = SecretStore::new(poidh_dir(data_dir));
        poidh_wallet_spec(&seal_path, &store)
            .create_idempotent()
            .map_err(map_poidh_wallet_err)?;
        Ok(poidh_wallet_status(data_dir))
    })
}

/// Imports a POIDH EOA key, refusing to replace a different existing POIDH wallet.
pub fn import_poidh_wallet(
    data_dir: &Path,
    private_key_hex: &str,
) -> Result<PoidhWalletStatus, PoidhError> {
    if private_key_hex.len() > MAX_PRIVATE_KEY_HEX_LEN {
        return Err(PoidhError::Wallet(
            "POIDH private key input exceeds maximum length.".into(),
        ));
    }
    with_poidh_lock(data_dir, || {
        let seal_path = wallet_seal_path(data_dir);
        let store = SecretStore::new(poidh_dir(data_dir));
        poidh_wallet_spec(&seal_path, &store)
            .import_key(private_key_hex, false, true)
            .map_err(map_poidh_wallet_err)?;
        Ok(poidh_wallet_status(data_dir))
    })
}

pub fn export_poidh_wallet_entry(data_dir: &Path) -> Result<Option<VaultEntry>, PoidhError> {
    let seal_path = wallet_seal_path(data_dir);
    let store = SecretStore::new(poidh_dir(data_dir));
    poidh_wallet_spec(&seal_path, &store)
        .export_vault_entry(WalletKind::Poidh, WalletKind::Poidh.chain_id())
        .map_err(map_poidh_wallet_err)
}

pub fn import_poidh_wallet_entry(
    data_dir: &Path,
    entry: &VaultEntry,
) -> Result<PoidhWalletStatus, PoidhError> {
    if entry.kind != WalletKind::Poidh {
        return Err(PoidhError::Wallet(
            "Vault entry is not a POIDH wallet.".into(),
        ));
    }
    let signer = EvmSecp256k1Signer::from_private_key_hex(entry.private_key_hex.clone())
        .map_err(|e| PoidhError::Wallet(format!("Invalid POIDH vault key: {e}")))?;
    if !signer.payer_address().eq_ignore_ascii_case(&entry.address) {
        return Err(PoidhError::Wallet(
            "POIDH vault entry private key does not match its address.".into(),
        ));
    }
    import_poidh_wallet(data_dir, &entry.private_key_hex)
}

pub fn is_allowed_m3_selector(selector: [u8; 4]) -> bool {
    selector == function_selector(SIG_CREATE_CLAIM)
        || selector == function_selector(SIG_JOIN_OPEN_BOUNTY)
        || selector == function_selector(SIG_WITHDRAW)
}

pub fn is_allowed_v3_selector(selector: [u8; 4]) -> bool {
    const ALLOWED_SIGS: &[&str] = &[
        SIG_CREATE_CLAIM,
        SIG_JOIN_OPEN_BOUNTY,
        SIG_WITHDRAW,
        SIG_CREATE_SOLO_BOUNTY,
        SIG_CREATE_OPEN_BOUNTY,
        SIG_WITHDRAW_FROM_OPEN_BOUNTY,
        SIG_CANCEL_SOLO_BOUNTY,
        SIG_CANCEL_OPEN_BOUNTY,
        SIG_CLAIM_REFUND_CANCELLED,
        SIG_ACCEPT_CLAIM,
        SIG_SUBMIT_CLAIM_FOR_VOTE,
        SIG_VOTE_CLAIM,
        SIG_RESOLVE_VOTE,
    ];
    ALLOWED_SIGS
        .iter()
        .any(|sig| selector == function_selector(sig))
}

fn encode_dynamic_strings_call(sig: &str, prefix_u64s: &[u64], strings: &[&str]) -> Vec<u8> {
    let tails: Vec<Vec<u8>> = strings
        .iter()
        .map(|s| abi_encode_dynamic_bytes(s.as_bytes()))
        .collect();
    let head_words = prefix_u64s.len() + strings.len();
    let mut off = (head_words as u64) * 32;
    let total = 4 + head_words * 32 + tails.iter().map(Vec::len).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&function_selector(sig));
    for &v in prefix_u64s {
        out.extend_from_slice(&u64_to_word(v));
    }
    for tail in &tails {
        out.extend_from_slice(&u64_to_word(off));
        off += tail.len() as u64;
    }
    for tail in tails {
        out.extend_from_slice(&tail);
    }
    out
}

pub fn encode_create_claim_calldata(
    bounty_id: u64,
    name: &str,
    description: &str,
    proof_uri: &str,
) -> Vec<u8> {
    encode_dynamic_strings_call(SIG_CREATE_CLAIM, &[bounty_id], &[name, description, proof_uri])
}

pub fn encode_join_open_bounty_calldata(bounty_id: u64) -> Vec<u8> {
    encode_single_uint256_calldata(SIG_JOIN_OPEN_BOUNTY, bounty_id)
}

pub fn encode_withdraw_calldata() -> Vec<u8> {
    function_selector(SIG_WITHDRAW).to_vec()
}

pub fn encode_create_bounty_calldata(is_open: bool, name: &str, description: &str) -> Vec<u8> {
    let sig = if is_open { SIG_CREATE_OPEN_BOUNTY } else { SIG_CREATE_SOLO_BOUNTY };
    encode_dynamic_strings_call(sig, &[], &[name, description])
}

pub fn encode_single_uint256_calldata(signature: &str, value: u64) -> Vec<u8> {
    [function_selector(signature).as_slice(), &u64_to_word(value)].concat()
}

pub fn encode_two_uint256_calldata(signature: &str, a: u64, b: u64) -> Vec<u8> {
    [function_selector(signature).as_slice(), &u64_to_word(a), &u64_to_word(b)].concat()
}

pub fn encode_vote_claim_calldata(bounty_id: u64, vote_yes: bool) -> Vec<u8> {
    encode_two_uint256_calldata(SIG_VOTE_CLAIM, bounty_id, u64::from(vote_yes))
}

fn parse_rpc_quantity_u128(raw: &str, label: &str) -> Result<u128, PoidhError> {
    parse_hex_u128(raw).map_err(|_| PoidhError::RpcDecode(format!("Unparseable hex quantity for {label}.")))
}

fn parse_rpc_quantity_u64(raw: &str, label: &str) -> Result<u64, PoidhError> {
    parse_hex_u64(raw).map_err(|_| PoidhError::RpcDecode(format!("Unparseable u64 for {label}.")))
}

fn parse_decimal_u128(raw: &str, label: &str) -> Result<u128, PoidhError> {
    let trimmed = raw.trim();
    parse_decimal_uint256_be(trimmed)
        .map_err(|_| PoidhError::TxRejected(format!("{label} must be a non-negative integer.")))?;
    if trimmed.len() > 1 && trimmed.starts_with('0') {
        return Err(PoidhError::TxRejected(format!(
            "{label} must not have leading zeros."
        )));
    }
    trimmed
        .parse::<u128>()
        .map_err(|_| PoidhError::TxRejected(format!("{label} exceeds supported ETH range.")))
}

fn parse_is_eoa_code(raw: &str) -> Result<bool, PoidhError> {
    let stripped = raw
        .trim()
        .strip_prefix("0x")
        .ok_or_else(|| PoidhError::RpcDecode("eth_getCode result missing 0x prefix.".into()))?;
    if !stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PoidhError::RpcDecode(
            "eth_getCode returned invalid hex.".into(),
        ));
    }
    Ok(stripped.is_empty())
}

fn decode_poidh_revert_message(err_obj: &Value) -> String {
    const KNOWN: &[(&str, &str)] = &[
        ("IssuerCannotClaim()", "The bounty issuer cannot submit a claim on their own bounty."),
        ("IssuerCannotWithdraw()", "The bounty issuer cannot withdraw from an open bounty directly."),
        ("WrongCaller()", "This wallet is not permitted to perform this action on this bounty."),
        ("MinimumBountyNotMet()", "Bounty reward is below the contract minimum."),
        ("MinimumContributionNotMet()", "Contribution is below the contract minimum."),
        ("NothingToWithdraw()", "No withdrawable ETH is currently available for this wallet."),
        ("NotOpenBounty()", "Only open multiplayer bounties support this action."),
        ("NotSoloBounty()", "Open bounties with external contributors must use contributor voting."),
        ("NotCancelledOpenBounty()", "Refund claims are only available after an open bounty is canceled."),
        ("NotActiveParticipant()", "Your POIDH wallet is not an active contributor on this bounty."),
        ("AlreadyVoted()", "Your POIDH wallet already voted in this round."),
        ("VotingOngoing()", "A claim vote is currently in progress on this bounty."),
        ("VotingEnded()", "The voting deadline for this round has already passed."),
        ("NoVotingPeriodSet()", "No active vote round exists on this bounty."),
        ("ClaimNotFound()", "Claim ID was not found on this bounty."),
        ("ClaimAlreadyAccepted()", "This claim was already accepted."),
        ("MaxParticipantsReached()", "This open bounty has reached its maximum contributor limit."),
        ("ContractsCannotCreateBounties()", "Contract wallets are not supported by POIDH v3."),
    ];
    let raw_msg = err_obj.get("message").and_then(Value::as_str).unwrap_or("Execution reverted");
    if let Some(data_hex) = err_obj.get("data").and_then(Value::as_str).and_then(|s| s.strip_prefix("0x"))
        && data_hex.len() >= 8
        && let Ok(sel_bytes) = hex::decode(&data_hex[..8])
        && let Ok(sel) = <[u8; 4]>::try_from(sel_bytes.as_slice())
        && let Some((_, friendly)) = KNOWN.iter().find(|(sig, _)| sel == function_selector(sig))
    {
        return (*friendly).to_string();
    }
    raw_msg.to_string()
}

fn compute_reviewed_intent_hash(op: &PoidhOpRecord) -> Result<String, PoidhError> {
    let calldata = decode_hex_result(&op.calldata_hex)?;
    let canonical = CanonicalPoidhIntent {
        version: "poidh-v3-intent-v1",
        action_kind: &op.action_kind,
        chain_id: op.chain_id,
        contract_address: op.contract_address.to_ascii_lowercase(),
        payer_address: op.payer_address.to_ascii_lowercase(),
        selector: op.selector.to_ascii_lowercase(),
        calldata_keccak256: encode_hex_0x(&keccak256(&calldata)),
        canonical_bounty_url: op.canonical_bounty_url.as_deref(),
        value_wei: &op.value_wei,
        nonce: op.nonce.to_string(),
        gas_limit: op.gas_limit.to_string(),
        max_fee_per_gas_wei: &op.max_fee_per_gas_wei,
        max_priority_fee_per_gas_wei: &op.max_priority_fee_per_gas_wei,
    };
    let jcs = canonical_jcs_bytes(&canonical)
        .map_err(|e| PoidhError::Journal(format!("Canonical intent serialization failed: {e}")))?;
    Ok(encode_hex_0x(&keccak256(&jcs)))
}

fn load_ops_journal(data_dir: &Path) -> Result<Vec<PoidhOpRecord>, PoidhError> {
    load_poidh_json_vec(
        &ops_journal_path(data_dir),
        MAX_JOURNAL_FILE_BYTES,
        "POIDH op journal",
        "poidh-ops",
    )
}

fn save_ops_journal(data_dir: &Path, ops: &[PoidhOpRecord]) -> Result<(), PoidhError> {
    let mut trimmed = ops.to_vec();
    if trimmed.len() > MAX_JOURNAL_ENTRIES {
        let (mut active, mut rest): (Vec<_>, Vec<_>) = trimmed.into_iter().partition(|o| {
            matches!(
                o.status,
                PoidhOpStatus::Dispatching | PoidhOpStatus::Submitted
            )
        });
        let keep = MAX_JOURNAL_ENTRIES.saturating_sub(active.len());
        if rest.len() > keep {
            rest = rest.split_off(rest.len() - keep);
        }
        active.extend(rest);
        trimmed = active;
    }
    save_poidh_json(&ops_journal_path(data_dir), MAX_JOURNAL_FILE_BYTES, &trimmed, "POIDH op journal")
}

fn rpc_req(id: u64, method: &str, params: Value) -> Value {
    EvmRpcClient::json_rpc_request(id, method, params)
}

fn eth_call_req(id: u64, to: &str, data: String) -> Value {
    EvmRpcClient::eth_call_request(id, to, &data)
}

fn try_mutate_and_persist(
    data_dir: &Path,
    op_id: &str,
    f: impl FnOnce(&mut PoidhOpRecord) -> Result<bool, PoidhError>,
) -> Result<PoidhOpRecord, PoidhError> {
    with_poidh_lock(data_dir, || {
        let mut ops = load_ops_journal(data_dir)?;
        let op = ops
            .iter_mut()
            .find(|o| o.op_id == op_id)
            .ok_or_else(|| PoidhError::Journal("POIDH transaction record not found.".into()))?;
        if !f(op)? {
            return Ok(op.clone());
        }
        op.updated_at_utc = Utc::now().to_rfc3339();
        let updated = op.clone();
        save_ops_journal(data_dir, &ops)?;
        Ok(updated)
    })
}

pub fn list_poidh_ops(data_dir: &Path) -> Result<Vec<PoidhOpRecord>, PoidhError> {
    let mut ops = load_ops_journal(data_dir)?;
    ops.reverse();
    Ok(ops)
}

/// Reads native ETH balance, EOA code status, and v3 pull-payment `pendingWithdrawals`.
pub async fn query_poidh_wallet_balance(
    network: PoidhNetwork,
    address: &str,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhChainBalance, PoidhError> {
    let trimmed = address.trim();
    if !is_valid_evm_address(trimmed) {
        return Err(PoidhError::InvalidAddress);
    }
    let contract = network.v3_core_contract();
    let pw_call = encode_address_call("pendingWithdrawals(address)", trimmed)?;
    let batch = vec![
        rpc_req(1, "eth_chainId", json!([])),
        rpc_req(2, "eth_getBalance", json!([trimmed, "latest"])),
        rpc_req(3, "eth_getCode", json!([trimmed, "latest"])),
        eth_call_req(4, contract, pw_call),
    ];
    let (rpc_endpoint, verified_via_tor, by_id) = send_rpc_batch(network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, network.chain_id())?;

    let bal_wei = parse_rpc_quantity_u128(
        &extract_result_hex(&by_id, 2, "eth_getBalance")?,
        "eth_getBalance",
    )?
    .to_string();
    let is_eoa = parse_is_eoa_code(&extract_result_hex(&by_id, 3, "eth_getCode")?)?;
    let pw_wei = decode_uint256_word(&decode_hex_result(&extract_result_hex(
        &by_id,
        4,
        "pendingWithdrawals",
    )?)?)?;
    Ok(PoidhChainBalance {
        network,
        chain_id: network.chain_id(),
        address: trimmed.to_string(),
        balance_eth: format_wei_exact(&bal_wei),
        balance_wei: bal_wei,
        pending_withdrawal_eth: format_wei_exact(&pw_wei),
        has_withdrawable: pw_wei != "0",
        pending_withdrawal_wei: pw_wei,
        is_eoa,
        rpc_endpoint,
        verified_via_tor,
        checked_at_utc: Utc::now().to_rfc3339(),
    })
}

fn validate_title_and_desc<'a>(
    name: &'a str,
    description: &'a str,
    noun: &str,
) -> Result<(&'a str, &'a str), PoidhError> {
    let (clean_name, clean_desc) = (name.trim(), description.trim());
    if clean_name.is_empty()
        || clean_name.chars().count() > MAX_CLAIM_NAME_CHARS
        || clean_name.chars().any(char::is_control)
    {
        return Err(PoidhError::TxRejected(format!(
            "{noun} title must be 1–200 printable characters."
        )));
    }
    if clean_desc.is_empty() || clean_desc.chars().count() > MAX_CLAIM_DESC_CHARS {
        return Err(PoidhError::TxRejected(format!(
            "{noun} description must be 1–4,000 characters."
        )));
    }
    Ok((clean_name, clean_desc))
}

fn ensure_public_text_clean(
    req: &PoidhPrepareTxRequest<'_>,
    combined: &str,
    label: &str,
) -> Result<(), PoidhError> {
    let probe: String = combined.chars().take(8_000).collect();
    let corpus = collect_private_corpus_from_data_dir(req.data_dir, &probe, req.private_corpus);
    let leak = scan_for_disclosure(combined.as_bytes(), req.private_terms, &corpus);
    if leak.secret_count > 0
        || leak.pii_count > 0
        || !leak.private_term_hits.is_empty()
        || !leak.corpus_overlap_hits.is_empty()
    {
        return Err(PoidhError::Blocked(format!(
            "{label} matched private terms, PII, or secrets. Remove sensitive text before preparing."
        )));
    }
    Ok(())
}

fn bounty_summary_line(id: &PoidhCanonicalId) -> String {
    format!(
        "Bounty: {} #{} (v3 #{})",
        id.network.display_name(),
        id.number,
        id.contract_id
    )
}

fn prepared_bounty_action(
    id: PoidhCanonicalId,
    action_kind: &'static str,
    action_label: &'static str,
    calldata: Vec<u8>,
    value_wei: u128,
    extra_lines: Vec<String>,
) -> PreparedAction {
    let mut summary_lines = Vec::with_capacity(1 + extra_lines.len());
    summary_lines.push(bounty_summary_line(&id));
    summary_lines.extend(extra_lines);
    PreparedAction {
        network: id.network,
        canonical_id: Some(id),
        action_kind,
        action_label,
        calldata,
        value_wei,
        summary_lines,
    }
}

fn prepared_single_bounty_call(
    bounty_url: &str,
    sig: &str,
    action_kind: &'static str,
    action_label: &'static str,
    detail: &str,
) -> Result<PreparedAction, PoidhError> {
    let id = PoidhCanonicalId::parse_link(bounty_url)?;
    let calldata = encode_single_uint256_calldata(sig, id.contract_id);
    Ok(prepared_bounty_action(
        id,
        action_kind,
        action_label,
        calldata,
        0,
        vec![detail.into()],
    ))
}

fn prepared_claim_action(
    bounty_url: &str,
    claim_id: u64,
    sig: &str,
    action_kind: &'static str,
    action_label: &'static str,
    detail: &str,
) -> Result<PreparedAction, PoidhError> {
    let id = PoidhCanonicalId::parse_link(bounty_url)?;
    if claim_id == 0 {
        return Err(PoidhError::TxRejected(
            "Claim ID must be greater than zero.".into(),
        ));
    }
    let calldata = encode_two_uint256_calldata(sig, id.contract_id, claim_id);
    let header = format!("{} · Claim #{claim_id}", bounty_summary_line(&id));
    Ok(PreparedAction {
        network: id.network,
        canonical_id: Some(id),
        action_kind,
        action_label,
        calldata,
        value_wei: 0,
        summary_lines: vec![header, detail.into()],
    })
}

fn validate_and_encode_action(
    req: &PoidhPrepareTxRequest<'_>,
) -> Result<PreparedAction, PoidhError> {
    let prepared = match &req.action {
        PoidhTxAction::CreateClaim {
            bounty_url,
            name,
            description,
            proof_url,
        } => {
            let id = PoidhCanonicalId::parse_link(bounty_url)?;
            let (clean_name, clean_desc) = validate_title_and_desc(name, description, "Claim")?;
            let url_report = validate_proof_url(proof_url)?;
            let combined = format!("{clean_name}\n{clean_desc}\n{}", url_report.normalized_url);
            ensure_public_text_clean(req, &combined, "Claim text or proof link")?;
            let calldata = encode_create_claim_calldata(
                id.contract_id,
                clean_name,
                clean_desc,
                &url_report.normalized_url,
            );
            prepared_bounty_action(
                id,
                "createClaim",
                "Submit proof claim",
                calldata,
                0,
                vec![
                    format!("Claim title: {clean_name}"),
                    format!("Proof link: {}", url_report.normalized_url),
                    "Submits a public on-chain claim and mints the claim NFT into POIDH escrow."
                        .into(),
                ],
            )
        }
        PoidhTxAction::JoinOpenBounty {
            bounty_url,
            amount_wei,
        } => {
            let id = PoidhCanonicalId::parse_link(bounty_url)?;
            let wei = parse_decimal_u128(amount_wei, "Contribution amount")?;
            if wei == 0 {
                return Err(PoidhError::TxRejected(
                    "Contribution amount must be positive.".into(),
                ));
            }
            let calldata = encode_join_open_bounty_calldata(id.contract_id);
            prepared_bounty_action(
                id,
                "joinOpenBounty",
                "Add ETH to open bounty",
                calldata,
                wei,
                vec![
                    format!("Contribution: {}", format_wei_exact(&wei.to_string())),
                    "Adds ETH to an open multiplayer bounty pool on POIDH v3.".into(),
                ],
            )
        }
        PoidhTxAction::Withdraw { network } => PreparedAction {
            network: *network,
            canonical_id: None,
            action_kind: "withdraw",
            action_label: "Withdraw pending ETH",
            calldata: encode_withdraw_calldata(),
            value_wei: 0,
            summary_lines: vec![
                format!("Network: {}", network.display_name()),
                "Pulls pending POIDH v3 ETH back to your POIDH Work Wallet.".into(),
            ],
        },
        PoidhTxAction::CreateSoloBounty {
            network,
            name,
            description,
            amount_wei,
        }
        | PoidhTxAction::CreateOpenBounty {
            network,
            name,
            description,
            amount_wei,
        } => {
            let is_open = matches!(req.action, PoidhTxAction::CreateOpenBounty { .. });
            let (clean_name, clean_desc) = validate_title_and_desc(name, description, "Bounty")?;
            let wei = parse_decimal_u128(amount_wei, "Bounty reward")?;
            if wei == 0 {
                return Err(PoidhError::TxRejected(
                    "Bounty reward must be positive.".into(),
                ));
            }
            ensure_public_text_clean(
                req,
                &format!("{clean_name}\n{clean_desc}"),
                "Bounty title or description",
            )?;
            PreparedAction {
                network: *network,
                canonical_id: None,
                action_kind: if is_open {
                    "createOpenBounty"
                } else {
                    "createSoloBounty"
                },
                action_label: if is_open {
                    "Create open bounty"
                } else {
                    "Create solo bounty"
                },
                calldata: encode_create_bounty_calldata(is_open, clean_name, clean_desc),
                value_wei: wei,
                summary_lines: vec![
                    format!(
                        "Network: {} · {}",
                        network.display_name(),
                        if is_open { "Open multiplayer" } else { "Solo" }
                    ),
                    format!("Title: {clean_name}"),
                    format!("Initial reward: {}", format_wei_exact(&wei.to_string())),
                    "Publishes a public on-chain bounty on POIDH v3 and locks ETH in the contract."
                        .into(),
                ],
            }
        }
        PoidhTxAction::WithdrawFromOpenBounty { bounty_url } => prepared_single_bounty_call(
            bounty_url,
            SIG_WITHDRAW_FROM_OPEN_BOUNTY,
            "withdrawFromOpenBounty",
            "Leave open bounty pool",
            "Credits your open-bounty contribution to pendingWithdrawals (call Withdraw next).",
        )?,
        PoidhTxAction::CancelSoloBounty { bounty_url } => prepared_single_bounty_call(
            bounty_url,
            SIG_CANCEL_SOLO_BOUNTY,
            "cancelSoloBounty",
            "Cancel solo bounty",
            "Cancels your solo bounty and credits the refund to pendingWithdrawals.",
        )?,
        PoidhTxAction::CancelOpenBounty { bounty_url } => prepared_single_bounty_call(
            bounty_url,
            SIG_CANCEL_OPEN_BOUNTY,
            "cancelOpenBounty",
            "Cancel open bounty",
            "Cancels your open bounty; contributors claim refunds separately via pendingWithdrawals.",
        )?,
        PoidhTxAction::ClaimRefundFromCancelledOpenBounty { bounty_url } => {
            prepared_single_bounty_call(
                bounty_url,
                SIG_CLAIM_REFUND_CANCELLED,
                "claimRefundFromCancelledOpenBounty",
                "Claim canceled pool refund",
                "Credits your canceled open-bounty refund to pendingWithdrawals (call Withdraw next).",
            )?
        }
        PoidhTxAction::AcceptClaim {
            bounty_url,
            claim_id,
        } => prepared_claim_action(
            bounty_url,
            *claim_id,
            SIG_ACCEPT_CLAIM,
            "acceptClaim",
            "Accept proof claim",
            "Finalizes bounty, credits claimant pendingWithdrawals (2.5% fee), and transfers claim NFT.",
        )?,
        PoidhTxAction::SubmitClaimForVote {
            bounty_url,
            claim_id,
        } => prepared_claim_action(
            bounty_url,
            *claim_id,
            SIG_SUBMIT_CLAIM_FOR_VOTE,
            "submitClaimForVote",
            "Start contributor vote",
            "Starts a 48-hour contribution-weighted vote and snapshots contributor weights.",
        )?,
        PoidhTxAction::VoteClaim {
            bounty_url,
            vote_yes,
        } => {
            let id = PoidhCanonicalId::parse_link(bounty_url)?;
            let calldata = encode_vote_claim_calldata(id.contract_id, *vote_yes);
            prepared_bounty_action(
                id,
                "voteClaim",
                if *vote_yes {
                    "Vote Yes on claim"
                } else {
                    "Vote No on claim"
                },
                calldata,
                0,
                vec![
                    format!(
                        "Vote: {}",
                        if *vote_yes {
                            "Approve claim (Yes)"
                        } else {
                            "Reject claim (No)"
                        }
                    ),
                    "Casts your contribution-weighted vote for the active round on POIDH v3."
                        .into(),
                ],
            )
        }
        PoidhTxAction::ResolveVote { bounty_url } => prepared_single_bounty_call(
            bounty_url,
            SIG_RESOLVE_VOTE,
            "resolveVote",
            "Resolve contributor vote",
            "Finalizes the expired vote round on chain (passes if Yes > 50% of cast weight).",
        )?,
    };
    ensure_allowed_v3_calldata(
        &prepared.calldata,
        "Transaction selector is outside the POIDH v3 allowlist.",
    )?;
    Ok(prepared)
}

fn rpc_decoded_bytes(
    by_id: &HashMap<u64, Value>,
    id: u64,
    label: &str,
) -> Result<Vec<u8>, PoidhError> {
    decode_hex_result(&extract_result_hex(by_id, id, label)?)
}

fn rpc_decoded_u256(
    by_id: &HashMap<u64, Value>,
    id: u64,
    label: &str,
) -> Result<String, PoidhError> {
    decode_uint256_word(&rpc_decoded_bytes(by_id, id, label)?)
}

fn rpc_participants_count(by_id: &HashMap<u64, Value>) -> Result<usize, PoidhError> {
    decode_participants_count_abi(&rpc_decoded_bytes(by_id, 10, "getParticipants")?)
}

fn ensure_tx(cond: bool, msg: &str) -> Result<(), PoidhError> {
    if cond {
        Ok(())
    } else {
        Err(PoidhError::TxRejected(msg.into()))
    }
}

fn ensure_allowed_v3_calldata(calldata: &[u8], msg: &str) -> Result<(), PoidhError> {
    let ok = calldata.len() >= 4
        && is_allowed_v3_selector([calldata[0], calldata[1], calldata[2], calldata[3]]);
    ensure_tx(ok, msg)
}

fn append_op_record(data_dir: &Path, record: PoidhOpRecord) -> Result<(), PoidhError> {
    with_poidh_lock(data_dir, || {
        let mut ops = load_ops_journal(data_dir)?;
        ops.push(record);
        save_ops_journal(data_dir, &ops)
    })
}

fn find_op_record(data_dir: &Path, op_id: &str, missing_msg: &str) -> Result<PoidhOpRecord, PoidhError> {
    with_poidh_lock(data_dir, || {
        load_ops_journal(data_dir)?
            .into_iter()
            .find(|o| o.op_id == op_id)
            .ok_or_else(|| PoidhError::Journal(missing_msg.into()))
    })
}

fn check_min_wei(
    by_id: &HashMap<u64, Value>,
    rpc_id: u64,
    rpc_label: &str,
    actual: u128,
    noun: &str,
) -> Result<(), PoidhError> {
    let min_str = rpc_decoded_u256(by_id, rpc_id, rpc_label)?;
    if actual < parse_decimal_u128(&min_str, rpc_label)? {
        return Err(PoidhError::TxRejected(format!(
            "{noun} {} is below the on-chain minimum {}.",
            format_wei_exact(&actual.to_string()),
            format_wei_exact(&min_str),
        )));
    }
    Ok(())
}

fn rpc_bal_and_nonce(
    by_id: &HashMap<u64, Value>,
    bal_id: u64,
    nonce_id: u64,
) -> Result<(u128, u64), PoidhError> {
    let bal = parse_rpc_quantity_u128(
        &extract_result_hex(by_id, bal_id, "eth_getBalance")?,
        "eth_getBalance",
    )?;
    let nonce = parse_rpc_quantity_u64(
        &extract_result_hex(by_id, nonce_id, "eth_getTransactionCount")?,
        "eth_getTransactionCount",
    )?;
    Ok((bal, nonce))
}

fn sign_eip1559_and_hash(
    signer: &EvmSecp256k1Signer,
    chain_id: u64,
    nonce: u64,
    fees: (u128, u128, u64),
    to: &str,
    value: u128,
    calldata: &[u8],
) -> Result<(String, String), PoidhError> {
    let raw = encode_signed_eip1559_tx(signer, chain_id, nonce, fees.0, fees.1, fees.2, to, value, calldata)
        .map_err(|e| PoidhError::TxRejected(format!("Signing failed: {e}")))?;
    Ok((encode_hex_0x(&raw), encode_hex_0x(&keccak256(&raw))))
}

fn verify_live_preconditions(
    action: &PoidhTxAction,
    prepared: &mut PreparedAction,
    payer: &str,
    block_timestamp: Option<u64>,
    by_id: &HashMap<u64, Value>,
) -> Result<(), PoidhError> {
    match action {
        PoidhTxAction::Withdraw { .. } => {
            let pw_wei = rpc_decoded_u256(by_id, 7, "pendingWithdrawals")?;
            ensure_tx(pw_wei != "0", "Nothing to withdraw on this network for your POIDH Work Wallet.")?;
            prepared.summary_lines.insert(1, format!("Withdrawable amount: {}", format_wei_exact(&pw_wei)));
            return Ok(());
        }
        PoidhTxAction::CreateSoloBounty { .. } | PoidhTxAction::CreateOpenBounty { .. } => {
            return check_min_wei(by_id, 7, "MIN_BOUNTY_AMOUNT", prepared.value_wei, "Bounty reward");
        }
        _ => {}
    }

    let id = prepared
        .canonical_id
        .as_ref()
        .ok_or_else(|| PoidhError::TxRejected("Missing canonical bounty ID for bounty transaction.".into()))?;
    let bounty_bytes = rpc_decoded_bytes(by_id, 7, "bounties")?;
    ensure_tx(!bounty_bytes.is_empty(), "Bounty not found on POIDH v3 contract.")?;
    let bounty = decode_bounty_tuple(&bounty_bytes)?;
    ensure_tx(
        bounty.issuer != ZERO_ADDRESS && bounty.id == id.contract_id,
        "Bounty ID does not exist on v3 contract.",
    )?;
    let voting_bytes = rpc_decoded_bytes(by_id, 8, "bountyCurrentVotingClaim")?;
    let voting_claim = if voting_bytes.len() >= 32 { word_to_u64(&voting_bytes[..32])? } else { 0 };
    let is_issuer = bounty.issuer.eq_ignore_ascii_case(payer);

    if matches!(action, PoidhTxAction::ClaimRefundFromCancelledOpenBounty { .. }) {
        ensure_tx(
            bounty.claimer.eq_ignore_ascii_case(&bounty.issuer),
            "This bounty is not canceled; refunds can only be claimed after cancellation.",
        )?;
        ensure_tx(!is_issuer, "Issuer refunds are credited automatically on cancellation; call Withdraw instead.")?;
        ensure_tx(rpc_participants_count(by_id)? > 0, "Only open multiplayer bounties have contributor refunds.")?;
        return Ok(());
    }
    ensure_tx(bounty.claimer == ZERO_ADDRESS, "This bounty is already closed or canceled.")?;

    match action {
        PoidhTxAction::CreateClaim { .. } => {
            ensure_tx(voting_claim == 0, "Voting is currently active on this bounty.")?;
            ensure_tx(!is_issuer, "Your POIDH wallet is the issuer of this bounty and cannot submit a claim.")?;
        }
        PoidhTxAction::JoinOpenBounty { .. } => {
            ensure_tx(voting_claim == 0, "Voting is currently active on this bounty.")?;
            ensure_tx(!is_issuer, "Your POIDH wallet is the issuer and cannot join as an external contributor.")?;
            check_min_wei(by_id, 9, "MIN_CONTRIBUTION", prepared.value_wei, "Contribution")?;
            ensure_tx(rpc_participants_count(by_id)? > 0, "Only open multiplayer bounties accept additional contributors.")?;
        }
        PoidhTxAction::WithdrawFromOpenBounty { .. } => {
            ensure_tx(voting_claim == 0, "Cannot withdraw from an open bounty while a vote is active.")?;
            ensure_tx(!is_issuer, "The bounty issuer cannot withdraw directly; cancel the bounty instead.")?;
            ensure_tx(rpc_participants_count(by_id)? > 0, "This is a solo bounty, not an open pool.")?;
        }
        PoidhTxAction::CancelSoloBounty { .. } => {
            ensure_tx(is_issuer, "Only the bounty issuer can cancel this bounty.")?;
            ensure_tx(rpc_participants_count(by_id)? == 0, "This is an open bounty; use Cancel Open Bounty instead.")?;
        }
        PoidhTxAction::CancelOpenBounty { .. } => {
            ensure_tx(voting_claim == 0, "Cannot cancel while a vote is active.")?;
            ensure_tx(is_issuer, "Only the bounty issuer can cancel this bounty.")?;
            ensure_tx(rpc_participants_count(by_id)? > 0, "This is a solo bounty; use Cancel Solo Bounty instead.")?;
        }
        PoidhTxAction::AcceptClaim { claim_id, .. } | PoidhTxAction::SubmitClaimForVote { claim_id, .. } => {
            ensure_tx(voting_claim == 0, "Voting is already active on this bounty.")?;
            ensure_tx(is_issuer, "Only the bounty issuer can accept claims or start contributor voting.")?;
            let participants = rpc_participants_count(by_id)?;
            let claim = decode_claim_tuple(&rpc_decoded_bytes(by_id, 11, "claims")?)?;
            ensure_tx(
                claim.issuer != ZERO_ADDRESS && claim.bounty_id == id.contract_id && claim.id == *claim_id,
                "Claim was not found on this bounty.",
            )?;
            ensure_tx(!claim.accepted, "This claim was already accepted.")?;
            if matches!(action, PoidhTxAction::AcceptClaim { .. }) {
                if participants > 0 {
                    let ext = rpc_decoded_bytes(by_id, 12, "everHadExternalContributor")?;
                    ensure_tx(
                        !decode_bool_word(&ext)?,
                        "This open bounty has external contributors; start a contributor vote instead of direct acceptance.",
                    )?;
                }
            } else {
                ensure_tx(participants > 0, "Solo bounties do not use voting; accept the claim directly instead.")?;
            }
        }
        PoidhTxAction::VoteClaim { .. } | PoidhTxAction::ResolveVote { .. } => {
            ensure_tx(rpc_participants_count(by_id)? > 0, "Voting only applies to open bounties.")?;
            ensure_tx(voting_claim > 0, "No active vote round exists on this bounty.")?;
            let tracker = decode_voting_tracker(&rpc_decoded_bytes(by_id, 11, "bountyVotingTracker")?)?;
            let now_ts = block_timestamp.ok_or_else(|| {
                PoidhError::RpcDecode("Latest block missing timestamp for vote deadline check.".into())
            })?;
            if matches!(action, PoidhTxAction::VoteClaim { .. }) {
                ensure_tx(now_ts < tracker.deadline_unix, "The voting deadline has passed; resolve the vote instead.")?;
                prepared.summary_lines.insert(1, format!("Voting on claim #{voting_claim}"));
            } else {
                ensure_tx(
                    now_ts >= tracker.deadline_unix,
                    "Voting is still ongoing; wait until the deadline passes before resolving.",
                )?;
                prepared.summary_lines.insert(
                    1,
                    format!(
                        "Tally for claim #{voting_claim}: Yes {} vs No {}",
                        format_wei_exact(&tracker.yes_wei),
                        format_wei_exact(&tracker.no_wei),
                    ),
                );
            }
        }
        _ => {}
    }
    Ok(())
}

/// Prepares, verifies live on-chain preconditions, simulates via `eth_call`, estimates EIP-1559
/// gas, computes `reviewedIntentHash`, and persists a `Prepared` op record (`0600`).
pub async fn prepare_poidh_tx(
    req: &PoidhPrepareTxRequest<'_>,
) -> Result<PoidhOpRecord, PoidhError> {
    prepare_poidh_tx_inner(req, None).await
}

/// Prepares an unsigned agent-proposed POIDH v3 transaction (`Prepared` only, zero signing),
/// tagged with proposer metadata and `policy_epoch` for Personal Agent Home review.
pub async fn prepare_poidh_tx_proposal(
    req: &PoidhPrepareTxRequest<'_>,
    proposed_by: &str,
    rationale: &str,
    policy_epoch: u64,
) -> Result<PoidhOpRecord, PoidhError> {
    let clean_proposer = proposed_by.trim();
    let clean_rationale = rationale.trim();
    if clean_rationale.is_empty() || clean_rationale.chars().count() > 500 {
        return Err(PoidhError::TxRejected(
            "Proposal rationale must be between 1 and 500 characters.".into(),
        ));
    }
    let proposer = if clean_proposer.is_empty() {
        "Connected Agent".to_string()
    } else {
        clean_proposer.chars().take(120).collect()
    };
    prepare_poidh_tx_inner(
        req,
        Some((proposer, clean_rationale.to_string(), policy_epoch)),
    )
    .await
}

async fn prepare_poidh_tx_inner(
    req: &PoidhPrepareTxRequest<'_>,
    proposal_meta: Option<(String, String, u64)>,
) -> Result<PoidhOpRecord, PoidhError> {
    let signer = load_poidh_signer(req.data_dir)?.ok_or_else(|| {
        PoidhError::Wallet(
            "Create a POIDH Work Wallet in Cloak -> Work -> POIDH -> Wallet first.".into(),
        )
    })?;
    let payer = signer.payer_address().to_string();
    let mut prep = validate_and_encode_action(req)?;
    let contract = prep.network.v3_core_contract();

    let mut state_batch = vec![
        rpc_req(1, "eth_chainId", json!([])),
        rpc_req(2, "eth_getCode", json!([&payer, "latest"])),
        rpc_req(3, "eth_getBalance", json!([&payer, "latest"])),
        rpc_req(4, "eth_getTransactionCount", json!([&payer, "pending"])),
        rpc_req(5, "eth_getBlockByNumber", json!(["latest", false])),
        rpc_req(6, "eth_maxPriorityFeePerGas", json!([])),
    ];
    match &req.action {
        PoidhTxAction::Withdraw { .. } => state_batch.push(eth_call_req(
            7,
            contract,
            encode_address_call("pendingWithdrawals(address)", &payer)?,
        )),
        PoidhTxAction::CreateSoloBounty { .. } | PoidhTxAction::CreateOpenBounty { .. } => {
            state_batch.push(eth_call_req(7, contract, encode_empty_call("MIN_BOUNTY_AMOUNT()")));
        }
        _ => {
            let cid = prep
                .canonical_id
                .as_ref()
                .ok_or_else(|| PoidhError::TxRejected("Missing canonical bounty ID.".into()))?
                .contract_id;
            state_batch.push(eth_call_req(7, contract, encode_uint256_call("bounties(uint256)", cid)));
            state_batch.push(eth_call_req(
                8,
                contract,
                encode_uint256_call("bountyCurrentVotingClaim(uint256)", cid),
            ));
            if matches!(req.action, PoidhTxAction::JoinOpenBounty { .. }) {
                state_batch.push(eth_call_req(9, contract, encode_empty_call("MIN_CONTRIBUTION()")));
            }
            if !matches!(req.action, PoidhTxAction::CreateClaim { .. }) {
                state_batch.push(eth_call_req(10, contract, encode_uint256_call("getParticipants(uint256)", cid)));
            }
            match req.action {
                PoidhTxAction::AcceptClaim { claim_id, .. } => {
                    state_batch.push(eth_call_req(11, contract, encode_uint256_call("claims(uint256)", claim_id)));
                    state_batch.push(eth_call_req(
                        12,
                        contract,
                        encode_uint256_call("everHadExternalContributor(uint256)", cid),
                    ));
                }
                PoidhTxAction::SubmitClaimForVote { claim_id, .. } => {
                    state_batch.push(eth_call_req(11, contract, encode_uint256_call("claims(uint256)", claim_id)));
                }
                PoidhTxAction::VoteClaim { .. } | PoidhTxAction::ResolveVote { .. } => {
                    state_batch.push(eth_call_req(11, contract, encode_uint256_call("bountyVotingTracker(uint256)", cid)));
                }
                _ => {}
            }
        }
    }

    let (rpc_endpoint, verified_via_tor, state_by_id) =
        send_rpc_batch(prep.network, req.policy, state_batch).await?;
    verify_rpc_chain_id(&state_by_id, prep.network.chain_id())?;
    ensure_tx(
        parse_is_eoa_code(&extract_result_hex(&state_by_id, 2, "eth_getCode")?)?,
        "POIDH v3 requires a standard EOA wallet; contract wallets are not supported.",
    )?;
    let (balance_wei, nonce) = rpc_bal_and_nonce(&state_by_id, 3, 4)?;
    let (block_timestamp, prio_fee, max_fee) = parse_eip1559_fees(&state_by_id, 5, 6)?;
    verify_live_preconditions(&req.action, &mut prep, &payer, block_timestamp, &state_by_id)?;

    let calldata_hex = encode_hex_0x(&prep.calldata);
    let tx_obj = json!({
        "from": &payer, "to": contract, "value": format!("0x{:x}", prep.value_wei), "data": &calldata_hex,
    });
    let sim_batch = vec![
        rpc_req(1, "eth_chainId", json!([])),
        rpc_req(2, "eth_call", json!([&tx_obj, "latest"])),
        rpc_req(3, "eth_estimateGas", json!([&tx_obj])),
    ];
    let (_, _, sim_by_id) = send_rpc_batch(prep.network, req.policy, sim_batch).await?;
    verify_rpc_chain_id(&sim_by_id, prep.network.chain_id())?;
    for (id, prefix) in [(2, "Simulation reverted"), (3, "Gas estimation failed")] {
        if let Some(err) = sim_by_id.get(&id).and_then(|v| v.get("error")) {
            return Err(PoidhError::TxRejected(format!("{prefix}: {}", decode_poidh_revert_message(err))));
        }
    }
    let _ = extract_result_hex(&sim_by_id, 2, "eth_call simulation")?;
    let est_gas = parse_rpc_quantity_u64(
        &extract_result_hex(&sim_by_id, 3, "eth_estimateGas")?,
        "eth_estimateGas",
    )?;
    if est_gas > MAX_GAS_LIMIT {
        return Err(PoidhError::TxRejected(format!(
            "Estimated gas ({est_gas}) exceeds safety cap ({MAX_GAS_LIMIT})."
        )));
    }
    let gas_limit = est_gas.saturating_mul(120).div_ceil(100).clamp(MIN_GAS_LIMIT, MAX_GAS_LIMIT);
    let est_fee_wei = u128::from(gas_limit)
        .checked_mul(max_fee)
        .ok_or_else(|| PoidhError::RpcDecode("Estimated max gas fee overflows u128.".into()))?;
    let total_req = prep
        .value_wei
        .checked_add(est_fee_wei)
        .ok_or_else(|| PoidhError::RpcDecode("Total required ETH overflows u128.".into()))?;
    if balance_wei < total_req {
        return Err(PoidhError::TxRejected(format!(
            "Insufficient ETH on {} ({} available for {}; need at least {} including gas). \
             Fund this address in Cloak -> Work -> POIDH -> Wallet.",
            prep.network.display_name(),
            format_wei_exact(&balance_wei.to_string()),
            payer,
            format_wei_exact(&total_req.to_string()),
        )));
    }

    let now = Utc::now();
    let (value_str, fee_str) = (prep.value_wei.to_string(), est_fee_wei.to_string());
    let mut record = PoidhOpRecord {
        op_id: Uuid::new_v4().to_string(),
        status: PoidhOpStatus::Prepared,
        action_kind: prep.action_kind.into(),
        action_label: prep.action_label.into(),
        network: prep.network,
        chain_id: prep.network.chain_id(),
        contract_address: contract.into(),
        payer_address: payer,
        canonical_bounty_url: prep.canonical_id.map(|c| c.canonical_url),
        selector: encode_hex_0x(&prep.calldata[..4]),
        calldata_hex,
        value_eth: format_wei_exact(&value_str),
        value_wei: value_str,
        nonce,
        gas_limit,
        max_priority_fee_per_gas_wei: prio_fee.to_string(),
        max_fee_per_gas_wei: max_fee.to_string(),
        estimated_max_fee_eth: format_wei_exact(&fee_str),
        estimated_max_fee_wei: fee_str,
        summary_lines: prep.summary_lines,
        reviewed_intent_hash: String::new(),
        rpc_endpoint,
        verified_via_tor,
        created_at_utc: now.to_rfc3339(),
        expires_at_utc: (now + Duration::minutes(PREPARED_TTL_MINUTES)).to_rfc3339(),
        updated_at_utc: now.to_rfc3339(),
        tx_hash: None,
        block_number: None,
        last_error: None,
        proposed_by: proposal_meta.as_ref().map(|(p, _, _)| p.clone()),
        proposal_rationale: proposal_meta.as_ref().map(|(_, r, _)| r.clone()),
        policy_epoch: proposal_meta.as_ref().map(|(_, _, e)| *e),
    };
    record.reviewed_intent_hash = compute_reviewed_intent_hash(&record)?;
    append_op_record(req.data_dir, record.clone())?;
    Ok(record)
}

/// Dismisses a `Prepared` (unsigned) POIDH op or agent proposal from `ops.json`.
/// Refuses to delete any op that has already entered dispatch or broadcast.
pub fn dismiss_prepared_poidh_op(data_dir: &Path, op_id: &str) -> Result<bool, PoidhError> {
    with_poidh_lock(data_dir, || {
        let mut ops = load_ops_journal(data_dir)?;
        let Some(pos) = ops.iter().position(|o| o.op_id == op_id) else {
            return Ok(false);
        };
        if ops[pos].status != PoidhOpStatus::Prepared {
            return Err(PoidhError::TxRejected(
                "Only unsigned prepared proposals can be dismissed.".into(),
            ));
        }
        ops.remove(pos);
        save_ops_journal(data_dir, &ops)?;
        Ok(true)
    })
}

fn verify_proposal_policy_epoch(data_dir: &Path, op: &PoidhOpRecord) -> Result<(), PoidhError> {
    if !(op.proposed_by.is_some() || op.policy_epoch.is_some_and(|e| e > 0)) {
        return Ok(());
    }
    let recorded = op.policy_epoch.filter(|&e| e > 0).ok_or_else(|| {
        PoidhError::TxRejected(
            "This agent proposal is missing a live policy epoch. Dismiss it and prepare a fresh proposal.".into(),
        )
    })?;
    let current = live_policy_epoch(data_dir)?.ok_or_else(|| {
        PoidhError::TxRejected(
            "Current security policy epoch is unavailable. Dismiss this proposal and prepare a fresh one.".into(),
        )
    })?;
    if current != recorded {
        return Err(PoidhError::TxRejected(format!(
            "Security posture changed since this proposal was prepared (epoch #{recorded} vs live epoch #{current}). \
             Dismiss it and prepare a fresh proposal."
        )));
    }
    Ok(())
}

fn parse_eip1559_fees(
    by_id: &HashMap<u64, Value>,
    block_id: u64,
    prio_id: u64,
) -> Result<(Option<u64>, u128, u128), PoidhError> {
    let block_ptr = |p: &str| by_id.get(&block_id).and_then(|v| v.pointer(p)).and_then(Value::as_str);
    let block_ts = block_ptr("/result/timestamp").and_then(|h| parse_rpc_quantity_u64(h, "block.timestamp").ok());
    let base_fee = block_ptr("/result/baseFeePerGas")
        .and_then(|h| parse_rpc_quantity_u128(h, "baseFeePerGas").ok())
        .unwrap_or(1_000_000);
    let prio_fee = extract_result_hex(by_id, prio_id, "eth_maxPriorityFeePerGas")
        .ok()
        .and_then(|h| parse_rpc_quantity_u128(&h, "eth_maxPriorityFeePerGas").ok())
        .unwrap_or(1_000_000)
        .max(MIN_PRIORITY_FEE_WEI);
    let max_fee = base_fee
        .checked_mul(2)
        .and_then(|d| d.checked_add(prio_fee))
        .ok_or_else(|| PoidhError::RpcDecode("RPC fee quote overflows u128.".into()))?
        .max(prio_fee);
    Ok((block_ts, prio_fee, max_fee))
}

fn is_inflight(status: PoidhOpStatus) -> bool {
    matches!(status, PoidhOpStatus::Dispatching | PoidhOpStatus::Submitted)
}

async fn broadcast_signed_poidh_tx(
    data_dir: &Path,
    op_id: &str,
    network: PoidhNetwork,
    policy: &PoidhRpcPolicy,
    signed_hex: String,
    expected_tx_hash: String,
    reject_prefix: &str,
) -> Result<(PoidhOpRecord, String), PoidhError> {
    let send_batch = vec![rpc_req(1, "eth_sendRawTransaction", json!([signed_hex]))];
    let mark_submitted = |hash_override: Option<String>| {
        try_mutate_and_persist(data_dir, op_id, |r| {
            if !is_inflight(r.status) {
                return Ok(false);
            }
            r.status = PoidhOpStatus::Submitted;
            if let Some(h) = hash_override {
                r.tx_hash = Some(h);
            }
            r.last_error = None;
            Ok(true)
        })
    };
    match send_rpc_batch(network, policy, send_batch).await {
        Ok((_, _, send_by_id)) => {
            let entry = send_by_id
                .get(&1)
                .ok_or_else(|| PoidhError::RpcDecode("Missing eth_sendRawTransaction reply.".into()))?;
            if let Some(err_obj) = entry.get("error") {
                let msg = decode_poidh_revert_message(err_obj);
                let low = msg.to_ascii_lowercase();
                if low.contains("already known") || low.contains("already imported") {
                    return Ok((mark_submitted(None)?, expected_tx_hash));
                }
                let _ = try_mutate_and_persist(data_dir, op_id, |r| {
                    if r.status != PoidhOpStatus::Dispatching {
                        return Ok(false);
                    }
                    r.status = PoidhOpStatus::FailedPreSend;
                    r.last_error = Some(msg.clone());
                    Ok(true)
                });
                return Err(PoidhError::TxRejected(format!("{reject_prefix}: {msg}")));
            }
            let tx_hash = entry
                .get("result")
                .and_then(Value::as_str)
                .filter(|h| is_tx_hash_hex(h))
                .map(str::to_string)
                .unwrap_or(expected_tx_hash);
            Ok((mark_submitted(Some(tx_hash.clone()))?, tx_hash))
        }
        Err(err) => {
            let _ = try_mutate_and_persist(data_dir, op_id, |r| {
                if !is_inflight(r.status) {
                    return Ok(false);
                }
                r.last_error = Some(err.to_string());
                Ok(true)
            });
            Err(err)
        }
    }
}

/// Transfers Base ETH from the sealed POIDH Work Wallet (`WalletKind::Poidh`) to the user's
/// Private Funds staging 0x address strictly over Tor (Step 1 of 2-step shielding).
/// Private key material stays strictly inside Rust memory and never crosses FFI.
/// Serializes dispatch and persists a `Dispatching` + `tx_hash` journal entry (`0600`)
/// BEFORE `eth_sendRawTransaction` so crashes/timeouts can reconcile without double-spending.
pub async fn shield_step1_transfer_base_eth_tor(
    data_dir: &Path,
    to_address: &str,
    amount_wei: &str,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhShieldTransferReceipt, PoidhError> {
    let clean_to = to_address.trim();
    if !is_valid_evm_address(clean_to) {
        return Err(PoidhError::InvalidAddress);
    }
    let wei = parse_decimal_u128(amount_wei, "Transfer amount")?;
    ensure_tx(wei > 0, "Transfer amount must be positive.")?;
    let require_tor = !policy.allow_loopback_rpc_for_test;
    let dec = evaluate_poidh_egress(policy.profile, policy.offline, require_tor, policy.tor_socks_proxy.as_deref());
    if !dec.allowed || (require_tor && !dec.use_tor) {
        return Err(PoidhError::Blocked(
            "Deposits into Private Funds require Tor active with All modes enabled.".into(),
        ));
    }

    let async_lock = POIDH_SHIELD_TX_LOCKS.get_or_init(data_dir, || tokio::sync::Mutex::new(()));
    let _tx_guard = async_lock.lock().await;
    let signer = load_poidh_signer(data_dir)?
        .ok_or_else(|| PoidhError::Wallet("Create a POIDH Work Wallet first.".into()))?;
    let payer = signer.payer_address().to_string();
    let batch = vec![
        rpc_req(1, "eth_chainId", json!([])),
        rpc_req(2, "eth_getBalance", json!([&payer, "latest"])),
        rpc_req(3, "eth_getTransactionCount", json!([&payer, "pending"])),
        rpc_req(4, "eth_getBlockByNumber", json!(["latest", false])),
        rpc_req(5, "eth_maxPriorityFeePerGas", json!([])),
    ];
    let (rpc_endpoint, verified_via_tor, by_id) = send_rpc_batch(PoidhNetwork::Base, policy, batch).await?;
    verify_rpc_chain_id(&by_id, PoidhNetwork::Base.chain_id())?;
    if !verified_via_tor && !policy.allow_loopback_rpc_for_test {
        return Err(PoidhError::Blocked("Private Funds transfer requires an active Tor route.".into()));
    }
    let (balance_wei, nonce) = rpc_bal_and_nonce(&by_id, 2, 3)?;
    let (_, prio_fee, max_fee) = parse_eip1559_fees(&by_id, 4, 5)?;
    let gas_limit = MIN_GAS_LIMIT;
    let est_fee = u128::from(gas_limit)
        .checked_mul(max_fee)
        .ok_or_else(|| PoidhError::RpcDecode("Estimated gas fee overflows u128.".into()))?;
    let total = wei
        .checked_add(est_fee)
        .ok_or_else(|| PoidhError::RpcDecode("Total required ETH overflows u128.".into()))?;
    if balance_wei < total {
        return Err(PoidhError::TxRejected(format!(
            "Insufficient Base ETH ({} available; need {} including gas).",
            format_wei_exact(&balance_wei.to_string()),
            format_wei_exact(&total.to_string()),
        )));
    }
    let (signed_hex, expected_hash) = sign_eip1559_and_hash(
        &signer,
        PoidhNetwork::Base.chain_id(),
        nonce,
        (prio_fee, max_fee, gas_limit),
        clean_to,
        wei,
        &[],
    )?;

    let now = Utc::now();
    let (wei_str, fee_str, op_id) = (wei.to_string(), est_fee.to_string(), Uuid::new_v4().to_string());
    let mut record = PoidhOpRecord {
        op_id: op_id.clone(),
        status: PoidhOpStatus::Dispatching,
        action_kind: "shieldStep1TransferBaseEth".into(),
        action_label: "Deposit Base ETH to Private Funds".into(),
        network: PoidhNetwork::Base,
        chain_id: PoidhNetwork::Base.chain_id(),
        contract_address: clean_to.to_string(),
        payer_address: payer.clone(),
        canonical_bounty_url: None,
        selector: "0x".into(),
        calldata_hex: "0x".into(),
        value_eth: format_wei_exact(&wei_str),
        value_wei: wei_str.clone(),
        nonce,
        gas_limit,
        max_priority_fee_per_gas_wei: prio_fee.to_string(),
        max_fee_per_gas_wei: max_fee.to_string(),
        estimated_max_fee_eth: format_wei_exact(&fee_str),
        estimated_max_fee_wei: fee_str,
        summary_lines: vec![format!(
            "Transfer {} Base ETH from {} to Private Funds staging address {} over Tor",
            format_wei_exact(&wei_str),
            payer,
            clean_to
        )],
        reviewed_intent_hash: String::new(),
        rpc_endpoint,
        verified_via_tor,
        created_at_utc: now.to_rfc3339(),
        expires_at_utc: (now + Duration::minutes(PREPARED_TTL_MINUTES)).to_rfc3339(),
        updated_at_utc: now.to_rfc3339(),
        tx_hash: Some(expected_hash.clone()),
        block_number: None,
        last_error: None,
        proposed_by: None,
        proposal_rationale: None,
        policy_epoch: None,
    };
    record.reviewed_intent_hash = compute_reviewed_intent_hash(&record)?;
    // Persist Dispatching + expected tx_hash atomically under lock BEFORE eth_sendRawTransaction.
    append_op_record(data_dir, record)?;
    let (_, tx_hash) = broadcast_signed_poidh_tx(
        data_dir,
        &op_id,
        PoidhNetwork::Base,
        policy,
        signed_hex,
        expected_hash,
        "Base transfer rejected by RPC",
    )
    .await?;
    Ok(PoidhShieldTransferReceipt {
        tx_hash,
        from_address: payer,
        to_address: clean_to.to_string(),
        amount_eth: format_wei_exact(&wei_str),
        amount_wei: wei_str,
        verified_via_tor,
    })
}

/// Signs and broadcasts a prepared POIDH v3 tx ONLY after human approval and exact JCS intent
/// hash verification. Persists `Dispatching` + `tx_hash` (`0600`) BEFORE `eth_sendRawTransaction`.
pub async fn execute_prepared_poidh_tx(
    req: &PoidhExecuteTxRequest<'_>,
) -> Result<PoidhOpRecord, PoidhError> {
    if !req.human_approved {
        return Err(PoidhError::Blocked("Explicit human approval is required before signing.".into()));
    }
    let _ = req.policy.enforce_egress("POIDH broadcast blocked by security policy.")?;
    let op = find_op_record(req.data_dir, req.op_id, "Prepared transaction record not found.")?;
    if op.status != PoidhOpStatus::Prepared {
        return Err(PoidhError::TxRejected(format!(
            "Transaction '{}' is already in '{:?}' state and cannot be signed again.",
            op.op_id, op.status
        )));
    }
    let expires_at = DateTime::parse_from_rfc3339(&op.expires_at_utc)
        .map_err(|_| PoidhError::Journal("Prepared transaction has invalid expiry.".into()))?
        .with_timezone(&Utc);
    ensure_tx(Utc::now() <= expires_at, "Prepared quote expired. Prepare a fresh quote.")?;
    verify_proposal_policy_epoch(req.data_dir, &op)?;
    let recomputed = compute_reviewed_intent_hash(&op)?;
    if !recomputed.eq_ignore_ascii_case(&op.reviewed_intent_hash)
        || !recomputed.eq_ignore_ascii_case(req.reviewed_intent_hash.trim())
    {
        return Err(PoidhError::IntentMismatch("Reviewed intent hash mismatch.".into()));
    }
    if op.chain_id != op.network.chain_id()
        || !op.contract_address.eq_ignore_ascii_case(op.network.v3_core_contract())
    {
        return Err(PoidhError::IntentMismatch("Unexpected chain or contract target.".into()));
    }
    let calldata = decode_hex_result(&op.calldata_hex)?;
    ensure_allowed_v3_calldata(&calldata, "Selector is not on the POIDH v3 allowlist.")?;
    let signer = load_poidh_signer(req.data_dir)?
        .ok_or_else(|| PoidhError::Wallet("POIDH Work Wallet is not available.".into()))?;
    if !signer.payer_address().eq_ignore_ascii_case(&op.payer_address) {
        return Err(PoidhError::IntentMismatch("POIDH wallet changed since preparation.".into()));
    }

    let (rpc_endpoint, verified_via_tor, chain_by_id) =
        send_rpc_batch(op.network, req.policy, vec![rpc_req(1, "eth_chainId", json!([]))]).await?;
    verify_rpc_chain_id(&chain_by_id, op.chain_id)?;
    let (signed_hex, expected_tx_hash) = sign_eip1559_and_hash(
        &signer,
        op.chain_id,
        op.nonce,
        (
            parse_decimal_u128(&op.max_priority_fee_per_gas_wei, "maxPriorityFeePerGas")?,
            parse_decimal_u128(&op.max_fee_per_gas_wei, "maxFeePerGas")?,
            op.gas_limit,
        ),
        &op.contract_address,
        parse_decimal_u128(&op.value_wei, "valueWei")?,
        &calldata,
    )?;

    try_mutate_and_persist(req.data_dir, req.op_id, |r| {
        ensure_tx(r.status == PoidhOpStatus::Prepared, "Transaction already claimed for dispatch.")?;
        verify_proposal_policy_epoch(req.data_dir, r)?;
        r.status = PoidhOpStatus::Dispatching;
        r.tx_hash = Some(expected_tx_hash.clone());
        r.rpc_endpoint = rpc_endpoint;
        r.verified_via_tor = verified_via_tor;
        r.last_error = None;
        Ok(true)
    })?;
    let (rec, _) = broadcast_signed_poidh_tx(
        req.data_dir,
        req.op_id,
        op.network,
        req.policy,
        signed_hex,
        expected_tx_hash,
        "Transaction rejected by RPC",
    )
    .await?;
    Ok(rec)
}

/// Strictly read-only receipt reconciliation for `Dispatching` or `Submitted` ops.
pub async fn reconcile_poidh_op(
    data_dir: &Path,
    op_id: &str,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhOpRecord, PoidhError> {
    let op = find_op_record(data_dir, op_id, "POIDH transaction record not found.")?;
    let Some(tx_hash) = is_inflight(op.status).then(|| op.tx_hash.clone()).flatten() else {
        return Ok(op);
    };
    let batch = vec![
        rpc_req(1, "eth_chainId", json!([])),
        rpc_req(2, "eth_getTransactionReceipt", json!([&tx_hash])),
        rpc_req(3, "eth_getTransactionByHash", json!([&tx_hash])),
    ];
    let (rpc_endpoint, verified_via_tor, by_id) = send_rpc_batch(op.network, policy, batch).await?;
    verify_rpc_chain_id(&by_id, op.chain_id)?;
    try_mutate_and_persist(data_dir, op_id, |r| {
        if !is_inflight(r.status) {
            return Ok(false);
        }
        r.rpc_endpoint = rpc_endpoint;
        r.verified_via_tor = verified_via_tor;
        if let Some(rcpt) = by_id.get(&2).and_then(|v| v.get("result")).filter(|v| v.is_object()) {
            r.block_number = rcpt
                .get("blockNumber")
                .and_then(Value::as_str)
                .and_then(|h| parse_rpc_quantity_u64(h, "blockNumber").ok());
            match classify_tx_receipt_status(rcpt) {
                Some(true) => {
                    r.status = PoidhOpStatus::Confirmed;
                    r.last_error = None;
                }
                Some(false) => {
                    r.status = PoidhOpStatus::Reverted;
                    r.last_error = Some("Transaction reverted on chain.".into());
                }
                None => {}
            }
        } else if by_id.get(&3).and_then(|v| v.get("result")).is_some_and(Value::is_object) {
            r.status = PoidhOpStatus::Submitted;
            r.last_error = None;
        } else {
            r.last_error = Some("Transaction not yet confirmed or indexed by RPC.".into());
        }
        Ok(true)
    })
}
