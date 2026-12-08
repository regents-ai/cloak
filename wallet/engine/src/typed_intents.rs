//! Strictly typed, Solidity-security-validated execution intents (`cloak-wallet/v1` dry-run)
//! blocking unrestricted raw `--tail-calls` / `transact-raw`, plus structured BN254 advisory.

use alloy::{primitives::{Address, Bytes, U256, address, keccak256}, sol, sol_types::SolCall};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

sol! { interface IERC20Transfer { function transfer(address to, uint256 value) external returns (bool); } }

use crate::{protocol::{Code, Failure}, stealth::{AtomicBatchCall, StealthMetaAddress, build_atomic_stealth_send_batch}};

const ENTRYPOINT_V07: Address = address!("0x0000000071727De22E5E9d8BAf0edAc6f37da032");
const ENTRYPOINT_V08: Address = address!("0x4337084D9E255Ff0702461CF8895CE9E3b5Ff108");
const SELECTOR_ERC20_APPROVE: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];
const FORBIDDEN_SELECTORS: &[([u8; 4], &str)] = &[
    ([0xa2, 0x2c, 0xb4, 0x65], "setApprovalForAll(address,bool)"),
    ([0x36, 0x59, 0xcf, 0xe6], "upgradeTo(address)"),
    ([0x4f, 0x1e, 0xf2, 0x86], "upgradeToAndCall(address,bytes)"),
    ([0xf2, 0xfd, 0xe3, 0x8b], "transferOwnership(address)"),
    ([0x79, 0xba, 0x50, 0x97], "acceptOwnership()"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TypedExecutionIntent {
    #[serde(rename_all = "camelCase")]
    NativeEthTransfer { to: String, #[serde(alias = "amount_wei")] amount_wei: String },
    #[serde(rename_all = "camelCase")]
    Erc20Transfer { token: String, to: String, #[serde(alias = "amount_raw")] amount_raw: String },
    #[serde(rename_all = "camelCase")]
    AtomicStealthSend {
        #[serde(alias = "stealth_meta_address_uri")] stealth_meta_address_uri: String,
        #[serde(default)] token: Option<String>,
        #[serde(alias = "amount_raw")] amount_raw: String,
    },
    #[serde(rename_all = "camelCase")]
    Eip7702RevokeDelegation { account: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareTypedIntentRequest {
    pub intent: TypedExecutionIntent,
    #[serde(default, alias = "max_eth_value_wei")]
    pub max_eth_value_wei: Option<String>,
    #[serde(default = "default_true", alias = "dry_run")]
    pub dry_run: bool,
    #[serde(default = "default_true", alias = "revoke_delegation_after_use")]
    pub revoke_delegation_after_use: bool,
    #[serde(default, alias = "raw_tail_calls")]
    pub raw_tail_calls: Option<Vec<String>>,
}

fn default_true() -> bool { true }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedCallPreview {
    pub index: usize,
    pub to: String,
    pub value_wei: String,
    pub calldata_bytes: usize,
    pub selector_hex: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypedIntentDryRunV1 {
    pub schema_version: String,
    pub chain_id: u64,
    pub dry_run: bool,
    pub broadcast: bool,
    pub intent_sha256: String,
    pub atomic_batch: bool,
    pub raw_tail_calls_blocked: bool,
    pub revoke_delegation_after_use: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stealth_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stealth_view_tag: Option<u8>,
    pub calls: Vec<DecodedCallPreview>,
}

pub fn validate_compiled_batch(sender: Address, calls: &[AtomicBatchCall], max_eth_value_wei: U256, max_erc20_approval: Option<U256>) -> Result<(), Failure> {
    validate_compiled_batch_with_delegate(sender, None, calls, max_eth_value_wei, max_erc20_approval)
}

pub fn validate_compiled_batch_with_delegate(
    sender: Address,
    active_delegate: Option<Address>,
    calls: &[AtomicBatchCall],
    max_eth_value_wei: U256,
    max_erc20_approval: Option<U256>,
) -> Result<(), Failure> {
    if calls.is_empty() { return Err(Failure::invalid_request("Execution batch cannot be empty.", "intent empty_batch")); }
    let mut total_value = U256::ZERO;
    for call in calls {
        if call.to == Address::ZERO { return Err(Failure::rejected("Refused call targeting the zero address.", "intent zero_target")); }
        if call.to == sender { return Err(Failure::rejected("Refused self-call targeting the delegated EOA address.", "intent self_call")); }
        if active_delegate.is_some_and(|d| d != Address::ZERO && call.to == d) {
            return Err(Failure::rejected("Refused call targeting the EOA's own EIP-7702 delegate contract.", "intent delegate_self_call"));
        }
        if call.to == ENTRYPOINT_V07 || call.to == ENTRYPOINT_V08 { return Err(Failure::rejected("Refused direct call targeting ERC-4337 EntryPoint.", "intent entrypoint_target")); }
        total_value = total_value.checked_add(call.value).ok_or_else(|| Failure::rejected("Batch ETH value overflowed uint256.", "intent value_overflow"))?;
        if total_value > max_eth_value_wei { return Err(Failure::rejected("Batch ETH value exceeds the owner-approved spend ceiling.", "intent value_exceeds_ceiling")); }
        if call.data.len() >= 4 {
            let selector: [u8; 4] = call.data[..4].try_into().expect("4 bytes");
            if FORBIDDEN_SELECTORS.iter().any(|(f, _)| *f == selector) {
                return Err(Failure::rejected("Refused forbidden admin, proxy-upgrade, or NFT operator-approval selector.", "intent forbidden_selector"));
            }
            if selector == SELECTOR_ERC20_APPROVE {
                if call.data.len() != 68 { return Err(Failure::rejected("Malformed ERC-20 approve calldata length.", "intent approve_malformed")); }
                let approved = U256::from_be_slice(&call.data[36..68]);
                if approved == U256::MAX { return Err(Failure::rejected("Refused unlimited ERC-20 approval (uint256.max); exact approvals only.", "intent unlimited_approval")); }
                if max_erc20_approval.is_some_and(|c| approved > c) {
                    return Err(Failure::rejected("ERC-20 approval exceeds the exact intent spend ceiling.", "intent approval_exceeds_ceiling"));
                }
            }
        }
    }
    Ok(())
}

pub fn prepare_typed_intent_dry_run(chain_id: u64, sender: Address, req: &PrepareTypedIntentRequest) -> Result<TypedIntentDryRunV1, Failure> {
    if req.raw_tail_calls.as_ref().is_some_and(|v| !v.is_empty()) {
        return Err(Failure::new(Code::Rejected, "Unrestricted raw --tail-calls / transact-raw calldata is permanently disabled in Cloak. Use a typed intent instead.", "intent raw_tail_calls_forbidden"));
    }
    let max_eth_ceiling = match req.max_eth_value_wei.as_deref() {
        Some(raw) => raw.trim().parse::<U256>().map_err(|_| Failure::invalid_request("maxEthValueWei must be a base-10 uint256.", "intent ceiling"))?,
        None => U256::MAX,
    };
    let (mut stealth_address, mut stealth_view_tag, mut calls, mut is_revocation) = (None, None, Vec::new(), false);
    match &req.intent {
        TypedExecutionIntent::NativeEthTransfer { to, amount_wei } => {
            let recipient: Address = to.trim().parse().map_err(|_| Failure::invalid_request("Invalid recipient Ethereum address.", "intent to"))?;
            let value: U256 = amount_wei.trim().parse().map_err(|_| Failure::invalid_request("Invalid ETH wei amount.", "intent amount"))?;
            if value.is_zero() { return Err(Failure::invalid_request("Transfer amount must be positive.", "intent zero_amount")); }
            calls.push(AtomicBatchCall { to: recipient, value, data: Bytes::new(), summary: format!("Transfer {value} wei ETH to {}", recipient.to_checksum(None)) });
        }
        TypedExecutionIntent::Erc20Transfer { token, to, amount_raw } => {
            let token_addr: Address = token.trim().parse().map_err(|_| Failure::invalid_request("Invalid ERC-20 token address.", "intent token"))?;
            let recipient: Address = to.trim().parse().map_err(|_| Failure::invalid_request("Invalid recipient Ethereum address.", "intent to"))?;
            let amount: U256 = amount_raw.trim().parse().map_err(|_| Failure::invalid_request("Invalid token base-unit amount.", "intent amount"))?;
            if amount.is_zero() { return Err(Failure::invalid_request("Transfer amount must be positive.", "intent zero_amount")); }
            calls.push(AtomicBatchCall {
                to: token_addr, value: U256::ZERO,
                data: Bytes::from(IERC20Transfer::transferCall { to: recipient, value: amount }.abi_encode()),
                summary: format!("Transfer {amount} units of {} to {}", token_addr.to_checksum(None), recipient.to_checksum(None)),
            });
        }
        TypedExecutionIntent::AtomicStealthSend { stealth_meta_address_uri, token, amount_raw } => {
            let meta = StealthMetaAddress::parse_uri(stealth_meta_address_uri)?;
            let token_addr = match token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(t) => Some(t.parse::<Address>().map_err(|_| Failure::invalid_request("Invalid ERC-20 token address.", "intent token"))?),
            };
            let amount: U256 = amount_raw.trim().parse().map_err(|_| Failure::invalid_request("Invalid stealth transfer amount.", "intent amount"))?;
            let (out, batch) = build_atomic_stealth_send_batch(&meta, token_addr, amount)?;
            stealth_address = Some(out.stealth_address.to_checksum(None));
            stealth_view_tag = Some(out.view_tag);
            calls = batch;
        }
        TypedExecutionIntent::Eip7702RevokeDelegation { account } => {
            let acct: Address = account.trim().parse().map_err(|_| Failure::invalid_request("Invalid account address.", "intent account"))?;
            if acct == Address::ZERO { return Err(Failure::rejected("Cannot revoke EIP-7702 delegation for the zero address.", "intent zero_account")); }
            is_revocation = true;
        }
    }
    if !is_revocation { validate_compiled_batch(sender, &calls, max_eth_ceiling, Some(U256::ZERO))?; }

    let mut hasher = Sha256::new();
    hasher.update(b"cloak.typed_intent.v1\x1f");
    hasher.update(chain_id.to_be_bytes());
    hasher.update(sender.as_slice());
    hasher.update([u8::from(req.revoke_delegation_after_use)]);
    for call in &calls {
        hasher.update(call.to.as_slice());
        hasher.update(call.value.to_be_bytes::<32>());
        hasher.update(keccak256(&call.data).as_slice());
    }
    let previews: Vec<DecodedCallPreview> = calls.iter().enumerate().map(|(index, c)| DecodedCallPreview {
        index, to: c.to.to_checksum(None), value_wei: c.value.to_string(), calldata_bytes: c.data.len(),
        selector_hex: if c.data.len() >= 4 { format!("0x{}", hex::encode(&c.data[..4])) } else { "0x".to_owned() },
        summary: c.summary.clone(),
    }).collect();
    Ok(TypedIntentDryRunV1 {
        schema_version: "cloak-wallet/v1".to_owned(), chain_id, dry_run: true, broadcast: false,
        intent_sha256: hex::encode(hasher.finalize()), atomic_batch: previews.len() > 1,
        raw_tail_calls_blocked: true, revoke_delegation_after_use: req.revoke_delegation_after_use || is_revocation,
        stealth_address, stealth_view_tag, calls: previews,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bn254AdvisoryReply {
    pub schema_version: String,
    pub advisory_date: String,
    pub affected_protocols: Vec<String>,
    pub title: String,
    pub summary: String,
    pub guidance: String,
    #[serde(default)]
    pub soundness_vs_confidentiality_note: String,
    #[serde(default)]
    pub production_hardened_eligible: bool,
    #[serde(default = "default_true")]
    pub recovery_always_available: bool,
    pub migration_status: String,
    pub reference_url: String,
}

pub fn bn254_advisory() -> Bn254AdvisoryReply {
    Bn254AdvisoryReply {
        schema_version: "cloak-wallet/v1".to_owned(),
        advisory_date: "2026-12-06".to_owned(),
        affected_protocols: vec![
            "RAILGUN v2 (Groth16 BN254)".to_owned(),
            "Privacy Pools v2 (Groth16 BN254)".to_owned(),
            "zkAPI (Groth16 BN254 · experimental single-party dev setup)".to_owned(),
        ],
        title: "BN254 cryptography release gate & advisory".to_owned(),
        summary: "On Dec 6, 2026, the Ethereum Foundation advised treating BN254 as insecure against classical attackers and explicitly named RAILGUN and Privacy Pools; Cloak's pinned zkAPI rail also uses Groth16 over BN254 with a single-party development setup. New production funding claims and autonomous spending are gated on a reviewed non-BN254 protocol migration.".to_owned(),
        guidance: "Treat BN254 rails as beta-only and keep balances modest while non-BN254 proving matures. Balance discovery, backups, reconciliation, and recovery remain unconditionally available. Standard ETH/ERC-20, Base x402, and Tempo MPP rails do not use BN254.".to_owned(),
        soundness_vs_confidentiality_note: "Proof soundness and historical confidentiality are distinct properties: a curve-soundness threat concerns whether an invalid spend claim could pass verification, and does not by itself establish recovery of historical deposit-withdrawal links or private witnesses. Tor routing and artifact pinning remain necessary, but cannot repair the underlying cryptographic assumption.".to_owned(),
        production_hardened_eligible: false,
        recovery_always_available: true,
        migration_status: "LeanSPHINCS + EIP-8141 Frames and leanPCS/WHIR prototypes active on main; non-BN254 verifier & circuit migration required before production-hardened eligibility.".to_owned(),
        reference_url: "https://blog.ethereum.org/2026/12/06/bn254-security-warning".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::sol_types::SolCall;

    #[test]
    fn rejects_raw_tail_calls_and_all_dangerous_solidity_patterns() {
        let sender = address!("0x1111111111111111111111111111111111111111");
        let target = address!("0x2222222222222222222222222222222222222222");
        let req = PrepareTypedIntentRequest {
            intent: TypedExecutionIntent::NativeEthTransfer { to: target.to_checksum(None), amount_wei: "1000".into() },
            max_eth_value_wei: Some("10000".into()), dry_run: true, revoke_delegation_after_use: true,
            raw_tail_calls: Some(vec!["0x2222222222222222222222222222222222222222:0x1234".into()]),
        };
        assert_eq!(prepare_typed_intent_dry_run(1, sender, &req).unwrap_err().place, "intent raw_tail_calls_forbidden");
        let call = |to, value, data: Vec<u8>| vec![AtomicBatchCall { to, value, data: Bytes::from(data), summary: String::new() }];
        assert_eq!(validate_compiled_batch(sender, &call(sender, U256::ZERO, vec![0xde, 0xad, 0xbe, 0xef]), U256::from(1u64), None).unwrap_err().place, "intent self_call");
        assert_eq!(validate_compiled_batch(sender, &call(ENTRYPOINT_V08, U256::ZERO, vec![1, 2, 3, 4]), U256::from(1u64), None).unwrap_err().place, "intent entrypoint_target");
        let unlim = crate::chain::Erc20::approveCall { spender: target, value: U256::MAX }.abi_encode();
        assert_eq!(validate_compiled_batch(sender, &call(target, U256::ZERO, unlim), U256::ZERO, Some(U256::from(100u64))).unwrap_err().place, "intent unlimited_approval");
        assert_eq!(validate_compiled_batch(sender, &call(target, U256::ZERO, vec![0x36, 0x59, 0xcf, 0xe6, 0]), U256::ZERO, None).unwrap_err().place, "intent forbidden_selector");
        assert_eq!(validate_compiled_batch(sender, &call(target, U256::from(500u64), vec![]), U256::from(100u64), None).unwrap_err().place, "intent value_exceeds_ceiling");
        assert_eq!(validate_compiled_batch_with_delegate(sender, Some(target), &call(target, U256::ZERO, vec![1, 2, 3, 4]), U256::ZERO, None).unwrap_err().place, "intent delegate_self_call");
    }

    #[test]
    fn atomic_stealth_send_dry_run_produces_v1_envelope() {
        let keys = crate::stealth::StealthKeySet::from_raw_keys(zeroize::Zeroizing::new([0x77u8; 32]), zeroize::Zeroizing::new([0x88u8; 32])).unwrap();
        let req = PrepareTypedIntentRequest {
            intent: TypedExecutionIntent::AtomicStealthSend { stealth_meta_address_uri: keys.meta_address.to_uri("eth"), token: None, amount_raw: "10000000000000000".into() },
            max_eth_value_wei: Some("20000000000000000".into()), dry_run: true, revoke_delegation_after_use: true, raw_tail_calls: None,
        };
        let dry = prepare_typed_intent_dry_run(1, address!("0x1111111111111111111111111111111111111111"), &req).unwrap();
        assert_eq!((dry.schema_version.as_str(), dry.dry_run, dry.broadcast, dry.atomic_batch, dry.raw_tail_calls_blocked, dry.revoke_delegation_after_use, dry.calls.len(), dry.intent_sha256.len()),
            ("cloak-wallet/v1", true, false, true, true, true, 2, 64));
        let adv = bn254_advisory();
        assert!(!adv.production_hardened_eligible);
        assert!(adv.recovery_always_available);
        assert!(adv.affected_protocols.iter().any(|p| p.contains("zkAPI")));
        assert!(adv.soundness_vs_confidentiality_note.contains("Proof soundness"));
    }
}
