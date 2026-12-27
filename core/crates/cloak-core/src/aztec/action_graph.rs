//! Deterministic human + agent Action Graph for `Private → Aztec` and `zk.money`,
//! plus secret-free persisted status summary for side-effect-free MCP inspection.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::aztec::zkmoney::{ZkMoneyFundingQuote, ZkMoneyInspectedLink, ZkMoneyProfile};
use crate::integration_kit::TypedStore;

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

type PhaseSpec = (
    AztecWorkspacePhase,
    &'static str,
    &'static str,
    AztecActionId,
    &'static str,
    &'static str,
    &'static str,
    bool,
);

fn resolve_phase(s: &AztecActionGraphInput, helper_ready: bool, network_ready: bool) -> PhaseSpec {
    use AztecActionId as A;
    use AztecWorkspacePhase as P;
    if !s.network.is_mainnet_allowed() {
        (
            P::OfflineBlocked,
            "Mainnet Locked",
            "warning",
            A::EnableNetwork,
            "Switch to Testnet Alpha or Local Sandbox",
            "Aztec mainnet L2 signing is locked off until security audit completes.",
            "Switch to Testnet Alpha",
            true,
        )
    } else if s.pack_busy {
        (
            P::RuntimeInstalling,
            "Installing Aztec Pack",
            "neutral",
            A::InstallRuntimePack,
            "Wait for Aztec runtime pack download",
            "Downloading and verifying SHA-256 pins for anon_funds_aztec.",
            "Installing…",
            true,
        )
    } else if !helper_ready {
        (
            P::RuntimeMissing,
            "Runtime Pack Required",
            "warning",
            A::InstallRuntimePack,
            "Install Aztec Private Runtime Pack",
            "Install the verified Aztec runtime pack over Tor before creating or unlocking an account.",
            "Install Runtime Pack",
            true,
        )
    } else if !network_ready {
        (
            P::OfflineBlocked,
            "Network / Tor Required",
            "warning",
            A::EnableNetwork,
            "Enable Tor or switch to Local Sandbox",
            "Testnet Alpha requires Private Cloud / Anon Cloud with an active Tor circuit (clearnet fallback blocked).",
            "Check Tor Posture",
            true,
        )
    } else if !s.has_wallet {
        (
            P::AccountNeeded,
            "No Aztec Account Yet",
            "neutral",
            A::CreateOrRestoreAccount,
            "Create or Restore an Aztec Account",
            "Create a local encrypted SQLCipher Aztec account or restore an encrypted .cloakaztec backup.",
            "Create Aztec Account",
            true,
        )
    } else if !s.account_open {
        (
            P::AccountLocked,
            "Account Locked",
            "neutral",
            A::UnlockAccount,
            "Unlock Aztec Account",
            "Start the sandboxed helper and unlock your encrypted SQLCipher account.",
            "Unlock Account",
            true,
        )
    } else if s.needs_reconcile {
        (
            P::ReconcileRequired,
            "Reconciliation Required",
            "warning",
            A::ReconcilePendingTx,
            "Reconcile Unknown Transaction Outcome",
            "A prior submission ended with an unknown outcome. Reconcile before initiating new spends.",
            "Reconcile Now",
            true,
        )
    } else if s.p256_local_key_missing {
        (
            P::KeyRepairNeeded,
            "Local Signing Key Missing",
            "warning",
            A::RepairLocalKey,
            "Restore .cloakaztec Backup",
            "Local hardware/keychain signing key is missing. Restore an encrypted .cloakaztec backup.",
            "Restore Backup",
            true,
        )
    } else if s.pending_claim_count > 0 {
        (
            P::BridgeClaimReady,
            "Bridge Deposit Ready to Claim",
            "accent",
            A::ClaimBridgeDeposit,
            "Claim Pending L1→L2 Bridge Deposit",
            "Claim your prepared L1→L2 bridge deposit into shielded L2 notes.",
            "Claim Deposit",
            true,
        )
    } else if s.funded_token_count == 0 {
        (
            P::FundingNeeded,
            "Account Unfunded",
            "neutral",
            A::FundPrivateDai,
            "Fund Private Oxide DAI or Sync",
            "Sync notes or prepare an L1→L2 bridge / Revolut zkTLS handoff to fund shielded notes.",
            "Sync Balances",
            false,
        )
    } else {
        (
            P::ReadyToTransact,
            "Ready for Shielded Transfers",
            "success",
            A::SendShielded,
            "Send Shielded Transfer",
            "Your Aztec account is synced and funded. Send privately or inspect zk.money links.",
            "Send Privately",
            true,
        )
    }
}

fn vec_if(cond: bool, msg: &str) -> Vec<String> {
    if cond { vec![msg.into()] } else { Vec::new() }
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
            resolve_phase(s, helper_ready, network_ready);

        let helper_blk = vec_if(
            !helper_ready,
            "Install anon_funds_aztec runtime pack first.",
        );
        let mut open_blk = helper_blk.clone();
        if !s.account_open {
            open_blk.push("Create or unlock your Aztec account first.".into());
        }
        let mut sync_blk = open_blk.clone();
        if !network_ready {
            sync_blk.push("Enable Tor or use Local Sandbox.".into());
        }
        let mut send_blk = open_blk.clone();
        for (cond, msg) in [
            (
                !network_ready,
                "Active Tor circuit (or Local Sandbox) is required.",
            ),
            (
                s.needs_reconcile,
                "Reconcile pending unknown-outcome transaction first.",
            ),
            (
                s.funded_token_count == 0,
                "No funded shielded token balance synced yet.",
            ),
        ] {
            if cond {
                send_blk.push(msg.into());
            }
        }

        use AztecActionId as A;
        let specs = [
            (
                A::InstallRuntimePack,
                "Runtime",
                "Verify & Install Aztec Pack",
                vec_if(
                    s.offline_session_enforced && !helper_ready,
                    "Offline Session blocks downloading optional packs.",
                ),
                "Download SHA-256-pinned anon_funds_aztec in Settings → Runtime Packs.",
                false,
                helper_ready,
            ),
            (
                A::CreateOrRestoreAccount,
                "Custody",
                "Create or Restore Account",
                helper_blk,
                "Run Create Account or Restore .cloakaztec in Private → Aztec.",
                false,
                s.has_wallet,
            ),
            (
                A::SyncBalances,
                "Wallet",
                "Sync Shielded Notes",
                sync_blk,
                "Click Sync Notes to refresh shielded balances through Cloak's Tor broker.",
                false,
                s.funded_token_count > 0,
            ),
            (
                A::SendShielded,
                "Wallet",
                "Send Shielded Transfer",
                send_blk,
                "Prepare transfer, review destination & fee, and authorize with owner presence.",
                false,
                false,
            ),
            (
                A::InspectZkMoneyLink,
                "zk.money",
                "Inspect wallet.zk.money Link",
                Vec::new(),
                "Decode any wallet.zk.money/request# or /paylink# URL offline with zero keys.",
                true,
                false,
            ),
            (
                A::VerifyOxideEnclave,
                "zk.money",
                "Verify Oxide Nitro Enclave (PCR0)",
                vec_if(
                    !s.online || !s.tor_available || s.offline_session_enforced,
                    "Requires online Tor posture for L1 TeeRegistry eth_call.",
                ),
                "Verify on-chain TeeRegistry.PCR0_HASH() and DAI portal capacity over Tor.",
                false,
                s.oxide_verified,
            ),
            (
                A::ExportEncryptedBackup,
                "Custody",
                "Export Encrypted .cloakaztec Backup",
                open_blk,
                "Export a passphrase-protected (>= 12 chars) 0600 .cloakaztec backup.",
                false,
                false,
            ),
            (
                A::RevolutZkTlsHandoff,
                "Companion",
                "Revolut → zkTLS Mobile Handoff",
                vec_if(
                    !network_ready,
                    "Requires Tor-routed online posture and paired Regents Mobile.",
                ),
                "Create a banking-PII-scrubbed handoff QR and verify cryptographic zkTLS proof before settling.",
                false,
                false,
            ),
        ];
        let nodes = specs
            .into_iter()
            .map(|(id, surface, title, blockers, hint, agent, complete)| {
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
                AztecActionNode {
                    id,
                    surface: surface.into(),
                    title: title.into(),
                    state,
                    agent_can_drive: agent,
                    blockers,
                    unblock_hint: hint.into(),
                }
            })
            .collect();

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
        funding_quote: Option<&ZkMoneyFundingQuote>,
    ) -> Value {
        json!({
            "domain": "aztec_zkmoney", "network": input.network.wire_name(), "mainnetLocked": !AZTEC_MAINNET_AUDITED,
            "bn254Advisory": "Aztec UltraHonk uses BN254; keep shielded preview balances modest.",
            "phase": self.phase, "phaseTitle": self.phase_title,
            "recommendedAction": {
                "id": self.recommended_action_id, "title": self.recommended_title,
                "summary": self.recommended_summary, "cta": self.recommended_cta,
                "requiresHumanInCloak": self.requires_human_in_cloak,
            },
            "readiness": {
                "packInstalled": input.pack_installed, "helperPresent": input.has_local_helper_binary,
                "hasWallet": input.has_wallet, "accountOpen": input.account_open,
                "needsReconcile": input.needs_reconcile, "oxideVerified": input.oxide_verified,
                "pendingHandoffCount": input.pending_handoff_count, "torAvailable": input.tor_available,
            },
            "pinnedZkMoneyV6": {
                "profileId": ZkMoneyProfile::PROFILE_ID, "ensDomain": ZkMoneyProfile::ENS_DOMAIN,
                "testnetEnsDomain": ZkMoneyProfile::TESTNET_ENS_DOMAIN, "rollupVersion": ZkMoneyProfile::ROLLUP_VERSION,
                "teeRegistry": ZkMoneyProfile::TEE_REGISTRY, "daiPortalAddress": ZkMoneyProfile::DAI_PORTAL_ADDRESS,
                "earlyLaunchCapUsd": ZkMoneyProfile::EARLY_LAUNCH_CAP_USD,
            },
            "actionGraph": self.nodes, "inspectedLink": inspected_link, "fundingQuote": funding_quote,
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
    TypedStore::new(default_aztec_status_path(data_dir))
        .load_read_only()
        .unwrap_or_default()
}
pub fn save_aztec_status_summary(
    data_dir: &Path,
    summary: AztecPersistedStatusSummary,
) -> std::io::Result<()> {
    TypedStore::new(default_aztec_status_path(data_dir)).mutate(|slot| {
        *slot = summary;
        Ok(())
    })
}
