//! Canonical protocol execution builders & isolated-Tor API clients for live
//! Sepolia (`11155111`), Local Testchain (`31337`), and opt-in Mainnet rails:
//!
//! 1. **CoW Protocol GPv2** (`0x9008D19f58AAbD9eD0D60971565AA8510560ab41`,
//!    VaultRelayer `0xC92E8bdf79f0507f65a392b0ab4667716BFE0110`):
//!    Exact EIP-712 `Gnosis Protocol` `v2` domain separator, `Order` struct hash,
//!    ECDSA `secp256k1` signing from a fresh single-use ephemeral HD order signer,
//!    and isolated-Tor `api.cow.fi/{mainnet,arbitrum_one,base,sepolia}` quote & order
//!    submission helpers.
//! 2. **Across Protocol v3 `SpokePool.depositV3`**:
//!    Canonical EIP-55 SpokePool registry across Ethereum, Arbitrum, Polygon, Base,
//!    and Sepolia, exact `depositV3` (`0x7b939232`) ABI calldata builder, and
//!    isolated-Tor `app.across.to/api/suggested-fees` quote helper.
//! 3. **RAILGUN `RelayAdapt` Atomic Multicall**:
//!    `RelayAdapt.multicall(true, [ERC20.approve(spender, amount), SpokePool.depositV3(...)])`
//!    calldata builder ready for atomic `eth_simulateV1` verification.
//! 4. **Hop-2 Ephemeral Private AI Rail Activation**:
//!    `ERC20.transfer(destinationDepositAddress, amount)` / native ETH activation
//!    builder executed strictly from the fresh ephemeral HD signer (`main EOA nonce == 0`).

use std::time::Duration;

use alloy::{
    primitives::{Address, B256, Bytes, U256, address, keccak256},
    rpc::types::TransactionRequest,
    signers::{SignerSync, local::PrivateKeySigner},
    sol,
    sol_types::{Eip712Domain, SolCall, SolStruct},
};
use serde::{Deserialize, Serialize};

use crate::{
    chains, http,
    protocol::{Code, Failure},
};

/// Canonical CoW Protocol GPv2Settlement contract (same address on Ethereum, Arbitrum, Base, Sepolia).
pub const COW_GP_V2_SETTLEMENT: Address = address!("0x9008D19f58AAbD9eD0D60971565AA8510560ab41");

/// Canonical CoW Protocol GPv2VaultRelayer contract (ERC-20 approval spender).
pub const COW_VAULT_RELAYER: Address = chains::COW_VAULT_RELAYER;

/// Canonical Cloak CoW Protocol `appData` JSON payload (hashed into `Order.appData`).
/// Deliberately omits wallet-identifying `appCode` to avoid fingerprinting Cloak orders on-chain.
pub const CLOAK_COW_APP_DATA_JSON: &str = r#"{"metadata":{},"version":"1.3.0"}"#;

/// Canonical Polygon PoS WETH address (bridged WETH used by Across v3).
pub const POLYGON_WETH: Address = address!("0x7ceB23fD6bC0adD59E62ac25578270cFf1b9f619");

/// Resolves the canonical ERC-20 address and decimal precision for `symbol` on `chain_id`.
/// Used for cross-chain bridge destination token resolution (e.g., Across v3 `outputToken`).
pub fn canonical_token_address(chain_id: u64, symbol: &str) -> Option<(Address, u8)> {
    match (chain_id, symbol.trim().to_ascii_uppercase().as_str()) {
        (1, "USDC" | "USDC.E") => Some((chains::ETHEREUM_USDC, 6)),
        (1, "ETH" | "WETH") => Some((chains::ETHEREUM_WETH, 18)),
        (42_161, "USDC" | "USDC.E") => Some((chains::ARBITRUM_USDC, 6)),
        (42_161, "ETH" | "WETH") => Some((chains::ARBITRUM_WETH, 18)),
        (137, "USDC" | "USDC.E") => Some((chains::POLYGON_USDC, 6)),
        (137, "ETH" | "WETH") => Some((POLYGON_WETH, 18)),
        (137, "POL" | "WPOL" | "MATIC") => Some((chains::POLYGON_WPOL, 18)),
        (8_453, "USDC" | "USDC.E") => Some((chains::BASE_USDC, 6)),
        (8_453, "ETH" | "WETH") => Some((chains::BASE_WETH, 18)),
        (11_155_111, "USDC" | "USDC.E") => Some((chains::SEPOLIA_USDC, 6)),
        (11_155_111, "ETH" | "WETH") => Some((chains::SEPOLIA_WETH, 18)),
        _ => None,
    }
}

/// Official Ethereum Mainnet CoW Protocol GPv2 EIP-712 domain separator.
pub const OFFICIAL_MAINNET_COW_DOMAIN_SEPARATOR: &str =
    "0xc078f884a2676e1345748b1feace7b0abee5d00ecadb6e574dcdd109a63e8943";

/// Official CoW Protocol `GPv2Order.TYPE_HASH` (`keccak256("Order(...)")`).
pub const OFFICIAL_COW_ORDER_TYPE_HASH: &str =
    "0xd5a25ba2e97094ad7d83dc28a6572da797d6b3e7fc6663bd93efb789fc17e489";

/// Canonical Across v3 `SpokePool` contracts (EIP-55 checksummed).
pub const ACROSS_SPOKE_POOL_ETHEREUM: Address =
    address!("0x5c7BCd6E7De5423a257D81B442095A1a6ced35C5");
pub const ACROSS_SPOKE_POOL_ARBITRUM: Address =
    address!("0xe35e9842fceaCA96570B734083f4a58e8F7C5f2A");
pub const ACROSS_SPOKE_POOL_POLYGON: Address =
    address!("0x9295ee1d8C5b022Be115A2AD3c30C72E34e7F096");
pub const ACROSS_SPOKE_POOL_BASE: Address = address!("0x09aea4b2242abC8bb4BB78D537A67a245A7bEC64");
pub const ACROSS_SPOKE_POOL_SEPOLIA: Address =
    address!("0x5ef6C01E11889d86803e0B23e3cB3F9E9d97B662");

/// Environment variable required to opt into live mainnet swap / Private AI rail execution.
/// Mainnet execution ALWAYS fails closed unless explicitly set to `"1"`.
pub const MAINNET_EXECUTE_ENV: &str = "CLOAK_SHIELDED_MAINNET_EXECUTE";

sol! {
    /// CoW Protocol GPv2 EIP-712 `Order` struct (matches `GPv2Order.sol`).
    #[derive(Debug, PartialEq, Eq)]
    struct Order {
        address sellToken;
        address buyToken;
        address receiver;
        uint256 sellAmount;
        uint256 buyAmount;
        uint32 validTo;
        bytes32 appData;
        uint256 feeAmount;
        string kind;
        bool partiallyFillable;
        string sellTokenBalance;
        string buyTokenBalance;
    }

    /// Across Protocol v3 `SpokePool.depositV3` (selector `0x7b939232`).
    interface SpokePoolV3 {
        function depositV3(
            address depositor,
            address recipient,
            address inputToken,
            address outputToken,
            uint256 inputAmount,
            uint256 outputAmount,
            uint256 destinationChainId,
            address exclusiveRelayer,
            uint32 quoteTimestamp,
            uint32 fillDeadline,
            uint32 exclusivityDeadline,
            bytes calldata message
        ) external payable;
    }

    /// RAILGUN v2 `RelayAdapt` atomic multicall contract interface.
    interface RailgunRelayAdapt {
        struct Call {
            address to;
            bytes data;
            uint256 value;
        }
        function multicall(bool _requireSuccess, Call[] calldata _calls) external payable;
    }

    interface MinimalErc20 {
        function approve(address spender, uint256 value) external returns (bool);
        function transfer(address to, uint256 value) external returns (bool);
    }
}

/// Returns whether real protocol execution is permitted on `chain_id`.
/// - Local testchain (`31337`) and Sepolia testnet (`11155111`): permitted.
/// - Mainnet networks (`1`, `42161`, `137`, `8453`, etc.): FAIL-CLOSED unless
///   `CLOAK_SHIELDED_MAINNET_EXECUTE=1` is explicitly set.
pub fn execution_allowed_on_chain(chain_id: u64) -> bool {
    if matches!(chain_id, 31_337 | 11_155_111) {
        return true;
    }
    std::env::var(MAINNET_EXECUTE_ENV).as_deref() == Ok("1")
}

/// Canonical CoW Orderbook API base URL for `chain_id`.
pub fn cow_api_base(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 => Some("https://api.cow.fi/mainnet"),
        42_161 => Some("https://api.cow.fi/arbitrum_one"),
        8_453 => Some("https://api.cow.fi/base"),
        11_155_111 => Some("https://api.cow.fi/sepolia"),
        _ => None,
    }
}

/// Canonical Across v3 SpokePool address for `chain_id`.
pub fn across_spoke_pool(chain_id: u64) -> Option<Address> {
    match chain_id {
        1 => Some(ACROSS_SPOKE_POOL_ETHEREUM),
        42_161 => Some(ACROSS_SPOKE_POOL_ARBITRUM),
        137 => Some(ACROSS_SPOKE_POOL_POLYGON),
        8_453 => Some(ACROSS_SPOKE_POOL_BASE),
        11_155_111 => Some(ACROSS_SPOKE_POOL_SEPOLIA),
        _ => None,
    }
}

/// Returns the canonical EIP-712 domain for CoW Protocol GPv2 on `chain_id`.
pub fn cow_eip712_domain(chain_id: u64) -> Eip712Domain {
    Eip712Domain::new(
        Some("Gnosis Protocol".into()),
        Some("v2".into()),
        Some(U256::from(chain_id)),
        Some(COW_GP_V2_SETTLEMENT),
        None,
    )
}

/// Computes the CoW Protocol GPv2 EIP-712 domain separator for `chain_id`.
pub fn cow_domain_separator(chain_id: u64) -> B256 {
    cow_eip712_domain(chain_id).separator()
}

/// Computes the canonical `keccak256` hash of `CLOAK_COW_APP_DATA_JSON`.
pub fn cloak_cow_app_data_hash() -> B256 {
    keccak256(CLOAK_COW_APP_DATA_JSON.as_bytes())
}

/// Signed CoW Protocol GPv2 order ready for `POST /api/v1/orders`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedCowOrder {
    pub signing_digest: B256,
    /// 65-byte ECDSA `r || s || v` (`v` in `{27, 28}`).
    pub signature_bytes: [u8; 65],
    pub signature_hex: String,
    pub signer_address: Address,
}

/// Builds the EIP-712 signing hash for a CoW GPv2 `Order` and signs it synchronously
/// using a single-use ephemeral HD `PrivateKeySigner` (never the user's main EOA).
pub fn sign_cow_order(
    chain_id: u64,
    order: &Order,
    ephemeral_signer: &PrivateKeySigner,
) -> Result<SignedCowOrder, Failure> {
    let domain = cow_eip712_domain(chain_id);
    let signing_digest = order.eip712_signing_hash(&domain);
    let sig = ephemeral_signer
        .sign_hash_sync(&signing_digest)
        .map_err(|_| Failure::internal("cow eip712 sign"))?;
    let mut raw = sig.as_bytes();
    if raw[64] < 27 {
        raw[64] = raw[64].saturating_add(27);
    }
    Ok(SignedCowOrder {
        signing_digest,
        signature_bytes: raw,
        signature_hex: format!("0x{}", hex::encode(raw)),
        signer_address: ephemeral_signer.address(),
    })
}

/// Parameters for `SpokePoolV3::depositV3`.
#[derive(Clone, Debug)]
pub struct AcrossDepositV3Params {
    pub depositor: Address,
    pub recipient: Address,
    pub input_token: Address,
    pub output_token: Address,
    pub input_amount: U256,
    pub output_amount: U256,
    pub destination_chain_id: u64,
    pub exclusive_relayer: Address,
    pub quote_timestamp: u32,
    pub fill_deadline: u32,
    pub exclusivity_deadline: u32,
    pub message: Bytes,
}

/// Encodes canonical Across v3 `SpokePool.depositV3` calldata (4-byte selector `0x7b939232`).
pub fn encode_across_deposit_v3(params: &AcrossDepositV3Params) -> Bytes {
    Bytes::from(
        SpokePoolV3::depositV3Call {
            depositor: params.depositor,
            recipient: params.recipient,
            inputToken: params.input_token,
            outputToken: params.output_token,
            inputAmount: params.input_amount,
            outputAmount: params.output_amount,
            destinationChainId: U256::from(params.destination_chain_id),
            exclusiveRelayer: params.exclusive_relayer,
            quoteTimestamp: params.quote_timestamp,
            fillDeadline: params.fill_deadline,
            exclusivityDeadline: params.exclusivity_deadline,
            message: params.message.clone(),
        }
        .abi_encode(),
    )
}

/// Builds an atomic RAILGUN `RelayAdapt.multicall(true, [ERC20.approve(spokePool, amount), SpokePool.depositV3(...)])`
/// transaction ready for pre-broadcast `eth_simulateV1` verification.
pub fn encode_relay_adapt_across_bridge(
    relay_adapt: Address,
    spoke_pool: Address,
    params: &AcrossDepositV3Params,
) -> TransactionRequest {
    let approve_data = Bytes::from(
        MinimalErc20::approveCall {
            spender: spoke_pool,
            value: params.input_amount,
        }
        .abi_encode(),
    );
    let deposit_data = encode_across_deposit_v3(params);
    let multicall = RailgunRelayAdapt::multicallCall {
        _requireSuccess: true,
        _calls: vec![
            RailgunRelayAdapt::Call {
                to: params.input_token,
                data: approve_data,
                value: U256::ZERO,
            },
            RailgunRelayAdapt::Call {
                to: spoke_pool,
                data: deposit_data,
                value: U256::ZERO,
            },
        ],
    }
    .abi_encode();
    TransactionRequest::default()
        .to(relay_adapt)
        .input(Bytes::from(multicall).into())
}

/// Encodes canonical `ERC20.transfer(to, amount)` calldata.
pub fn encode_erc20_transfer(to: Address, amount: U256) -> Bytes {
    Bytes::from(MinimalErc20::transferCall { to, value: amount }.abi_encode())
}

/// Builds the Hop-2 Private AI provider deposit transaction from a fresh ephemeral HD
/// address (`from = ephemeral_addr`) to `destination_deposit_address`, keeping the
/// user's main public EOA completely untouched (`nonce == 0`).
pub fn build_ai_rail_activation_tx(
    ephemeral_addr: Address,
    destination_deposit_address: Address,
    token_addr: Option<Address>,
    amount: U256,
) -> TransactionRequest {
    match token_addr {
        Some(erc20) => TransactionRequest::default()
            .from(ephemeral_addr)
            .to(erc20)
            .input(encode_erc20_transfer(destination_deposit_address, amount).into()),
        None => TransactionRequest::default()
            .from(ephemeral_addr)
            .to(destination_deposit_address)
            .value(amount),
    }
}

// MARK: - Live Isolated-Tor CoW Protocol & Across Protocol API Clients

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CowApiQuoteResponse {
    pub quote: CowApiQuotedOrder,
    pub id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CowApiQuotedOrder {
    pub sell_amount: String,
    pub buy_amount: String,
    pub fee_amount: String,
    pub valid_to: u32,
}

/// Queries live CoW Orderbook `POST /api/v1/quote` over an isolated Tor circuit.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_cow_quote(
    chain_id: u64,
    circuit_id: &str,
    from: Address,
    receiver: Address,
    sell_token: Address,
    buy_token: Address,
    sell_amount_units: u128,
) -> Result<CowApiQuoteResponse, Failure> {
    let base = cow_api_base(chain_id).ok_or_else(|| {
        Failure::invalid_request(
            "CoW Protocol is not configured for that chain.",
            "cow chain",
        )
    })?;
    let client = http::build_client(&format!("cow-q-{circuit_id}"), Duration::from_secs(30))?;
    let url = format!("{base}/api/v1/quote");
    let body = serde_json::json!({
        "sellToken": sell_token.to_checksum(None),
        "buyToken": buy_token.to_checksum(None),
        "receiver": receiver.to_checksum(None),
        "from": from.to_checksum(None),
        "appData": CLOAK_COW_APP_DATA_JSON,
        "appDataHash": format!("{:#x}", cloak_cow_app_data_hash()),
        "sellTokenBalance": "erc20",
        "buyTokenBalance": "erc20",
        "priceQuality": "verified",
        "signingScheme": "eip712",
        "onchainOrder": false,
        "kind": "sell",
        "sellAmountBeforeFee": sell_amount_units.to_string(),
    });
    let resp = client.post(&url).json(&body).send().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "CoW Protocol quote API could not be reached over Tor.",
            "cow quote net",
        )
    })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "CoW Protocol refused the quote request.",
            "cow quote status",
        ));
    }
    resp.json::<CowApiQuoteResponse>()
        .await
        .map_err(|_| Failure::network("cow quote decode"))
}

/// Submits an EIP-712 signed CoW GPv2 order to `POST /api/v1/orders` over an isolated Tor circuit.
/// Returns the CoW order UID string returned by the orderbook.
pub async fn submit_cow_order(
    chain_id: u64,
    circuit_id: &str,
    order: &Order,
    signed: &SignedCowOrder,
) -> Result<String, Failure> {
    let base = cow_api_base(chain_id).ok_or_else(|| {
        Failure::invalid_request(
            "CoW Protocol is not configured for that chain.",
            "cow chain",
        )
    })?;
    let client = http::build_client(&format!("cow-ord-{circuit_id}"), Duration::from_secs(30))?;
    let url = format!("{base}/api/v1/orders");
    let body = serde_json::json!({
        "sellToken": order.sellToken.to_checksum(None),
        "buyToken": order.buyToken.to_checksum(None),
        "receiver": order.receiver.to_checksum(None),
        "sellAmount": order.sellAmount.to_string(),
        "buyAmount": order.buyAmount.to_string(),
        "validTo": order.validTo,
        "appData": CLOAK_COW_APP_DATA_JSON,
        "appDataHash": format!("{:#x}", order.appData),
        "feeAmount": order.feeAmount.to_string(),
        "kind": order.kind,
        "partiallyFillable": order.partiallyFillable,
        "sellTokenBalance": order.sellTokenBalance,
        "buyTokenBalance": order.buyTokenBalance,
        "signingScheme": "eip712",
        "signature": signed.signature_hex,
        "from": signed.signer_address.to_checksum(None),
    });
    let resp = client.post(&url).json(&body).send().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "CoW Protocol orderbook could not be reached over Tor.",
            "cow order net",
        )
    })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "CoW Protocol orderbook refused the signed order.",
            "cow order status",
        ));
    }
    resp.json::<String>()
        .await
        .map_err(|_| Failure::network("cow order decode"))
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AcrossSuggestedFeesResponse {
    pub total_relay_fee: AcrossFeeBreakdown,
    pub timestamp: String,
    pub fill_deadline: String,
    #[serde(default)]
    pub exclusive_relayer: Option<String>,
    #[serde(default)]
    pub exclusivity_deadline: Option<u32>,
    #[serde(default)]
    pub spoke_pool_address: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AcrossFeeBreakdown {
    pub total: String,
}

/// Queries live Across v3 `GET https://app.across.to/api/suggested-fees` over an isolated Tor circuit.
pub async fn fetch_across_suggested_fees(
    circuit_id: &str,
    origin_chain_id: u64,
    destination_chain_id: u64,
    input_token: Address,
    output_token: Address,
    amount_units: u128,
) -> Result<AcrossSuggestedFeesResponse, Failure> {
    let client = http::build_client(&format!("across-q-{circuit_id}"), Duration::from_secs(30))?;
    let url = format!(
        "https://app.across.to/api/suggested-fees?inputToken={}&outputToken={}&originChainId={}&destinationChainId={}&amount={}",
        input_token.to_checksum(None),
        output_token.to_checksum(None),
        origin_chain_id,
        destination_chain_id,
        amount_units
    );
    let resp = client.get(&url).send().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "Across suggested-fees API could not be reached over Tor.",
            "across quote net",
        )
    })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "Across API refused the bridge quote request.",
            "across quote status",
        ));
    }
    resp.json::<AcrossSuggestedFeesResponse>()
        .await
        .map_err(|_| Failure::network("across quote decode"))
}

#[cfg(test)]
mod tests {
    use alloy::primitives::Signature;

    use super::*;

    #[test]
    fn cow_mainnet_domain_separator_and_order_type_hash_match_official_gpv2_spec() {
        let sep = cow_domain_separator(1);
        assert_eq!(
            format!("{sep:#x}"),
            OFFICIAL_MAINNET_COW_DOMAIN_SEPARATOR,
            "CoW GPv2 Ethereum mainnet EIP-712 domain separator must match official deployment byte-for-byte"
        );
        let type_hash = Order::eip712_type_hash(&Order {
            sellToken: Address::ZERO,
            buyToken: Address::ZERO,
            receiver: Address::ZERO,
            sellAmount: U256::ZERO,
            buyAmount: U256::ZERO,
            validTo: 0,
            appData: B256::ZERO,
            feeAmount: U256::ZERO,
            kind: "sell".to_owned(),
            partiallyFillable: false,
            sellTokenBalance: "erc20".to_owned(),
            buyTokenBalance: "erc20".to_owned(),
        });
        assert_eq!(
            format!("{type_hash:#x}"),
            OFFICIAL_COW_ORDER_TYPE_HASH,
            "GPv2Order.TYPE_HASH must match CoW Protocol Solidity GPv2Order.sol"
        );
        // Domain separator on Sepolia (11155111) must differ from mainnet (1).
        assert_ne!(cow_domain_separator(11_155_111), sep);
    }

    #[test]
    fn cow_order_eip712_signature_recovers_ephemeral_signer_address() {
        let ephemeral = PrivateKeySigner::random();
        let order = Order {
            sellToken: chains::SEPOLIA_USDC,
            buyToken: chains::SEPOLIA_WETH,
            receiver: address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"),
            sellAmount: U256::from(100_000_000u64),
            buyAmount: U256::from(39_500_000_000_000_000u64),
            validTo: 1_800_000_000,
            appData: cloak_cow_app_data_hash(),
            feeAmount: U256::ZERO,
            kind: "sell".to_owned(),
            partiallyFillable: false,
            sellTokenBalance: "erc20".to_owned(),
            buyTokenBalance: "erc20".to_owned(),
        };
        let signed = sign_cow_order(11_155_111, &order, &ephemeral).expect("signs CoW order");
        assert!(signed.signature_bytes[64] == 27 || signed.signature_bytes[64] == 28);
        let parsed = Signature::try_from(signed.signature_bytes.as_slice()).expect("65-byte sig");
        let recovered = parsed
            .recover_address_from_prehash(&signed.signing_digest)
            .expect("ecrecover succeeds");
        assert_eq!(recovered, ephemeral.address());
    }

    #[test]
    fn across_deposit_v3_selector_and_relay_adapt_multicall_encode_cleanly() {
        assert_eq!(
            SpokePoolV3::depositV3Call::SELECTOR,
            [0x7b, 0x93, 0x92, 0x32],
            "Across v3 SpokePool.depositV3 selector must be 0x7b939232"
        );
        let params = AcrossDepositV3Params {
            depositor: address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"),
            recipient: address!("0x000000000000000000000000000000000000a101"),
            input_token: chains::ETHEREUM_USDC,
            output_token: chains::BASE_USDC,
            input_amount: U256::from(25_000_000u64),
            output_amount: U256::from(24_850_000u64),
            destination_chain_id: 8_453,
            exclusive_relayer: Address::ZERO,
            quote_timestamp: 1_765_000_000,
            fill_deadline: 1_765_021_600,
            exclusivity_deadline: 0,
            message: Bytes::new(),
        };
        let calldata = encode_across_deposit_v3(&params);
        assert_eq!(&calldata[..4], &[0x7b, 0x93, 0x92, 0x32]);

        let tx = encode_relay_adapt_across_bridge(
            chains::ARBITRUM_RELAY_ADAPT,
            ACROSS_SPOKE_POOL_ARBITRUM,
            &params,
        );
        let raw = tx.input.input().expect("multicall calldata present");
        let decoded = RailgunRelayAdapt::multicallCall::abi_decode(raw)
            .expect("RelayAdapt.multicall decodes");
        assert!(decoded._requireSuccess);
        assert_eq!(decoded._calls.len(), 2);
        assert_eq!(decoded._calls[0].to, chains::ETHEREUM_USDC);
        assert_eq!(decoded._calls[1].to, ACROSS_SPOKE_POOL_ARBITRUM);
        assert_eq!(&decoded._calls[1].data[..4], &[0x7b, 0x93, 0x92, 0x32]);
    }

    #[test]
    fn mainnet_execution_fails_closed_by_default_while_sepolia_and_testchain_allowed() {
        assert!(execution_allowed_on_chain(31_337));
        assert!(execution_allowed_on_chain(11_155_111));
        if std::env::var(MAINNET_EXECUTE_ENV).as_deref() != Ok("1") {
            assert!(!execution_allowed_on_chain(1));
            assert!(!execution_allowed_on_chain(42_161));
            assert!(!execution_allowed_on_chain(137));
        }
    }

    #[test]
    fn cow_app_data_omits_wallet_fingerprint_and_canonical_tokens_resolve_per_chain() {
        assert!(
            !CLOAK_COW_APP_DATA_JSON.contains("appCode")
                && !CLOAK_COW_APP_DATA_JSON.contains("Cloak"),
            "CoW appData must not fingerprint Cloak on-chain"
        );
        assert_eq!(
            canonical_token_address(8_453, "USDC"),
            Some((chains::BASE_USDC, 6))
        );
        assert_eq!(
            canonical_token_address(42_161, "ETH"),
            Some((chains::ARBITRUM_WETH, 18))
        );
        assert_eq!(
            canonical_token_address(137, "WETH"),
            Some((POLYGON_WETH, 18))
        );
        assert_eq!(canonical_token_address(999_999, "USDC"), None);
    }
}
