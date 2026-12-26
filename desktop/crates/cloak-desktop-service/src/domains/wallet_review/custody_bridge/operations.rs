//! Custody bridge domain operations: hardware scanning, Privacy Pools, RAILGUN,
//! ERC-20 allowances, Safe/DeFi, Tor ENS resolution, seed/vault backups, Tacit, and
//! multi-rail runtime status probing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::credentials::{CredentialError, EncryptedCredentialStore, keccak256};
use cloak_core::hardware_policy::{
    HardwareTransport, HardwareVendor, evaluate_hardware_policy, hardware_challenge_message,
    hardware_derivation_path,
};
use cloak_core::sidecar_integrity::locate_bundled_manifest;
use cloak_core::starfish::StarfishArchiveReport;
use cloak_core::starfish_journal::{self, StarfishJournalError, StarfishJournalView};
use cloak_core::starfish_live::StarfishLiveSnapshot;
use cloak_core::storage::{
    SecretStore, make_owner_only_dir, reject_symlink_path, write_owner_only_atomically,
};
use cloak_core::vault::{VaultError, WalletRecoveryVault, is_valid_evm_address};
use cloak_core::zama::{has_verified_valid_wrapper, load_zama_journal_read_only};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use wallet_clear_sign_core::{
    U256, eip55_checksum, format_exact_decimal, parse_checked_decimal, parse_eip55_or_hex_address,
};

use super::dispatch::{
    decode_railgun_snapshot, has_verified_seal_backup, is_pinned_sidecar_present,
    railgun_token_meta, summarize_wallet_snapshot,
};
use super::sidecar::{ServiceCustodySlot, custody_slot_for_service};
use super::tor_bridge::probe_private_funds_tor_socks;
use super::types::decode_wallet_view;
use super::{
    AllRailsRuntimeStatus, AllocatedEphemeralRecipient, BROADCAST_RPC_TIMEOUT, CustodyBridgeError,
    CustodySidecarKind, CustomAllowanceTarget, DEFAULT_RPC_TIMEOUT, DEFAULT_ZCASH_TESTNET_ENDPOINT,
    EnsResolutionResult, EphemeralVaultStatus, HardwareScanReport, LeanPcsStatusSummary,
    LiveAllowanceEntry, LiveDefiPlanRequest, LiveDefiPlanResult, LiveDefiState, LiveHardwareDevice,
    LiveSafeState, OpenedWalletSession, OpenedZcashSession, PREWARM_RPC_TIMEOUT, PoolStatsSnapshot,
    PreparedPrivacyPoolsPlan, PreparedRailgunQuote, PrivacyPoolsReadiness, PrivateQuotePreview,
    PrivateQuoteRequest, RailConnectionState, RailRuntimeStatus, RailgunArtifactStatus,
    RailgunWalletSnapshot, SeedCreateResult, SeedImportResult, SweepSimulation,
    USB_SCAN_UNAVAILABLE, VaultBackupResult, VaultRestoreResult, ZCASH_DB_KEY_AAD,
    ZcashCreateResult, ZcashRestoreResult, ZeroizingText, blocked, encode_0x_bytes,
    is_blocked_zcash_address, j_bool, j_nonempty, j_str, j_str_or, j_str_vec,
    require_nonzero_evm_addr, require_tor_routed, wipe_json_strings, wipe_string, worker_err,
};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, PrivateClearSignPlan, PrivateClearSignRequest, PrivateFundsRailId,
};
use crate::service::DesktopService;

// ============================================================================
// Pure Local ENS & BIP-39 / Network Helpers
// ============================================================================

/// Validates an ENS name locally and computes canonical EIP-137 `namehash` without network I/O.
pub fn validate_ens_name_and_hash(name: &str) -> Result<(String, String), String> {
    let normalized = name.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 253 {
        return Err("ENS name is empty or exceeds 253 characters.".into());
    }
    let labels: Vec<&str> = normalized.split('.').collect();
    if labels.len() < 2 {
        return Err("Enter a full ENS name (for example, vitalik.eth).".into());
    }
    let mut node = [0u8; 32];
    for label in labels.iter().rev() {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("ENS label contains invalid characters or hyphen placement.".into());
        }
        let mut combined = [0u8; 64];
        combined[..32].copy_from_slice(&node);
        combined[32..].copy_from_slice(&keccak256(label.as_bytes()));
        node = keccak256(&combined);
    }
    Ok((normalized, encode_0x_bytes(&node)))
}

fn default_https_rpc_for_chain(chain_id: u64) -> Result<&'static str, ServiceError> {
    match chain_id {
        1 => Ok("https://ethereum-rpc.publicnode.com"),
        8_453 => Ok("https://base-rpc.publicnode.com"),
        42_161 => Ok("https://arbitrum-one-rpc.publicnode.com"),
        137 => Ok("https://polygon-bor-rpc.publicnode.com"),
        11_155_111 => Ok("https://ethereum-sepolia-rpc.publicnode.com"),
        _ => Err(blocked(format!(
            "Unsupported EVM chain ID {chain_id} for custody sidecar RPC."
        ))),
    }
}

fn validate_seed_words(raw: &str, expected_words: usize) -> Result<String, ServiceError> {
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.len() != expected_words {
        return Err(blocked(format!(
            "Expected exactly {expected_words} lowercase recovery words (got {}).",
            words.len()
        )));
    }
    let mut normalized = String::with_capacity(words.len() * 7);
    for (idx, w) in words.iter().enumerate() {
        let lower = w.to_ascii_lowercase();
        if lower.len() < 3 || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
            wipe_string(&mut normalized);
            return Err(blocked(
                "Recovery phrase must contain valid ASCII BIP-39 words.",
            ));
        }
        if idx > 0 {
            normalized.push(' ');
        }
        normalized.push_str(&lower);
    }
    Ok(normalized)
}

// Matches the worker’s database name under CLOAK_ZCASH_DATA_DIR.
const ZCASH_DATABASE: &str = "zcash/wallet-testnet.sqlite";
const CLOAKVAULT_COVERS: &str =
    "Covers independent Cloud, Work, Colony, Arkhai, SEAL gas, and Zama keys only.";

fn plural_word(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// Read-only shared phrase root scope summary (never opens credentials or signing keys).
fn shared_root_scope_note(data_dir: &Path) -> String {
    const SEPARATE: &str = "Shared phrase roots need a separate .cloakseed backup in \
        Cloud → Wallets → Recovery; shielded recovery words stay separate.";
    if !cloak_core::shared_wallet::has_routing_state(data_dir) {
        return SEPARATE.to_owned();
    }
    let Ok(view) = cloak_core::shared_wallet::public_snapshot(data_dir) else {
        return "Couldn’t check shared phrase roots — back up any shared wallets separately \
            as .cloakseed in Cloud → Wallets → Recovery; shielded recovery words stay separate."
            .to_owned();
    };
    let mut roots: BTreeMap<Uuid, (usize, Option<u32>)> = BTreeMap::new();
    for account in &view.accounts {
        let Some(wallet_id) = account.wallet_id else {
            continue;
        };
        let entry = roots
            .entry(wallet_id)
            .or_insert((0, account.backed_up_count));
        entry.0 += 1;
        if account.index == 0 {
            entry.1 = account.backed_up_count;
        }
    }
    let total = roots.len();
    if total == 0 {
        return SEPARATE.to_owned();
    }
    let need_backup = roots
        .values()
        .filter(|&&(count, covered)| covered.is_none_or(|n| (n as usize) < count))
        .count();
    let root_word = plural_word(total, "shared phrase root", "shared phrase roots");
    let verb = plural_word(total, "is", "are");
    let detail = if need_backup == 0 {
        if total == 1 {
            "back it up separately as .cloakseed in Cloud → Wallets → Recovery".to_owned()
        } else {
            "back up each separately as .cloakseed in Cloud → Wallets → Recovery".to_owned()
        }
    } else if total == 1 {
        "it needs a current .cloakseed backup in Cloud → Wallets → Recovery".to_owned()
    } else {
        format!(
            "{need_backup} of {total} {} a current .cloakseed backup in Cloud → Wallets → Recovery",
            plural_word(need_backup, "needs", "need")
        )
    };
    format!(
        "{total} {root_word} in this profile {verb} not included — {detail}; \
         shielded recovery words stay separate."
    )
}
fn zcash_wallet_exists(data_dir: &Path) -> bool {
    crate::domains::wallet_review::is_regular_non_symlink(&data_dir.join(ZCASH_DATABASE))
}

fn load_or_create_zcash_db_key_hex(data_dir: &Path) -> Result<String, ServiceError> {
    crate::domains::wallet_review::load_or_create_sealed_32b_hex(
        data_dir,
        &data_dir.join(ZCASH_DATABASE),
        "zcash/db.key.sealed",
        ZCASH_DB_KEY_AAD,
        "Zcash DB key",
    )
}

// ============================================================================
// DesktopService Custody Bridge Operations
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHwDevice {
    device_id: Option<String>,
    vendor: Option<String>,
    model: Option<String>,
    transport: Option<String>,
    firmware_version: Option<String>,
    app_version: Option<String>,
    #[serde(default)]
    version_allowed: bool,
    block_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAllowanceItem {
    #[serde(default)]
    token: String,
    #[serde(default)]
    spender: String,
    token_symbol: Option<String>,
    token_decimals: Option<u64>,
    spender_label: Option<String>,
    allowance_raw: Option<String>,
    #[serde(default)]
    is_unlimited: bool,
    allowance_formatted: Option<String>,
}

impl DesktopService {
    /// Queries `cloak-wallet`'s `hardwareDevices` RPC off the UI thread and evaluates every
    /// discovered device against `cloak_core::hardware_policy` (USB-only, EOL Nano S blocked).
    pub fn scan_hardware_devices(
        &self,
        account_index: u32,
    ) -> Result<HardwareScanReport, ServiceError> {
        let mut report = HardwareScanReport {
            sidecar_staged: false,
            usb_only: true,
            bluetooth_blocked: true,
            challenge_message: hardware_challenge_message(account_index),
            derivation_path: hardware_derivation_path(account_index),
            devices: Vec::new(),
            status_message: String::new(),
        };
        let val = match self.wallet_rpc(
            "hardwareDevices",
            json!({ "accountIndex": account_index }),
            false,
        ) {
            Ok(val) => val,
            Err(CustodyBridgeError::NotStaged { detail, .. }) => {
                report.status_message = format!("Custody sidecar not staged — {detail}");
                return Ok(report);
            }
            Err(err) => return Err(err.into()),
        };
        let raw_list: Vec<RawHwDevice> = val
            .get("devices")
            .and_then(|d| serde_json::from_value(d.clone()).ok())
            .unwrap_or_default();
        report.sidecar_staged = true;
        report.usb_only = j_bool(&val, "usbOnly").unwrap_or(true);
        report.bluetooth_blocked = j_bool(&val, "bluetoothBlocked").unwrap_or(true);
        if let Some(m) = j_str(&val, "challengeMessage") {
            report.challenge_message = m.to_owned();
        }
        if let Some(p) = j_str(&val, "derivationPath") {
            report.derivation_path = p.to_owned();
        }
        report.devices = raw_list
            .into_iter()
            .map(|item| {
                let vendor = item.vendor.unwrap_or_else(|| "unknown".into());
                let model = item.model.unwrap_or_else(|| "unknown".into());
                let transport = item.transport.unwrap_or_else(|| "unknown".into());
                let fw = item.firmware_version.unwrap_or_else(|| "unverified".into());
                let host_policy = HardwareVendor::from_str_strict(&vendor)
                    .ok_or_else(|| format!("Unsupported hardware vendor '{vendor}'."))
                    .and_then(|v| {
                        let norm = model.trim().to_ascii_lowercase().replace(['-', ' '], "_");
                        let canon = match (v, norm.as_str()) {
                            (HardwareVendor::Trezor, "one") => "trezor_one",
                            (HardwareVendor::Trezor, "model_t" | "t") => "trezor_model_t",
                            (HardwareVendor::Trezor, "safe_3") => "trezor_safe_3",
                            (HardwareVendor::Trezor, "safe_5") => "trezor_safe_5",
                            (_, other) => other,
                        };
                        evaluate_hardware_policy(
                            v,
                            canon,
                            HardwareTransport::parse_loose(&transport),
                            Some(&fw),
                            item.app_version.as_deref(),
                        )
                        .map_err(|e| e.to_string())
                    });
                let (version_allowed, block_reason) = match host_policy {
                    Ok(()) if item.version_allowed => (true, None),
                    Ok(()) => (
                        false,
                        item.block_reason
                            .or_else(|| Some("Device blocked by sidecar policy.".into())),
                    ),
                    Err(reason) => (false, item.block_reason.or(Some(reason))),
                };
                LiveHardwareDevice {
                    device_id: item.device_id.unwrap_or_else(|| "usb-device".into()),
                    vendor,
                    model,
                    transport,
                    firmware_version: fw,
                    app_version: item.app_version,
                    version_allowed,
                    block_reason,
                }
            })
            .collect();
        report.status_message = if report.devices.is_empty() {
            USB_SCAN_UNAVAILABLE
                .unwrap_or("No USB test devices found.")
                .into()
        } else {
            let ok_cnt = report.devices.iter().filter(|d| d.version_allowed).count();
            format!(
                "Detected {} USB device(s) ({ok_cnt} verified allowed).",
                report.devices.len()
            )
        };
        Ok(report)
    }

    pub fn prepare_privacy_pool(
        &self,
        mut req: PrivateClearSignRequest,
        session: Uuid,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        let invalid = || blocked("Wallet or quote details changed. Prepare a fresh review.");
        let kind = match req.operation_kind.as_str() {
            "ppv2.deposit" => "deposit",
            "ppv2.relayed_withdraw" => "relayed_withdraw",
            "ppv2.private_transfer" => "private_transfer",
            "ppv2.ragequit" | "ppv2.ragequit_public_exit" => "ragequit_public_exit",
            _ => return Err(invalid()),
        };
        let (amount, asset) = req.amount_display.split_once(' ').ok_or_else(invalid)?;
        let is_ragequit = kind == "ragequit_public_exit";
        let recipient = matches!(kind, "relayed_withdraw" | "private_transfer")
            .then_some(req.target_address.as_str());
        let (reply, wallet) = self.wallet_preview_op(
            "privacyPoolsPrepare",
            Some(req.chain_id),
            Some(session),
            json!({
                "kind": kind,
                "assetSymbol": asset,
                "amountDecimal": amount,
                "recipient": recipient,
            }),
        )?;
        let mut pool: PreparedPrivacyPoolsPlan = decode_wallet_view(&reply)?;
        let asset_decimals = if asset.eq_ignore_ascii_case("ETH") {
            18
        } else {
            6
        };
        let amount_ok = if is_ragequit {
            parse_checked_decimal(&pool.amount_decimal, asset_decimals).is_ok_and(|u| !u.is_zero())
        } else {
            pool.amount_decimal == amount
        };
        if wallet.public_address.is_none()
            || req.rail != PrivateFundsRailId::PrivacyPoolsV2
            || pool.chain_id != req.chain_id
            || pool.kind != kind
            || pool.asset_symbol != asset
            || req.token_symbol.as_deref() != Some(asset)
            || !amount_ok
            || pool.recipient.as_deref() != recipient
            || pool.op_id.trim().is_empty()
            || pool.plan_sha256.len() != 64
            || !pool.plan_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || pool.requires_ragequit_ack != is_ragequit
            || pool.expires_at_unix <= Utc::now().timestamp()
        {
            return Err(invalid());
        }
        if is_ragequit {
            req.amount_display = format!("{} {}", pool.amount_decimal, pool.asset_symbol);
        }
        req.target_address.clone_from(&pool.processor_address);
        if let Some(summary) = &pool.privacy_impact_summary {
            req.disclosure_note.clone_from(summary);
        }
        let extra = pool
            .requires_ragequit_ack
            .then_some(("ragequit_public_exit", "I understand this exit is public."));
        let (mut plan, binding) = self.bind_prepared_plan(&req, &pool, wallet, session, extra)?;
        pool.binding = Some(binding);
        plan.prepared_pool = Some(Box::new(pool));
        Ok(plan)
    }

    pub fn prewarm_privacy_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<PrivacyPoolsReadiness, ServiceError> {
        let (state, _) = self.wallet_preview_op_timeout(
            "privacyPoolsPrewarm",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        if state["perTxTorIsolated"] == false {
            return Err(worker_err(
                "Refused Privacy Pools prewarm response reporting non-Tor routing.",
            ));
        }
        PrivacyPoolsReadiness::from_state(&state, chain_id)
    }

    pub fn allocate_ephemeral_recipient(
        &self,
        chain_id: u64,
        purpose: &str,
        destination_label: &str,
    ) -> Result<AllocatedEphemeralRecipient, ServiceError> {
        let (reply, wallet) = self.wallet_preview_op(
            "allocateEphemeralRecipient",
            Some(chain_id),
            None,
            json!({
                "purpose": purpose,
                "destinationLabel": destination_label,
                "chainId": chain_id,
            }),
        )?;
        let out: AllocatedEphemeralRecipient = decode_wallet_view(&reply)?;
        if !wallet.is_separate_address(&out.address) {
            return Err(worker_err(
                "Refused ephemeral recipient matching the opened main EOA.",
            ));
        }
        Ok(out)
    }

    pub fn lean_pcs_status(
        &self,
        profile: Option<&str>,
    ) -> Result<LeanPcsStatusSummary, ServiceError> {
        let req = json!({ "profile": profile });
        match self.wallet_rpc("leanPcsStatus", req, false) {
            Ok(val) => {
                let experimental = j_bool(&val, "experimentalEnabled").unwrap_or(false);
                let hiding_mode = j_str_or(&val, "hidingMode", "NonZkPrototypeGf192");
                let is_zk = j_bool(&val, "isZeroKnowledge").unwrap_or(false);
                let gates = j_str_vec(&val, "unsatisfiedProductionGates");
                let note = if !experimental {
                    "Experimental leanPCS feature is compiled out of this production sidecar."
                        .to_owned()
                } else if !is_zk {
                    format!(
                        "Dev prototype active ({hiding_mode}; non-ZK synthetic lab only; \
                         {} production gate(s) open).",
                        gates.len()
                    )
                } else {
                    format!("Experimental leanPCS profile ready ({hiding_mode}).")
                };
                Ok(LeanPcsStatusSummary {
                    experimental_enabled: experimental,
                    profile_id: j_str_or(&val, "profileId", "daisugi-devnet-0"),
                    dialect: j_str_or(&val, "dialect", "eip8288-draft"),
                    hiding_mode,
                    is_zero_knowledge: is_zk,
                    interoperating_execution_clients: val
                        .get("interoperatingExecutionClients")
                        .and_then(Value::as_u64)
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or(0),
                    unsatisfied_production_gates: gates,
                    note,
                })
            }
            Err(CustodyBridgeError::SidecarRejected { message, .. }) => Ok(LeanPcsStatusSummary {
                experimental_enabled: false,
                profile_id: "hegota-devnet-0".into(),
                dialect: "compiled-out".into(),
                hiding_mode: "disabled".into(),
                is_zero_knowledge: false,
                interoperating_execution_clients: 0,
                unsatisfied_production_gates: vec![
                    "lean-pcs-experimental feature disabled in production build".into(),
                ],
                note: message,
            }),
            Err(err) => Err(err.into()),
        }
    }

    pub fn sync_railgun_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<RailgunWalletSnapshot, ServiceError> {
        let (snap_val, _) = self.wallet_preview_op_timeout(
            "sync",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        let notes_val = self
            .wallet_preview_op("notesAndUtxos", Some(chain_id), Some(session), json!({}))
            .map(|(v, _)| v)
            .unwrap_or_else(|_| json!({}));
        Ok(decode_railgun_snapshot(chain_id, &snap_val, &notes_val))
    }

    pub fn prewarm_railgun_artifacts(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<RailgunArtifactStatus, ServiceError> {
        let (val, _) = self.wallet_preview_op_timeout(
            "prewarm",
            Some(chain_id),
            Some(session),
            json!({}),
            PREWARM_RPC_TIMEOUT,
        )?;
        decode_wallet_view(&val)
    }

    pub fn prepare_railgun_op(
        &self,
        mut req: PrivateClearSignRequest,
        session: Uuid,
    ) -> Result<PrivateClearSignPlan, ServiceError> {
        let invalid =
            || blocked("Wallet or RAILGUN quote details changed. Prepare a fresh review.");
        let (amount_dec, asset) = req.amount_display.split_once(' ').ok_or_else(invalid)?;
        let (token_addr, decimals) = railgun_token_meta(req.chain_id, asset)
            .ok_or_else(|| blocked("Choose USDC or ETH on a supported RAILGUN network."))?;
        let atomic =
            parse_checked_decimal(amount_dec, decimals).map_err(|e| blocked(e.to_string()))?;
        if atomic.is_zero() {
            return Err(blocked("Amount must be greater than zero."));
        }
        let amount_atomic = atomic.to_dec_string();
        let (action_kind, action_json, recipient_opt) = match req.operation_kind.as_str() {
            "railgun.deposit" => {
                let tok = if asset.eq_ignore_ascii_case("ETH") {
                    Value::Null
                } else {
                    json!(token_addr)
                };
                (
                    "deposit",
                    json!({ "kind": "deposit", "token": tok, "amount": amount_atomic }),
                    None,
                )
            }
            "railgun.send" => {
                let to = req.target_address.trim().to_owned();
                if !to.starts_with("0zk") || to.len() < 60 {
                    return Err(blocked("Enter a valid RAILGUN 0zk recipient address."));
                }
                (
                    "send",
                    json!({
                        "kind": "send",
                        "token": token_addr,
                        "amount": amount_atomic,
                        "to": to,
                    }),
                    Some(to),
                )
            }
            "railgun.withdraw" => {
                let to = require_nonzero_evm_addr(&req.target_address, "target EVM address")?;
                (
                    "withdraw",
                    json!({
                        "kind": "withdraw",
                        "token": token_addr,
                        "amount": amount_atomic,
                        "to": to,
                    }),
                    Some(to),
                )
            }
            _ => return Err(invalid()),
        };
        let (reply, wallet) = self.wallet_preview_op(
            "quote",
            Some(req.chain_id),
            Some(session),
            json!({
                "action": action_json,
                "broadcast": { "mode": "self_eoa" },
            }),
        )?;
        let protocol_fee = j_nonempty(&reply, "protocolFee")
            .ok_or_else(invalid)?
            .to_owned();
        let arrives = j_nonempty(&reply, "arrives")
            .ok_or_else(invalid)?
            .to_owned();
        let network_fee = j_nonempty(&reply, "networkFee")
            .ok_or_else(invalid)?
            .to_owned();
        let broadcast_mode = j_str_or(&reply, "broadcastMode", "self_eoa");
        if action_kind == "deposit" {
            req.target_address = wallet
                .public_address
                .clone()
                .ok_or_else(|| blocked("Open an EVM wallet with a public address first."))?;
        }
        let mut rg = PreparedRailgunQuote {
            chain_id: req.chain_id,
            action_kind: action_kind.into(),
            token_symbol: asset.to_owned(),
            amount_decimal: amount_dec.to_owned(),
            recipient: recipient_opt,
            protocol_fee_atomic: protocol_fee,
            arrives_atomic: arrives,
            network_fee_wei: network_fee,
            broadcast_mode,
            expires_at_unix: Utc::now().timestamp() + 180,
            quote_json: reply,
            binding: None,
        };
        let (mut plan, binding) = self.bind_prepared_plan(&req, &rg, wallet, session, None)?;
        rg.binding = Some(binding);
        plan.prepared_railgun = Some(Box::new(rg));
        Ok(plan)
    }

    pub fn privacy_pool_readiness(
        &self,
        chain: u64,
        session: Uuid,
        op_id: Option<&str>,
    ) -> Result<PrivacyPoolsReadiness, ServiceError> {
        let op = if op_id.is_some() {
            "privacyPoolsReconcile"
        } else {
            "privacyPoolsState"
        };
        let (state, _) =
            self.wallet_preview_op(op, Some(chain), Some(session), json!({ "opId": op_id }))?;
        if op_id.is_some() && state["perTxTorIsolated"] != true {
            return Err(blocked("Refresh the wallet connection."));
        }
        PrivacyPoolsReadiness::from_state(&state, chain)
    }

    pub fn sync_privacy_pool(
        &self,
        chain_id: u64,
        session: Uuid,
    ) -> Result<(PoolStatsSnapshot, PrivacyPoolsReadiness), ServiceError> {
        let (state, _) =
            self.wallet_preview_op("privacyPoolsSync", Some(chain_id), Some(session), json!({}))?;
        let stats: PoolStatsSnapshot = decode_wallet_view(&state["poolStats"])?;
        if state["supportedOnChain"] != true
            || state["perTxTorIsolated"] != true
            || state["syncedBlock"] != stats.as_of_block
            || stats.as_of_block == 0
            || stats.chain_id != chain_id
            || stats.protocol != "privacy_pools_v2"
        {
            return Err(worker_err(
                "Couldn’t verify the selected pool over Tor. Sync again.",
            ));
        }
        Ok((stats, PrivacyPoolsReadiness::from_state(&state, chain_id)?))
    }

    pub fn private_ai_fund_quote(
        &self,
        request: PrivateQuoteRequest,
    ) -> Result<PrivateQuotePreview, ServiceError> {
        let target = match (
            request.destination_chain_id,
            request.destination_token_symbol,
        ) {
            (1, "ETH") => "zkapiEth",
            (8453, "USDC") => "veniceBaseUsdc",
            (4217, "USDC.e") => "boundlessTempoUsdce",
            _ => return Err(blocked("Choose a supported AI provider.")),
        };
        let (reply, wallet) = self.wallet_preview_op(
            "privateAiFundQuote",
            Some(request.source_chain_id),
            None,
            json!({
                "target": target,
                "sourceChainId": request.source_chain_id,
                "sourceTokenSymbol": request.source_token_symbol,
                "sourceAmountDecimal": request.source_amount_decimal,
                "maxSlippageBps": request.max_slippage_bps,
                "requireIsolatedTorCircuit": true,
                "destinationDepositAddress": request.recipient_address,
            }),
        )?;
        if reply["target"] != target
            || reply["destinationDepositAddress"] != json!(request.recipient_address)
            || reply["sourceAmountDecimal"] != request.source_amount_decimal
            || !reply["estimatedAiCreditsUsd"].is_string()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        let preview = request.preview(reply)?;
        let addr = preview
            .fresh_ephemeral_address
            .as_deref()
            .unwrap_or_default();
        if !wallet.is_separate_address(addr)
            || request
                .recipient_address
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(addr))
        {
            return Err(worker_err(
                "Couldn’t verify the one-time address. Request a new quote.",
            ));
        }
        Ok(preview)
    }

    pub fn private_swap_quote(
        &self,
        request: PrivateQuoteRequest,
    ) -> Result<PrivateQuotePreview, ServiceError> {
        let (reply, _) = self.wallet_preview_op(
            "privateSwapQuote",
            Some(request.source_chain_id),
            None,
            json!({
                "sourceChainId": request.source_chain_id,
                "destinationChainId": request.destination_chain_id,
                "sellTokenSymbol": request.source_token_symbol,
                "buyTokenSymbol": request.destination_token_symbol,
                "sellAmountDecimal": request.source_amount_decimal,
                "maxSlippageBps": request.max_slippage_bps,
                "recipientAddress": request.recipient_address,
            }),
        )?;
        if reply["sellAmountDecimal"] != request.source_amount_decimal
            || reply["recipientAddress"] != json!(request.recipient_address)
            || reply["slippageBps"] != request.max_slippage_bps
            || !reply["expectedBuyAmountDecimal"].is_string()
            || !reply["freshEphemeralAddress"].is_null()
        {
            return Err(ServiceError::PlanDigestMismatch);
        }
        request.preview(reply)
    }

    pub fn ephemeral_vaults(&self) -> Result<Vec<EphemeralVaultStatus>, ServiceError> {
        let (reply, wallet) = self.wallet_preview_op("ephemeralVaults", None, None, json!({}))?;
        let mut vaults: Vec<EphemeralVaultStatus> = decode_wallet_view(&reply["vaults"])?;
        let (mut indices, mut addresses) = (BTreeSet::new(), BTreeSet::new());
        for v in &mut vaults {
            if !indices.insert(v.address_index)
                || !addresses.insert(v.ephemeral_address.trim().to_ascii_lowercase())
                || !wallet.is_separate_address(&v.ephemeral_address)
                || v.polled_chain_id.is_some_and(|id| id != wallet.chain_id)
            {
                return Err(worker_err(
                    "Couldn’t verify the wallet’s one-time addresses. Refresh vaults.",
                ));
            }
            if v.polled_chain_id.is_none() || v.balance_read_failed {
                continue;
            }
            parse_checked_decimal(&v.live_usdc_decimal, 6)?;
            parse_checked_decimal(&v.live_eth_decimal, 18)?;
            if let Some(weth) = &v.live_weth_decimal {
                parse_checked_decimal(weth, 18)?;
            }
            if v.can_sweep_on_active_network == Some(true) && v.sweep_blocked_reason.is_none() {
                v.sweep_request_id = Some(wallet.sweep_id(v));
            }
        }
        Ok(vaults)
    }

    /// Balance preview only. The wallet has no dry-run fee RPC. Never submit a sweep.
    pub fn simulate_owner_pool_sweep(
        &self,
        address_index: u32,
        request_id: Uuid,
    ) -> Result<SweepSimulation, ServiceError> {
        if request_id.is_nil() {
            return Err(blocked("Refresh vaults to start a preview."));
        }
        let vault = self
            .ephemeral_vaults()?
            .into_iter()
            .find(|v| v.address_index == address_index && v.sweep_request_id == Some(request_id))
            .ok_or_else(|| {
                blocked("Vault or balance changed. Refresh vaults before previewing.")
            })?;
        let chain = vault
            .polled_chain_id
            .ok_or(ServiceError::PlanDigestMismatch)?;
        let (reply, wallet) = self.wallet_preview_op("poolStats", Some(chain), None, json!({}))?;
        let stats: PoolStatsSnapshot = decode_wallet_view(&reply)?;
        let (protocol, pool) = if chain == 8453 {
            ("privacy_pools_v2", "Privacy Pools v2")
        } else {
            ("railgun", "RAILGUN")
        };
        if wallet.sweep_id(&vault) != request_id
            || stats.chain_id != chain
            || stats.protocol != protocol
            || stats.as_of_block == 0
            || stats.is_stale()
        {
            return Err(worker_err(
                "Pool data unavailable. Refresh the wallet and try again.",
            ));
        }
        let (symbol, amount_decimal) =
            if !parse_checked_decimal(&vault.live_usdc_decimal, 6)?.is_zero() {
                ("USDC", vault.live_usdc_decimal)
            } else if let Some(weth) = vault.live_weth_decimal.filter(|_| chain != 8453)
                && !parse_checked_decimal(&weth, 18)?.is_zero()
            {
                ("WETH", weth)
            } else {
                let reserve = if matches!(chain, 8453 | 42161 | 137) {
                    "0.0002"
                } else {
                    "0.003"
                };
                let amount = parse_checked_decimal(&vault.live_eth_decimal, 18)?
                    .checked_sub(parse_checked_decimal(reserve, 18)?)
                    .filter(|n| !n.is_zero())
                    .ok_or_else(|| blocked("No ETH remains after the gas reserve."))?;
                ("ETH", format_exact_decimal(amount, 18, true))
            };
        Ok(SweepSimulation {
            address_index,
            pool,
            amount_decimal,
            symbol,
        })
    }

    /// Checks the wallet's default USDC spenders over Private Funds Tor.
    pub fn scan_token_allowances(
        &self,
        owner: Option<&str>,
    ) -> Result<Vec<LiveAllowanceEntry>, ServiceError> {
        self.scan_token_allowances_with_targets(owner, &[])
    }

    /// Checks ERC-20 token approvals over Private Funds Tor, supporting both the default USDC
    /// spender set (when `targets` is empty) and arbitrary custom `(token, spender)` pairs.
    pub fn scan_token_allowances_with_targets(
        &self,
        owner: Option<&str>,
        targets: &[CustomAllowanceTarget],
    ) -> Result<Vec<LiveAllowanceEntry>, ServiceError> {
        let owner = owner.map(str::trim).filter(|s| !s.is_empty());
        let mut req = json!({ "securityProfile": self.custody_posture().profile_wire });
        if let Some(addr) = owner {
            let checked = parse_eip55_or_hex_address(addr).map_err(|e| blocked(e.to_string()))?;
            req["owner"] = json!(eip55_checksum(&checked));
        }
        if !targets.is_empty() {
            let mut encoded_targets = Vec::with_capacity(targets.len());
            for t in targets {
                let tok = parse_eip55_or_hex_address(&t.token)
                    .map_err(|e| blocked(format!("Token address: {e}")))?;
                let sp = parse_eip55_or_hex_address(&t.spender)
                    .map_err(|e| blocked(format!("Spender address: {e}")))?;
                if tok == [0u8; 20] || sp == [0u8; 20] {
                    return Err(blocked(
                        "Custom allowance scan requires non-zero token and spender addresses.",
                    ));
                }
                encoded_targets.push(json!({
                    "token": eip55_checksum(&tok),
                    "spender": eip55_checksum(&sp),
                    "tokenSymbol": t.token_symbol.as_deref().unwrap_or("ERC20"),
                    "tokenDecimals": t.token_decimals.unwrap_or(18),
                    "spenderLabel": t.spender_label.as_deref().unwrap_or("Custom Spender"),
                }));
            }
            req["targets"] = Value::Array(encoded_targets);
        }
        let val = self.wallet_rpc("allowanceScan", req, true)?;
        let chain_id = val
            .get("chainId")
            .and_then(Value::as_u64)
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                worker_err("Allowance scan response omitted a valid numeric chainId.")
            })?;
        if chain_id != 31_337 && j_bool(&val, "routedViaTor") != Some(true) {
            return Err(worker_err(
                "Refused allowance scan response that was not routed over Private Funds Tor.",
            ));
        }
        if targets.is_empty() && !matches!(chain_id, 1 | 137 | 8_453 | 42_161 | 11_155_111) {
            return Err(blocked(format!(
                "Default USDC scans are unavailable on chain {chain_id}. Add a custom token + spender pair to scan on this chain."
            )));
        }
        let wallet = j_str(&val, "owner").unwrap_or_default();
        if !is_valid_evm_address(wallet) || owner.is_some_and(|a| !wallet.eq_ignore_ascii_case(a)) {
            return Err(worker_err("Allowance scan returned an unexpected wallet."));
        }
        let raw_items: Vec<RawAllowanceItem> = val
            .get("allowances")
            .filter(|v| v.is_array())
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| worker_err("Allowance scan returned no results list."))?;
        raw_items
            .into_iter()
            .map(|item| {
                if !is_valid_evm_address(&item.token) || !is_valid_evm_address(&item.spender) {
                    return Err(worker_err("Invalid address in allowance scan."));
                }
                let sym = item.token_symbol.unwrap_or_else(|| "ERC20".into());
                let raw = item.allowance_raw.unwrap_or_else(|| "0".into());
                let is_zero = U256::from_ascii_digits(raw.trim()).is_ok_and(|u| u == U256::ZERO);
                let state = if item.is_unlimited {
                    AllowanceBadgeState::UnlimitedRisk
                } else if is_zero {
                    AllowanceBadgeState::RevokedVerified
                } else {
                    AllowanceBadgeState::BoundedActive
                };
                let amount_display = item
                    .allowance_formatted
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{raw} {sym}"));
                let spender_label = item
                    .spender_label
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| item.spender.clone());
                Ok(LiveAllowanceEntry {
                    id: format!("{chain_id}:{wallet}:{}:{}", item.token, item.spender)
                        .to_ascii_lowercase(),
                    chain_id,
                    token_symbol: sym,
                    token_decimals: item
                        .token_decimals
                        .and_then(|d| u8::try_from(d).ok())
                        .unwrap_or(18),
                    token_address: item.token,
                    spender_label,
                    spender_address: item.spender,
                    allowance_raw: raw,
                    amount_display,
                    state,
                })
            })
            .collect()
    }

    /// Queries live Gnosis Safe v1.4.1 on-chain state (`nonce`, `threshold`, `owners`) via
    /// `cloak-wallet`'s `safeState` RPC strictly over Private Funds Tor.
    pub fn fetch_safe_state(&self, safe_address: &str) -> Result<LiveSafeState, ServiceError> {
        let safe = require_nonzero_evm_addr(safe_address, "Safe address")?;
        let val = self.wallet_rpc(
            "safeState",
            json!({ "safeAddress": safe, "securityProfile": self.custody_posture().profile_wire }),
            true,
        )?;
        let chain_id = val.get("chainId").and_then(Value::as_u64).unwrap_or(0);
        let routed_via_tor = require_tor_routed(&val, chain_id, "Safe state")?;
        Ok(LiveSafeState {
            chain_id,
            safe_address: j_str_or(&val, "safeAddress", &safe),
            nonce: val.get("nonce").and_then(Value::as_u64).unwrap_or(0),
            threshold: val.get("threshold").and_then(Value::as_u64).unwrap_or(1),
            owners: j_str_vec(&val, "owners"),
            routed_via_tor,
        })
    }

    /// Reads native OS P-256 passkey signer status for Gnosis Safe `SafeWebAuthnSigner`.
    pub fn safe_passkey_status(&self) -> cloak_platform::passkey::SafePasskeyStatus {
        cloak_platform::passkey::safe_passkey_status(
            cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
        )
    }

    /// Enrolls (or loads) the native OS P-256 passkey for Gnosis Safe `SafeWebAuthnSigner`.
    pub fn ensure_safe_passkey(
        &self,
    ) -> Result<cloak_platform::passkey::SafePasskeyStatus, ServiceError> {
        cloak_platform::passkey::ensure_safe_passkey_key(
            cloak_platform::passkey::DEFAULT_SAFE_PASSKEY_TAG,
        )
        .map_err(|e| blocked(e.to_string()))
    }

    /// Reads live protocol state (`morpho`, `stake_eth`, `cow_orders`, `ens`) via `cloak-wallet`'s
    /// `defiReadState` RPC over Private Funds Tor.
    pub fn read_defi_state(
        &self,
        module: &str,
        owner: Option<&str>,
        vault_address: Option<&str>,
        morpho_market_id_hex: Option<&str>,
        ens_name: Option<&str>,
    ) -> Result<LiveDefiState, ServiceError> {
        let mut fields = Map::from_iter([
            ("module".into(), json!(module)),
            (
                "securityProfile".into(),
                json!(self.custody_posture().profile_wire),
            ),
        ]);
        for (k, raw) in [("owner", owner), ("vaultAddress", vault_address)] {
            if let Some(addr) = raw.map(str::trim).filter(|s| !s.is_empty()) {
                let checked =
                    parse_eip55_or_hex_address(addr).map_err(|e| blocked(e.to_string()))?;
                fields.insert(k.into(), json!(eip55_checksum(&checked)));
            }
        }
        for (k, raw) in [
            ("morphoMarketIdHex", morpho_market_id_hex),
            ("ensName", ens_name),
        ] {
            if let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) {
                fields.insert(k.into(), json!(s));
            }
        }
        let val = self.wallet_rpc("defiReadState", Value::Object(fields), true)?;
        let chain_id = val.get("chainId").and_then(Value::as_u64).unwrap_or(0);
        let routed_via_tor = require_tor_routed(&val, chain_id, "DeFi state")?;
        let pairs = val
            .get("fields")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        Some((
                            j_str(item, "label")?.to_owned(),
                            j_str(item, "value")?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(LiveDefiState {
            module: j_str_or(&val, "module", module),
            chain_id,
            owner: j_str_or(&val, "owner", ""),
            routed_via_tor,
            summary: j_str_or(&val, "summary", "DeFi state loaded."),
            fields: pairs,
        })
    }

    /// Builds an ABI-encoded EOA or atomic Gnosis Safe `MultiSendCallOnly` DeFi execution plan
    /// via `cloak-wallet`'s `defiBuildPlan` RPC (`populateLiveParams` + Tor simulation).
    pub fn build_defi_plan(
        &self,
        req: &LiveDefiPlanRequest,
    ) -> Result<LiveDefiPlanResult, ServiceError> {
        let mut fields = match serde_json::to_value(req)
            .map_err(|e| worker_err(format!("Encode defiBuildPlan: {e}")))?
        {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        fields.retain(|_, v| match v {
            Value::Null => false,
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    false
                } else {
                    if t.len() != s.len() {
                        *s = t.to_owned();
                    }
                    true
                }
            }
            _ => true,
        });
        fields.insert("populateLiveParams".into(), json!(true));
        fields.insert("simulate".into(), json!(true));
        fields.insert(
            "securityProfile".into(),
            json!(self.custody_posture().profile_wire),
        );
        let val = self.wallet_rpc("defiBuildPlan", Value::Object(fields), true)?;
        let execution_mode = j_str_or(&val, "executionMode", "eoa");
        let atomic_batch = j_bool(&val, "atomicBatch").unwrap_or(false);
        let order_hash_hex = j_str(&val, "orderHashHex").map(str::to_owned);
        let notes = j_str_vec(&val, "notes");

        let (chain_id, target_address, value_wei_dec, calldata_hex, safe_tx) =
            if let Some(stx_val) = val.get("safeTx").filter(|v| v.is_object()) {
                let stx: wallet_clear_sign_core::SafeTxInputCore =
                    serde_json::from_value(stx_val.clone())
                        .map_err(|e| worker_err(format!("Decode defiBuildPlan safeTx: {e}")))?;
                (
                    stx.chain_id,
                    stx.to.clone(),
                    stx.value_wei.clone(),
                    stx.data_hex.clone(),
                    Some(stx),
                )
            } else {
                let tx = val
                    .get("tx")
                    .filter(|v| v.is_object())
                    .ok_or_else(|| worker_err("defiBuildPlan returned neither safeTx nor tx."))?;
                (
                    tx.get("chainId")
                        .and_then(Value::as_u64)
                        .unwrap_or(req.chain_id),
                    j_str_or(tx, "to", ""),
                    j_str_or(tx, "valueWei", "0"),
                    j_str_or(tx, "dataHex", "0x"),
                    None,
                )
            };
        Ok(LiveDefiPlanResult {
            module: req.module.clone(),
            action: req.action.clone(),
            execution_mode,
            atomic_batch,
            chain_id,
            target_address,
            value_wei_dec,
            calldata_hex,
            safe_tx,
            order_hash_hex,
            notes,
        })
    }

    /// Resolves an ENS `.eth` name strictly over Private Funds' isolated Tor circuit via
    /// `cloak-wallet`'s `resolveEns` op (including ERC-3668 CCIP-Read SSRF validation).
    pub fn resolve_ens_over_tor(&self, name: &str) -> Result<EnsResolutionResult, ServiceError> {
        let (normalized, local_hash) = validate_ens_name_and_hash(name).map_err(blocked)?;
        let val = self.wallet_rpc("resolveEns", json!({ "name": normalized }), true)?;
        let routed_via_isolated_tor = j_bool(&val, "routedViaIsolatedTor").unwrap_or(false);
        if !routed_via_isolated_tor {
            return Err(worker_err(
                "Refused ENS resolution response that was not routed over isolated Tor.",
            ));
        }
        if let Some(got) = j_str(&val, "namehash")
            && !got.eq_ignore_ascii_case(&local_hash)
        {
            return Err(worker_err(
                "Refused ENS resolution response whose namehash did not match the requested name.",
            ));
        }
        let address = j_nonempty(&val, "address")
            .map(|raw| {
                let bytes = parse_eip55_or_hex_address(raw)
                    .map_err(|e| worker_err(format!("Invalid ENS address returned: {e}")))?;
                if bytes == [0u8; 20] {
                    return Err(worker_err(
                        "Refused ENS resolution returning the zero address.",
                    ));
                }
                Ok(eip55_checksum(&bytes))
            })
            .transpose()?;
        Ok(EnsResolutionResult {
            name: j_str_or(&val, "name", &normalized),
            namehash: j_str_or(&val, "namehash", &local_hash),
            resolver: j_str_or(&val, "resolver", ""),
            address,
            stealth_meta_address: j_str(&val, "stealthMetaAddress").map(str::to_owned),
            routed_via_isolated_tor,
            ccip_used: j_bool(&val, "ccipUsed").unwrap_or(false),
            wildcard_used: j_bool(&val, "wildcardUsed").unwrap_or(false),
        })
    }

    fn presence_wallet_secret_field(
        &self,
        presence: &PresenceEvidence,
        action: &str,
        audit_msg: &str,
        op: &str,
        field: &str,
        empty_err: &str,
    ) -> Result<String, ServiceError> {
        self.authorize_recovery(presence, &action.replace('_', " "))?;
        let mut val = self.wallet_rpc(op, json!({}), false)?;
        let extracted = j_nonempty(&val, field).map(str::to_owned);
        wipe_json_strings(&mut val);
        let secret = extracted.ok_or_else(|| worker_err(empty_err))?;
        self.record_custody_success(action, audit_msg);
        Ok(secret)
    }

    fn open_verified_credential_store(&self) -> Result<EncryptedCredentialStore, ServiceError> {
        let data_dir = self.data_dir();
        let cred_path = data_dir.join("credentials.enc");
        reject_symlink_path(&cred_path).map_err(|e| blocked(format!("Unsafe vault store: {e}")))?;
        EncryptedCredentialStore::open(&cred_path, SecretStore::new(&data_dir))
            .map_err(|e| worker_err(e.to_string()))
    }

    /// Generates a fresh 12-word BIP-39 EVM shielded seed via `cloak-wallet` behind fresh OS presence.
    pub fn create_evm_shielded_seed(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<SeedCreateResult, ServiceError> {
        let phrase = self.presence_wallet_secret_field(
            presence,
            "evm_seed_create",
            "Generated ephemeral 12-word EVM shielded seed via verified custody sidecar.",
            "phrase",
            "phrase",
            "Custody sidecar returned an empty recovery phrase.",
        )?;
        Ok(SeedCreateResult {
            word_count: phrase.split_whitespace().count(),
            phrase,
            sidecar_kind: CustodySidecarKind::CloakWallet,
        })
    }

    /// Opens / imports a 12-word EVM shielded seed in `cloak-wallet` over Tor behind fresh OS presence.
    pub fn import_evm_shielded_seed(
        &self,
        phrase: &str,
        chain_id: u64,
        presence: &PresenceEvidence,
    ) -> Result<SeedImportResult, ServiceError> {
        let clean = ZeroizingText::new(validate_seed_words(phrase, 12)?);
        self.authorize_recovery(presence, &format!("EVM wallet import on chain {chain_id}"))?;
        let rpc = default_https_rpc_for_chain(chain_id)?;
        let slot = custody_slot_for_service(self);
        let state_dir = cloak_core::storage::shielded_wallet_dir(&slot.data_dir).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                super::blocked(e.to_string())
            } else {
                super::blocked("Could not read wallet storage. Keep the original files.")
            }
        })?;
        make_owner_only_dir(&state_dir)
            .map_err(|_| super::blocked("Could not open the wallet folder."))?;

        *slot.wallet_opened.lock().expect("wallet session") = None;
        let (val, instance_id) = self.call_wallet_json_with_id(
            "open",
            json!({
                "secret": { "phrase": &*clean },
                "network": { "chainID": chain_id, "rpc": rpc },
                "stateDirectory": state_dir,
            }),
            true,
            BROADCAST_RPC_TIMEOUT,
        )?;
        drop(clean);
        let wallet_id = j_str(&val, "walletID")
            .filter(|id| !id.is_empty())
            .ok_or_else(|| worker_err("Missing wallet identity."))?
            .to_owned();
        let private_address = j_str_or(&val, "privateAddress", "");
        let public_address = j_str(&val, "publicAddress").map(str::to_owned);
        let synced_block = val
            .get("syncedBlock")
            .or_else(|| val.get("snapshot").and_then(|s| s.get("block")))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let balance_summary = val.get("snapshot").and_then(summarize_wallet_snapshot);
        if let Ok(mut opened) = slot.wallet_opened.lock() {
            *opened = Some(OpenedWalletSession {
                session: Uuid::new_v4(),
                wallet_id: wallet_id.clone(),
                instance_id,
                chain_id,
                private_address: private_address.clone(),
                public_address: public_address.clone(),
                synced_block,
                balance_summary,
            });
        }
        self.record_custody_success(
            "evm_seed_import",
            &format!("Opened 12-word EVM shielded wallet on chain {chain_id}."),
        );
        Ok(SeedImportResult {
            wallet_id,
            chain_id,
            private_address,
            public_address,
            synced_block,
        })
    }

    /// Exports the active RAILGUN 0zk viewing key from `cloak-wallet` behind fresh OS presence.
    pub fn reveal_railgun_viewing_key(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<String, ServiceError> {
        self.presence_wallet_secret_field(
            presence,
            "railgun_viewing_key_export",
            "Exported volatile RAILGUN viewing key from verified custody sidecar.",
            "exportViewingKey",
            "viewingKey",
            "No RAILGUN viewing key returned (open a 12-word shielded wallet first).",
        )
    }

    fn record_zcash_opened_from_reply(
        slot: &ServiceCustodySlot,
        instance_id: u64,
        val: &Value,
        fallback_bday: u64,
        bad_addr_err: &str,
    ) -> Result<(String, String, u64, Vec<String>), ServiceError> {
        let wallet_id = j_str_or(val, "walletId", "default");
        let unified_address = j_nonempty(val, "unifiedAddress")
            .ok_or_else(|| worker_err("Zcash did not return a receive address."))?
            .to_owned();
        if is_blocked_zcash_address(&unified_address) {
            return Err(worker_err(bad_addr_err));
        }
        let bday = val
            .get("birthdayHeight")
            .and_then(Value::as_u64)
            .unwrap_or(fallback_bday);
        let pending_txids = j_str_vec(val, "pendingTxids");
        if let Ok(mut opened) = slot.zcash_opened.lock() {
            *opened = Some(OpenedZcashSession {
                instance_id,
                wallet_id: wallet_id.clone(),
                unified_address: unified_address.clone(),
                spendable_zatoshis: 0,
                synced_height: 0,
                tip_height: 0,
                pending_txids: pending_txids.clone(),
            });
        }
        Ok((wallet_id, unified_address, bday, pending_txids))
    }

    /// Generates a fresh isolated 24-word Zcash Orchard seed via `cloak-zcash-wallet`.
    pub fn create_zcash_seed(
        &self,
        presence: &PresenceEvidence,
    ) -> Result<ZcashCreateResult, ServiceError> {
        self.authorize_recovery(presence, "Zcash wallet creation")?;
        let slot = custody_slot_for_service(self);
        let db_key = ZeroizingText::new(load_or_create_zcash_db_key_hex(&slot.data_dir)?);
        let (mut val, instance_id) = self.call_zcash_op_with_id(
            "CreateWallet",
            json!({ "dbKeyHex": &*db_key, "endpoint": Value::Null }),
            false,
            DEFAULT_RPC_TIMEOUT,
        )?;
        drop(db_key);
        let mut mnemonic24 = ZeroizingText::new(j_str_or(&val, "mnemonic24", ""));
        if mnemonic24.split_whitespace().count() != 24 {
            wipe_json_strings(&mut val);
            return Err(worker_err(
                "Zcash sidecar did not return a valid 24-word recovery phrase.",
            ));
        }
        let reply = Self::record_zcash_opened_from_reply(
            &slot,
            instance_id,
            &val,
            0,
            "Refused non-Orchard transparent or Sapling Zcash address.",
        );
        wipe_json_strings(&mut val);
        let (wallet_id, unified_address, birthday_height, _) = reply?;
        self.record_custody_success(
            "zcash_seed_create",
            "Created isolated 24-word Zcash Orchard wallet via verified sidecar.",
        );
        Ok(ZcashCreateResult {
            wallet_id,
            mnemonic24: mnemonic24.take(),
            unified_address,
            birthday_height,
        })
    }

    /// Restores an isolated 24-word Zcash Orchard seed via `cloak-zcash-wallet`.
    pub fn restore_zcash_seed(
        &self,
        mnemonic24: &str,
        birthday_height: Option<u64>,
        presence: &PresenceEvidence,
    ) -> Result<ZcashRestoreResult, ServiceError> {
        let clean = ZeroizingText::new(validate_seed_words(mnemonic24, 24)?);
        self.authorize_recovery(presence, "Zcash wallet recovery")?;
        let slot = custody_slot_for_service(self);
        // Restore creates a new database. Open instead checks the phrase against
        // the existing account and returns its pending transactions.
        let existing = zcash_wallet_exists(&slot.data_dir);
        let db_key = ZeroizingText::new(load_or_create_zcash_db_key_hex(&slot.data_dir)?);
        // Open and restore touch only the testnet database. Sync still requires live Tor.
        let (val, instance_id) = self.call_zcash_op_with_id(
            if existing {
                "OpenWallet"
            } else {
                "RestoreWallet"
            },
            json!({
                "mnemonic24": &*clean,
                "dbKeyHex": &*db_key,
                "birthdayHeight": birthday_height,
                "useQsk": true,
                "endpoint": DEFAULT_ZCASH_TESTNET_ENDPOINT,
            }),
            false,
            BROADCAST_RPC_TIMEOUT,
        )?;
        drop(clean);
        drop(db_key);
        let network = j_str_or(&val, "network", "testnet");
        let (wallet_id, unified_address, birthday_height, pending_txids) =
            Self::record_zcash_opened_from_reply(
                &slot,
                instance_id,
                &val,
                birthday_height.unwrap_or(0),
                "Refused non-Orchard transparent or Sapling Zcash address on restore.",
            )?;
        if existing {
            self.record_custody_success(
                "zcash_wallet_open",
                "Opened the existing Zcash testnet wallet.",
            );
        } else {
            self.record_custody_success("zcash_seed_restore", "Restored a Zcash testnet wallet.");
        }
        Ok(ZcashRestoreResult {
            wallet_id,
            network,
            unified_address,
            birthday_height,
            pending_txids,
        })
    }

    fn require_backup_passphrase(passphrase: &str) -> Result<(), ServiceError> {
        if passphrase.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
            return Err(blocked(format!(
                "Use a recovery passphrase of at least {} characters.",
                WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
            )));
        }
        Ok(())
    }

    /// Build the phone-compatible subset in memory. Only the encrypted envelope
    /// and the public routing metadata can leave the custody service.
    pub fn prepare_guardian_backup(
        &self,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<Value, ServiceError> {
        use cloak_core::security_profile::SecurityProfile;
        use cloak_core::vault::{VaultEntry, VaultEnvelope, WalletKind};

        Self::require_backup_passphrase(passphrase)?;
        let snap = self.snapshot()?;
        if snap.security_profile != SecurityProfile::PrivateCloud || snap.offline_session_enforced {
            return Err(blocked(
                "Phone Companion is paused by your privacy settings.",
            ));
        }
        self.authorize_recovery(presence, "Guardian Vault backup")?;
        let store = self.open_verified_credential_store()?;
        if store.is_locked() {
            return Err(blocked(
                "Unlock your wallet store before creating a backup.",
            ));
        }
        let mut addresses = Map::new();
        let mut entries = Vec::new();
        for wallet in store.list_wallets() {
            // These are the four kinds accepted by the companion's v1 envelope.
            let name = match wallet.kind {
                WalletKind::Venice => "venice",
                WalletKind::Surplus => "surplus",
                WalletKind::Tempo => "tempo",
                WalletKind::Arc => "arc",
                _ => continue,
            };
            if addresses.contains_key(name) {
                return Err(blocked(
                    "Multiple wallets of the same kind. Export a full backup in Private.",
                ));
            }
            let (address, key) = store
                .wallet_private_key_by_id(wallet.id)
                .ok_or_else(|| blocked("Wallet unavailable. No backup was created."))?;
            addresses.insert(name.into(), Value::String(address.into()));
            entries.push(VaultEntry::new(wallet.kind, address, key));
        }
        drop(store);
        if entries.is_empty() {
            return Err(blocked(
                "Set up a Venice, Surplus, Boundless or Arc wallet first.",
            ));
        }
        let now = Utc::now();
        let sealed = WalletRecoveryVault::seal(
            &entries,
            passphrase,
            WalletRecoveryVault::DEFAULT_ROUNDS,
            now,
        )
        .map_err(|_| blocked("Couldn’t encrypt your wallets. No backup was created."))?;
        drop(entries);
        let env: VaultEnvelope = serde_json::from_slice(&sealed)
            .map_err(|_| worker_err("Couldn’t read the encrypted backup."))?;
        let digest = Sha256::digest(format!(
            "{}|{}|{}|{}|{}|{}",
            env.format, env.version, env.kdf, env.rounds, env.salt_base64, env.ciphertext_base64
        ));
        Ok(json!({
            "schemaVersion": 1,
            "bundleID": Uuid::new_v4(),
            "deviceName": "Cloak Desktop",
            "createdAt": now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "walletKinds": addresses.keys().collect::<Vec<_>>(),
            "walletAddresses": addresses,
            "envelopeSHA256": hex::encode(digest),
            "envelope": env,
        }))
    }

    fn prepare_backup_dest(
        data_dir: &Path,
        prefix: &str,
        ext: &str,
    ) -> Result<PathBuf, ServiceError> {
        let backups_dir = data_dir.join("backups");
        make_owner_only_dir(&backups_dir)
            .map_err(|e| worker_err(format!("Could not prepare backups dir: {e}")))?;
        let mut buf = [0u8; 4];
        rand::rngs::OsRng.fill_bytes(&mut buf);
        Ok(backups_dir.join(format!(
            "{prefix}-{}-{}.{ext}",
            Utc::now().format("%Y-%m-%d-%H%M%S"),
            hex::encode(buf)
        )))
    }

    /// Exports an encrypted `.cloakvault` backup (PBKDF2-HMAC-SHA512 600k + ChaCha20-Poly1305)
    /// into `<data_dir>/backups/` with owner-only `0600` permissions behind fresh OS presence.
    pub fn export_cloakvault_backup(
        &self,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultBackupResult, ServiceError> {
        Self::require_backup_passphrase(passphrase)?;
        self.authorize_recovery(presence, ".cloakvault backup export")?;
        let data_dir = self.data_dir();
        let dest = Self::prepare_backup_dest(&data_dir, "Regents-Cloak-Wallets", "cloakvault")?;
        let summary = self
            .open_verified_credential_store()?
            .export_cloakvault(passphrase, &dest)
            .map_err(|e| match e {
                CredentialError::Vault(VaultError::EmptyEntries) => worker_err(format!(
                    "No readable independent Cloud, Work, Colony, Arkhai, SEAL gas, or Zama keys \
                     to export in .cloakvault. {}",
                    shared_root_scope_note(&data_dir)
                )),
                other => worker_err(other.to_string()),
            })?;
        if !summary.partial {
            self.record_custody_success(
                "cloakvault_export",
                "Exported encrypted 0600 .cloakvault recovery backup.",
            );
        }
        let scope = shared_root_scope_note(&data_dir);
        Ok(VaultBackupResult {
            path: summary.path,
            partial: summary.partial,
            entry_count: summary.entry_count,
            sha256_prefix: summary.sha256_prefix,
            summary: format!("{} {CLOAKVAULT_COVERS} {scope}", summary.summary),
        })
    }

    /// Decrypts and restores non-conflicting wallets from a `.cloakvault` backup behind fresh presence.
    pub fn restore_cloakvault_backup(
        &self,
        source_path: &Path,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultRestoreResult, ServiceError> {
        if passphrase.trim().is_empty() {
            return Err(blocked(
                "Enter the backup passphrase to decrypt .cloakvault.",
            ));
        }
        reject_symlink_path(source_path)
            .map_err(|e| blocked(format!("Refused unsafe backup path: {e}")))?;
        self.authorize_recovery(presence, ".cloakvault backup restore")?;
        let mut restored = self.import_verified_archive(source_path, passphrase, None)?;
        if !restored.summary.ends_with('.') {
            restored.summary.push('.');
        }
        restored.summary.push_str(
            " Restores independent .cloakvault entries only; shared phrase roots (.cloakseed), \
             app connections, and protocol or payment records stay separate.",
        );
        Ok(restored)
    }

    pub(crate) fn import_verified_archive(
        &self,
        source_path: &Path,
        passphrase: &str,
        selection: Option<([u8; 32], usize)>,
    ) -> Result<VaultRestoreResult, ServiceError> {
        let bytes = EncryptedCredentialStore::read_cloakvault(source_path)
            .map_err(|e| worker_err(e.to_string()))?;
        let path = self.data_dir().join("credentials.enc");
        let imported = cloak_core::storage::with_file_lock(&path, || {
            Ok::<_, std::io::Error>(self.open_verified_credential_store().and_then(|mut store| {
                store
                    .restore_cloakvault(&bytes, passphrase, selection)
                    .map_err(|e| worker_err(e.to_string()))
            }))
        })
        .map_err(|e| worker_err(e.to_string()))??;
        if imported.imported_count > 0 {
            self.door_gateway_reload_credentials();
        }
        if imported.not_restored.is_empty() {
            self.record_custody_success("cloakvault_restore", "Restored encrypted wallet backup.");
        }
        Ok(VaultRestoreResult {
            imported_count: imported.imported_count,
            skipped_duplicates: imported.skipped_duplicates,
            summary: imported.summary(),
            total_wallets: imported.wallets.len(),
            addresses: imported.wallets.into_iter().map(|w| w.address).collect(),
        })
    }

    /// Exports an encrypted 0600 Zcash recovery envelope from `cloak-zcash-wallet`.
    pub fn export_zcash_recovery_backup(
        &self,
        passphrase: &str,
        presence: &PresenceEvidence,
    ) -> Result<VaultBackupResult, ServiceError> {
        Self::require_backup_passphrase(passphrase)?;
        self.authorize_recovery(presence, "Zcash backup export")?;
        let val = self.zcash_rpc("ExportRecovery", json!({ "passphrase": passphrase }), false)?;
        let bytes = serde_json::to_vec_pretty(&val)
            .map_err(|e| worker_err(format!("Encode Zcash backup: {e}")))?;
        let dest =
            Self::prepare_backup_dest(&self.data_dir(), "Regents-Cloak-Zcash", "cloakzcash")?;
        write_owner_only_atomically(&dest, &bytes)
            .map_err(|e| worker_err(format!("Write Zcash backup: {e}")))?;
        self.record_custody_success(
            "zcash_backup_export",
            "Exported encrypted 0600 Zcash recovery backup.",
        );
        Ok(VaultBackupResult {
            path: dest.display().to_string(),
            partial: false,
            entry_count: 1,
            sha256_prefix: hex::encode(&Sha256::digest(&bytes)[..8]),
            summary: format!("Saved encrypted 0600 Zcash backup to {}", dest.display()),
        })
    }

    /// Side-effect-free read of the durable `0600` STARFISH V2 journal, live share valuations,
    /// recovery advisory, and live `PolicyEpoch` (never creates directories or writes disk).
    pub fn tacit_journal_view(&self) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::build_journal_view(&self.data_dir(), Utc::now())
    }

    /// Explicit crash/posture reconciliation for interrupted or expired STARFISH operations.
    pub fn tacit_reconcile_journal(
        &self,
    ) -> Result<(StarfishJournalView, usize), StarfishJournalError> {
        starfish_journal::reconcile_interrupted_operations(&self.data_dir(), Utc::now())
    }

    /// Verifies a public STARFISH V2 archive offline and saves newly discovered bookmarks.
    pub fn tacit_ingest_archive(
        &self,
        raw_json: &str,
    ) -> Result<(StarfishArchiveReport, usize, StarfishJournalView), StarfishJournalError> {
        starfish_journal::ingest_verified_archive(&self.data_dir(), raw_json, Utc::now())
    }

    /// Removes a recovered STARFISH bookmark from the durable `0600` journal.
    pub fn tacit_remove_note(
        &self,
        bookmark: &str,
    ) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::remove_recovered_note(&self.data_dir(), bookmark, Utc::now())
    }

    /// Persists a Tor-verified live STARFISH V2 snapshot into the `0600` journal.
    pub fn tacit_record_live_snapshot(
        &self,
        snap: StarfishLiveSnapshot,
    ) -> Result<StarfishJournalView, StarfishJournalError> {
        starfish_journal::record_live_snapshot(&self.data_dir(), snap, Utc::now())
    }

    /// Side-effect-free runtime status probe across all 11 Private Funds rails.
    /// Runs off the UI thread and strictly distinguishes live synced custody from unattached sidecars.
    pub fn probe_all_private_rails_status(&self) -> AllRailsRuntimeStatus {
        use PrivateFundsRailId as Rail;
        use RailConnectionState as Conn;
        let data_dir = self.data_dir();
        let slot = custody_slot_for_service(self);
        let posture = self.custody_posture();
        let wallet_st = self.custody_sidecar_status(CustodySidecarKind::CloakWallet);
        let zcash_st = self.custody_sidecar_status(CustodySidecarKind::CloakZcashWallet);
        let tor_ep = (!posture.locked && !posture.network_blocked())
            .then(|| {
                slot.cached_tor_endpoint
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .or_else(|| probe_private_funds_tor_socks(&data_dir))
            })
            .flatten();

        let wallet_opened =
            slot.opened_if_running(CustodySidecarKind::CloakWallet, &slot.wallet_opened, |o| {
                o.instance_id
            });
        let zcash_opened = slot.opened_if_running(
            CustodySidecarKind::CloakZcashWallet,
            &slot.zcash_opened,
            |o| o.instance_id,
        );

        let zama_journal = load_zama_journal_read_only(&data_dir).ok();
        let zama_valid = zama_journal.as_ref().is_some_and(|j| {
            j.verified_wrappers.iter().any(|w| {
                has_verified_valid_wrapper(
                    j,
                    cloak_core::zama::ZamaNetwork::Sepolia,
                    &w.wrapper_address,
                )
            })
        });
        let zama_interrupted = zama_journal.as_ref().map_or(0, |j| {
            j.operations
                .iter()
                .filter(|op| {
                    op.needs_reconcile_on_reopen
                        || matches!(
                            op.phase,
                            cloak_core::zama::ZamaOperationPhase::Submitted
                                | cloak_core::zama::ZamaOperationPhase::Confirming
                                | cloak_core::zama::ZamaOperationPhase::WaitingForFinalization
                        )
                })
                .count()
        });

        let exe = std::env::current_exe().ok();
        let manifest = locate_bundled_manifest(exe.as_deref());
        let ext = if cfg!(windows) { ".exe" } else { "" };
        let sidecar_ok = |env: &str, stem: &str, subs: &[&str]| {
            let name = format!("{stem}{ext}");
            is_pinned_sidecar_present(env, &[name.as_str()], subs, manifest.as_deref())
        };
        let (gnosis_bins_ok, gnosis_daemon_running, gnosis_det) =
            crate::domains::gnosis_vpn::probe_gnosis_vpn_runtime_summary(&data_dir);
        let (coinbase_cli_ok, coinbase_authed, coinbase_det) =
            crate::domains::coinbase::probe_coinbase_runtime_summary(&data_dir);
        let seal_bin_ok = self.verify_private_runtime_pack("anon_funds_seal")
            || sidecar_ok(
                "CLOAK_SEAL_BIN",
                "seal",
                &[
                    "runtime-packs/anon_funds_seal",
                    "packs/anon_funds_seal",
                    "seal-sepolia",
                    "seal-sepolia-dev",
                    "seal",
                    "binaries",
                    "",
                ],
            );
        let seal_bkp_ok = has_verified_seal_backup(&data_dir);
        let tacit_ok = sidecar_ok(
            "CLOAK_TACIT_PROVER_BIN",
            "tacit-prover",
            &["tacit", "binaries", ""],
        );
        let tacit_view = starfish_journal::build_journal_view(&data_dir, Utc::now()).ok();
        let aztec_ok = self.verify_private_runtime_pack("anon_funds_aztec");

        let conn_of = |connected: bool, staged: bool| match (connected, staged) {
            (true, _) => Conn::ConnectedSynced,
            (false, true) => Conn::StagedDisconnected,
            (false, false) => Conn::NotConnected,
        };
        let evm_conn = match wallet_opened.as_ref().filter(|_| wallet_st.running) {
            Some(w) if w.synced_block > 0 => Conn::ConnectedSynced,
            Some(_) => Conn::ConnectedAwaitingSync,
            None => conn_of(false, wallet_st.staged),
        };
        let zcash_synced = zcash_opened
            .as_ref()
            .filter(|z| zcash_st.running && z.tip_height > 0 && z.synced_height == z.tip_height);
        let wallet_bal = wallet_opened
            .as_ref()
            .filter(|w| w.synced_block > 0)
            .map(|w| {
                let det = w
                    .balance_summary
                    .as_ref()
                    .or(w.public_address.as_ref())
                    .unwrap_or(&w.private_address);
                format!("Chain {} · Block {} · {det}", w.chain_id, w.synced_block)
            });
        let zcash_conn = if zcash_st.running && zcash_opened.is_some() && zcash_synced.is_none() {
            Conn::ConnectedAwaitingSync
        } else {
            conn_of(zcash_synced.is_some(), zcash_st.staged)
        };
        let zcash_bal = zcash_synced.map(|z| {
            format!(
                "{} zats · height {}/{}",
                z.spendable_zatoshis, z.synced_height, z.tip_height
            )
        });
        let aztec_live = self
            .aztec_runtime
            .lock()
            .ok()
            .map(|s| {
                (
                    s.is_running() && s.account_open,
                    s.is_running(),
                    s.balances.len(),
                    s.network.label(),
                )
            })
            .unwrap_or((false, false, 0, "Testnet Alpha"));
        let aztec_conn = if aztec_live.0 {
            Conn::ConnectedSynced
        } else if aztec_live.1 {
            Conn::ConnectedAwaitingSync
        } else {
            conn_of(false, aztec_ok)
        };
        let aztec_det = if aztec_live.0 {
            format!(
                "Aztec {} PXE active ({} shielded assets).",
                aztec_live.3, aztec_live.2
            )
        } else if aztec_live.1 {
            format!("Aztec {} helper running (wallet locked).", aztec_live.3)
        } else if aztec_ok {
            "Aztec is installed. Unlock or create an account.".into()
        } else {
            "Install the Aztec runtime pack to use Aztec and zk.money.".into()
        };
        let zama_worker_staged = self.verify_private_runtime_pack("anon_funds_zama");
        let zama_live = self
            .zama_runtime
            .lock()
            .ok()
            .is_some_and(|s| s.is_running());
        let zama_det = if zama_valid && zama_live {
            format!("Verified Sepolia wrapper · worker active ({zama_interrupted} pending).")
        } else if zama_valid {
            format!("Verified Sepolia wrapper in local journal ({zama_interrupted} pending).")
        } else if zama_worker_staged {
            "anon_funds_zama pack staged; verify Sepolia wrapper onchain.".into()
        } else {
            "Install anon_funds_zama runtime pack or verify Sepolia wrapper onchain.".into()
        };
        let mk = |rail, connection, detail: String, balance_summary| RailRuntimeStatus {
            rail,
            connection,
            detail,
            balance_summary,
        };
        let staged = |rail, ok: bool, yes: &str, no: &str| {
            mk(
                rail,
                conn_of(false, ok),
                if ok { yes } else { no }.into(),
                None,
            )
        };
        let tacit_base = if tacit_ok {
            "tacit-prover binary staged on disk"
        } else {
            "Public reads and bookmarks available without a local prover"
        };
        let tacit_det = match tacit_view.as_ref().filter(|v| {
            !v.journal.notes.is_empty() || v.active_op_count > 0 || v.needs_reconcile_count > 0
        }) {
            Some(v) => format!(
                "{tacit_base} · Journal: {} bookmarks, {} active ops, {} to reconcile.",
                v.journal.notes.len(),
                v.active_op_count,
                v.needs_reconcile_count,
            ),
            None => format!("{tacit_base}."),
        };
        let rails = vec![
            mk(
                Rail::PrivacyPoolsV2,
                evm_conn,
                wallet_st.detail.clone(),
                None,
            ),
            mk(
                Rail::Railgun,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal.clone(),
            ),
            mk(Rail::Zcash, zcash_conn, zcash_st.detail.clone(), zcash_bal),
            mk(
                Rail::PqaiEthereum,
                conn_of(false, wallet_st.staged),
                "Offline hegota-devnet-0 structural policy ready (Mainnet locked off).".into(),
                None,
            ),
            mk(Rail::Tacit, conn_of(false, tacit_ok), tacit_det, None),
            staged(
                Rail::Seal,
                seal_bin_ok || seal_bkp_ok,
                if seal_bin_ok && seal_bkp_ok {
                    "Pinned seal worker and encrypted 0600 backup ready for confined Tor runs."
                } else if seal_bin_ok {
                    "Pinned seal worker staged on disk; export an encrypted 0600 backup after setup."
                } else {
                    "Encrypted 0600 SEAL backup present; install or verify pinned seal worker."
                },
                "SEAL worker not installed (install anon_funds_seal pack or verify a local seal binary).",
            ),
            mk(Rail::Aztec, aztec_conn, aztec_det, None),
            mk(
                Rail::Zama,
                conn_of(zama_valid && zama_live, zama_valid || zama_worker_staged),
                zama_det,
                None,
            ),
            self.probe_monerium_rail_status(tor_ep.as_deref()),
            mk(
                Rail::GnosisVpn,
                conn_of(gnosis_daemon_running, gnosis_bins_ok),
                gnosis_det,
                None,
            ),
            mk(
                Rail::Coinbase,
                conn_of(coinbase_authed, coinbase_cli_ok),
                coinbase_det,
                None,
            ),
            mk(
                Rail::NativeSignerDefi,
                evm_conn,
                wallet_st.detail.clone(),
                wallet_bal,
            ),
        ];
        let mut status = AllRailsRuntimeStatus {
            wallet_sidecar: Some(wallet_st),
            zcash_sidecar: Some(zcash_st),
            zcash_wallet_exists: !posture.locked && zcash_wallet_exists(&data_dir),
            tor_endpoint: tor_ep,
            zama_wrapper_valid: zama_valid,
            zama_interrupted_count: zama_interrupted,
            gnosis_binaries_verified: gnosis_bins_ok,
            gnosis_daemon_running,
            rails,
            ..Default::default()
        };
        if let Some(w) = wallet_opened {
            status.wallet_session = Some(w.session);
            status.wallet_opened_address = w.public_address;
            status.wallet_private_address = Some(w.private_address);
            status.wallet_chain_id = Some(w.chain_id);
            status.wallet_synced_block = w.synced_block;
        }
        if let Some(z) = zcash_opened {
            status.zcash_unified_address = Some(z.unified_address);
            status.zcash_spendable_zatoshis = z.spendable_zatoshis;
            status.zcash_synced_height = z.synced_height;
            status.zcash_tip_height = z.tip_height;
            status.zcash_pending_txids = z.pending_txids;
        }
        status
    }
}
