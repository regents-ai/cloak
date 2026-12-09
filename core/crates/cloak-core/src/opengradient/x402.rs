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
            provider: Arc::new(rustls::crypto::ring::default_provider()),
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
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| OpenGradientError::Crypto(format!("TLS protocol config error: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();

    let mut builder = reqwest::Client::builder()
        .use_preconfigured_tls(tls_cfg)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(90));
    if via_tor {
        let proxy = tor_socks_proxy
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| OpenGradientError::TorNotQualified("no active Tor SOCKS5 proxy".into()))?;
        builder = builder.proxy(
            reqwest::Proxy::all(proxy)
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
        let expected_pay = expected_tee_payment_address.trim();
        let expected_hex = expected_pay.strip_prefix("0x").or_else(|| expected_pay.strip_prefix("0X")).unwrap_or("");
        if expected_hex.len() != 40
            || !expected_hex.bytes().all(|b| b.is_ascii_hexdigit())
            || expected_hex.bytes().all(|b| b == b'0')
        {
            return Err(OpenGradientError::Payment(
                "on-chain TEE paymentAddress is missing or zero; refusing x402 payment".into(),
            ));
        }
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

/// Fetches Base Mainnet `$OPG` balance, Permit2 allowance, and ETH gas balance via JSON-RPC.
pub async fn fetch_opg_wallet_status(
    client: &reqwest::Client,
    base_rpc_url: &str,
    address: &str,
) -> Result<OpenGradientOpgWalletStatus, OpenGradientError> {
    let addr_hex = address
        .trim()
        .strip_prefix("0x")
        .or_else(|| address.trim().strip_prefix("0X"))
        .ok_or_else(|| OpenGradientError::Payment("invalid Base wallet address".into()))?;
    if addr_hex.len() != 40 || !addr_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OpenGradientError::Payment("invalid Base wallet address length".into()));
    }
    let permit2_hex = SURPLUS_PERMIT2_CONTRACT.trim_start_matches("0x");
    // balanceOf(address) = 0x70a08231
    let bal_data = format!("0x70a08231{:0>64}", addr_hex.to_ascii_lowercase());
    // allowance(address,address) = 0xdd62ed3e
    let allow_data = format!("0xdd62ed3e{:0>64}{:0>64}", addr_hex.to_ascii_lowercase(), permit2_hex.to_ascii_lowercase());

    let batch = json!([
        {"jsonrpc":"2.0","id":1,"method":"eth_call","params":[{"to":OG_BASE_OPG_ADDRESS,"data":bal_data},"latest"]},
        {"jsonrpc":"2.0","id":2,"method":"eth_call","params":[{"to":OG_BASE_OPG_ADDRESS,"data":allow_data},"latest"]},
        {"jsonrpc":"2.0","id":3,"method":"eth_getBalance","params":[address,"latest"]}
    ]);
    let resp = client
        .post(base_rpc_url)
        .json(&batch)
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| OpenGradientError::Payment(format!("Base RPC failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(OpenGradientError::Payment(format!("Base RPC returned HTTP {}", resp.status())));
    }
    let arr: Vec<Value> = resp
        .json()
        .await
        .map_err(|e| OpenGradientError::Payment(format!("Base RPC invalid JSON: {e}")))?;

    let hex_to_dec = |id: u64| -> Result<String, OpenGradientError> {
        let item = arr
            .iter()
            .find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
            .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC batch missing response id={id}")))?;
        if let Some(err) = item.get("error") && !err.is_null() {
            return Err(OpenGradientError::Payment(format!("Base RPC error (id={id}): {err}")));
        }
        let h = item
            .get("result")
            .and_then(Value::as_str)
            .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC missing hex result for id={id}")))?;
        let clean = h.strip_prefix("0x").or_else(|| h.strip_prefix("0X")).unwrap_or(h);
        if clean.is_empty() || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(OpenGradientError::Payment(format!("Base RPC invalid hex result for id={id}")));
        }
        let padded = if clean.len() % 2 == 1 { format!("0{clean}") } else { clean.to_string() };
        let bytes = hex::decode(padded)
            .map_err(|e| OpenGradientError::Payment(format!("Base RPC hex decode failed (id={id}): {e}")))?;
        Ok(decimal_uint256_from_bytes(&bytes))
    };
    let opg_bal = hex_to_dec(1)?;
    let allow = hex_to_dec(2)?;
    let eth_wei = hex_to_dec(3)?;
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
pub async fn send_bounded_opg_permit2_approve(
    client: &reqwest::Client,
    base_rpc_url: &str,
    wallet_key: &WalletSigningKey,
    wallet_address: &str,
    amount_wei_decimal: &str,
) -> Result<String, OpenGradientError> {
    let key_hex = wallet_key.trim().strip_prefix("0x").or_else(|| wallet_key.trim().strip_prefix("0X")).unwrap_or(wallet_key.trim());
    let key_bytes: [u8; 32] = hex::decode(key_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| OpenGradientError::Payment("invalid wallet private key".into()))?;
    let derived = crate::vault::derive_evm_address_from_key(&key_bytes)
        .ok_or_else(|| OpenGradientError::Payment("invalid secp256k1 wallet private key".into()))?;
    if !derived.eq_ignore_ascii_case(wallet_address.trim()) {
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
    let resp = client
        .post(base_rpc_url)
        .json(&batch)
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| OpenGradientError::Payment(format!("Base RPC gas/nonce query failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(OpenGradientError::Payment(format!("Base RPC gas/nonce query HTTP {}", resp.status())));
    }
    let arr: Vec<Value> = resp.json().await.map_err(|e| OpenGradientError::Payment(e.to_string()))?;
    let parse_u64 = |id: u64| -> Result<u64, OpenGradientError> {
        let item = arr.iter().find(|v| v.get("id").and_then(Value::as_u64) == Some(id))
            .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC missing response id={id}")))?;
        if let Some(err) = item.get("error") && !err.is_null() {
            return Err(OpenGradientError::Payment(format!("Base RPC error id={id}: {err}")));
        }
        let h = item.get("result").and_then(Value::as_str)
            .ok_or_else(|| OpenGradientError::Payment(format!("Base RPC missing result id={id}")))?;
        u64::from_str_radix(h.trim_start_matches("0x"), 16).map_err(|e| OpenGradientError::Payment(e.to_string()))
    };
    let nonce = parse_u64(1)?;
    let gas_price = parse_u64(2)?.saturating_mul(12).saturating_div(10).max(1_000_000);
    let raw_tx_hex = sign_eip1559_base_tx(wallet_key, nonce, gas_price, 100_000, OG_BASE_OPG_ADDRESS, &calldata)?;
    let send_resp = client
        .post(base_rpc_url)
        .json(&json!({"jsonrpc":"2.0","id":3,"method":"eth_sendRawTransaction","params":[raw_tx_hex]}))
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| OpenGradientError::Payment(format!("Base eth_sendRawTransaction failed: {e}")))?;
    if !send_resp.status().is_success() {
        return Err(OpenGradientError::Payment(format!("Base eth_sendRawTransaction HTTP {}", send_resp.status())));
    }
    let body: Value = send_resp.json().await.map_err(|e| OpenGradientError::Payment(e.to_string()))?;
    if let Some(err) = body.get("error") && !err.is_null() {
        return Err(OpenGradientError::Payment(format!("Permit2 approval tx rejected: {err}")));
    }
    body.get("result")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| OpenGradientError::Payment("Base RPC returned no tx hash".into()))
}

fn rlp_bytes(b: &[u8]) -> Vec<u8> {
    if b.len() == 1 && b[0] < 0x80 {
        vec![b[0]]
    } else if b.len() <= 55 {
        let mut out = Vec::with_capacity(1 + b.len());
        out.push(0x80 + b.len() as u8);
        out.extend_from_slice(b);
        out
    } else {
        let lb = u64_be_minimal(b.len() as u64);
        let mut out = Vec::with_capacity(1 + lb.len() + b.len());
        out.push(0xb7 + lb.len() as u8);
        out.extend_from_slice(&lb);
        out.extend_from_slice(b);
        out
    }
}

fn rlp_u64(v: u64) -> Vec<u8> { rlp_bytes(&u64_be_minimal(v)) }
fn u64_be_minimal(v: u64) -> Vec<u8> {
    if v == 0 { return Vec::new(); }
    let b = v.to_be_bytes();
    let i = b.iter().position(|&x| x != 0).unwrap_or(8);
    b[i..].to_vec()
}
fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = items.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total + 9);
    if total <= 55 {
        out.push(0xc0 + total as u8);
    } else {
        let lb = u64_be_minimal(total as u64);
        out.push(0xf7 + lb.len() as u8);
        out.extend_from_slice(&lb);
    }
    for it in items { out.extend_from_slice(it); }
    out
}

fn sign_eip1559_base_tx(
    wallet_key: &WalletSigningKey,
    nonce: u64,
    max_fee_per_gas: u64,
    gas_limit: u64,
    to_addr: &str,
    data: &[u8],
) -> Result<String, OpenGradientError> {
    let sk_hex = wallet_key.trim().strip_prefix("0x").unwrap_or(wallet_key.trim());
    let sk_bytes = hex::decode(sk_hex).map_err(|_| OpenGradientError::Payment("invalid wallet private key".into()))?;
    let sk = k256::ecdsa::SigningKey::from_slice(&sk_bytes)
        .map_err(|_| OpenGradientError::Payment("invalid secp256k1 key".into()))?;
    let to_bytes = hex::decode(to_addr.trim_start_matches("0x"))
        .map_err(|_| OpenGradientError::Payment("invalid contract address".into()))?;
    let priority_fee = (max_fee_per_gas / 10).max(100_000);
    let unsigned_items = vec![
        rlp_u64(OG_BASE_CHAIN_ID),
        rlp_u64(nonce),
        rlp_u64(priority_fee),
        rlp_u64(max_fee_per_gas),
        rlp_u64(gas_limit),
        rlp_bytes(&to_bytes),
        rlp_u64(0),
        rlp_bytes(data),
        rlp_list(&[]), // empty accessList
    ];
    let mut sighash_input = vec![0x02u8];
    sighash_input.extend_from_slice(&rlp_list(&unsigned_items));
    let digest = crate::credentials::keccak256(&sighash_input);
    let (sig, recid) = sk.sign_prehash_recoverable(&digest)
        .map_err(|e| OpenGradientError::Payment(format!("secp256k1 tx sign failed: {e}")))?;
    let sig_bytes = sig.to_bytes();
    let trim_be = |s: &[u8]| -> Vec<u8> {
        let i = s.iter().position(|&b| b != 0).unwrap_or(s.len());
        s[i..].to_vec()
    };
    let mut signed_items = unsigned_items;
    signed_items.push(rlp_u64(u64::from(recid.to_byte())));
    signed_items.push(rlp_bytes(&trim_be(&sig_bytes[..32])));
    signed_items.push(rlp_bytes(&trim_be(&sig_bytes[32..64])));
    let mut raw = vec![0x02u8];
    raw.extend_from_slice(&rlp_list(&signed_items));
    Ok(format!("0x{}", hex::encode(raw)))
}
