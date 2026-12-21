//! Deterministic human + agent Action Graph for `Private → Aztec` and `zk.money`,
//! plus secret-free persisted status summary for side-effect-free MCP inspection.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app_platform::OwnerOnlyJournal;
use crate::aztec::zkmoney::{ZkMoneyInspectedLink, ZkMoneyProfile};

/// Aztec Mainnet L2 signing remains compile-locked OFF until an external security audit completes.
pub const AZTEC_MAINNET_AUDITED: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AztecNetwork {
    #[default]
    #[serde(rename = "aztec-testnet", alias = "testnet")]
    Testnet,
    #[serde(rename = "aztec-sandbox", alias = "sandbox")]
    Sandbox,
    #[serde(rename = "aztec-mainnet", alias = "mainnet")]
    Mainnet,
}

impl AztecNetwork {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Testnet => "aztec-testnet",
            Self::Sandbox => "aztec-sandbox",
            Self::Mainnet => "aztec-mainnet",
        }
    }

    pub const fn helper_network_arg(self) -> &'static str {
        match self {
            Self::Testnet => "testnet",
            Self::Sandbox => "sandbox",
            Self::Mainnet => "mainnet",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Testnet => "Testnet Alpha",
            Self::Sandbox => "Local Sandbox",
            Self::Mainnet => "Mainnet (Locked)",
        }
    }

    pub const fn is_mainnet_allowed(self) -> bool {
        !matches!(self, Self::Mainnet) || AZTEC_MAINNET_AUDITED
    }

    pub const fn is_preview(self) -> bool {
        matches!(self, Self::Testnet | Self::Sandbox)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "aztec-testnet" | "testnet" => Some(Self::Testnet),
            "aztec-sandbox" | "sandbox" | "local" => Some(Self::Sandbox),
            "aztec-mainnet" | "mainnet" => Some(Self::Mainnet),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AztecWorkspacePhase {
    OfflineBlocked,
    RuntimeMissing,
    RuntimeInstalling,
    AccountNeeded,
    AccountLocked,
    ReconcileRequired,
    KeyRepairNeeded,
    FundingNeeded,
    BridgeClaimReady,
    ReadyToTransact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AztecActionId {
    EnableNetwork,
    InstallRuntimePack,
    CreateOrRestoreAccount,
    UnlockAccount,
    ReconcilePendingTx,
    RepairLocalKey,
    SyncBalances,
    FundPrivateDai,
    ClaimBridgeDeposit,
    SendShielded,
    InspectZkMoneyLink,
    VerifyOxideEnclave,
    ExportEncryptedBackup,
    ManageAuthWits,
    RevolutZkTlsHandoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AztecActionState {
    Ready,
    Recommended,
    Blocked,
    Busy,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecActionNode {
    pub id: AztecActionId,
    pub surface: String,
    pub title: String,
    pub state: AztecActionState,
    pub agent_can_drive: bool,
    pub blockers: Vec<String>,
    pub unblock_hint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecActionGraphInput {
    pub network: AztecNetwork,
    pub online: bool,
    pub offline_session_enforced: bool,
    pub tor_available: bool,
    pub pack_installed: bool,
    pub pack_busy: bool,
    pub has_local_helper_binary: bool,
    pub has_wallet: bool,
    pub account_open: bool,
    pub needs_reconcile: bool,
    pub p256_local_key_missing: bool,
    pub prover_active: bool,
    pub has_verified_bridge_tokens: bool,
    pub funded_token_count: usize,
    pub pending_claim_count: usize,
    pub claiming_bridge_count: usize,
    pub active_authwit_count: usize,
    pub recent_tx_count: usize,
    pub busy: bool,
    pub proving: bool,
    pub oxide_verified: bool,
    pub pending_handoff_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecActionGraph {
    pub phase: AztecWorkspacePhase,
    pub phase_title: String,
    pub phase_tone: String,
    pub recommended_action_id: AztecActionId,
    pub recommended_title: String,
    pub recommended_summary: String,
    pub recommended_cta: String,
    pub requires_human_in_cloak: bool,
    pub nodes: Vec<AztecActionNode>,
}

impl AztecActionGraph {
    pub fn evaluate(s: &AztecActionGraphInput) -> Self {
        let helper_ready = s.pack_installed || s.has_local_helper_binary;
        let network_ready = match s.network {
            AztecNetwork::Sandbox => !s.offline_session_enforced,
            AztecNetwork::Testnet => s.online && !s.offline_session_enforced && s.tor_available,
            AztecNetwork::Mainnet => false,
        };

        let (phase, phase_title, phase_tone, rec_id, rec_title, rec_summary, rec_cta, human_req) =
            if !s.network.is_mainnet_allowed() {
                (
                    AztecWorkspacePhase::OfflineBlocked,
                    "Mainnet Locked",
                    "warning",
                    AztecActionId::EnableNetwork,
                    "Switch to Testnet Alpha or Local Sandbox",
                    "Aztec mainnet L2 signing is locked off until security audit completes.",
                    "Switch to Testnet Alpha",
                    true,
                )
            } else if s.pack_busy {
                (
                    AztecWorkspacePhase::RuntimeInstalling,
                    "Installing Aztec Pack",
                    "neutral",
                    AztecActionId::InstallRuntimePack,
                    "Wait for Aztec runtime pack download",
                    "Downloading and verifying SHA-256 pins for anon_funds_aztec.",
                    "Installing…",
                    true,
                )
            } else if !helper_ready {
                (
                    AztecWorkspacePhase::RuntimeMissing,
                    "Runtime Pack Required",
                    "warning",
                    AztecActionId::InstallRuntimePack,
                    "Install Aztec Private Runtime Pack",
                    "Stage the SHA-256-verified cloak-aztec-helper pack over Tor before creating or unlocking an Aztec account.",
                    "Install Runtime Pack",
                    true,
                )
            } else if !network_ready {
                (
                    AztecWorkspacePhase::OfflineBlocked,
                    "Network / Tor Required",
                    "warning",
                    AztecActionId::EnableNetwork,
                    "Enable Tor or switch to Local Sandbox",
                    "Testnet Alpha requires Private Cloud / Anon Cloud with an active Tor circuit (clearnet fallback blocked).",
                    "Check Tor Posture",
                    true,
                )
            } else if !s.has_wallet {
                (
                    AztecWorkspacePhase::AccountNeeded,
                    "No Aztec Account Yet",
                    "neutral",
                    AztecActionId::CreateOrRestoreAccount,
                    "Create or Restore an Aztec Account",
                    "Create a local encrypted SQLCipher Aztec account or restore an encrypted .cloakaztec backup.",
                    "Create Aztec Account",
                    true,
                )
            } else if !s.account_open {
                (
                    AztecWorkspacePhase::AccountLocked,
                    "Account Locked",
                    "neutral",
                    AztecActionId::UnlockAccount,
                    "Unlock Aztec Account",
                    "Start the sandboxed helper and unlock your encrypted SQLCipher account.",
                    "Unlock Account",
                    true,
                )
            } else if s.needs_reconcile {
                (
                    AztecWorkspacePhase::ReconcileRequired,
                    "Reconciliation Required",
                    "warning",
                    AztecActionId::ReconcilePendingTx,
                    "Reconcile Unknown Transaction Outcome",
                    "A prior submission ended with an unknown outcome. Reconcile before initiating new spends.",
                    "Reconcile Now",
                    true,
                )
            } else if s.p256_local_key_missing {
                (
                    AztecWorkspacePhase::KeyRepairNeeded,
                    "Local Signing Key Missing",
                    "warning",
                    AztecActionId::RepairLocalKey,
                    "Restore .cloakaztec Backup",
                    "Local hardware/keychain signing key is missing. Restore an encrypted .cloakaztec backup.",
                    "Restore Backup",
                    true,
                )
            } else if s.pending_claim_count > 0 {
                (
                    AztecWorkspacePhase::BridgeClaimReady,
                    "Bridge Deposit Ready to Claim",
                    "accent",
                    AztecActionId::ClaimBridgeDeposit,
                    "Claim Pending L1→L2 Bridge Deposit",
                    "Claim your prepared L1→L2 bridge deposit into shielded L2 notes.",
                    "Claim Deposit",
                    true,
                )
            } else if s.funded_token_count == 0 {
                (
                    AztecWorkspacePhase::FundingNeeded,
                    "Account Unfunded",
                    "neutral",
                    AztecActionId::FundPrivateDai,
                    "Fund Private Oxide DAI or Sync",
                    "Sync notes or prepare an L1→L2 bridge / Revolut zkTLS handoff to fund shielded notes.",
                    "Sync Balances",
                    false,
                )
            } else {
                (
                    AztecWorkspacePhase::ReadyToTransact,
                    "Ready for Shielded Transfers",
                    "success",
                    AztecActionId::SendShielded,
                    "Send Shielded Transfer",
                    "Your Aztec account is synced and funded. Send privately or inspect zk.money links.",
                    "Send Privately",
                    true,
                )
            };

        let mut nodes = Vec::new();
        let push = |nodes: &mut Vec<AztecActionNode>,
                    id: AztecActionId,
                    surface: &str,
                    title: &str,
                    blockers: Vec<String>,
                    hint: &str,
                    agent: bool,
                    complete: bool| {
            let state = if s.busy && id == rec_id {
                AztecActionState::Busy
            } else if !blockers.is_empty() {
                AztecActionState::Blocked
            } else if complete {
                AztecActionState::Complete
            } else if id == rec_id {
                AztecActionState::Recommended
            } else {
                AztecActionState::Ready
            };
            nodes.push(AztecActionNode {
                id,
                surface: surface.into(),
                title: title.into(),
                state,
                agent_can_drive: agent,
                blockers,
                unblock_hint: hint.into(),
            });
        };

        let mut helper_blockers = Vec::new();
        if !helper_ready {
            helper_blockers.push("Install anon_funds_aztec runtime pack first.".into());
        }
        let mut open_blockers = helper_blockers.clone();
        if !s.account_open {
            open_blockers.push("Create or unlock your Aztec account first.".into());
        }
        let mut send_blockers = open_blockers.clone();
        if !network_ready {
            send_blockers.push("Active Tor circuit (or Local Sandbox) is required.".into());
        }
        if s.needs_reconcile {
            send_blockers.push("Reconcile pending unknown-outcome transaction first.".into());
        }
        if s.funded_token_count == 0 {
            send_blockers.push("No funded shielded token balance synced yet.".into());
        }

        push(
            &mut nodes,
            AztecActionId::InstallRuntimePack,
            "Runtime",
            "Verify & Install Aztec Pack",
            if s.offline_session_enforced && !helper_ready {
                vec!["Offline Session blocks downloading optional packs.".into()]
            } else {
                Vec::new()
            },
            "Download SHA-256-pinned anon_funds_aztec in Settings → Runtime Packs.",
            false,
            helper_ready,
        );
        push(
            &mut nodes,
            AztecActionId::CreateOrRestoreAccount,
            "Custody",
            "Create or Restore Account",
            helper_blockers.clone(),
            "Run Create Account or Restore .cloakaztec in Private → Aztec.",
            false,
            s.has_wallet,
        );
        push(
            &mut nodes,
            AztecActionId::SyncBalances,
            "Wallet",
            "Sync Shielded Notes",
            {
                let mut b = open_blockers.clone();
                if !network_ready {
                    b.push("Enable Tor or use Local Sandbox.".into());
                }
                b
            },
            "Click Sync Notes to refresh shielded balances through Cloak's Tor broker.",
            false,
            s.funded_token_count > 0,
        );
        push(
            &mut nodes,
            AztecActionId::SendShielded,
            "Wallet",
            "Send Shielded Transfer",
            send_blockers,
            "Prepare transfer, review destination & fee, and authorize with owner presence.",
            false,
            false,
        );
        push(
            &mut nodes,
            AztecActionId::InspectZkMoneyLink,
            "zk.money",
            "Inspect wallet.zk.money Link",
            Vec::new(),
            "Decode any wallet.zk.money/request# or /paylink# URL offline with zero keys.",
            true,
            false,
        );
        push(
            &mut nodes,
            AztecActionId::VerifyOxideEnclave,
            "zk.money",
            "Verify Oxide Nitro Enclave (PCR0)",
            if !s.online || !s.tor_available || s.offline_session_enforced {
                vec!["Requires online Tor posture for L1 TeeRegistry eth_call.".into()]
            } else {
                Vec::new()
            },
            "Verify on-chain TeeRegistry.PCR0_HASH() and DAI portal capacity over Tor.",
            false,
            s.oxide_verified,
        );
        push(
            &mut nodes,
            AztecActionId::ExportEncryptedBackup,
            "Custody",
            "Export Encrypted .cloakaztec Backup",
            open_blockers.clone(),
            "Export a passphrase-protected (>= 12 chars) 0600 .cloakaztec backup.",
            false,
            false,
        );
        push(
            &mut nodes,
            AztecActionId::RevolutZkTlsHandoff,
            "Companion",
            "Revolut → zkTLS Mobile Handoff",
            if !network_ready {
                vec!["Requires Tor-routed online posture and paired Regents Mobile.".into()]
            } else {
                Vec::new()
            },
            "Create a banking-PII-scrubbed handoff QR and verify cryptographic zkTLS proof before settling.",
            false,
            false,
        );

        Self {
            phase,
            phase_title: phase_title.into(),
            phase_tone: phase_tone.into(),
            recommended_action_id: rec_id,
            recommended_title: rec_title.into(),
            recommended_summary: rec_summary.into(),
            recommended_cta: rec_cta.into(),
            requires_human_in_cloak: human_req,
            nodes,
        }
    }

    pub fn to_agent_json(
        &self,
        input: &AztecActionGraphInput,
        inspected_link: Option<&ZkMoneyInspectedLink>,
        funding_quote: Option<&crate::aztec::zkmoney::ZkMoneyFundingQuote>,
    ) -> Value {
        json!({
            "domain": "aztec_zkmoney",
            "network": input.network.wire_name(),
            "mainnetLocked": !AZTEC_MAINNET_AUDITED,
            "bn254Advisory": "Aztec UltraHonk uses BN254; keep shielded preview balances modest.",
            "phase": self.phase,
            "phaseTitle": self.phase_title,
            "recommendedAction": {
                "id": self.recommended_action_id,
                "title": self.recommended_title,
                "summary": self.recommended_summary,
                "cta": self.recommended_cta,
                "requiresHumanInCloak": self.requires_human_in_cloak,
            },
            "readiness": {
                "packInstalled": input.pack_installed,
                "helperPresent": input.has_local_helper_binary,
                "hasWallet": input.has_wallet,
                "accountOpen": input.account_open,
                "needsReconcile": input.needs_reconcile,
                "oxideVerified": input.oxide_verified,
                "pendingHandoffCount": input.pending_handoff_count,
                "torAvailable": input.tor_available,
            },
            "pinnedZkMoneyV6": {
                "profileId": ZkMoneyProfile::PROFILE_ID,
                "ensDomain": ZkMoneyProfile::ENS_DOMAIN,
                "testnetEnsDomain": ZkMoneyProfile::TESTNET_ENS_DOMAIN,
                "rollupVersion": ZkMoneyProfile::ROLLUP_VERSION,
                "teeRegistry": ZkMoneyProfile::TEE_REGISTRY,
                "daiPortalAddress": ZkMoneyProfile::DAI_PORTAL_ADDRESS,
                "earlyLaunchCapUsd": ZkMoneyProfile::EARLY_LAUNCH_CAP_USD,
            },
            "actionGraph": self.nodes,
            "inspectedLink": inspected_link,
            "fundingQuote": funding_quote,
            "privacyBoundary": "Read-only status. Zero private keys, zero decrypted balances, zero signing authority.",
        })
    }
}

/// Secret-free persisted summary written by `DesktopService` for read-only MCP status queries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecPersistedStatusSummary {
    pub schema_version: u32,
    pub network: AztecNetwork,
    pub has_wallet: bool,
    pub account_open: bool,
    pub needs_reconcile: bool,
    pub funded_token_count: usize,
    pub pending_claim_count: usize,
    pub active_authwit_count: usize,
    pub oxide_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_pcr0_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

pub fn default_aztec_status_path(data_dir: &Path) -> PathBuf {
    data_dir.join("aztec").join("status.json")
}

/// Strictly side-effect-free read of non-secret Aztec workspace readiness summary.
pub fn load_aztec_status_read_only(data_dir: &Path) -> AztecPersistedStatusSummary {
    OwnerOnlyJournal::<AztecPersistedStatusSummary>::new(default_aztec_status_path(data_dir))
        .load_read_only()
        .unwrap_or_default()
}

pub fn save_aztec_status_summary(
    data_dir: &Path,
    summary: AztecPersistedStatusSummary,
) -> std::io::Result<()> {
    OwnerOnlyJournal::<AztecPersistedStatusSummary>::new(default_aztec_status_path(data_dir))
        .mutate(|slot| {
            *slot = summary;
            Ok(())
        })
}
