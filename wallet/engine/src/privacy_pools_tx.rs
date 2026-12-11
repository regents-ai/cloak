//! Privacy Pools v2 Phase 1B EIP-1559 (Type 2) signed transaction construction,
//! target/selector manifest enforcement, and dev-only IPC reply builders.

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
    protocol::Failure,
};

pub const SELECTOR_ENTRYPOINT_DEPOSIT: &str = "0x5dc67ea4";
pub const SELECTOR_POOL_VAULT_RAGEQUIT: &str = "0x769284c2";
pub const SELECTOR_POOL_VAULT_TRANSACT: &str = "0x85afaff4";
pub const SELECTOR_KEYSTORE_SET_AUTH_POLICY: &str = "0x735aeddc";
pub const SELECTOR_KEYSTORE_UPDATE_AUTH_POLICY: &str = "0x8e0b26e3";
pub const SELECTOR_KEYSTORE_SET_VIEWING_KEY: &str = "0x73897d65";
pub const SELECTOR_ERC20_APPROVE: &str = "0x095ea7b3";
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

fn manifest_for_chain(chain_id: u64, place: &'static str) -> Result<PrivacyPoolsChainManifest, Failure> {
    frozen_chain_manifests()
        .into_iter()
        .find(|m| m.chain_id == chain_id)
        .ok_or_else(|| Failure::invalid_request("Unsupported Privacy Pools chain ID.", place))
}

pub fn manifests_reply() -> PrivacyPoolsManifestsReply {
    let manifests = frozen_chain_manifests();
    let ceremony_by_chain = manifests
        .iter()
        .filter_map(|m| {
            CeremonyTier::for_chain_id(m.chain_id).ok().map(|tier| ChainCeremonyEntry {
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
    let manifest = manifest_for_chain(chain_id, "pp routes chain_id")?;
    Ok(PrivacyPoolsRoutesReply {
        chain_id: manifest.chain_id,
        chain_name: manifest.name.to_owned(),
        ceremony_tier: CeremonyTier::for_chain_id(chain_id)?,
        pool_vault: manifest.pool_vault.to_owned(),
        entrypoint: manifest.entrypoint.to_owned(),
        privacy_pool_relay: manifest.privacy_pool_relay.to_owned(),
        swaps_supported: manifest.swaps_supported,
        routes: manifest.asset_routes,
        pp_router_withdraw_selector: SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING.to_owned(),
        pp_router_deposit_selector: SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES.to_owned(),
    })
}

pub fn build_and_sign_eip1559_tx(
    req: &BuildSignedTxRequest,
    signer: &PrivateKeySigner,
) -> Result<SignedPrivacyPoolsTx, Failure> {
    if matches!(req.chain_id, 1 | 8_453) && !req.allow_mainnet_signing {
        return Err(Failure::rejected(
            "Privacy Pools signs on Base and Ethereum only after a sync has checked the pool's verifier contracts and its list of approved deposits. Sync, then try again.",
            "pp tx mainnet_locked",
        ));
    }
    let manifest = manifest_for_chain(req.chain_id, "pp tx chain_id")?;
    let to_addr: Address = req
        .to
        .parse()
        .map_err(|_| Failure::invalid_request("Invalid target contract address.", "pp tx to_address"))?;
    let to_lower = format!("{to_addr:#x}").to_ascii_lowercase();

    let mut allowed_approve_spenders: Vec<String> = Vec::new();
    let allowed_selectors: &'static [&'static str] =
        if to_lower == manifest.entrypoint.to_ascii_lowercase() {
            &[SELECTOR_ENTRYPOINT_DEPOSIT]
        } else if to_lower == manifest.pool_vault.to_ascii_lowercase() {
            &[SELECTOR_POOL_VAULT_RAGEQUIT, SELECTOR_POOL_VAULT_TRANSACT]
        } else if to_lower == manifest.keystore.to_ascii_lowercase() {
            &[
                SELECTOR_KEYSTORE_SET_AUTH_POLICY,
                SELECTOR_KEYSTORE_UPDATE_AUTH_POLICY,
                SELECTOR_KEYSTORE_SET_VIEWING_KEY,
            ]
        } else if manifest.asset_routes.iter().any(|route| {
            matches!(
                route,
                AssetRoute::YieldShareWrapped { pp_router_address, .. }
                if pp_router_address.eq_ignore_ascii_case(&to_lower)
            )
        }) {
            &[
                SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES,
                SELECTOR_PP_ROUTER_DEPOSIT_EXACT_SHARES_NATIVE,
                SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING,
            ]
        } else {
            for route in &manifest.asset_routes {
                match route {
                    AssetRoute::DirectPoolAsset { pool_asset_address, .. }
                        if !pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
                            && pool_asset_address.eq_ignore_ascii_case(&to_lower) =>
                    {
                        allowed_approve_spenders.push(manifest.entrypoint.to_ascii_lowercase());
                    }
                    AssetRoute::YieldShareWrapped { external_token_address, pp_router_address, native_mode: false, .. }
                        if external_token_address.eq_ignore_ascii_case(&to_lower) =>
                    {
                        allowed_approve_spenders.push(pp_router_address.to_ascii_lowercase());
                    }
                    _ => {}
                }
            }
            if !allowed_approve_spenders.is_empty() {
                &[SELECTOR_ERC20_APPROVE]
            } else {
                return Err(Failure::rejected(
                    "Target contract is not in the frozen Privacy Pools manifest allowlist.",
                    "pp tx target_not_allowlisted",
                ));
            }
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
    if !allowed_selectors.iter().any(|a| a.eq_ignore_ascii_case(&selector)) {
        return Err(Failure::rejected(
            "Calldata 4-byte function selector is not allowlisted for this target contract.",
            "pp tx selector_not_allowlisted",
        ));
    }
    if !allowed_approve_spenders.is_empty() {
        if calldata_bytes.len() != 68 || calldata_bytes[4..16].iter().any(|&b| b != 0) {
            return Err(Failure::rejected(
                "Malformed ERC-20 approve calldata.",
                "pp tx approve_calldata",
            ));
        }
        let spender_hex = format!("0x{}", hex::encode(&calldata_bytes[16..36]));
        if !allowed_approve_spenders.iter().any(|s| s.eq_ignore_ascii_case(&spender_hex)) {
            return Err(Failure::rejected(
                "ERC-20 approve spender is not an allowlisted Privacy Pools Entrypoint or PPRouter.",
                "pp tx spender_not_allowlisted",
            ));
        }
    }
    if req.gas_limit == 0
        || req.max_fee_per_gas_wei == 0
        || req.max_fee_per_gas_wei < req.max_priority_fee_per_gas_wei
    {
        return Err(Failure::rejected(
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
    let signature = signer
        .sign_hash_sync(&tx.signature_hash())
        .map_err(|_| Failure::internal("pp tx sign"))?;
    let raw_bytes = TxEnvelope::Eip1559(tx.into_signed(signature)).encoded_2718();
    if raw_bytes.first().copied() != Some(0x02) {
        return Err(Failure::internal("pp tx eip1559 type byte"));
    }
    Ok(SignedPrivacyPoolsTx {
        chain_id: req.chain_id,
        from: signer.address().to_checksum(None),
        to: to_addr.to_checksum(None),
        selector,
        nonce: req.nonce,
        gas_limit: req.gas_limit,
        tx_hash: format!("0x{}", hex::encode(keccak256(&raw_bytes))),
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
        let sepolia = manifest_for_chain(11_155_111, "test").unwrap();
        let base_req = BuildSignedTxRequest {
            chain_id: 11_155_111,
            to: sepolia.entrypoint.to_owned(),
            calldata_hex: format!("{SELECTOR_ENTRYPOINT_DEPOSIT}0000"),
            value_wei: "10000000000000000".to_owned(),
            nonce: 7,
            gas_limit: 450_000,
            max_fee_per_gas_wei: 2_000_000_000,
            max_priority_fee_per_gas_wei: 100_000_000,
            allow_mainnet_signing: false,
        };

        let ok_tx = build_and_sign_eip1559_tx(&base_req, &signer).unwrap();
        assert!(ok_tx.raw_tx_hex.starts_with("0x02"));
        assert_eq!(ok_tx.selector, SELECTOR_ENTRYPOINT_DEPOSIT);
        assert_eq!(ok_tx.from, signer.address().to_checksum(None));
        assert_eq!(ok_tx.tx_hash.len(), 66);

        let base = manifest_for_chain(8_453, "test").unwrap();
        let base_pp_usdc_router = base
            .asset_routes
            .iter()
            .find_map(|r| match r {
                AssetRoute::YieldShareWrapped { share_symbol, pp_router_address, .. }
                    if share_symbol == "ppUSDC" => Some(pp_router_address.clone()),
                _ => None,
            })
            .unwrap();

        let mainnet_req = BuildSignedTxRequest {
            chain_id: 8_453,
            to: base_pp_usdc_router,
            calldata_hex: format!("{SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING}0000"),
            ..base_req.clone()
        };
        assert_eq!(build_and_sign_eip1559_tx(&mainnet_req, &signer).unwrap_err().place, "pp tx mainnet_locked");

        let bad_sel = BuildSignedTxRequest { calldata_hex: "0xdeadbeef0000".to_owned(), ..base_req.clone() };
        assert_eq!(build_and_sign_eip1559_tx(&bad_sel, &signer).unwrap_err().place, "pp tx selector_not_allowlisted");

        let mismatch_sel = BuildSignedTxRequest {
            calldata_hex: format!("{SELECTOR_PP_ROUTER_WITHDRAW_TO_UNDERLYING}0000"),
            ..base_req.clone()
        };
        assert_eq!(build_and_sign_eip1559_tx(&mismatch_sel, &signer).unwrap_err().place, "pp tx selector_not_allowlisted");

        let bad_target = BuildSignedTxRequest {
            to: "0x000000000000000000000000000000000000dEaD".to_owned(),
            ..base_req
        };
        assert_eq!(build_and_sign_eip1559_tx(&bad_target, &signer).unwrap_err().place, "pp tx target_not_allowlisted");
    }

    #[test]
    fn eip1559_tx_builder_allowlists_keystore_and_spender_pinned_erc20_approve() {
        let signer: PrivateKeySigner =
            "0x4455667788990011223344556677889900112233445566778899001122334455"
                .parse()
                .unwrap();
        let base = manifest_for_chain(8_453, "test").unwrap();
        let (usdc_addr, pp_usdc_router) = base
            .asset_routes
            .iter()
            .find_map(|r| match r {
                AssetRoute::YieldShareWrapped { share_symbol, external_token_address, pp_router_address, .. }
                    if share_symbol == "ppUSDC" => Some((external_token_address.clone(), pp_router_address.clone())),
                _ => None,
            })
            .unwrap();
        let req_template = BuildSignedTxRequest {
            chain_id: 8_453,
            to: base.keystore.to_owned(),
            calldata_hex: format!("{SELECTOR_KEYSTORE_SET_AUTH_POLICY}{}", "00".repeat(64)),
            value_wei: "0".to_owned(),
            nonce: 0,
            gas_limit: 500_000,
            max_fee_per_gas_wei: 2_000_000_000,
            max_priority_fee_per_gas_wei: 100_000_000,
            allow_mainnet_signing: true,
        };
        assert!(build_and_sign_eip1559_tx(&req_template, &signer).is_ok());
        assert!(build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            calldata_hex: format!("{SELECTOR_KEYSTORE_SET_VIEWING_KEY}{}", "11".repeat(32)),
            ..req_template.clone()
        }, &signer).is_ok());
        assert_eq!(build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            calldata_hex: "0xdeadbeef0000".to_owned(),
            ..req_template.clone()
        }, &signer).unwrap_err().place, "pp tx selector_not_allowlisted");

        let router_hex = pp_usdc_router.trim_start_matches("0x");
        let good_approve = format!("{SELECTOR_ERC20_APPROVE}000000000000000000000000{router_hex}{}", "ff".repeat(32));
        assert!(build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            to: usdc_addr.clone(),
            calldata_hex: good_approve,
            ..req_template.clone()
        }, &signer).is_ok());
        let bad_spender_approve = format!("{SELECTOR_ERC20_APPROVE}000000000000000000000000{}0000000000000000000000000000000000000000000000000000000000000001", "de".repeat(20));
        assert_eq!(build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            to: usdc_addr.clone(),
            calldata_hex: bad_spender_approve,
            ..req_template.clone()
        }, &signer).unwrap_err().place, "pp tx spender_not_allowlisted");
        assert_eq!(build_and_sign_eip1559_tx(&BuildSignedTxRequest {
            to: usdc_addr,
            calldata_hex: format!("0xa9059cbb{}", "00".repeat(64)),
            ..req_template
        }, &signer).unwrap_err().place, "pp tx selector_not_allowlisted");
    }
}
