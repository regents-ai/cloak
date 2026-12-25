//! Private rail identities, transport and network posture shared by host applications.
//! A ready network is never authorization to sign or submit a payment.

use crate::seal::SEAL_MAINNET_AUDITED;
use crate::security_profile::SecurityProfile;
use crate::zama::ZAMA_MAINNET_AUDITED;
use serde::{Deserialize, Serialize};

pub const PQAI_MAINNET_LOCKED: bool = true;
pub const AZTEC_MAINNET_LOCKED: bool = true;
pub const SEAL_MAINNET_LOCKED: bool = !SEAL_MAINNET_AUDITED;
pub const ZAMA_MAINNET_LOCKED: bool = !ZAMA_MAINNET_AUDITED;
pub const ZCASH_MAINNET_LOCKED: bool = true;
pub const HEGOTA_DEVNET_CHAIN_ID: u64 = 705_632_405;
pub const HARDWARE_SIGNER_BOUNDARY_NOTICE: &str = concat!(
    "Native 3-OS USB HID transport and protocol framing (Ledger 0x04/0x0C, Trezor 452/464) ",
    "are wired in cloak-wallet and still awaiting independent physical device bench verification. ",
    "Hardware-derived 0zk custody seals derived keys locally and does not prove 0zk spends on the device screen."
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivateFundsRailId {
    Overview,
    PrivacyPoolsV2,
    Railgun,
    Zcash,
    PqaiEthereum,
    Tacit,
    Seal,
    Aztec,
    Zama,
    Monerium,
    GnosisVpn,
    Coinbase,
    NativeSignerDefi,
}

impl PrivateFundsRailId {
    pub const ALL: &'static [Self] = &[
        Self::Overview,
        Self::PrivacyPoolsV2,
        Self::Railgun,
        Self::Zcash,
        Self::PqaiEthereum,
        Self::Tacit,
        Self::Seal,
        Self::Aztec,
        Self::Zama,
        Self::Monerium,
        Self::GnosisVpn,
        Self::Coinbase,
        Self::NativeSignerDefi,
    ];
    pub const RAILS_ONLY: &'static [Self] = Self::ALL.split_first().unwrap().1;

    pub const fn key(self) -> &'static str {
        PRIVATE_RAIL_SPECS[self as usize].key
    }

    pub const fn spec(self) -> &'static PrivateRailSpec {
        &PRIVATE_RAIL_SPECS[self as usize]
    }

    pub const fn is_evm_rail(self) -> bool {
        matches!(
            self,
            Self::PrivacyPoolsV2
                | Self::Railgun
                | Self::Tacit
                | Self::Seal
                | Self::Zama
                | Self::Monerium
                | Self::NativeSignerDefi
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivateTransportPolicy {
    MandatoryTor,
    AllModesOnly,
    HoprMixnetIndependent,
    OfflineDevnetPreview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivateRailSpec {
    pub id: PrivateFundsRailId,
    pub key: &'static str,
    pub title: &'static str,
    pub short_label: &'static str,
    pub network_label: &'static str,
    pub transport_policy: PrivateTransportPolicy,
    pub mainnet_compile_locked: bool,
    pub summary: &'static str,
    pub privacy_disclosure: &'static str,
    pub agent_context: &'static str,
    pub list_heading: Option<&'static str>,
    pub list_empty: &'static str,
}

macro_rules! rail_specs {
    ($(($id:ident, $key:literal, $title:literal, $short:literal, $net:literal, $tp:ident,
        $lk:expr, $sum:literal, $disc:literal, $ag:literal, $lh:expr, $le:literal)),* $(,)?) => {
        [$(PrivateRailSpec {
            id: PrivateFundsRailId::$id,
            key: $key,
            title: $title,
            short_label: $short,
            network_label: $net,
            transport_policy: PrivateTransportPolicy::$tp,
            mainnet_compile_locked: $lk,
            summary: $sum,
            privacy_disclosure: $disc,
            agent_context: $ag,
            list_heading: $lh,
            list_empty: $le,
        }),*]
    };
}

pub const PRIVATE_RAIL_SPECS: [PrivateRailSpec; 13] = rail_specs![
    (
        Overview,
        "overview",
        "Private Funds Overview",
        "Overview",
        "12 Unified Rails",
        MandatoryTor,
        false,
        "View balances, check rail status, fund AI, and manage encrypted vault backups.",
        "Private Funds enforces its own Tor policy and locks on switch, leave, or offline.",
        "Unified Private Funds overview across 12 rails: balances, rail health, \
         Relay.link swaps/funding/bridge, and .cloakvault recovery.",
        None,
        ""
    ),
    (
        PrivacyPoolsV2,
        "privacy-pools-v2",
        "Privacy Pools v2 (0xbow)",
        "Privacy Pools v2",
        "Base · ETH · Sepolia",
        MandatoryTor,
        false,
        "Shield, transfer, and withdraw privately over Tor with compliance screening.",
        "Per-tx isolated Tor circuits and bulk-only screening; Ragequit exits publicly.",
        "0xbow Privacy Pools v2 on Base/ETH/Sepolia: Tor-only shield/transfer/relayed \
         withdraw, bulk ASP screening, .eth ENS, and public Ragequit.",
        Some("Shielded Notes & Activity"),
        "Zero Privacy Pools v2 notes on this network"
    ),
    (
        Railgun,
        "railgun",
        "RAILGUN (0zk)",
        "RAILGUN",
        "Mainnet Opt-In · Tor",
        MandatoryTor,
        false,
        "Private EVM balances, shielded sends, and owner-approved viewing keys over Tor.",
        "Viewing keys require owner presence and clear immediately on lock or rail switch.",
        "RAILGUN 0zk via Kohaku: shielded balances, local Proof-of-Innocence (PoI), \
         ENS linkability guard, and ephemeral viewing keys.",
        Some("Shielded Activity & PoI Recovery"),
        "No RAILGUN shielded activity recorded"
    ),
    (
        Zcash,
        "zcash",
        "Zcash (ZEC)",
        "Zcash (ZEC)",
        "Testnet Beta · Orchard",
        MandatoryTor,
        ZCASH_MAINNET_LOCKED,
        "Shielded-only Zcash wallet with unified private addresses over Tor.",
        "Shielded addresses only; separate 24-word vault locks when Tor stops or goes offline.",
        "Pinned cloak-zcash-wallet sidecar using Orchard Unified Addresses and exact \
         zatoshis; zero transparent t-addresses; mainnet compile-locked.",
        Some("Orchard Notes & Activity"),
        "No shielded ZEC notes synced yet"
    ),
    (
        PqaiEthereum,
        "pqai-ethereum",
        "PQAI Ethereum",
        "PQAI Ethereum",
        "hegota-devnet-0 · EIP-8182",
        OfflineDevnetPreview,
        PQAI_MAINNET_LOCKED,
        "Offline preview for post-quantum Ethereum devnet testing and dry-run transactions.",
        "Public mainnets and testnets are locked off; devnet preview only.",
        "Hegota devnet-0 (Chain 705632405, EIP-8141) and offline EIP-8182 6-frame dry-runs; \
         Mainnet (1), Base (8453), Sepolia (11155111) compile-locked off.",
        Some("Tracked PQ Profiles & Devnets"),
        "No PQAI devnet profiles"
    ),
    (
        Tacit,
        "tacit",
        "Tacit",
        "Tacit",
        "Starfish Beta · Ethereum",
        MandatoryTor,
        false,
        "Check Starfish via Tor or inspect public archives offline.",
        "Network checks use Tor.",
        "Saved bookmarks, recovery notices and ERC-8810 checks. Public totals do not show a wallet balance.",
        Some("Starfish Beta & ERC-8810"),
        "No bookmarks saved"
    ),
    (
        Seal,
        "seal-sepolia",
        "SEAL (Sepolia)",
        "SEAL (Sepolia)",
        "Sepolia Preview · Hash-Based SNARK",
        MandatoryTor,
        SEAL_MAINNET_LOCKED,
        "Testnet preview for private payments, 12 Sepolia positions, and Aave Earn over Tor.",
        "Mainnet is locked off; 0600 encrypted backups verify against the pinned SEAL runtime.",
        "Sepolia hash-based SNARK pool (zero ASPs, 12 positions), Aave V3 Earn, peer \
         payments, and 0600 encrypted backups against pinned seal-mono-repo deployment.",
        Some("Private Cash, Aave Earn & Peer Payments"),
        "No Sepolia SEAL positions synced"
    ),
    (
        Aztec,
        "aztec-zkmoney",
        "Aztec · zk.money · Revolut zkTLS",
        "Aztec · zkTLS",
        "Sandbox / Testnet Alpha",
        MandatoryTor,
        AZTEC_MAINNET_LOCKED,
        "Testnet preview for Aztec private notes, backups, and mobile zkTLS handoff.",
        "Mainnet is locked off; banking secrets, card numbers, and account IDs are blocked.",
        "Preview Aztec notes, .cloakaztec encrypted backup, and 4-step Revolut -> zkTLS \
         mobile handoff with strict PII/wire-sim blocking.",
        Some("Aztec Notes & Mobile Handoffs"),
        "No Aztec notes or handoff sessions"
    ),
    (
        Zama,
        "zama-sepolia",
        "Zama (v1 Sepolia)",
        "Zama",
        "Sepolia Preview · Normal Web",
        AllModesOnly,
        ZAMA_MAINNET_LOCKED,
        "Testnet preview for confidential token balances with hidden amounts.",
        "Amounts stay encrypted while wallet addresses stay public; requires Normal Web.",
        "Zama fhEVM v1 Sepolia: confidential ERC-20 wrap, 2-phase unwrap reconciliation, \
         and 3-category ACL grants; requires Normal Web.",
        Some("Confidential Operations & Access Grants"),
        "No Zama operations or grants recorded"
    ),
    (
        Monerium,
        "monerium-sepa",
        "Monerium (SEPA IBAN ↔ EURe)",
        "Monerium",
        "Sandbox Default · API v2",
        AllModesOnly,
        false,
        "Connect a self-custody euro IBAN to move between bank transfers and on-chain EURe.",
        "Identity-linked bank account requires Normal Web and Private Funds Tor; defaults to Sandbox until you opt into Live.",
        "Monerium API v2: OAuth PKCE + SIWE over mandatory Tor, IBAN MOD-97 validation, \
         exact EUR cents, durable daily cap, and ERC-7730 clear-signing.",
        Some("SEPA Instant Orders & Reconciliation"),
        "No Monerium orders recorded"
    ),
    (
        GnosisVpn,
        "gnosis-vpn-hopr",
        "Gnosis VPN (HOPR Mixnet)",
        "Gnosis VPN",
        "HOPR Mixnet · Gnosis",
        HoprMixnetIndependent,
        false,
        "Route traffic through the decentralized HOPR mixnet using a verified local client.",
        "HOPR mixnet is separate from Cloak Tor, requires Normal Web, and stops when Offline.",
        "SHA-256 pinned gnosis_vpn-{ctl,root,worker} sidecars, HOPR exit selection, \
         Safe/wxHOPR/PIX funding checks, independent of Cloak Tor.",
        Some("HOPR Mixnet Exit Destinations"),
        "No HOPR exit destinations discovered"
    ),
    (
        Coinbase,
        "coinbase",
        "Coinbase CLI (Device Login)",
        "Coinbase CLI",
        "Custodial · Normal Web",
        AllModesOnly,
        false,
        "Check Coinbase Spot balances, agent spend limits, and approve agent trades or x402 payments.",
        "Custodial KYC Coinbase account over direct HTTPS (Normal Web); sign in via Device Login without storing API keys.",
        "Official @coinbase/coinbase-cli Device Login session: read-only Spot balances and \
         agent-controls guardrails, plus owner-approved orders create and x402 pay proposals.",
        Some("Coinbase Spot Balances & Agent Proposals"),
        "Sign in with Coinbase CLI Device Login above to view Spot balances"
    ),
    (
        NativeSignerDefi,
        "native-signer-defi",
        "Native Signer & Local DeFi",
        "Signer & DeFi",
        "Safe v1.4.1 · ERC-7730",
        MandatoryTor,
        false,
        "Review and sign transactions clearly, revoke token approvals, and connect USB hardware wallets.",
        "Every transaction is decoded locally in native UI before you approve it.",
        "4-state Allowance Revoker, Safe v1.4.1 + Zodiac spend caps, 4 local DeFi modules, \
         USB HID Ledger/Trezor framing, ERC-7730 clear-signing, zero webview.",
        None,
        ""
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateFundsPostureDecision {
    pub network_allowed: bool,
    pub writes_allowed: bool,
    pub uses_private_funds_tor: bool,
    pub requires_hard_teardown: bool,
    pub status_code: &'static str,
    pub headline: String,
    pub detail: String,
}

impl PrivateFundsPostureDecision {
    pub const fn short_human_status(&self) -> &'static str {
        match self.status_code.as_bytes() {
            b"offline_session_enforced" => "Offline",
            b"local_only_profile" => "Local only",
            b"surface_locked" => "Locked",
            b"offline_devnet_preview" => "Devnet preview",
            b"private_funds_tor_required" => "Tor required",
            b"tor_ready" => "Tor proxy reachable",
            b"all_modes_required" => "Cloud allowed only",
            b"monerium_prod_gate" => "Prod opt-in",
            b"all_modes_ready" => "Ready",
            b"hopr_mixnet_ready" => "HOPR ready",
            _ => "Unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PostureEvalInput<'a> {
    pub rail: PrivateFundsRailId,
    pub profile: SecurityProfile,
    pub offline_enforced: bool,
    pub private_funds_tor_available: bool,
    pub locked: bool,
    pub lock_reason: Option<&'a str>,
    pub monerium_is_production: bool,
    pub monerium_prod_opted_in: bool,
    pub is_consequential_write: bool,
}

fn decision(
    flags: [bool; 4],
    code: &'static str,
    headline: &str,
    detail: &str,
) -> PrivateFundsPostureDecision {
    PrivateFundsPostureDecision {
        network_allowed: flags[0],
        writes_allowed: flags[1],
        uses_private_funds_tor: flags[2],
        requires_hard_teardown: flags[3],
        status_code: code,
        headline: headline.into(),
        detail: detail.into(),
    }
}

pub fn evaluate_private_funds_posture(i: &PostureEvalInput<'_>) -> PrivateFundsPostureDecision {
    evaluate_private_funds_posture_with_monerium_tor(i, true)
}

pub fn evaluate_private_funds_posture_with_monerium_tor(
    i: &PostureEvalInput<'_>,
    monerium_prefer_tor: bool,
) -> PrivateFundsPostureDecision {
    use PrivateTransportPolicy::*;
    let spec = i.rail.spec();
    if i.offline_enforced {
        return decision(
            [false, false, false, true],
            "offline_session_enforced",
            "Offline Session active — Private Funds networking stopped",
            "Active rails, HOPR tunnels, and clipboard secrets are cleared until Offline ends.",
        );
    }
    if i.profile == SecurityProfile::LocalOnly {
        let preview = spec.transport_policy == OfflineDevnetPreview;
        let (head, det) = if preview {
            (
                "Local only — offline structural dry-run available",
                "Zero network calls; offline EIP-8182 dry-runs remain readable.",
            )
        } else {
            (
                "Local only — Private Funds network access paused",
                "Live sessions tear down in Local only. Switch Connections to resume.",
            )
        };
        return decision(
            [false, false, false, !preview],
            "local_only_profile",
            head,
            det,
        );
    }
    if i.locked {
        return decision(
            [false, false, false, false],
            "surface_locked",
            "Private Funds locked",
            i.lock_reason
                .unwrap_or("Unlock with fresh owner presence to resume."),
        );
    }
    let tor = i.private_funds_tor_available;
    match spec.transport_policy {
        OfflineDevnetPreview => decision(
            [false, false, false, false],
            "offline_devnet_preview",
            "Devnet preview · Mainnet compile-locked off",
            "Zero background network calls; Mainnet (1), Base (8453), and Sepolia blocked.",
        ),
        MandatoryTor if !tor => decision(
            [false, false, false, false],
            "private_funds_tor_required",
            "Private Funds Tor circuit required",
            "Blocks requests instead of clearnet downgrade (separate from AI-token Tor).",
        ),
        MandatoryTor => decision(
            [true, true, true, false],
            "tor_ready",
            "Private Funds Tor proxy reachable",
            "This check only confirms proxy access. It can’t verify a separate circuit for each operation.",
        ),
        AllModesOnly | HoprMixnetIndependent if i.profile != SecurityProfile::PrivateCloud => {
            decision(
                [false, false, false, false],
                "all_modes_required",
                "Paused in Anonymous cloud",
                spec.privacy_disclosure,
            )
        }
        AllModesOnly
            if i.rail == PrivateFundsRailId::Monerium && monerium_prefer_tor && !tor =>
        {
            decision(
                [false, false, false, false],
                "private_funds_tor_required",
                "Private Funds Tor circuit required",
                "Blocks Monerium requests instead of clearnet downgrade (separate from AI-token Tor).",
            )
        }
        AllModesOnly
            if i.rail == PrivateFundsRailId::Monerium
                && i.monerium_is_production
                && i.is_consequential_write
                && !i.monerium_prod_opted_in =>
        {
            decision(
                [true, false, monerium_prefer_tor && tor, false],
                "monerium_prod_gate",
                "Production EUR transfer locked until explicit opt-in",
                "Sandbox (api.monerium.dev) is default; enable Prod opt-in for live EUR.",
            )
        }
        AllModesOnly if i.rail == PrivateFundsRailId::Monerium && !monerium_prefer_tor => {
            decision(
                [true, true, false, false],
                "all_modes_ready",
                "Cloud allowed · Direct HTTPS (Monerium Tor off)",
                "Monerium direct HTTPS enabled (required if Production blocks Tor exits). Shielded pools still require Tor.",
            )
        }
        AllModesOnly if i.rail == PrivateFundsRailId::Coinbase => decision(
            [true, true, false, false],
            "all_modes_ready",
            "Normal Web · Direct HTTPS (Coinbase CLI)",
            spec.privacy_disclosure,
        ),
        AllModesOnly => decision(
            [true, true, tor, false],
            "all_modes_ready",
            if tor {
                "Cloud allowed · Tor proxy reachable"
            } else {
                "Cloud allowed · Direct HTTPS (start Tor for IP isolation)"
            },
            spec.privacy_disclosure,
        ),
        HoprMixnetIndependent => decision(
            [true, true, false, false],
            "hopr_mixnet_ready",
            "HOPR Mixnet ready (separate from Cloak Tor)",
            "Routes OS tunnel over HOPR relays; disconnects on Local only or Offline.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starfish_read_policy_agrees_with_the_tor_client() {
        for profile in SecurityProfile::ALL {
            for offline in [false, true] {
                for tor in [None, Some("socks5h://127.0.0.1:9050")] {
                    let posture = evaluate_private_funds_posture(&PostureEvalInput {
                        rail: PrivateFundsRailId::Tacit,
                        profile,
                        offline_enforced: offline,
                        private_funds_tor_available: tor.is_some(),
                        locked: false,
                        lock_reason: None,
                        monerium_is_production: false,
                        monerium_prod_opted_in: false,
                        is_consequential_write: false,
                    });
                    let client = crate::starfish_live::enforce_tor_policy(profile, offline, tor);
                    let allowed = !offline && profile != SecurityProfile::LocalOnly && tor.is_some();
                    assert_eq!(posture.network_allowed, allowed);
                    assert_eq!(client.is_ok(), allowed);
                    if allowed {
                        assert!(posture.uses_private_funds_tor);
                    }
                }
            }
        }
    }
}
