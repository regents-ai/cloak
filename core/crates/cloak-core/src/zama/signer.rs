//! Host-side EVM custody signer for `Private → Zama` (Sepolia v1 & audited networks).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use crate::approval_contract::{ApprovalBindingV3, ApprovalStage};
use crate::credentials::{SealedEvmWalletSpec, SealedWalletError, keccak_words, keccak256};
use crate::integration_kit::{
    TypedStore, addr_to_word, encode_hex_0x, u64_to_word, u128_to_word, word_to_u64,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::storage::{SecretStore, reject_symlink_path, with_file_lock};
use crate::taskmarket::{EvmSecp256k1Signer, PaymentSigner, encode_signed_eip1559_tx};
use crate::vault::{VaultEntry, VaultSigner};
use crate::zama::journal::{
    ZamaApprovalIntent, ZamaOperationKind, has_verified_valid_wrapper, load_zama_journal_read_only,
    validate_zama_action_preconditions, verify_zama_approval_for_execution,
};
use crate::zama::policy::{
    ZamaError, ZamaNetwork, evaluate_zama_egress, validate_evm_address,
    validate_positive_atomic_u128,
};
use crate::zama::registry::reviewed_zama_deployment;

const ERC20_APPROVE_SELECTOR: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];
const WRAP_SELECTOR: [u8; 4] = [0xbf, 0x37, 0x6c, 0x7a];
const CONFIDENTIAL_TRANSFER_SELECTOR: [u8; 4] = [0x2f, 0xb7, 0x4e, 0x62];
const UNWRAP_SELECTOR: [u8; 4] = [0x5b, 0xf4, 0xef, 0x06];
const FINALIZE_UNWRAP_SELECTOR: [u8; 4] = [0x5b, 0xb6, 0x7a, 0x05];
const SET_OPERATOR_SELECTOR: [u8; 4] = [0xd4, 0xfe, 0xbb, 0x96];
const ACL_DELEGATE_USER_DECRYPT_SELECTOR: [u8; 4] = [0x04, 0xf6, 0x1a, 0x95];
const ACL_REVOKE_USER_DECRYPT_SELECTOR: [u8; 4] = [0x66, 0x9e, 0x63, 0x16];
const MAX_CALLDATA_BYTES: usize = 128 * 1024;
const MIN_GAS_LIMIT: u64 = 21_000;
const MAX_GAS_LIMIT: u64 = 15_000_000;
const MAX_DECRYPT_DURATION_DAYS: u64 = 1;

pub const ZAMA_WALLET_DIR: &str = "zama";
pub const ZAMA_WALLET_KEY_FILE: &str = "zama/wallet-key.enc";
pub const ZAMA_WALLET_KEY_AAD: &[u8] = b"regents-cloak/zama-wallet-key/v1";
const MAX_ZAMA_SIGNER_BYTES: u64 = 4096;

/// Canonical relative path for a per-address sealed Zama Sepolia signer under `<data_dir>`.
pub fn zama_wallet_key_rel_path(address: &str) -> String {
    format!(
        "{ZAMA_WALLET_DIR}/wallet-{}.enc",
        address.to_ascii_lowercase()
    )
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaWalletMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet_address: Option<String>,
    #[serde(default)]
    pub is_watch_only: bool,
}

pub fn zama_meta_store(data_dir: &Path) -> TypedStore<ZamaWalletMeta> {
    TypedStore::new(data_dir.join("zama/wallet-meta.json"))
}

/// Result of scanning `<data_dir>/zama/` for `.cloakvault` backup export.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ZamaVaultExport {
    pub entries: Vec<VaultEntry<VaultSigner>>,
    pub unreadable_count: usize,
}

fn map_zama_wallet_err(e: SealedWalletError) -> ZamaError {
    match e {
        SealedWalletError::AlreadyExists | SealedWalletError::DifferentWalletExists => signing_err(
            "zama_signer_exists",
            "Zama Sepolia signer already exists; refusing to overwrite.",
        ),
        SealedWalletError::Corrupted(m) => signing_err(
            "zama_signer_corrupted",
            format!("Zama signer unreadable: {m}"),
        ),
        SealedWalletError::InvalidKey(m) => signing_err("signing_key_invalid", m),
        SealedWalletError::Storage(m) => {
            ZamaError::JournalIo(format!("Zama signer storage error: {m}"))
        }
    }
}

fn with_zama_signer_spec<'a, R>(
    store: &'a SecretStore,
    path: &'a Path,
    f: impl FnOnce(&SealedEvmWalletSpec<'a>) -> Result<R, SealedWalletError>,
) -> Result<R, ZamaError> {
    with_file_lock::<Result<R, ZamaError>, std::io::Error>(path, || {
        let spec = SealedEvmWalletSpec {
            seal_path: path,
            store,
            aad: ZAMA_WALLET_KEY_AAD,
            max_bytes: MAX_ZAMA_SIGNER_BYTES,
        };
        Ok(f(&spec).map_err(map_zama_wallet_err))
    })
    .map_err(|e| ZamaError::JournalIo(format!("Zama signer lock error: {e}")))?
}

/// Exports all active Zama Sepolia signers (`zama/wallet-0x*.enc` and legacy `zama/wallet-key.enc`)
/// deduplicated by address. Strictly side-effect free when absent; never exports relayer keys or metadata.
fn scan_zama_signers(data_dir: &Path) -> ZamaVaultExport {
    let mut out = ZamaVaultExport::default();
    let zama_dir = data_dir.join(ZAMA_WALLET_DIR);
    if reject_symlink_path(&zama_dir).is_err() {
        out.unreadable_count = 1;
        return out;
    }
    let read_dir = match fs::read_dir(&zama_dir) {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
        Err(_) => {
            out.unreadable_count = 1;
            return out;
        }
    };
    let mut candidates: Vec<(PathBuf, Option<String>)> = Vec::new();
    for dir_entry in read_dir {
        let Ok(de) = dir_entry else {
            out.unreadable_count += 1;
            continue;
        };
        let name = de.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str == "wallet-key.enc" {
            candidates.push((de.path(), None));
        } else if let Some(addr) = name_str
            .strip_prefix("wallet-")
            .and_then(|s| s.strip_suffix(".enc"))
        {
            if validate_evm_address(addr, "walletAddress").is_ok() {
                candidates.push((de.path(), Some(addr.to_owned())));
            } else {
                out.unreadable_count += 1;
            }
        }
    }
    candidates.sort_by(|a, b| {
        a.1.is_none()
            .cmp(&b.1.is_none())
            .then_with(|| a.0.cmp(&b.0))
    });
    let store = SecretStore::new(data_dir);
    let chain_id = ZamaNetwork::Sepolia.chain_id();
    let mut seen = HashSet::new();
    for (path, expected_addr) in candidates {
        let is_reg = reject_symlink_path(&path).is_ok()
            && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file());
        if !is_reg {
            out.unreadable_count += 1;
            continue;
        }
        match with_zama_signer_spec(&store, &path, |s| {
            s.export_vault_entry(VaultSigner::Zama, chain_id)
        }) {
            Ok(Some(entry))
                if expected_addr
                    .as_deref()
                    .is_none_or(|exp| entry.address.eq_ignore_ascii_case(exp)) =>
            {
                if seen.insert(entry.address.to_ascii_lowercase()) {
                    out.entries.push(entry);
                }
            }
            _ => out.unreadable_count += 1,
        }
    }
    out
}

/// Put the active signer first so a new profile selects the same account after restore.
pub fn export_zama_wallet_entries_in(data_dir: &Path) -> ZamaVaultExport {
    let mut out = scan_zama_signers(data_dir);
    match zama_meta_store(data_dir).load_read_only() {
        Ok(meta) if !meta.is_watch_only => {
            if let Some(active) = meta.wallet_address {
                if let Some(i) = out
                    .entries
                    .iter()
                    .position(|k| k.address.eq_ignore_ascii_case(&active))
                {
                    out.entries[..=i].rotate_right(1);
                } else {
                    out.unreadable_count += 1;
                }
            }
        }
        Err(_) => out.unreadable_count += 1,
        _ => {}
    }
    out
}

// Each recovered signer lives at its own address. Only initialize selection on
// a fresh profile or when retrying a partial import of the same set.
pub(crate) fn plan_zama_restore<'a>(
    data_dir: &Path,
    meta: &ZamaWalletMeta,
    entries: &[&'a VaultEntry<VaultSigner>],
) -> Result<(Vec<&'a VaultEntry<VaultSigner>>, bool), ZamaError> {
    let local = scan_zama_signers(data_dir);
    if local.unreadable_count > 0 {
        return Err(signing_err("zama_signer_corrupted", "Could not open an existing Zama wallet."));
    }
    let mut missing = entries.to_vec();
    missing.retain(|k| !local.entries.iter().any(|e| e.address.eq_ignore_ascii_case(&k.address)));
    let includes = |address: &str| entries.iter().any(|k| k.address.eq_ignore_ascii_case(address));
    let same_set = local.entries.iter().all(|k| includes(&k.address));
    Ok((missing, same_set && !meta.is_watch_only && meta.wallet_address.is_none()))
}

// Restore the ordered set under the same lock as the desktop account picker.
// An interrupted restore can be retried, without changing an existing selection.
pub(crate) fn restore_zama_signers(
    data_dir: &Path,
    entries: &[&VaultEntry<VaultSigner>],
) -> Result<usize, ZamaError> {
    let Some(first) = entries.first() else {
        return Ok(0);
    };
    let io_err = |e: std::io::Error| ZamaError::JournalIo(e.to_string());
    let (_, added) = zama_meta_store(data_dir).mutate_typed(
        |meta| {
            let (missing, select) = plan_zama_restore(data_dir, meta, entries)?;
            let store = SecretStore::new(data_dir);
            let mut count = 0;
            for entry in missing {
                let path = data_dir.join(zama_wallet_key_rel_path(&entry.address));
                if with_zama_signer_spec(&store, &path, |s| {
                    s.restore_if_absent(&entry.private_key_hex)
                })? {
                    count += 1;
                }
            }
            if select {
                meta.wallet_address = Some(first.address.clone());
            }
            Ok((select, count))
        },
        io_err,
        io_err,
    )?;
    Ok(added)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaPreparedTxSpec {
    pub chain_id: u64,
    pub to: String,
    pub data: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct ZamaPreparedTxBundleBinding {
    pub prepared_txs: Vec<ZamaPreparedTxSpec>,
    pub tx_index: usize,
    pub expected_burnt_amount_handle: Option<String>,
}

/// Computes the deterministic host-side SHA-256 digest committing the exact ordered prepared
/// transaction bundle `(chainId, to, data, value)` into `ApprovalBindingV3`.
pub fn compute_zama_prepared_tx_bundle_digest(
    txs: &[ZamaPreparedTxSpec],
) -> Result<String, ZamaError> {
    if txs.is_empty() {
        return Err(signing_err(
            "empty_prepared_txs",
            "Prepared transaction bundle must contain at least one transaction.",
        ));
    }
    let mut normalized = Vec::with_capacity(txs.len());
    for tx in txs {
        let to = validate_evm_address(&tx.to, "to")?.to_ascii_lowercase();
        let data = decode_prefixed_hex(&tx.data, "data", MAX_CALLDATA_BYTES)?;
        let value = parse_u128_decimal(&tx.value, "value")?;
        normalized.push(json!({
            "chainId": tx.chain_id,
            "data": encode_hex_0x(&data),
            "to": to,
            "value": value.to_string(),
        }));
    }
    sha256_prefixed_jcs(&normalized).map_err(|e| signing_err("jcs_error", e.to_string()))
}

#[derive(Debug, Clone, Copy)]
pub struct ZamaSigningPosture<'a> {
    pub profile: SecurityProfile,
    pub offline_enforced: bool,
    pub prefer_tor: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub has_user_relayer_api_key: bool,
}

#[derive(Debug, Clone)]
pub struct ZamaSignEip1559Request {
    pub binding: ApprovalBindingV3,
    pub intent: ZamaApprovalIntent,
    pub source_proposal_id: Option<String>,
    pub private_key_hex: Zeroizing<String>,
    pub to: String,
    pub data_hex: String,
    pub value_wei: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub max_priority_fee_per_gas_wei: String,
    pub max_fee_per_gas_wei: String,
    pub prior_step_max_fee_wei: String,
    pub allowed_approve_token: Option<String>,
    pub actual_cost_micro_usd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaSignedTxOutcome {
    pub signed_raw_tx_hex: String,
    pub tx_hash: String,
    pub signer_address: String,
    pub max_possible_fee_wei: String,
    pub approval_binding_digest: String,
}

#[derive(Debug, Clone)]
pub struct ZamaUserDecryptSignRequest {
    pub network: ZamaNetwork,
    pub private_key_hex: Zeroizing<String>,
    pub verifying_contract: String,
    pub public_key_hex: String,
    pub contract_addresses: Vec<String>,
    pub start_timestamp: u64,
    pub duration_days: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaSignedTypedDataOutcome {
    pub signature: String,
    pub digest: String,
    pub signer_address: String,
}

fn signing_err(code: &'static str, message: impl Into<String>) -> ZamaError {
    ZamaError::ApprovalRevalidationFailed { code: code.into(), message: message.into() }
}
fn ensure_sign(cond: bool, code: &'static str, msg: impl Into<String>) -> Result<(), ZamaError> {
    if cond { Ok(()) } else { Err(signing_err(code, msg)) }
}

fn decode_prefixed_hex(raw: &str, field: &str, max_bytes: usize) -> Result<Vec<u8>, ZamaError> {
    let t = raw.trim();
    let body = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
        .ok_or_else(|| signing_err("invalid_hex", format!("{field} must be 0x-prefixed hex")))?;
    ensure_sign(
        !body.is_empty() && body.len().is_multiple_of(2),
        "invalid_hex",
        format!("{field} must be non-empty even-length hex"),
    )?;
    ensure_sign(body.len() / 2 <= max_bytes, "hex_too_large", format!("{field} exceeds {max_bytes} bytes"))?;
    hex::decode(body).map_err(|e| signing_err("invalid_hex", format!("invalid hex in {field}: {e}")))
}

fn parse_u128_decimal(raw: &str, field: &str) -> Result<u128, ZamaError> {
    raw.trim().parse::<u128>().map_err(|_| signing_err("invalid_fee", format!("{field} must be an unsigned integer")))
}

fn addr_word_32(addr: &str) -> Result<[u8; 32], ZamaError> {
    addr_to_word(addr, true).map_err(|_| ZamaError::InvalidAddress { field: "address" })
}

fn encode_sel(sel: [u8; 4], words: &[[u8; 32]]) -> String {
    let mut out = Vec::with_capacity(4 + words.len() * 32);
    out.extend_from_slice(&sel);
    for w in words { out.extend_from_slice(w); }
    encode_hex_0x(&out)
}

pub fn encode_zama_acl_delegate_calldata(delegate: &str, wrapper: &str, expiration_unix: u64) -> Result<String, ZamaError> {
    Ok(encode_sel(
        ACL_DELEGATE_USER_DECRYPT_SELECTOR,
        &[addr_word_32(delegate)?, addr_word_32(wrapper)?, u64_to_word(expiration_unix)],
    ))
}

pub fn encode_zama_acl_revoke_calldata(delegate: &str, wrapper: &str) -> Result<String, ZamaError> {
    Ok(encode_sel(ACL_REVOKE_USER_DECRYPT_SELECTOR, &[addr_word_32(delegate)?, addr_word_32(wrapper)?]))
}

pub fn encode_zama_set_operator_calldata(operator: &str, valid_until_u48: u64) -> Result<String, ZamaError> {
    ensure_sign(
        valid_until_u48 <= 0xffff_ffff_ffff,
        "invalid_operator_expiry",
        "ERC-7984 setOperator validUntil must fit in uint48.",
    )?;
    Ok(encode_sel(SET_OPERATOR_SELECTOR, &[addr_word_32(operator)?, u64_to_word(valid_until_u48)]))
}

pub fn encode_exact_erc20_approve_calldata(spender: &str, amount_atomic: u128) -> Result<String, ZamaError> {
    Ok(encode_sel(ERC20_APPROVE_SELECTOR, &[addr_word_32(spender)?, u128_to_word(amount_atomic)]))
}

fn verify_exact_erc20_approve_calldata(calldata: &[u8], expected_spender: &str, expected_amount: u128) -> Result<(), ZamaError> {
    ensure_sign(calldata.len() == 68 && calldata[..4] == ERC20_APPROVE_SELECTOR,
        "invalid_approve_calldata", "Step-1 token approval calldata must be exact 68-byte ERC-20 approve(address,uint256).")?;
    ensure_sign(calldata[4..36] == addr_word_32(expected_spender)?,
        "approve_spender_mismatch", "ERC-20 approve spender does not match the verified Zama wrapper.")?;
    ensure_sign(calldata[36..68] == u128_to_word(expected_amount),
        "approve_amount_mismatch", "ERC-20 approve amount must match the exact reviewed amount (unlimited approvals refused).")
}

fn verify_acl_delegation_calldata(
    kind: ZamaOperationKind,
    calldata: &[u8],
    delegate: &str,
    wrapper: &str,
    now_unix: u64,
) -> Result<(), ZamaError> {
    ensure_sign(!delegate.eq_ignore_ascii_case(wrapper),
        "delegate_cannot_be_contract", "Delegated viewer address cannot equal the confidential token wrapper contract.")?;
    let (dw, ww) = (addr_word_32(delegate)?, addr_word_32(wrapper)?);
    let (want_len, want_sel, bad_msg, arg_msg) = match kind {
        ZamaOperationKind::GrantDecryption => (
            100, ACL_DELEGATE_USER_DECRYPT_SELECTOR,
            "GrantDecryption calldata must be 100-byte ACL delegateForUserDecryption(address,address,uint64).",
            "ACL delegation arguments do not match the reviewed viewer and wrapper.",
        ),
        ZamaOperationKind::RevokeDecryption => (
            68, ACL_REVOKE_USER_DECRYPT_SELECTOR,
            "RevokeDecryption calldata must be 68-byte ACL revokeDelegationForUserDecryption(address,address).",
            "ACL revocation arguments do not match the reviewed viewer and wrapper.",
        ),
        _ => return Ok(()),
    };
    ensure_sign(calldata.len() == want_len && calldata[..4] == want_sel, "invalid_acl_calldata", bad_msg)?;
    ensure_sign(calldata[4..36] == dw && calldata[36..68] == ww, "acl_args_mismatch", arg_msg)?;
    if kind == ZamaOperationKind::GrantDecryption {
        let exp = word_to_u64(&calldata[68..100])
            .map_err(|_| signing_err("invalid_acl_expiry", "ACL expirationDate must fit in uint64."))?;
        ensure_sign(
            exp > now_unix,
            "expiration_in_the_past",
            "ACL delegated decryption expirationDate must be strictly in the future.",
        )?;
    }
    Ok(())
}

fn verify_set_operator_calldata(kind: ZamaOperationKind, calldata: &[u8], operator: &str, now_unix: u64) -> Result<(), ZamaError> {
    ensure_sign(calldata.len() == 68 && calldata[..4] == SET_OPERATOR_SELECTOR,
        "invalid_operator_calldata", "Operator calldata must be 68-byte ERC-7984 setOperator(address,uint48).")?;
    ensure_sign(calldata[4..36] == addr_word_32(operator)? && calldata[36..62] == [0u8; 26],
        "operator_args_mismatch", "ERC-7984 setOperator arguments do not match the reviewed spender or uint48 expiry.")?;
    let until = word_to_u64(&calldata[36..68]).map_err(|_| signing_err("operator_args_mismatch", "invalid uint48 expiry"))?;
    ensure_sign(!(kind == ZamaOperationKind::RevokeOperator && until != 0),
        "revoke_operator_nonzero_expiry", "RevokeOperator must set validUntil == 0.")?;
    ensure_sign(!(kind == ZamaOperationKind::SetOperator && until <= now_unix),
        "operator_expiry_in_past", "SetOperator validUntil must be strictly in the future.")
}

fn verify_dynamic_bytes_tail(
    calldata: &[u8],
    offset_word_start: usize,
    expected_offset: u64,
) -> Result<(), ZamaError> {
    let head_end = offset_word_start + 32;
    if calldata.len() < head_end + 32 || !(calldata.len() - 4).is_multiple_of(32) {
        return Err(signing_err(
            "invalid_abi_dynamic_bytes",
            "Dynamic bytes ABI payload is truncated or misaligned.",
        ));
    }
    ensure_sign(
        calldata[offset_word_start..head_end] == u64_to_word(expected_offset),
        "invalid_abi_offset",
        "Dynamic bytes ABI offset does not match canonical head layout.",
    )?;
    let len_word = &calldata[head_end..head_end + 32];
    let raw_len_u64 = word_to_u64(len_word).map_err(|_| {
        signing_err("invalid_abi_length", "Dynamic bytes ABI length overflows bounds.")
    })?;
    let raw_len = usize::try_from(raw_len_u64).map_err(|_| {
        signing_err("invalid_abi_length", "Dynamic bytes ABI length overflows bounds.")
    })?;
    ensure_sign(
        raw_len <= calldata.len().saturating_sub(head_end + 32),
        "invalid_abi_length",
        "Dynamic bytes ABI length overflows calldata.",
    )?;
    let padded_len = raw_len.div_ceil(32) * 32;
    ensure_sign(
        head_end + 32 + padded_len == calldata.len(),
        "invalid_abi_length",
        "Dynamic bytes ABI length does not match calldata byte length.",
    )?;
    ensure_sign(
        calldata[head_end + 32 + raw_len..].iter().all(|&b| b == 0),
        "invalid_abi_padding",
        "Dynamic bytes ABI tail contains non-zero padding bytes.",
    )
}

fn verify_wrap_calldata(
    calldata: &[u8],
    expected_recipient: &str,
    expected_amount: u128,
) -> Result<(), ZamaError> {
    ensure_sign(
        calldata.len() == 68 && calldata[..4] == WRAP_SELECTOR,
        "invalid_wrap_calldata",
        "MakeConfidential step-2 calldata must be 68-byte wrap(address,uint256).",
    )?;
    ensure_sign(
        calldata[4..36] == addr_word_32(expected_recipient)?,
        "wrap_recipient_mismatch",
        "wrap(address,uint256) recipient does not match the reviewed recipient.",
    )?;
    ensure_sign(
        calldata[36..68] == u128_to_word(expected_amount),
        "wrap_amount_mismatch",
        "wrap(address,uint256) amount does not match the reviewed amount.",
    )
}

fn verify_confidential_transfer_calldata(
    calldata: &[u8],
    expected_recipient: &str,
) -> Result<(), ZamaError> {
    ensure_sign(
        calldata.len() >= 132 && calldata[..4] == CONFIDENTIAL_TRANSFER_SELECTOR,
        "invalid_transfer_calldata",
        "ConfidentialTransfer calldata must invoke confidentialTransfer(address,bytes32,bytes).",
    )?;
    ensure_sign(
        calldata[4..36] == addr_word_32(expected_recipient)?,
        "transfer_recipient_mismatch",
        "confidentialTransfer recipient does not match the reviewed recipient.",
    )?;
    ensure_sign(
        calldata[36..68].iter().any(|&b| b != 0),
        "empty_ciphertext_handle",
        "confidentialTransfer ciphertext handle cannot be all-zero.",
    )?;
    verify_dynamic_bytes_tail(calldata, 68, 96)
}

fn verify_unwrap_calldata(
    calldata: &[u8],
    expected_from: &str,
    expected_recipient: &str,
) -> Result<(), ZamaError> {
    ensure_sign(
        calldata.len() >= 164 && calldata[..4] == UNWRAP_SELECTOR,
        "invalid_unwrap_calldata",
        "ConvertToPublic step-1 calldata must invoke unwrap(address,address,bytes32,bytes).",
    )?;
    ensure_sign(
        calldata[4..36] == addr_word_32(expected_from)?,
        "unwrap_sender_mismatch",
        "unwrap 'from' address must match the Cloak signing account.",
    )?;
    ensure_sign(
        calldata[36..68] == addr_word_32(expected_recipient)?,
        "unwrap_recipient_mismatch",
        "unwrap recipient does not match the reviewed recipient.",
    )?;
    ensure_sign(
        calldata[68..100].iter().any(|&b| b != 0),
        "empty_ciphertext_handle",
        "unwrap ciphertext handle cannot be all-zero.",
    )?;
    verify_dynamic_bytes_tail(calldata, 100, 128)
}

fn verify_finalize_unwrap_calldata(
    calldata: &[u8],
    expected_handle: Option<&str>,
    expected_amount: u128,
) -> Result<(), ZamaError> {
    ensure_sign(
        calldata.len() >= 132 && calldata[..4] == FINALIZE_UNWRAP_SELECTOR,
        "invalid_finalize_calldata",
        "FinalPublish calldata must invoke finalizeUnwrap(bytes32,uint64,bytes).",
    )?;
    ensure_sign(
        calldata[4..36].iter().any(|&b| b != 0),
        "empty_burnt_handle",
        "finalizeUnwrap burntAmountHandle cannot be all-zero.",
    )?;
    if let Some(raw_h) = expected_handle {
        let expected_bytes = decode_prefixed_hex(raw_h, "expectedBurntAmountHandle", 32)?;
        ensure_sign(
            expected_bytes.len() == 32 && calldata[4..36] == expected_bytes[..],
            "finalize_handle_mismatch",
            "finalizeUnwrap burntAmountHandle does not match the recorded unwrap operation.",
        )?;
    }
    ensure_sign(
        calldata[36..68] == u128_to_word(expected_amount),
        "finalize_amount_mismatch",
        "finalizeUnwrap cleartextAmount does not match the reviewed amount.",
    )?;
    verify_dynamic_bytes_tail(calldata, 68, 96)
}

fn sign_zama_eip1559_tx_inner(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    req: ZamaSignEip1559Request,
    bundle: Option<&ZamaPreparedTxBundleBinding>,
    now: DateTime<Utc>,
) -> Result<ZamaSignedTxOutcome, ZamaError> {
    let live_policy = validate_zama_action_preconditions(
        data_dir,
        posture,
        &req.intent,
        req.source_proposal_id.as_deref(),
        now,
    )?;
    verify_zama_approval_for_execution(
        &req.binding,
        &req.intent,
        &live_policy,
        req.actual_cost_micro_usd,
        now,
    )?;

    let to = validate_evm_address(&req.to, "to")?;
    let calldata = decode_prefixed_hex(&req.data_hex, "dataHex", MAX_CALLDATA_BYTES)?;
    ensure_sign(
        calldata.len() >= 4,
        "invalid_calldata",
        "Zama contract transaction must include a 4-byte function selector.",
    )?;
    let value_wei = parse_u128_decimal(&req.value_wei, "valueWei")?;
    ensure_sign(
        value_wei == 0,
        "nonzero_eth_value_refused",
        "Zama confidential token transactions must have valueWei == 0.",
    )?;

    if let Some(b) = bundle {
        // Bind the signed transaction byte-for-byte to the reviewed `preparedTxDigest` bundle.
        let computed_bundle_digest = compute_zama_prepared_tx_bundle_digest(&b.prepared_txs)?;
        ensure_sign(
            computed_bundle_digest.eq_ignore_ascii_case(&req.intent.prepared_tx_digest),
            "prepared_tx_digest_mismatch",
            "Prepared transaction bundle does not match the approved preparedTxDigest.",
        )?;
        let expected_step = b.prepared_txs.get(b.tx_index).ok_or_else(|| {
            signing_err(
                "tx_index_out_of_bounds",
                "txIndex is outside the reviewed prepared transaction bundle.",
            )
        })?;
        let expected_step_to = validate_evm_address(&expected_step.to, "preparedTx.to")?;
        let expected_step_data =
            decode_prefixed_hex(&expected_step.data, "preparedTx.data", MAX_CALLDATA_BYTES)?;
        let expected_step_value = parse_u128_decimal(&expected_step.value, "preparedTx.value")?;
        ensure_sign(
            expected_step.chain_id == req.intent.network.chain_id()
                && expected_step_to.eq_ignore_ascii_case(&to)
                && expected_step_data == calldata
                && expected_step_value == value_wei,
            "tx_payload_mismatch",
            "Transaction to/data/value/chainId does not match the approved prepared transaction step.",
        )?;
    }

    ensure_sign(
        (MIN_GAS_LIMIT..=MAX_GAS_LIMIT).contains(&req.gas_limit),
        "invalid_gas_limit",
        format!("gasLimit must be within {MIN_GAS_LIMIT}..={MAX_GAS_LIMIT}"),
    )?;
    let max_priority = parse_u128_decimal(&req.max_priority_fee_per_gas_wei, "maxPriorityFeePerGasWei")?;
    let max_fee_per_gas = parse_u128_decimal(&req.max_fee_per_gas_wei, "maxFeePerGasWei")?;
    ensure_sign(
        max_fee_per_gas > 0 && max_priority <= max_fee_per_gas,
        "invalid_fee_bounds",
        "maxFeePerGasWei must be > 0 and >= maxPriorityFeePerGasWei.",
    )?;
    let approved_cap = validate_positive_atomic_u128(&req.intent.max_fee_wei, "maxFeeWei")?;
    let prior_fee = parse_u128_decimal(&req.prior_step_max_fee_wei, "priorStepMaxFeeWei")?;
    let max_possible_fee = u128::from(req.gas_limit)
        .checked_mul(max_fee_per_gas)
        .ok_or_else(|| signing_err("fee_overflow", "gasLimit * maxFeePerGasWei overflowed"))?;
    let cumulative_fee = prior_fee
        .checked_add(max_possible_fee)
        .ok_or_else(|| signing_err("fee_overflow", "cumulative multi-tx gas fee overflowed"))?;
    ensure_sign(
        cumulative_fee <= approved_cap,
        "tx_fee_exceeds_approval_cap",
        format!("Combined maximum transaction fee ({cumulative_fee} wei) exceeds approved ceiling ({approved_cap} wei)."),
    )?;

    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;

    let now_unix = now.timestamp().max(0) as u64;
    let expected_handle = bundle.and_then(|b| b.expected_burnt_amount_handle.as_deref());
    if matches!(req.intent.kind, ZamaOperationKind::GrantDecryption | ZamaOperationKind::RevokeDecryption) {
        let acl = reviewed_zama_deployment(req.intent.network).acl_contract_address
            .ok_or_else(|| signing_err("acl_contract_unavailable", "No reviewed Zama ACL contract is configured for this network."))?;
        ensure_sign(
            to.eq_ignore_ascii_case(&acl),
            "tx_target_mismatch",
            "Delegated decryption transaction target must match the reviewed Zama ACL contract.",
        )?;
        verify_acl_delegation_calldata(
            req.intent.kind,
            &calldata,
            &req.intent.recipient_or_target,
            &req.intent.wrapper_address,
            now_unix,
        )?;
    } else if !to.eq_ignore_ascii_case(&req.intent.wrapper_address) {
        let allowed_token = req.allowed_approve_token.as_deref()
            .filter(|_| req.intent.kind == ZamaOperationKind::MakeConfidential)
            .map(|t| validate_evm_address(t, "allowedApproveToken")).transpose()?;
        if allowed_token.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(&to)) {
            let amount = validate_positive_atomic_u128(&req.intent.plaintext_amount_atomic, "plaintextAmountAtomic")?;
            verify_exact_erc20_approve_calldata(&calldata, &req.intent.wrapper_address, amount)?;
        } else {
            return Err(signing_err(
                "tx_target_mismatch",
                "Transaction target does not match the verified Zama wrapper contract.",
            ));
        }
    } else {
        match req.intent.kind {
            ZamaOperationKind::MakeConfidential => {
                let amount = validate_positive_atomic_u128(
                    &req.intent.plaintext_amount_atomic,
                    "plaintextAmountAtomic",
                )?;
                verify_wrap_calldata(&calldata, &req.intent.recipient_or_target, amount)?;
            }
            ZamaOperationKind::ConfidentialTransfer => {
                verify_confidential_transfer_calldata(&calldata, &req.intent.recipient_or_target)?;
            }
            ZamaOperationKind::ConvertToPublic => {
                if req.intent.stage == ApprovalStage::FinalPublish {
                    let amount = validate_positive_atomic_u128(
                        &req.intent.plaintext_amount_atomic,
                        "plaintextAmountAtomic",
                    )?;
                    verify_finalize_unwrap_calldata(&calldata, expected_handle, amount)?;
                } else {
                    verify_unwrap_calldata(
                        &calldata,
                        signer.payer_address(),
                        &req.intent.recipient_or_target,
                    )?;
                }
            }
            ZamaOperationKind::SetOperator | ZamaOperationKind::RevokeOperator => {
                verify_set_operator_calldata(
                    req.intent.kind,
                    &calldata,
                    &req.intent.recipient_or_target,
                    now_unix,
                )?;
            }
            ZamaOperationKind::GrantDecryption | ZamaOperationKind::RevokeDecryption => {
                return Err(signing_err(
                    "tx_target_mismatch",
                    "ACL delegation transactions must target the reviewed ACL contract.",
                ));
            }
        }
    }

    let self_grant = req.intent.kind == ZamaOperationKind::GrantDecryption
        && signer.payer_address().eq_ignore_ascii_case(&req.intent.recipient_or_target);
    ensure_sign(
        !self_grant,
        "sender_cannot_be_delegate",
        "You cannot delegate user decryption to your own signing address.",
    )?;
    let signed_bytes = encode_signed_eip1559_tx(
        &signer,
        req.intent.network.chain_id(),
        req.nonce,
        max_priority,
        max_fee_per_gas,
        req.gas_limit,
        &to,
        value_wei,
        &calldata,
    ).map_err(|e| signing_err("eip1559_sign_failed", e.to_string()))?;
    let binding_digest = req.binding.canonical_sha256().map_err(|e| signing_err("jcs_error", e.to_string()))?;
    Ok(ZamaSignedTxOutcome {
        tx_hash: encode_hex_0x(&keccak256(&signed_bytes)),
        signed_raw_tx_hex: encode_hex_0x(&signed_bytes),
        signer_address: signer.payer_address().into(),
        max_possible_fee_wei: max_possible_fee.to_string(),
        approval_binding_digest: binding_digest,
    })
}

/// Signs a Zama EIP-1559 (Type-2) transaction inside Cloak's host custody boundary with exact
/// per-operation 4-byte selector and ABI-decoded parameter validation.
pub fn sign_zama_eip1559_tx(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    req: ZamaSignEip1559Request,
    now: DateTime<Utc>,
) -> Result<ZamaSignedTxOutcome, ZamaError> {
    sign_zama_eip1559_tx_inner(data_dir, posture, req, None, now)
}

/// Signs a Zama EIP-1559 (Type-2) transaction additionally bound byte-for-byte to a host-computed
/// canonical `preparedTxDigest` transaction bundle and optional unwrap handle.
pub fn sign_zama_eip1559_tx_bundled(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    req: ZamaSignEip1559Request,
    bundle: &ZamaPreparedTxBundleBinding,
    now: DateTime<Utc>,
) -> Result<ZamaSignedTxOutcome, ZamaError> {
    sign_zama_eip1559_tx_inner(data_dir, posture, req, Some(bundle), now)
}

/// Computes the canonical Zama Protocol EIP-712 digest for `UserDecryptRequestVerification`.
pub fn compute_zama_user_decrypt_eip712_digest(
    chain_id: u64,
    verifying_contract: &str,
    public_key_bytes: &[u8],
    contract_addresses: &[String],
    start_timestamp: u64,
    duration_days: u64,
) -> Result<[u8; 32], ZamaError> {
    ensure_sign((32..=1024).contains(&public_key_bytes.len()), "invalid_decrypt_public_key", "publicKey must be 32..=1024 bytes")?;
    ensure_sign(!contract_addresses.is_empty() && contract_addresses.len() <= 16,
        "invalid_contract_addresses", "contractAddresses must contain 1..=16 verified EVM addresses")?;
    ensure_sign(start_timestamp > 0 && duration_days > 0 && duration_days <= MAX_DECRYPT_DURATION_DAYS,
        "invalid_decrypt_window", format!("durationDays must be 1..={MAX_DECRYPT_DURATION_DAYS} and startTimestamp > 0"))?;
    let domain_sep = keccak_words(&[
        keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
        keccak256(b"Decryption"), keccak256(b"1"), u64_to_word(chain_id), addr_word_32(verifying_contract)?,
    ]);
    let addr_words: Vec<[u8; 32]> = contract_addresses.iter().map(|a| addr_word_32(a)).collect::<Result<_, _>>()?;
    let struct_hash = keccak_words(&[
        keccak256(
            b"UserDecryptRequestVerification(bytes publicKey,address[] contractAddresses,uint256 startTimestamp,uint256 durationDays)",
        ),
        keccak256(public_key_bytes), keccak_words(&addr_words), u64_to_word(start_timestamp), u64_to_word(duration_days),
    ]);
    let mut preimage = [0u8; 66];
    preimage[..2].copy_from_slice(&[0x19, 0x01]);
    preimage[2..34].copy_from_slice(&domain_sep);
    preimage[34..66].copy_from_slice(&struct_hash);
    Ok(keccak256(&preimage))
}

fn sign_zama_user_decrypt_eip712_inner(
    journal_binding: Option<(&Path, &str)>,
    posture: ZamaSigningPosture<'_>,
    req: ZamaUserDecryptSignRequest,
) -> Result<ZamaSignedTypedDataOutcome, ZamaError> {
    let egress = evaluate_zama_egress(
        posture.profile,
        posture.offline_enforced,
        posture.prefer_tor,
        posture.tor_socks_proxy,
        req.network,
        posture.has_user_relayer_api_key,
    );
    if !egress.allowed {
        return Err(ZamaError::ApprovalRevalidationFailed {
            code: egress.code,
            message: egress
                .reason
                .unwrap_or_else(|| "Zama decryption signing blocked by live security posture.".into()),
        });
    }
    let expected_verifying = reviewed_zama_deployment(req.network)
        .decryption_verifying_contract
        .ok_or_else(|| {
            signing_err(
                "decryption_contract_unavailable",
                "No reviewed Zama Decryption verifyingContract is configured for this network.",
            )
        })?;
    let verifying = validate_evm_address(&req.verifying_contract, "verifyingContract")?;
    ensure_sign(
        verifying.eq_ignore_ascii_case(&expected_verifying),
        "verifying_contract_mismatch",
        "EIP-712 verifyingContract must match the reviewed Zama Decryption contract.",
    )?;
    ensure_sign(
        req.contract_addresses.len() == 1,
        "decrypt_scope_mismatch",
        "EIP-712 contractAddresses must contain only the single authorized wrapper.",
    )?;
    let target_wrapper = validate_evm_address(&req.contract_addresses[0], "contractAddresses[0]")?;
    if let Some((data_dir, authorized_wrapper_raw)) = journal_binding {
        let authorized_wrapper = validate_evm_address(authorized_wrapper_raw, "authorizedWrapper")?;
        ensure_sign(
            target_wrapper.eq_ignore_ascii_case(&authorized_wrapper),
            "decrypt_scope_mismatch",
            "EIP-712 contractAddresses must contain only the single authorized wrapper.",
        )?;
        let journal = load_zama_journal_read_only(data_dir)?;
        ensure_sign(
            has_verified_valid_wrapper(&journal, req.network, &authorized_wrapper),
            "wrapper_not_verified",
            "Authorized decryption wrapper is not VerifiedValid in ZamaJournal.",
        )?;
    }
    ensure_sign(
        req.duration_days == 1,
        "decrypt_duration_exceeded",
        "Balance reveal decryption sessions are strictly limited to durationDays == 1.",
    )?;
    let pk_bytes = decode_prefixed_hex(&req.public_key_hex, "publicKeyHex", 1024)?;
    let digest = compute_zama_user_decrypt_eip712_digest(
        req.network.chain_id(),
        &verifying,
        &pk_bytes,
        &req.contract_addresses,
        req.start_timestamp,
        req.duration_days,
    )?;
    let mut pk = req.private_key_hex;
    let signer = EvmSecp256k1Signer::from_private_key_hex(std::mem::take(&mut *pk))
        .map_err(|e| signing_err("signing_key_invalid", e.to_string()))?;
    let sig65 = signer
        .sign_digest_raw_65(&digest)
        .map_err(|e| signing_err("eip712_sign_failed", e.to_string()))?;
    Ok(ZamaSignedTypedDataOutcome {
        signature: encode_hex_0x(&sig65),
        digest: encode_hex_0x(&digest),
        signer_address: signer.payer_address().into(),
    })
}

/// Signs a Zama EIP-712 `UserDecryptRequestVerification` session request on the host,
/// pinning the exact reviewed `DECRYPTION` verifying contract, single-wrapper scope,
/// and a strict `durationDays == 1` ceiling.
pub fn sign_zama_user_decrypt_eip712(
    posture: ZamaSigningPosture<'_>,
    req: ZamaUserDecryptSignRequest,
) -> Result<ZamaSignedTypedDataOutcome, ZamaError> {
    sign_zama_user_decrypt_eip712_inner(None, posture, req)
}

/// Signs a Zama EIP-712 `UserDecryptRequestVerification` session request on the host,
/// additionally binding a single Touch-ID-authorized `VerifiedValid` wrapper in `ZamaJournal`.
pub fn sign_zama_user_decrypt_eip712_verified(
    data_dir: &Path,
    posture: ZamaSigningPosture<'_>,
    authorized_wrapper: &str,
    req: ZamaUserDecryptSignRequest,
) -> Result<ZamaSignedTypedDataOutcome, ZamaError> {
    sign_zama_user_decrypt_eip712_inner(Some((data_dir, authorized_wrapper)), posture, req)
}
