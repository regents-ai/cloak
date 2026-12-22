//! Reviewed Zama Protocol deployment snapshots (`zama-ai/protocol-registry`),
//! mandatory onchain `ConfidentialTokenWrappersRegistry` `isValid` verification,
//! and the 3-category `"Who can see or spend?"` access & observer policy model.

use serde::{Deserialize, Serialize};

use crate::zama::policy::{ZamaError, ZamaNetwork, validate_evm_address};

pub const SEPOLIA_WRAPPER_REGISTRY_ADDRESS: &str = "0x2f0750Bbb0A246059d80e94c454586a7F27a128e";
pub const MAINNET_WRAPPER_REGISTRY_ADDRESS: &str = "0xeb5015fF021DB115aCe010f23F55C2591059bBA0";
pub const SEPOLIA_ACL_CONTRACT_ADDRESS: &str = "0xf0Ffdc93b7E186bC2f8CB3dAA75D86d1930A433D";
pub const MAINNET_ACL_CONTRACT_ADDRESS: &str = "0xcA2E8f1F656CD25C01F05d0b243Ab1ecd4a8ffb6";
pub const SEPOLIA_DECRYPTION_VERIFYING_CONTRACT: &str = "0x5D8BD78e2ea6bbE41f26dFe9fdaEAa349e077478";
pub const MAINNET_DECRYPTION_VERIFYING_CONTRACT: &str = "0x0f6024a97684f7d90ddb0fAAD79cB15F2C888D24";
pub const SEPOLIA_USDC_ADDRESS: &str = "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238";
pub const MAINNET_USDC_ADDRESS: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaWrapperVerificationStatus {
    VerifiedValid,
    Revoked,
    Unregistered,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaCuratedAsset {
    pub asset_id: String,
    pub display_name: String,
    pub confidential_symbol: String,
    pub underlying_symbol: String,
    pub underlying_address: String,
    pub decimals: u8,
    pub network: ZamaNetwork,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_wrapper_address: Option<String>,
    pub verification_status: ZamaWrapperVerificationStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaDeploymentSnapshot {
    pub network: ZamaNetwork,
    pub chain_id: u64,
    pub registry_source: String,
    pub wrapper_registry_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acl_contract_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decryption_verifying_contract: Option<String>,
    pub default_chain_rpc_url: String,
    pub default_fhe_rpc_url: String,
    pub default_relayer_url: String,
    pub requires_relayer_api_key: bool,
    pub telemetry_mode: String,
    pub curated_assets: Vec<ZamaCuratedAsset>,
}

fn curated_usdc(asset_id: &str, display_name: &str, addr: &str, network: ZamaNetwork) -> ZamaCuratedAsset {
    ZamaCuratedAsset {
        asset_id: asset_id.into(), display_name: display_name.into(), confidential_symbol: "cUSDC".into(),
        underlying_symbol: "USDC".into(), underlying_address: addr.into(), decimals: 6, network,
        verified_wrapper_address: None, verification_status: ZamaWrapperVerificationStatus::Unverified,
    }
}

/// Returns Cloak's reviewed deployment snapshot for the requested Zama network.
pub fn reviewed_zama_deployment(network: ZamaNetwork) -> ZamaDeploymentSnapshot {
    let (source, reg, acl, dec, rpc, relayer, assets) = match network {
        ZamaNetwork::Sepolia => (
            "zama-ai/protocol-registry (testnet.json)",
            Some(SEPOLIA_WRAPPER_REGISTRY_ADDRESS),
            Some(SEPOLIA_ACL_CONTRACT_ADDRESS),
            Some(SEPOLIA_DECRYPTION_VERIFYING_CONTRACT),
            "https://ethereum-sepolia-rpc.publicnode.com",
            "https://relayer.testnet.zama.org",
            vec![curated_usdc("sepolia-cusdc", "Confidential USDC (Sepolia)", SEPOLIA_USDC_ADDRESS, network)],
        ),
        ZamaNetwork::EthereumMainnet => (
            "zama-ai/protocol-registry (mainnet.json)",
            Some(MAINNET_WRAPPER_REGISTRY_ADDRESS),
            Some(MAINNET_ACL_CONTRACT_ADDRESS),
            Some(MAINNET_DECRYPTION_VERIFYING_CONTRACT),
            "https://ethereum-rpc.publicnode.com",
            "https://relayer.mainnet.zama.org",
            vec![curated_usdc("mainnet-cusdc", "Confidential USDC", MAINNET_USDC_ADDRESS, network)],
        ),
        ZamaNetwork::PolygonMainnet => (
            "zama-ai/protocol-registry (mainnet.json — explicit wrapper review required)",
            None,
            None,
            None,
            "https://polygon-bor-rpc.publicnode.com",
            "https://relayer.mainnet.zama.org",
            Vec::new(),
        ),
    };
    ZamaDeploymentSnapshot {
        network,
        chain_id: network.chain_id(),
        registry_source: source.into(),
        wrapper_registry_address: reg.map(str::to_string),
        acl_contract_address: acl.map(str::to_string),
        decryption_verifying_contract: dec.map(str::to_string),
        default_chain_rpc_url: rpc.into(),
        default_fhe_rpc_url: rpc.into(),
        default_relayer_url: relayer.into(),
        requires_relayer_api_key: network.requires_relayer_api_key(),
        telemetry_mode: "off".into(),
        curated_assets: assets,
    }
}

/// Verifies an onchain `ConfidentialTokenWrappersRegistry` lookup (`(bool isValid, address wrapper)`).
pub fn verify_wrapper_registry_lookup(
    underlying_token: &str,
    registry_is_valid: bool,
    returned_wrapper: Option<&str>,
) -> Result<(ZamaWrapperVerificationStatus, Option<String>), ZamaError> {
    let _ = validate_evm_address(underlying_token, "underlyingToken")?;
    let Some(raw) = returned_wrapper.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((ZamaWrapperVerificationStatus::Unregistered, None));
    };
    let is_zero = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))
        .is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b == b'0'));
    if is_zero { return Ok((ZamaWrapperVerificationStatus::Unregistered, None)); }
    let valid_addr = validate_evm_address(raw, "wrapperAddress")?;
    let status = if registry_is_valid { ZamaWrapperVerificationStatus::VerifiedValid } else { ZamaWrapperVerificationStatus::Revoked };
    Ok((status, Some(valid_addr)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZamaGrantStatus {
    Active,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ZamaDecryptionScope {
    #[serde(rename_all = "camelCase")]
    ContractScoped { wrapper_address: String },
    WildcardAllContracts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaDecryptionGrant {
    pub grant_id: String,
    pub delegate_address: String,
    pub label: String,
    pub scope: ZamaDecryptionScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<i64>,
    pub status: ZamaGrantStatus,
    pub holder_revocable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaOperatorGrant {
    pub grant_id: String,
    pub operator_address: String,
    pub label: String,
    pub wrapper_address: String,
    pub valid_until_unix: i64,
    pub status: ZamaGrantStatus,
    pub holder_revocable: bool,
    pub budget_cap_caveat: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum ZamaTokenObserverPolicy {
    #[serde(rename_all = "camelCase")]
    NoneDetected { checked_at_block: u64, checked_at_rfc3339: String, holder_revocable: bool },
    #[serde(rename_all = "camelCase")]
    Appointed { observer_address: String, checked_at_block: u64, checked_at_rfc3339: String, holder_revocable: bool },
    #[serde(rename_all = "camelCase")]
    Unknown { reason: String, holder_revocable: bool },
}

impl ZamaTokenObserverPolicy {
    pub const fn is_holder_revocable(&self) -> bool { false }

    pub fn concise_summary(&self) -> String {
        match self {
            Self::NoneDetected { checked_at_block, checked_at_rfc3339, .. } => {
                format!("No wrapper observer detected (checked at block {checked_at_block}, {checked_at_rfc3339})")
            }
            Self::Appointed { observer_address, checked_at_block, checked_at_rfc3339, .. } => format!(
                "Wrapper-appointed observer {observer_address} (managed by token owner; \
                 checked at block {checked_at_block}, {checked_at_rfc3339})"
            ),
            Self::Unknown { reason, .. } => format!("Unknown ({reason})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZamaDisclosureSummary {
    pub amount_visibility: String,
    pub token_observers: String,
    pub public_information: String,
    pub encrypted_amount_signing_caveat: String,
}

pub fn build_zama_disclosure_summary(
    active_viewer_count: usize,
    observer_policy: &ZamaTokenObserverPolicy,
    is_public_boundary_transition: bool,
) -> ZamaDisclosureSummary {
    let amount_visibility = if is_public_boundary_transition {
        "Public conversion amount: entering or exiting a confidential wrapper reveals the converted amount onchain.".into()
    } else if active_viewer_count == 0 {
        "You can see confidential amounts (no delegated viewers currently active).".into()
    } else {
        format!("You and {active_viewer_count} authorized viewer(s) can see confidential amounts.")
    };
    ZamaDisclosureSummary {
        amount_visibility,
        token_observers: format!("Token observers: {}", observer_policy.concise_summary()),
        public_information: "Public information: sender/recipient addresses, wrapper contract, \
                             and transaction activity remain visible onchain.".into(),
        encrypted_amount_signing_caveat: concat!(
            "Confidential amounts are encrypted in the transaction payload; hardware-wallet screens alone ",
            "cannot independently verify the encrypted amount — review intent in Cloak."
        ).into(),
    }
}
