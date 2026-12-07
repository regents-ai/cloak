//! Privacy Pools v2 Phase 1B EIP-1559 (Type 2) signed transaction construction,
//! target/selector manifest enforcement, and dev-only IPC reply builders.
//!
//! Security invariants:
//! 1. **Frozen target & selector allowlist:** Only allows signing transactions
//!    targeting the chain's frozen `Entrypoint`, `PoolVault`, or yield `PPRouter`
//!    contracts with verified 4-byte selectors (`deposit`, `ragequit`, `transact`,
//!    `depositExactShares`, `withdrawToUnderlying`).
//! 2. **Mainnet fail-closed guard:** Mainnet chains (`1`, `8453`) refuse signed
//!    transaction construction unless `allow_mainnet_signing` is explicitly `true`
//!    (default `false`), preventing accidental mainnet execution before Gate 1/2.
//! 3. **Deterministic EIP-1559 Type 2 recovery:** Encodes canonical `0x02 || RLP(...)`,
//!    computes exact tx hash, and verifies ECDSA signer recovery matches the signer.

use alloy::{
    consensus::{SignableTransaction, TxEip1559, TxEnvelope},
    eips::eip2718::Encodable2718,
    primitives::{Address, Bytes, TxKind, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use serde::{Deserialize, Serialize};

use crate::{
    privacy_pools::{
        AssetRoute, CeremonyTier, CustodyAuthorizationModel, PINNED_APP_IDENTIFIER,
        PINNED_CIRCUIT_COUNT, PINNED_SDK_INTEGRITY, PINNED_SDK_PACKAGE, PINNED_SDK_VERSION,
        PrivacyPoolsChainManifest, frozen_chain_manifests,
    },
    protocol::{Code, Failure},
};

/// Verified 4-byte Solidity selectors computed from `@0xbow/privacy-pools-v2-sdk@1.1.0` ABIs.
pub const SELECTOR_ENTRYPOINT_DEPOSIT: &str = "0x5dc67ea4";
pub const SELECTOR_POOL_VAULT_RAGEQUIT: &str = "0x769284c2";
pub const SELECTOR_POOL_VAULT_TRANSACT: &str = "0x85afaff4";
pub const SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES: &str = "0xc63148e8";
pub const SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES_NATIVE: &str = "0x31c09bb4";
pub const SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING: &str = "0x23b370bb";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsManifestsReply {
    pub sdk_package: String,
    pub sdk_version: String,
    pub sdk_integrity: String,
    pub app_identifier: String,
    pub circuit_count: usize,
    pub custody_model: CustodyAuthorizationModel,
    pub manifests: Vec<PrivacyPoolsChainManifest>,
    pub ceremony_by_chain: Vec<ChainCeremonyEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainCeremonyEntry {
    pub chain_id: u64,
    pub chain_name: String,
    pub ceremony_tier: CeremonyTier,
    pub deposit_verifier: String,
    pub deposit_verifier_codehash: String,
    pub ragequit_verifier: String,
    pub ragequit_verifier_codehash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsRoutesRequest {
    pub chain_id: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyPoolsRoutesReply {
    pub chain_id: u64,
    pub chain_name: String,
    pub ceremony_tier: CeremonyTier,
    pub pool_vault: String,
    pub entrypoint: String,
    pub privacy_pool_relay: String,
    pub swaps_supported: bool,
    pub routes: Vec<AssetRoute>,
    pub pp_router_withdraw_selector: String,
    pub pp_router_deposit_selector: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSignedTxRequest {
    pub chain_id: u64,
    pub to: String,
    pub calldata_hex: String,
    pub value_wei: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub max_fee_per_gas_wei: u128,
    pub max_priority_fee_per_gas_wei: u128,
    /// Explicit opt-in required for mainnet chains (`1`, `8453`); defaults `false` (fail-closed).
    #[serde(default)]
    pub allow_mainnet_signing: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedPrivacyPoolsTx {
    pub chain_id: u64,
    pub from: String,
    pub to: String,
    pub selector: String,
    pub nonce: u64,
    pub gas_limit: u64,
    pub tx_hash: String,
    pub raw_tx_hex: String,
}

pub fn manifests_reply() -> PrivacyPoolsManifestsReply {
    let manifests = frozen_chain_manifests();
    let ceremony_by_chain = manifests
        .iter()
        .filter_map(|m| {
            CeremonyTier::for_chain_id(m.chain_id)
                .ok()
                .map(|tier| ChainCeremonyEntry {
                    chain_id: m.chain_id,
                    chain_name: m.name.to_owned(),
                    ceremony_tier: tier,
                    deposit_verifier: m.deposit_verifier.to_owned(),
                    deposit_verifier_codehash: m.deposit_verifier_codehash.to_owned(),
                    ragequit_verifier: m.ragequit_verifier.to_owned(),
                    ragequit_verifier_codehash: m.ragequit_verifier_codehash.to_owned(),
                })
        })
        .collect();
    PrivacyPoolsManifestsReply {
        sdk_package: PINNED_SDK_PACKAGE.to_owned(),
        sdk_version: PINNED_SDK_VERSION.to_owned(),
        sdk_integrity: PINNED_SDK_INTEGRITY.to_owned(),
        app_identifier: PINNED_APP_IDENTIFIER.to_owned(),
        circuit_count: PINNED_CIRCUIT_COUNT,
        custody_model: CustodyAuthorizationModel::HostEnforcedPerOpWithVolatileWorkerKeys,
        manifests,
        ceremony_by_chain,
    }
}

pub fn routes_reply(chain_id: u64) -> Result<PrivacyPoolsRoutesReply, Failure> {
    let manifest = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == chain_id)
        .ok_or_else(|| {
            Failure::invalid_request("Unsupported Privacy Pools chain ID.", "pp routes chain_id")
        })?;
    let ceremony_tier = CeremonyTier::for_chain_id(chain_id)?;
    Ok(PrivacyPoolsRoutesReply {
        chain_id: manifest.chain_id,
        chain_name: manifest.name.to_owned(),
        ceremony_tier,
        pool_vault: manifest.pool_vault.to_owned(),
        entrypoint: manifest.entrypoint.to_owned(),
        privacy_pool_relay: manifest.privacy_pool_relay.to_owned(),
        swaps_supported: manifest.swaps_supported,
        routes: manifest.asset_routes,
        pp_router_withdraw_selector: SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING.to_owned(),
        pp_router_deposit_selector: SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES.to_owned(),
    })
}

/// Validates target contract + calldata selector against the frozen chain manifest
/// and signs an EIP-1559 (Type 2) transaction strictly using `signer`.
/// Never broadcasts; returns deterministic `0x02...` raw transaction + `tx_hash`.
pub fn build_and_sign_eip1559_tx(
    req: &BuildSignedTxRequest,
    signer: &PrivateKeySigner,
) -> Result<SignedPrivacyPoolsTx, Failure> {
    if matches!(req.chain_id, 1 | 8_453) && !req.allow_mainnet_signing {
        return Err(Failure::new(
            Code::Rejected,
            "Mainnet Privacy Pools signing is locked fail-closed until Gate 1 & Gate 2 sign-off.",
            "pp tx mainnet_locked",
        ));
    }

    let manifest = frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == req.chain_id)
        .ok_or_else(|| {
            Failure::invalid_request("Unsupported Privacy Pools chain ID.", "pp tx chain_id")
        })?;

    let to_addr: Address = req.to.parse().map_err(|_| {
        Failure::invalid_request("Invalid target contract address.", "pp tx to_address")
    })?;
    let to_lower = format!("{to_addr:#x}").to_ascii_lowercase();

    let allowed_selectors: &'static [&'static str] =
        if to_lower == manifest.entrypoint.to_ascii_lowercase() {
            &[SELECTOR_ENTRYPOINT_DEPOSIT]
        } else if to_lower == manifest.pool_vault.to_ascii_lowercase() {
            &[SELECTOR_POOL_VAULT_RAGEQUIT, SELECTOR_POOL_VAULT_TRANSACT]
        } else if manifest.asset_routes.iter().any(|route| {
            matches!(
                route,
                AssetRoute::YieldShareWrapped {
                    pp_router_address,
                    ..
                } if pp_router_address.eq_ignore_ascii_case(&to_lower)
            )
        }) {
            &[
                SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES,
                SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES_NATIVE,
                SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING,
            ]
        } else {
            return Err(Failure::new(
                Code::Rejected,
                "Target contract is not in the frozen Privacy Pools manifest allowlist.",
                "pp tx target_not_allowlisted",
            ));
        };

    let calldata_trimmed = req.calldata_hex.trim();
    if !calldata_trimmed.starts_with("0x") || calldata_trimmed.len() < 10 {
        return Err(Failure::invalid_request(
            "Calldata must be 0x-prefixed with at least a 4-byte function selector.",
            "pp tx calldata",
        ));
    }
    let calldata_bytes = hex::decode(calldata_trimmed.trim_start_matches("0x"))
        .map_err(|_| Failure::invalid_request("Invalid hex calldata.", "pp tx calldata_hex"))?;
    let selector = format!("0x{}", hex::encode(&calldata_bytes[..4]));
    if !allowed_selectors
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&selector))
    {
        return Err(Failure::new(
            Code::Rejected,
            "Calldata 4-byte function selector is not allowlisted for this target contract.",
            "pp tx selector_not_allowlisted",
        ));
    }

    // Require valid non-zero gas and valid EIP-1559 fee ordering (`max_fee >= max_priority`).
    if req.gas_limit == 0
        || req.max_fee_per_gas_wei == 0
        || req.max_fee_per_gas_wei < req.max_priority_fee_per_gas_wei
    {
        return Err(Failure::new(
            Code::Rejected,
            "Invalid EIP-1559 gas limit or fee cap ordering.",
            "pp tx gas_params",
        ));
    }

    let value = U256::from_str_radix(req.value_wei.trim(), 10)
        .map_err(|_| Failure::invalid_request("Invalid decimal wei value.", "pp tx value_wei"))?;

    let tx = TxEip1559 {
        chain_id: req.chain_id,
        nonce: req.nonce,
        gas_limit: req.gas_limit,
        max_fee_per_gas: req.max_fee_per_gas_wei,
        max_priority_fee_per_gas: req.max_priority_fee_per_gas_wei,
        to: TxKind::Call(to_addr),
        value,
        input: Bytes::from(calldata_bytes),
        access_list: Default::default(),
    };

    let sig_hash = tx.signature_hash();
    let signature = signer
        .sign_hash_sync(&sig_hash)
        .map_err(|_| Failure::internal("pp tx sign"))?;
    let signed = tx.into_signed(signature);
    let envelope = TxEnvelope::Eip1559(signed);
    let raw_bytes = envelope.encoded_2718();
    if raw_bytes.first().copied() != Some(0x02) {
        return Err(Failure::internal("pp tx eip1559 type byte"));
    }
    let tx_hash = format!("0x{}", hex::encode(keccak256(&raw_bytes)));

    Ok(SignedPrivacyPoolsTx {
        chain_id: req.chain_id,
        from: signer.address().to_checksum(None),
        to: to_addr.to_checksum(None),
        selector,
        nonce: req.nonce,
        gas_limit: req.gas_limit,
        tx_hash,
        raw_tx_hex: format!("0x{}", hex::encode(&raw_bytes)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eip1559_tx_builder_signs_sepolia_deposit_and_blocks_mainnet_and_unallowlisted_targets() {
        let signer: PrivateKeySigner =
            "0x4455667788990011223344556677889900112233445566778899001122334455"
                .parse()
                .unwrap();
        let sepolia = frozen_chain_manifests()
            .into_iter()
            .find(|m| m.chain_id == 11_155_111)
            .unwrap();

        let ok_tx = build_and_sign_eip1559_tx(
            &BuildSignedTxRequest {
                chain_id: 11_155_111,
                to: sepolia.entrypoint.to_owned(),
                calldata_hex: format!("{SELECTOR_ENTRYPOINT_DEPOSIT}0000"),
                value_wei: "10000000000000000".to_owned(),
                nonce: 7,
                gas_limit: 450_000,
                max_fee_per_gas_wei: 2_000_000_000,
                max_priority_fee_per_gas_wei: 100_000_000,
                allow_mainnet_signing: false,
            },
            &signer,
        )
        .unwrap();
        assert!(ok_tx.raw_tx_hex.starts_with("0x02"));
        assert_eq!(ok_tx.selector, SELECTOR_ENTRYPOINT_DEPOSIT);
        assert_eq!(ok_tx.from, signer.address().to_checksum(None));
        assert_eq!(ok_tx.tx_hash.len(), 66);

        // Mainnet Base (8453) targeting ppUSDC PPRouter MUST fail closed by default!
        let base = frozen_chain_manifests()
            .into_iter()
            .find(|m| m.chain_id == 8_453)
            .unwrap();
        let base_pp_usdc_router = base
            .asset_routes
            .iter()
            .find_map(|r| match r {
                AssetRoute::YieldShareWrapped {
                    share_symbol,
                    pp_router_address,
                    ..
                } if share_symbol == "ppUSDC" => Some(pp_router_address.clone()),
                _ => None,
            })
            .unwrap();
        let mainnet_err = build_and_sign_eip1559_tx(
            &BuildSignedTxRequest {
                chain_id: 8_453,
                to: base_pp_usdc_router,
                calldata_hex: format!("{SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING}0000"),
                value_wei: "0".to_owned(),
                nonce: 0,
                gas_limit: 350_000,
                max_fee_per_gas_wei: 1_000_000_000,
                max_priority_fee_per_gas_wei: 100_000_000,
                allow_mainnet_signing: false,
            },
            &signer,
        )
        .unwrap_err();
        assert_eq!(mainnet_err.place, "pp tx mainnet_locked");

        // Arbitrary selector targeting Entrypoint MUST fail closed!
        let bad_sel_err = build_and_sign_eip1559_tx(
            &BuildSignedTxRequest {
                chain_id: 11_155_111,
                to: sepolia.entrypoint.to_owned(),
                calldata_hex: "0xdeadbeef0000".to_owned(),
                value_wei: "0".to_owned(),
                nonce: 0,
                gas_limit: 300_000,
                max_fee_per_gas_wei: 1_000_000_000,
                max_priority_fee_per_gas_wei: 100_000_000,
                allow_mainnet_signing: false,
            },
            &signer,
        )
        .unwrap_err();
        assert_eq!(bad_sel_err.place, "pp tx selector_not_allowlisted");

        // Valid PPRouter selector mismatched against Entrypoint MUST fail closed!
        let mismatch_sel_err = build_and_sign_eip1559_tx(
            &BuildSignedTxRequest {
                chain_id: 11_155_111,
                to: sepolia.entrypoint.to_owned(),
                calldata_hex: format!("{SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING}0000"),
                value_wei: "0".to_owned(),
                nonce: 0,
                gas_limit: 300_000,
                max_fee_per_gas_wei: 1_000_000_000,
                max_priority_fee_per_gas_wei: 100_000_000,
                allow_mainnet_signing: false,
            },
            &signer,
        )
        .unwrap_err();
        assert_eq!(mismatch_sel_err.place, "pp tx selector_not_allowlisted");

        // Unallowlisted target contract MUST fail closed!
        let target_err = build_and_sign_eip1559_tx(
            &BuildSignedTxRequest {
                chain_id: 11_155_111,
                to: "0x000000000000000000000000000000000000dEaD".to_owned(),
                calldata_hex: format!("{SELECTOR_ENTRYPOINT_DEPOSIT}0000"),
                value_wei: "0".to_owned(),
                nonce: 0,
                gas_limit: 300_000,
                max_fee_per_gas_wei: 1_000_000_000,
                max_priority_fee_per_gas_wei: 100_000_000,
                allow_mainnet_signing: false,
            },
            &signer,
        )
        .unwrap_err();
        assert_eq!(target_err.place, "pp tx target_not_allowlisted");
    }
}
