//! Track 2 (`opengradient_verified`): Registry-pinned TLS + Base `$OPG` x402 Permit2 client.

use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Utc};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    OG_BASE_CHAIN_ID, OG_BASE_NETWORK, OG_BASE_OPG_ADDRESS, OpenGradientError,
    OpenGradientOpgWalletStatus, format_wei_18,
};
use crate::{
    credentials::WalletSigningKey,
    integration_kit::{
        EvmRpcClient, IntegrationHttp, TxReceiptOutcome, addr_to_word,
        classify_tx_receipt_status as kit_classify_tx_receipt_status, encode_erc20_allowance,
        encode_erc20_approve, encode_erc20_balance_of, encode_hex_0x, extract_rpc_result_str,
        parse_hex_u64, strip_0x,
    },
    spend_guard::OperationLifecycleStage,
    surplus::{
        SURPLUS_PERMIT2_CONTRACT, SURPLUS_UPTO_PERMIT2_PROXY, decimal_uint256_from_bytes,
        parse_decimal_uint256_be, permit2_witness_transfer_digest, sign_base_permit2_digest,
    },
    taskmarket::PaymentSigner,
};

const MAX_RPC_JSON_BYTES: usize = 4 * 1024 * 1024;
fn pay_err(m: impl Into<String>) -> OpenGradientError { OpenGradientError::Payment(m.into()) }

/// Strict leaf-DER X.509 certificate pin verifier against on-chain `TEERegistry.TEEInfo.tlsCertificate`.
#[derive(Debug)]
pub struct PinnedDerCertVerifier {
    expected_der: Vec<u8>,
    provider: Arc<CryptoProvider>,
}

impl PinnedDerCertVerifier {
    pub fn new(expected_der: Vec<u8>) -> Self {
        Self { expected_der, provider: Arc::new(rustls::crypto::aws_lc_rs::default_provider()) }
    }
}

impl ServerCertVerifier for PinnedDerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if end_entity.as_ref() == self.expected_der.as_slice() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::InvalidCertificate(rustls::CertificateError::UnknownIssuer))
        }
    }
    fn verify_tls12_signature(
        &self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub fn build_pinned_tee_http_client(
    expected_tls_cert_der: &[u8],
    tor_socks_proxy: Option<&str>,
    via_tor: bool,
) -> Result<reqwest::Client, OpenGradientError> {
    if expected_tls_cert_der.is_empty() {
        return Err(OpenGradientError::VerificationFailed("TEE has no on-chain TLS certificate to pin".into()));
    }
    let verifier = Arc::new(PinnedDerCertVerifier::new(expected_tls_cert_der.to_vec()));
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| OpenGradientError::Crypto(format!("TLS protocol config error: {e}")))?
        .dangerous().with_custom_certificate_verifier(verifier).with_no_client_auth();
    IntegrationHttp::build_with_tls(tls_cfg, tor_socks_proxy, via_tor, Duration::from_secs(90)).map_err(|msg| {
        if via_tor && msg.contains("Tor") { OpenGradientError::TorNotQualified(msg) }
        else { OpenGradientError::Crypto(format!("failed to build pinned TLS HTTP client: {msg}")) }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpgX402Challenge {
    pub scheme: String,
    pub network: String,
    pub asset: String,
    pub pay_to: String,
    pub amount_wei_decimal: String,
    pub amount_word: [u8; 32],
    pub max_timeout_seconds: u64,
    pub spender: String,
    pub facilitator: String,
    pub accepted_json: Value,
    pub resource_json: Option<Value>,
}

/// Parses an x402 v2 `PAYMENT-REQUIRED` header for Base Mainnet `$OPG` Permit2 (`upto`).
pub fn parse_opg_x402_challenge(
    payment_required_b64: &str,
    expected_tee_payment_address: &str,
    max_turn_opg_wei: &[u8; 32],
) -> Result<OpgX402Challenge, OpenGradientError> {
    let raw = BASE64.decode(payment_required_b64.trim()).map_err(|_| pay_err("PAYMENT-REQUIRED header is not valid base64"))?;
    let root: Value = serde_json::from_slice(&raw).map_err(|e| pay_err(format!("PAYMENT-REQUIRED header not valid JSON: {e}")))?;
    let accepts = root.get("accepts").and_then(Value::as_array).ok_or_else(|| pay_err("PAYMENT-REQUIRED missing 'accepts' array"))?;
    let resource_json = root.get("resource").cloned();

    for opt in accepts {
        let (scheme, network, asset) = (
            opt.get("scheme").and_then(Value::as_str).unwrap_or(""),
            opt.get("network").and_then(Value::as_str).unwrap_or(""),
            opt.get("asset").and_then(Value::as_str).unwrap_or(""),
        );
        if scheme != "upto" || network != OG_BASE_NETWORK || !asset.eq_ignore_ascii_case(OG_BASE_OPG_ADDRESS) { continue; }
        addr_to_word(expected_tee_payment_address, true)
            .map_err(|_| pay_err("on-chain TEE paymentAddress is missing or zero; refusing x402 payment"))?;
        let expected_pay = expected_tee_payment_address.trim();
        let pay_to = opt.get("payTo").or_else(|| opt.get("pay_to")).and_then(Value::as_str)
            .ok_or_else(|| pay_err("x402 option missing payTo"))?;
        if !pay_to.eq_ignore_ascii_case(expected_pay) {
            return Err(pay_err(format!("x402 payTo {pay_to} does not match on-chain TEE paymentAddress {expected_pay}")));
        }
        let amt_str = opt.get("amount").or_else(|| opt.get("maxAmountRequired")).and_then(Value::as_str)
            .ok_or_else(|| pay_err("x402 option missing amount"))?;
        let amount_word = parse_decimal_uint256_be(amt_str)?;
        if amount_word > *max_turn_opg_wei {
            return Err(OpenGradientError::BudgetRejected(format!(
                "x402 $OPG amount ({}) exceeds per-turn cap", format_wei_18(amt_str)
            )));
        }
        let extra = opt.get("extra").and_then(Value::as_object);
        let spender = extra.and_then(|e| e.get("permit2Proxy").or_else(|| e.get("spender")))
            .and_then(Value::as_str).unwrap_or(SURPLUS_UPTO_PERMIT2_PROXY).to_string();
        if !spender.eq_ignore_ascii_case(SURPLUS_UPTO_PERMIT2_PROXY) {
            return Err(pay_err(format!(
                "x402 Permit2 spender {spender} is not canonical x402UptoPermit2Proxy ({SURPLUS_UPTO_PERMIT2_PROXY})"
            )));
        }
        let facilitator = extra.and_then(|e| e.get("facilitator").or_else(|| e.get("facilitatorAddress")))
            .and_then(Value::as_str).unwrap_or(pay_to).to_string();
        let max_timeout_seconds = opt.get("maxTimeoutSeconds").and_then(Value::as_u64).unwrap_or(120).clamp(30, 600);
        return Ok(OpgX402Challenge {
            scheme: scheme.into(), network: network.into(), asset: asset.into(), pay_to: pay_to.into(),
            amount_wei_decimal: amt_str.into(), amount_word, max_timeout_seconds, spender, facilitator,
            accepted_json: opt.clone(), resource_json,
        });
    }
    Err(pay_err("no valid Base Mainnet $OPG Permit2 'upto' option in 402 challenge"))
}

/// Signs an x402 v2 Base `$OPG` Permit2 `upto` payment authorization and encodes `PAYMENT-SIGNATURE`.
pub fn sign_opg_permit2_payment_header(
    wallet_key: &WalletSigningKey,
    wallet_address: &str,
    challenge: &OpgX402Challenge,
    now_unix: u64,
) -> Result<(String, String), OpenGradientError> {
    let mut nonce_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce_bytes);
    let nonce_decimal = decimal_uint256_from_bytes(&nonce_bytes);
    let (valid_after, deadline) = (now_unix.saturating_sub(60), now_unix.saturating_add(challenge.max_timeout_seconds));
    let digest = permit2_witness_transfer_digest(
        &challenge.asset, challenge.amount_word, &challenge.spender, &nonce_decimal,
        deadline, &challenge.pay_to, &challenge.facilitator, valid_after,
    )?;
    let sig_hex = sign_base_permit2_digest(wallet_key, wallet_address, digest)?;
    let payload = json!({
        "signature": sig_hex,
        "permit2Authorization": {
            "from": wallet_address,
            "permitted": { "token": challenge.asset, "amount": challenge.amount_wei_decimal },
            "spender": challenge.spender, "nonce": nonce_decimal, "deadline": deadline.to_string(),
            "witness": { "to": challenge.pay_to, "facilitator": challenge.facilitator, "validAfter": valid_after.to_string() }
        }
    });
    let mut root = Map::from_iter([
        ("x402Version".into(), json!(2)), ("payload".into(), payload), ("accepted".into(), challenge.accepted_json.clone()),
    ]);
    if let Some(res) = &challenge.resource_json { root.insert("resource".into(), res.clone()); }
    let raw = serde_json::to_vec(&Value::Object(root)).map_err(|e| pay_err(format!("encode x402 header: {e}")))?;
    Ok((BASE64.encode(raw), nonce_decimal))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenGradientPaymentGuard {
    pub operation_id: uuid::Uuid,
    pub wallet_address: String,
    pub nonce_decimal: String,
    pub amount_wei_decimal: String,
    pub tee_id: String,
    pub expires_at_unix: u64,
    pub recorded_at: DateTime<Utc>,
}

impl OpenGradientPaymentGuard {
    pub fn is_expired(&self, now_unix: u64) -> bool { now_unix >= self.expires_at_unix }

    pub fn lifecycle_stage(&self, now_unix: u64) -> OperationLifecycleStage {
        if self.is_expired(now_unix) {
            OperationLifecycleStage::NeedsReconciliation
        } else {
            OperationLifecycleStage::PossiblySent
        }
    }

    pub fn blocks_retry(&self, now_unix: u64) -> bool {
        self.lifecycle_stage(now_unix).blocks_retry()
    }
}

/// Fetches Base Mainnet `$OPG` balance, Permit2 allowance, and ETH gas balance via JSON-RPC.
pub async fn fetch_opg_wallet_status(
    client: &reqwest::Client,
    base_rpc_url: &str,
    address: &str,
) -> Result<OpenGradientOpgWalletStatus, OpenGradientError> {
    let bal_hex = encode_hex_0x(&encode_erc20_balance_of(address).map_err(|_| pay_err("invalid Base wallet address"))?);
    let allow_call = encode_erc20_allowance(address, SURPLUS_PERMIT2_CONTRACT)
        .map_err(|_| pay_err("invalid Base wallet address"))?;
    let allow_hex = encode_hex_0x(&allow_call);
    let batch = [
        EvmRpcClient::eth_call_request(1, OG_BASE_OPG_ADDRESS, &bal_hex),
        EvmRpcClient::eth_call_request(2, OG_BASE_OPG_ADDRESS, &allow_hex),
        EvmRpcClient::json_rpc_request(3, "eth_getBalance", json!([address, "latest"])),
    ];
    let rpc = EvmRpcClient::single(base_rpc_url, client.clone(), None).with_max_response_bytes(MAX_RPC_JSON_BYTES);
    let (_, by_id) = rpc.post_batch(&batch, None, "Base RPC").await.map_err(|e| pay_err(e.to_string()))?;
    let hex_to_dec = |id: u64| -> Result<String, OpenGradientError> {
        let clean = strip_0x(extract_rpc_result_str(&by_id, id, "Base RPC").map_err(|e| pay_err(e.to_string()))?);
        if clean.is_empty() || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(pay_err(format!("Base RPC invalid hex result for id={id}")));
        }
        let padded = if clean.len() % 2 == 1 { format!("0{clean}") } else { clean.to_string() };
        let bytes = hex::decode(padded).map_err(|e| pay_err(format!("Base RPC hex decode (id={id}): {e}")))?;
        Ok(decimal_uint256_from_bytes(&bytes))
    };
    let (opg_bal, allow, eth_wei) = (hex_to_dec(1)?, hex_to_dec(2)?, hex_to_dec(3)?);
    Ok(OpenGradientOpgWalletStatus {
        address: Some(address.to_string()),
        opg_balance_display: format_wei_18(&opg_bal), opg_balance_wei: opg_bal,
        permit2_allowance_display: format_wei_18(&allow), permit2_allowance_wei: allow,
        has_minimum_gas: eth_wei.parse::<u128>().unwrap_or(0) >= 100_000_000_000_000, eth_balance_wei: eth_wei,
    })
}

/// Encodes calldata for ERC-20 `approve(Permit2, bounded_amount_wei)` on Base Mainnet (`8453`).
pub fn encode_opg_permit2_approve_calldata(amount_wei_decimal: &str) -> Result<Vec<u8>, OpenGradientError> {
    encode_erc20_approve(SURPLUS_PERMIT2_CONTRACT, &parse_decimal_uint256_be(amount_wei_decimal)?).map_err(pay_err)
}

/// Signs and broadcasts a bounded Base Mainnet EIP-1559 (Type-2) ERC-20 `approve(Permit2, cap)` tx.
pub async fn send_bounded_opg_permit2_approve(
    client: &reqwest::Client,
    base_rpc_url: &str,
    wallet_key: &WalletSigningKey,
    wallet_address: &str,
    amount_wei_decimal: &str,
) -> Result<(String, bool), OpenGradientError> {
    let signer = crate::taskmarket::EvmSecp256k1Signer::from_private_key_hex(wallet_key.to_string())
        .map_err(|_| pay_err("invalid secp256k1 wallet private key"))?;
    if !signer.payer_address().eq_ignore_ascii_case(wallet_address.trim()) {
        return Err(pay_err("OpenGradient wallet private key does not match expected walletAddress"));
    }
    let calldata = encode_opg_permit2_approve_calldata(amount_wei_decimal)?;
    let rpc = EvmRpcClient::single(base_rpc_url, client.clone(), None).with_max_response_bytes(MAX_RPC_JSON_BYTES);
    let batch = [
        EvmRpcClient::json_rpc_request(1, "eth_getTransactionCount", json!([wallet_address, "pending"])),
        EvmRpcClient::json_rpc_request(2, "eth_gasPrice", json!([])),
    ];
    let (_, by_id) = rpc.post_batch(&batch, None, "Base RPC gas/nonce query").await.map_err(|e| pay_err(e.to_string()))?;
    let u64_id = |id: u64, lbl: &str| {
        parse_hex_u64(extract_rpc_result_str(&by_id, id, lbl).map_err(|e| pay_err(e.to_string()))?).map_err(pay_err)
    };
    let nonce = u64_id(1, "nonce")?;
    let gas_price = u64_id(2, "gasPrice")?.saturating_mul(12).saturating_div(10).max(1_000_000);
    let priority_fee = u128::from((gas_price / 10).max(100_000));
    let raw = crate::taskmarket::encode_signed_eip1559_tx(
        &signer, OG_BASE_CHAIN_ID, nonce, priority_fee, u128::from(gas_price), 100_000, OG_BASE_OPG_ADDRESS, 0, &calldata,
    ).map_err(|e| pay_err(e.to_string()))?;
    let tx_hash = rpc.eth_send_raw_transaction(&raw, "Permit2 approval tx").await.map_err(|e| pay_err(e.to_string()))?;
    let confirmed = match rpc.poll_tx_receipt(&tx_hash, 8, Duration::from_millis(1500)).await {
        TxReceiptOutcome::Confirmed(_) => true,
        TxReceiptOutcome::Reverted => return Err(pay_err(format!("Permit2 approval transaction reverted on Base ({tx_hash})"))),
        TxReceiptOutcome::Pending => false,
    };
    Ok((tx_hash, confirmed))
}

/// Classifies an `eth_getTransactionReceipt` `result` object: `None` if pending/null,
/// `Some(true)` if mined with status `0x1`, or `Some(false)` if mined and reverted.
pub fn classify_tx_receipt_status(receipt_result: &Value) -> Option<bool> {
    kit_classify_tx_receipt_status(receipt_result)
}
