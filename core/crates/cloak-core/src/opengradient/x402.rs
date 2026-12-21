//! Track 2 (`opengradient_verified`): Registry-pinned TLS + Base `$OPG` x402 Permit2 client.
//!
//! - Enforces exact leaf X.509 DER TLS certificate pinning (`TEEInfo.tlsCertificate`), never TOFU.
//! - Reuses `surplus::permit2_witness_transfer_digest` with full 256-bit `uint256` amounts
//!   for 18-decimal `$OPG` (`0xFbC2051AE2265686a469421b2C5A2D5462FbF5eB`) on Base (8453).
//! - Defaults strictly to `X-SETTLEMENT-TYPE: private` (explicit opt-in for `batch`).
//! - Persists pre-dispatch `OpenGradientPaymentGuard` to prevent double-signing on uncertain outcomes.

use std::sync::Arc;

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
    surplus::{
        SURPLUS_PERMIT2_CONTRACT, SURPLUS_UPTO_PERMIT2_PROXY, decimal_uint256_from_bytes,
        parse_decimal_uint256_be, permit2_witness_transfer_digest, sign_base_permit2_digest,
    },
    taskmarket::PaymentSigner,
};

/// Strict leaf-DER X.509 certificate pin verifier: ONLY accepts a server presenting the exact
/// certificate bytes recorded on-chain in `TEERegistry.TEEInfo.tlsCertificate` AND a valid
/// TLS 1.2/1.3 handshake signature over that certificate's public key.
#[derive(Debug)]
pub struct PinnedDerCertVerifier {
    expected_der: Vec<u8>,
    provider: Arc<CryptoProvider>,
}

impl PinnedDerCertVerifier {
    pub fn new(expected_der: Vec<u8>) -> Self {
        Self {
            expected_der,
            provider: Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        }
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
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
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
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();

    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .use_preconfigured_tls(tls_cfg)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(90));
    if via_tor {
        let proxy = tor_socks_proxy
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| OpenGradientError::TorNotQualified("no active Tor SOCKS5 proxy".into()))?;
        let isolated = crate::taskmarket_tempo::isolate_socks5_url(proxy)
            .map_err(OpenGradientError::TorNotQualified)?;
        builder = builder.proxy(
            reqwest::Proxy::all(&isolated)
                .map_err(|e| OpenGradientError::TorNotQualified(format!("invalid Tor proxy: {e}")))?,
        );
    }
    builder
        .build()
        .map_err(|e| OpenGradientError::Crypto(format!("failed to build pinned TLS HTTP client: {e}")))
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
    let raw = BASE64
        .decode(payment_required_b64.trim())
        .map_err(|_| OpenGradientError::Payment("PAYMENT-REQUIRED header is not valid base64".into()))?;
    let root: Value = serde_json::from_slice(&raw)
        .map_err(|e| OpenGradientError::Payment(format!("PAYMENT-REQUIRED header not valid JSON: {e}")))?;
    let accepts = root
        .get("accepts")
        .and_then(Value::as_array)
        .ok_or_else(|| OpenGradientError::Payment("PAYMENT-REQUIRED missing 'accepts' array".into()))?;
    let resource_json = root.get("resource").cloned();

    for opt in accepts {
        let scheme = opt.get("scheme").and_then(Value::as_str).unwrap_or("");
        let network = opt.get("network").and_then(Value::as_str).unwrap_or("");
        let asset = opt.get("asset").and_then(Value::as_str).unwrap_or("");
        if scheme != "upto" || network != OG_BASE_NETWORK || !asset.eq_ignore_ascii_case(OG_BASE_OPG_ADDRESS) {
            continue;
        }
        strip_evm_address_hex(expected_tee_payment_address, true, "on-chain TEE paymentAddress is missing or zero; refusing x402 payment")?;
        let expected_pay = expected_tee_payment_address.trim();
        let pay_to = opt
            .get("payTo")
            .or_else(|| opt.get("pay_to"))
            .and_then(Value::as_str)
            .ok_or_else(|| OpenGradientError::Payment("x402 option missing payTo".into()))?;
        if !pay_to.eq_ignore_ascii_case(expected_pay) {
            return Err(OpenGradientError::Payment(format!(
                "x402 payTo {pay_to} does not match on-chain TEE paymentAddress {expected_pay}"
            )));
        }
        let amt_str = opt
            .get("amount")
            .or_else(|| opt.get("maxAmountRequired"))
            .and_then(Value::as_str)
            .ok_or_else(|| OpenGradientError::Payment("x402 option missing amount".into()))?;
        let amount_word = parse_decimal_uint256_be(amt_str)?;
        if amount_word > *max_turn_opg_wei {
            return Err(OpenGradientError::BudgetRejected(format!(
                "x402 $OPG amount ({}) exceeds per-turn cap",
                format_wei_18(amt_str)
            )));
        }
        let extra = opt.get("extra").and_then(Value::as_object);
        let spender = extra
            .and_then(|e| e.get("permit2Proxy").or_else(|| e.get("spender")))
            .and_then(Value::as_str)
            .unwrap_or(SURPLUS_UPTO_PERMIT2_PROXY)
            .to_string();
        if !spender.eq_ignore_ascii_case(SURPLUS_UPTO_PERMIT2_PROXY) {
            return Err(OpenGradientError::Payment(format!(
                "x402 Permit2 spender {spender} is not the canonical audited x402UptoPermit2Proxy ({SURPLUS_UPTO_PERMIT2_PROXY})"
            )));
        }
        let facilitator = extra
            .and_then(|e| e.get("facilitator").or_else(|| e.get("facilitatorAddress")))
            .and_then(Value::as_str)
            .unwrap_or(pay_to)
            .to_string();
        let max_timeout_seconds = opt
            .get("maxTimeoutSeconds")
            .and_then(Value::as_u64)
            .unwrap_or(120)
            .clamp(30, 600);

        return Ok(OpgX402Challenge {
            scheme: scheme.to_string(),
            network: network.to_string(),
            asset: asset.to_string(),
            pay_to: pay_to.to_string(),
            amount_wei_decimal: amt_str.to_string(),
            amount_word,
            max_timeout_seconds,
            spender,
            facilitator,
            accepted_json: opt.clone(),
            resource_json,
        });
    }
    Err(OpenGradientError::Payment("no valid Base Mainnet $OPG Permit2 'upto' option in 402 challenge".into()))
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
    let valid_after = now_unix.saturating_sub(60);
    let deadline = now_unix.saturating_add(challenge.max_timeout_seconds);

    let digest = permit2_witness_transfer_digest(
        &challenge.asset,
        challenge.amount_word,
        &challenge.spender,
        &nonce_decimal,
        deadline,
        &challenge.pay_to,
        &challenge.facilitator,
        valid_after,
    )?;
    let sig_hex = sign_base_permit2_digest(wallet_key, wallet_address, digest)?;

    let payload = json!({
        "signature": sig_hex,
        "permit2Authorization": {
            "from": wallet_address,
            "permitted": { "token": challenge.asset, "amount": challenge.amount_wei_decimal },
            "spender": challenge.spender,
            "nonce": nonce_decimal,
            "deadline": deadline.to_string(),
            "witness": {
                "to": challenge.pay_to,
                "facilitator": challenge.facilitator,
                "validAfter": valid_after.to_string()
            }
        }
    });
    let mut root = Map::from_iter([
        ("x402Version".into(), json!(2)),
        ("payload".into(), payload),
        ("accepted".into(), challenge.accepted_json.clone()),
    ]);
    if let Some(res) = &challenge.resource_json {
        root.insert("resource".into(), res.clone());
    }
    let raw = serde_json::to_vec(&Value::Object(root))
        .map_err(|e| OpenGradientError::Payment(format!("encode x402 header: {e}")))?;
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
    pub fn is_expired(&self, now_unix: u64) -> bool {
        now_unix >= self.expires_at_unix
    }
}

fn strip_evm_address_hex<'a>(
    raw: &'a str,
    reject_zero: bool,
    err_msg: &str,
) -> Result<&'a str, OpenGradientError> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .ok_or_else(|| OpenGradientError::Payment(err_msg.into()))?;
    if hex.len() != 40
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        || (reject_zero && hex.bytes().all(|b| b == b'0'))
    {
        return Err(OpenGradientError::Payment(err_msg.into()));
    }
    Ok(hex)
}

pub(super) async fn post_json_rpc<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    payload: &Value,
    timeout_secs: u64,
    label: &str,
    map_err: fn(String) -> OpenGradientError,
) -> Result<T, OpenGradientError> {
    let resp = client
        .post(url)
        .json(payload)
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .send()
        .await
        .map_err(|e| map_err(format!("{label} failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(map_err(format!("{label} HTTP {}", resp.status())));
    }
    resp.json()
        .await
        .map_err(|e| map_err(format!("{label} invalid JSON: {e}")))
}

fn rpc_batch_hex_result(arr: &[Value], id: u64) -> Result<&str, OpenGradientError> {
    let item = arr
        .iter()
        .find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
        .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC batch missing response id={id}")))?;
    if let Some(err) = item.get("error") && !err.is_null() {
        return Err(OpenGradientError::Payment(format!("Base RPC error (id={id}): {err}")));
    }
    item.get("result")
        .and_then(Value::as_str)
        .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC missing hex result for id={id}")))
}

/// Fetches Base Mainnet `$OPG` balance, Permit2 allowance, and ETH gas balance via JSON-RPC.
pub async fn fetch_opg_wallet_status(
    client: &reqwest::Client,
    base_rpc_url: &str,
    address: &str,
) -> Result<OpenGradientOpgWalletStatus, OpenGradientError> {
    let addr_hex = strip_evm_address_hex(address, false, "invalid Base wallet address")?;
    let permit2_hex = SURPLUS_PERMIT2_CONTRACT.trim_start_matches("0x");
    // balanceOf(address) = 0x70a08231; allowance(address,address) = 0xdd62ed3e
    let bal_data = format!("0x70a08231{:0>64}", addr_hex.to_ascii_lowercase());
    let allow_data = format!("0xdd62ed3e{:0>64}{:0>64}", addr_hex.to_ascii_lowercase(), permit2_hex.to_ascii_lowercase());
    let batch = json!([
        {"jsonrpc":"2.0","id":1,"method":"eth_call","params":[{"to":OG_BASE_OPG_ADDRESS,"data":bal_data},"latest"]},
        {"jsonrpc":"2.0","id":2,"method":"eth_call","params":[{"to":OG_BASE_OPG_ADDRESS,"data":allow_data},"latest"]},
        {"jsonrpc":"2.0","id":3,"method":"eth_getBalance","params":[address,"latest"]}
    ]);
    let arr: Vec<Value> = post_json_rpc(client, base_rpc_url, &batch, 12, "Base RPC", OpenGradientError::Payment).await?;

    let hex_to_dec = |id: u64| -> Result<String, OpenGradientError> {
        let clean = crate::taskmarket_tempo::strip_hex_prefix(rpc_batch_hex_result(&arr, id)?);
        if clean.is_empty() || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(OpenGradientError::Payment(format!("Base RPC invalid hex result for id={id}")));
        }
        let padded = if clean.len() % 2 == 1 { format!("0{clean}") } else { clean.to_string() };
        let bytes = hex::decode(padded).map_err(|e| OpenGradientError::Payment(format!("Base RPC hex decode failed (id={id}): {e}")))?;
        Ok(decimal_uint256_from_bytes(&bytes))
    };
    let (opg_bal, allow, eth_wei) = (hex_to_dec(1)?, hex_to_dec(2)?, hex_to_dec(3)?);
    let has_gas = eth_wei.parse::<u128>().unwrap_or(0) >= 100_000_000_000_000; // >= 0.0001 ETH

    Ok(OpenGradientOpgWalletStatus {
        address: Some(address.to_string()),
        opg_balance_display: format_wei_18(&opg_bal),
        opg_balance_wei: opg_bal,
        permit2_allowance_display: format_wei_18(&allow),
        permit2_allowance_wei: allow,
        eth_balance_wei: eth_wei,
        has_minimum_gas: has_gas,
    })
}

/// Encodes calldata for ERC-20 `approve(Permit2, bounded_amount_wei)` on Base Mainnet (`8453`).
pub fn encode_opg_permit2_approve_calldata(amount_wei_decimal: &str) -> Result<Vec<u8>, OpenGradientError> {
    let amt_word = parse_decimal_uint256_be(amount_wei_decimal)?;
    if amt_word == [0xff; 32] {
        return Err(OpenGradientError::Payment("unbounded uint256::MAX Permit2 approval is forbidden; specify a bounded $OPG cap".into()));
    }
    let permit2_bytes = hex::decode(SURPLUS_PERMIT2_CONTRACT.trim_start_matches("0x"))
        .map_err(|_| OpenGradientError::Payment("invalid Permit2 constant".into()))?;
    let mut out = Vec::with_capacity(68);
    out.extend_from_slice(&[0x09, 0x5e, 0xa7, 0xb3]); // approve(address,uint256)
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(&permit2_bytes);
    out.extend_from_slice(&amt_word);
    Ok(out)
}

/// Signs and broadcasts a bounded Base Mainnet EIP-1559 (Type-2) ERC-20 `approve(Permit2, cap)` tx.
/// Returns `(tx_hash, confirmed)` where `confirmed` is `true` only if a mined `0x1` receipt was observed.
pub async fn send_bounded_opg_permit2_approve(
    client: &reqwest::Client,
    base_rpc_url: &str,
    wallet_key: &WalletSigningKey,
    wallet_address: &str,
    amount_wei_decimal: &str,
) -> Result<(String, bool), OpenGradientError> {
    let signer = crate::taskmarket::EvmSecp256k1Signer::from_private_key_hex(wallet_key.to_string())
        .map_err(|_| OpenGradientError::Payment("invalid secp256k1 wallet private key".into()))?;
    if !signer.payer_address().eq_ignore_ascii_case(wallet_address.trim()) {
        return Err(OpenGradientError::Payment(
            "OpenGradient wallet private key does not match expected walletAddress".into(),
        ));
    }
    let calldata = encode_opg_permit2_approve_calldata(amount_wei_decimal)?;
    // Fetch nonce & gas price via Base RPC
    let batch = json!([
        {"jsonrpc":"2.0","id":1,"method":"eth_getTransactionCount","params":[wallet_address,"pending"]},
        {"jsonrpc":"2.0","id":2,"method":"eth_gasPrice","params":[]}
    ]);
    let arr: Vec<Value> = post_json_rpc(client, base_rpc_url, &batch, 12, "Base RPC gas/nonce query", OpenGradientError::Payment).await?;
    let parse_u64 = |id: u64| -> Result<u64, OpenGradientError> {
        let h = crate::taskmarket_tempo::strip_hex_prefix(rpc_batch_hex_result(&arr, id)?);
        u64::from_str_radix(h, 16).map_err(|e| OpenGradientError::Payment(e.to_string()))
    };
    let nonce = parse_u64(1)?;
    let gas_price = parse_u64(2)?.saturating_mul(12).saturating_div(10).max(1_000_000);
    let priority_fee = u128::from((gas_price / 10).max(100_000));
    let raw = crate::taskmarket::encode_signed_eip1559_tx(
        &signer, OG_BASE_CHAIN_ID, nonce, priority_fee, u128::from(gas_price), 100_000, OG_BASE_OPG_ADDRESS, 0, &calldata,
    ).map_err(|e| OpenGradientError::Payment(e.to_string()))?;
    let raw_tx_hex = format!("0x{}", hex::encode(raw));
    let send_req = json!({"jsonrpc":"2.0","id":3,"method":"eth_sendRawTransaction","params":[raw_tx_hex]});
    let body: Value = post_json_rpc(client, base_rpc_url, &send_req, 20, "Base eth_sendRawTransaction", OpenGradientError::Payment).await?;
    if let Some(err) = body.get("error") && !err.is_null() {
        return Err(OpenGradientError::Payment(format!("Permit2 approval tx rejected: {err}")));
    }
    let tx_hash = body
        .get("result")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| OpenGradientError::Payment("Base RPC returned no tx hash".into()))?;
    // Poll Base receipt (~2s blocks, bounded to 12s) so reverted approvals fail closed and
    // immediate allowance refreshes reflect the newly mined approval or revocation.
    let receipt_req = json!({"jsonrpc":"2.0","id":4,"method":"eth_getTransactionReceipt","params":[&tx_hash]});
    let mut confirmed = false;
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let Ok(rec): Result<Value, _> = post_json_rpc(client, base_rpc_url, &receipt_req, 8, "Base eth_getTransactionReceipt", OpenGradientError::Payment).await else {
            continue;
        };
        match rec.get("result").and_then(classify_tx_receipt_status) {
            Some(true) => { confirmed = true; break; }
            Some(false) => {
                return Err(OpenGradientError::Payment(format!(
                    "Permit2 approval transaction reverted on Base ({tx_hash})"
                )));
            }
            None => continue,
        }
    }
    Ok((tx_hash, confirmed))
}

/// Classifies an `eth_getTransactionReceipt` `result` object: `None` if pending/null,
/// `Some(true)` if mined with status `0x1`, or `Some(false)` if mined and reverted.
pub fn classify_tx_receipt_status(receipt_result: &Value) -> Option<bool> {
    let status = receipt_result.as_object()?.get("status")?.as_str()?.trim();
    Some(status.eq_ignore_ascii_case("0x1") || status == "1")
}
