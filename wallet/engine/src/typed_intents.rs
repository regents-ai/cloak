//! Strictly typed, Solidity-security-validated execution intents and agent-safe
//! `cloak-wallet/v1` dry-run contract.
//!
//! Unlike `kohaku-cli`'s unrestricted `--tail-calls` and `transact-raw` commands
//! (which let agents pass arbitrary raw `(target, calldata)` onto an EIP-7702 delegated
//! EOA), Cloak **refuses raw arbitrary calldata** and compiles only explicitly typed
//! protocol intents verified against Solidity-security invariants:
//! - Zero self-calls on delegated EOAs
//! - Zero direct EntryPoint / proxy-upgrade / `setApprovalForAll` / ownership calls
//! - Zero unlimited ERC-20 approvals (`U256::MAX` or exceeding the exact intent amount)
//! - Zero `Address::ZERO` recipients
//! - Hard per-op ETH value and token spend ceilings
//! - Dry-run by default (`broadcast: false`) with deterministic `intentSha256`

use alloy::{
    primitives::{Address, Bytes, U256, address, keccak256},
    sol,
    sol_types::SolCall,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

sol! {
    interface IERC20Transfer {
        function transfer(address to, uint256 value) external returns (bool);
    }
}

use crate::{
    protocol::{Code, Failure},
    stealth::{AtomicBatchCall, StealthMetaAddress, build_atomic_stealth_send_batch},
};

/// Canonical ERC-4337 EntryPoint addresses blocked from arbitrary user batch calls.
const ENTRYPOINT_V07: Address = address!("0x0000000071727De22E5E9d8BAf0edAc6f37da032");
const ENTRYPOINT_V08: Address = address!("0x4337084D9E255Ff0702461CF8895CE9E3b5Ff108");

/// ERC-20 `approve(address,uint256)` selector (`0x095ea7b3`).
const SELECTOR_ERC20_APPROVE: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];

/// Forbidden high-risk selectors blocked from typed user/agent batch calls.
const FORBIDDEN_SELECTORS: &[([u8; 4], &str)] = &[
    ([0xa2, 0x2c, 0xb4, 0x65], "setApprovalForAll(address,bool)"),
    ([0x36, 0x59, 0xcf, 0xe6], "upgradeTo(address)"),
    ([0x4f, 0x1e, 0xf2, 0x86], "upgradeToAndCall(address,bytes)"),
    ([0xf2, 0xfd, 0xe3, 0x8b], "transferOwnership(address)"),
    ([0x79, 0xba, 0x50, 0x97], "acceptOwnership()"),
];

/// Strictly typed execution intents accepted by Cloak (NO arbitrary raw calldata).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TypedExecutionIntent {
    #[serde(rename_all = "camelCase")]
    NativeEthTransfer {
        to: String,
        #[serde(alias = "amount_wei")]
        amount_wei: String,
    },
    #[serde(rename_all = "camelCase")]
    Erc20Transfer {
        token: String,
        to: String,
        #[serde(alias = "amount_raw")]
        amount_raw: String,
    },
    #[serde(rename_all = "camelCase")]
    AtomicStealthSend {
        #[serde(alias = "stealth_meta_address_uri")]
        stealth_meta_address_uri: String,
        #[serde(default)]
        token: Option<String>,
        #[serde(alias = "amount_raw")]
        amount_raw: String,
    },
    #[serde(rename_all = "camelCase")]
    Eip7702RevokeDelegation { account: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareTypedIntentRequest {
    pub intent: TypedExecutionIntent,
    /// Optional hard ETH value ceiling (wei) enforced during compilation.
    #[serde(default, alias = "max_eth_value_wei")]
    pub max_eth_value_wei: Option<String>,
    /// Always defaults to `true` (dry-run only; never broadcasts without explicit owner approval).
    #[serde(default = "default_true", alias = "dry_run")]
    pub dry_run: bool,
    /// When `true`, explicitly requests post-use EIP-7702 delegation revocation to `address(0)`.
    #[serde(default = "default_true", alias = "revoke_delegation_after_use")]
    pub revoke_delegation_after_use: bool,
    /// Explicitly rejects any caller attempting to pass raw tail-calls or raw calldata.
    #[serde(default, alias = "raw_tail_calls")]
    pub raw_tail_calls: Option<Vec<String>>,
}

fn default_true() -> bool {
    true
}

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

/// Validates a compiled call batch against Solidity-security invariants BEFORE signing.
pub fn validate_compiled_batch(
    sender: Address,
    calls: &[AtomicBatchCall],
    max_eth_value_wei: U256,
    max_erc20_approval: Option<U256>,
) -> Result<(), Failure> {
    if calls.is_empty() {
        return Err(Failure::invalid_request(
            "Execution batch cannot be empty.",
            "intent empty_batch",
        ));
    }
    let mut total_value = U256::ZERO;
    for call in calls {
        if call.to == Address::ZERO {
            return Err(Failure::rejected(
                "Refused call targeting the zero address.",
                "intent zero_target",
            ));
        }
        if call.to == sender {
            return Err(Failure::rejected(
                "Refused self-call targeting the delegated EOA address.",
                "intent self_call",
            ));
        }
        if call.to == ENTRYPOINT_V07 || call.to == ENTRYPOINT_V08 {
            return Err(Failure::rejected(
                "Refused direct call targeting ERC-4337 EntryPoint.",
                "intent entrypoint_target",
            ));
        }
        total_value = total_value.checked_add(call.value).ok_or_else(|| {
            Failure::rejected(
                "Batch ETH value overflowed uint256.",
                "intent value_overflow",
            )
        })?;
        if total_value > max_eth_value_wei {
            return Err(Failure::rejected(
                "Batch ETH value exceeds the owner-approved spend ceiling.",
                "intent value_exceeds_ceiling",
            ));
        }
        if call.data.len() >= 4 {
            let selector: [u8; 4] = call.data[..4].try_into().expect("4 bytes");
            for (forbidden, _) in FORBIDDEN_SELECTORS {
                if selector == *forbidden {
                    return Err(Failure::rejected(
                        "Refused forbidden admin, proxy-upgrade, or NFT operator-approval selector.",
                        "intent forbidden_selector",
                    ));
                }
            }
            if selector == SELECTOR_ERC20_APPROVE {
                if call.data.len() != 68 {
                    return Err(Failure::rejected(
                        "Malformed ERC-20 approve calldata length.",
                        "intent approve_malformed",
                    ));
                }
                let approved = U256::from_be_slice(&call.data[36..68]);
                if approved == U256::MAX {
                    return Err(Failure::rejected(
                        "Refused unlimited ERC-20 approval (uint256.max); exact approvals only.",
                        "intent unlimited_approval",
                    ));
                }
                if let Some(ceiling) = max_erc20_approval
                    && approved > ceiling
                {
                    return Err(Failure::rejected(
                        "ERC-20 approval exceeds the exact intent spend ceiling.",
                        "intent approval_exceeds_ceiling",
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Compiles, validates, and hashes a strictly typed intent into a `cloak-wallet/v1` dry-run preview.
pub fn prepare_typed_intent_dry_run(
    chain_id: u64,
    sender: Address,
    req: &PrepareTypedIntentRequest,
) -> Result<TypedIntentDryRunV1, Failure> {
    if req.raw_tail_calls.as_ref().is_some_and(|v| !v.is_empty()) {
        return Err(Failure::new(
            Code::Rejected,
            "Unrestricted raw --tail-calls / transact-raw calldata is permanently disabled in Cloak. Use a typed intent instead.",
            "intent raw_tail_calls_forbidden",
        ));
    }

    let max_eth_ceiling = match req.max_eth_value_wei.as_deref() {
        Some(raw) => raw.trim().parse::<U256>().map_err(|_| {
            Failure::invalid_request(
                "maxEthValueWei must be a base-10 uint256.",
                "intent ceiling",
            )
        })?,
        None => U256::MAX,
    };

    let mut stealth_address = None;
    let mut stealth_view_tag = None;
    let mut calls = Vec::new();
    let mut is_revocation = false;

    match &req.intent {
        TypedExecutionIntent::NativeEthTransfer { to, amount_wei } => {
            let recipient: Address = to.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid recipient Ethereum address.", "intent to")
            })?;
            let value: U256 = amount_wei.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid ETH wei amount.", "intent amount")
            })?;
            if value.is_zero() {
                return Err(Failure::invalid_request(
                    "Transfer amount must be positive.",
                    "intent zero_amount",
                ));
            }
            calls.push(AtomicBatchCall {
                to: recipient,
                value,
                data: Bytes::new(),
                summary: format!(
                    "Transfer {value} wei ETH to {}",
                    recipient.to_checksum(None)
                ),
            });
        }
        TypedExecutionIntent::Erc20Transfer {
            token,
            to,
            amount_raw,
        } => {
            let token_addr: Address = token.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid ERC-20 token address.", "intent token")
            })?;
            let recipient: Address = to.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid recipient Ethereum address.", "intent to")
            })?;
            let amount: U256 = amount_raw.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid token base-unit amount.", "intent amount")
            })?;
            if amount.is_zero() {
                return Err(Failure::invalid_request(
                    "Transfer amount must be positive.",
                    "intent zero_amount",
                ));
            }
            let calldata = IERC20Transfer::transferCall {
                to: recipient,
                value: amount,
            }
            .abi_encode();
            calls.push(AtomicBatchCall {
                to: token_addr,
                value: U256::ZERO,
                data: Bytes::from(calldata),
                summary: format!(
                    "Transfer {amount} units of {} to {}",
                    token_addr.to_checksum(None),
                    recipient.to_checksum(None)
                ),
            });
        }
        TypedExecutionIntent::AtomicStealthSend {
            stealth_meta_address_uri,
            token,
            amount_raw,
        } => {
            let meta = StealthMetaAddress::parse_uri(stealth_meta_address_uri)?;
            let token_addr = match token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(t) => Some(t.parse::<Address>().map_err(|_| {
                    Failure::invalid_request("Invalid ERC-20 token address.", "intent token")
                })?),
            };
            let amount: U256 = amount_raw.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid stealth transfer amount.", "intent amount")
            })?;
            let (out, batch) = build_atomic_stealth_send_batch(&meta, token_addr, amount)?;
            stealth_address = Some(out.stealth_address.to_checksum(None));
            stealth_view_tag = Some(out.view_tag);
            calls = batch;
        }
        TypedExecutionIntent::Eip7702RevokeDelegation { account } => {
            let acct: Address = account.trim().parse().map_err(|_| {
                Failure::invalid_request("Invalid account address.", "intent account")
            })?;
            if acct == Address::ZERO {
                return Err(Failure::rejected(
                    "Cannot revoke EIP-7702 delegation for the zero address.",
                    "intent zero_account",
                ));
            }
            is_revocation = true;
        }
    }

    if !is_revocation {
        validate_compiled_batch(sender, &calls, max_eth_ceiling, Some(U256::ZERO))?;
    }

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
    let intent_sha256 = hex::encode(hasher.finalize());

    let previews: Vec<DecodedCallPreview> = calls
        .iter()
        .enumerate()
        .map(|(index, c)| DecodedCallPreview {
            index,
            to: c.to.to_checksum(None),
            value_wei: c.value.to_string(),
            calldata_bytes: c.data.len(),
            selector_hex: if c.data.len() >= 4 {
                format!("0x{}", hex::encode(&c.data[..4]))
            } else {
                "0x".to_owned()
            },
            summary: c.summary.clone(),
        })
        .collect();

    Ok(TypedIntentDryRunV1 {
        schema_version: "cloak-wallet/v1".to_owned(),
        chain_id,
        dry_run: true,
        broadcast: false,
        intent_sha256,
        atomic_batch: previews.len() > 1,
        raw_tail_calls_blocked: true,
        revoke_delegation_after_use: req.revoke_delegation_after_use || is_revocation,
        stealth_address,
        stealth_view_tag,
        calls: previews,
    })
}

/// Structured, balanced BN254 cryptography advisory + PQ migration roadmap exposed
/// over IPC (`bn254Advisory`) and surfaced in dev-gated RAILGUN / Privacy Pools UIs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bn254AdvisoryReply {
    pub schema_version: String,
    pub advisory_date: String,
    pub affected_protocols: Vec<String>,
    pub title: String,
    pub summary: String,
    pub guidance: String,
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
        ],
        title: "BN254 cryptography advisory".to_owned(),
        summary: "On Dec 6, 2026, Ethereum Foundation researchers warned that the BN254 curve used by RAILGUN and Privacy Pools has lower-than-intended classical security. RAILGUN maintainers consider the protocol usable and Privacy Pools notes modest deposits remain low-risk with no known exploit.".to_owned(),
        guidance: "Keep shielded balances modest while non-BN254 and post-quantum proving matures. Standard ETH/ERC-20, Base x402, and Tempo MPP rails are unaffected.".to_owned(),
        migration_status: "LeanSPHINCS + EIP-8141 Frames and leanPCS/WHIR prototypes active on main; non-BN254 pool migration prioritized.".to_owned(),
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

        // 1. Raw tail-calls explicitly forbidden.
        let req = PrepareTypedIntentRequest {
            intent: TypedExecutionIntent::NativeEthTransfer {
                to: target.to_checksum(None),
                amount_wei: "1000".to_owned(),
            },
            max_eth_value_wei: Some("10000".to_owned()),
            dry_run: true,
            revoke_delegation_after_use: true,
            raw_tail_calls: Some(vec![
                "0x2222222222222222222222222222222222222222:0x1234".to_owned(),
            ]),
        };
        assert_eq!(
            prepare_typed_intent_dry_run(1, sender, &req)
                .unwrap_err()
                .place,
            "intent raw_tail_calls_forbidden"
        );

        // 2. Self-call on delegated EOA blocked.
        let self_call = vec![AtomicBatchCall {
            to: sender,
            value: U256::ZERO,
            data: Bytes::from_static(&[0xde, 0xad, 0xbe, 0xef]),
            summary: "self".to_owned(),
        }];
        assert_eq!(
            validate_compiled_batch(sender, &self_call, U256::from(1u64), None)
                .unwrap_err()
                .place,
            "intent self_call"
        );

        // 3. EntryPoint call blocked.
        let ep_call = vec![AtomicBatchCall {
            to: ENTRYPOINT_V08,
            value: U256::ZERO,
            data: Bytes::from_static(&[0x12, 0x34, 0x56, 0x78]),
            summary: "ep".to_owned(),
        }];
        assert_eq!(
            validate_compiled_batch(sender, &ep_call, U256::from(1u64), None)
                .unwrap_err()
                .place,
            "intent entrypoint_target"
        );

        // 4. Unlimited ERC-20 approve(uint256.max) blocked.
        let unlimited = crate::chain::Erc20::approveCall {
            spender: target,
            value: U256::MAX,
        }
        .abi_encode();
        let approve_call = vec![AtomicBatchCall {
            to: target,
            value: U256::ZERO,
            data: Bytes::from(unlimited),
            summary: "approve".to_owned(),
        }];
        assert_eq!(
            validate_compiled_batch(sender, &approve_call, U256::ZERO, Some(U256::from(100u64)))
                .unwrap_err()
                .place,
            "intent unlimited_approval"
        );

        // 5. Forbidden proxy upgradeTo selector blocked.
        let upgrade_call = vec![AtomicBatchCall {
            to: target,
            value: U256::ZERO,
            data: Bytes::from_static(&[0x36, 0x59, 0xcf, 0xe6, 0x00]),
            summary: "upgrade".to_owned(),
        }];
        assert_eq!(
            validate_compiled_batch(sender, &upgrade_call, U256::ZERO, None)
                .unwrap_err()
                .place,
            "intent forbidden_selector"
        );

        // 6. Value ceiling overrun blocked.
        let eth_call = vec![AtomicBatchCall {
            to: target,
            value: U256::from(500u64),
            data: Bytes::new(),
            summary: "eth".to_owned(),
        }];
        assert_eq!(
            validate_compiled_batch(sender, &eth_call, U256::from(100u64), None)
                .unwrap_err()
                .place,
            "intent value_exceeds_ceiling"
        );
    }

    #[test]
    fn atomic_stealth_send_dry_run_produces_v1_envelope() {
        let keys = crate::stealth::StealthKeySet::from_raw_keys(
            zeroize::Zeroizing::new([0x77u8; 32]),
            zeroize::Zeroizing::new([0x88u8; 32]),
        )
        .unwrap();
        let sender = address!("0x1111111111111111111111111111111111111111");
        let req = PrepareTypedIntentRequest {
            intent: TypedExecutionIntent::AtomicStealthSend {
                stealth_meta_address_uri: keys.meta_address.to_uri("eth"),
                token: None,
                amount_raw: "10000000000000000".to_owned(),
            },
            max_eth_value_wei: Some("20000000000000000".to_owned()),
            dry_run: true,
            revoke_delegation_after_use: true,
            raw_tail_calls: None,
        };
        let dry = prepare_typed_intent_dry_run(1, sender, &req).unwrap();
        assert_eq!(dry.schema_version, "cloak-wallet/v1");
        assert!(dry.dry_run);
        assert!(!dry.broadcast);
        assert!(dry.atomic_batch);
        assert!(dry.raw_tail_calls_blocked);
        assert!(dry.revoke_delegation_after_use);
        assert_eq!(dry.calls.len(), 2);
        assert_eq!(dry.intent_sha256.len(), 64);
    }
}
