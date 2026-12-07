//! Atomic ERC-5564 / ERC-6538 Stealth Addresses (Scheme 1: `SECP256K1_WITH_VIEW_TAGS`)
//! and Tor-isolated ENS + ERC-3668 CCIP-Read resolution.
//!
//! Strictly safer than `kohaku-cli`:
//! 1. Stealth sends ALWAYS compile transfer + `ERC5564Announcer.announce` into a single
//!    atomic EIP-7702 batch — funds can NEVER land unannounced if a second tx fails.
//! 2. `.stealth-start-block` is encrypted inside `CSW2` (`Saved.stealth_start_block`),
//!    never stored as a plaintext dotfile on disk.
//! 3. All ENS registry, resolver, and ERC-3668 offchain CCIP-Read lookups route strictly
//!    over isolated Tor circuits (`ens-resolve` / `ens-ccip`) with SSRF protection
//!    (HTTPS-only, loopback/RFC1918/link-local blocked, redirects disabled, 64 KiB cap).

use std::{net::IpAddr, time::Duration};

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, Bytes, U256, address, keccak256},
    providers::Provider,
    rpc::types::TransactionRequest,
    sol,
    sol_types::{SolCall, SolError},
    transports::http::reqwest::Url,
};
use k256::{
    EncodedPoint, ProjectivePoint, PublicKey, Scalar, SecretKey,
    elliptic_curve::{
        ops::Reduce,
        sec1::{FromEncodedPoint, ToEncodedPoint},
    },
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{chain::QuorumRpc, http, protocol::Failure};

/// ERC-5564 Scheme 1 (`SECP256K1_WITH_VIEW_TAGS`).
pub const ERC5564_SCHEME_ID: u64 = 1;

/// Canonical ERC-5564 Singleton Stealth Announcer (same address on mainnet, Sepolia, L2s).
pub const ERC5564_ANNOUNCER_ADDRESS: Address =
    address!("0x55649E01B5Df198D18F95b5cc5051630cfD45564");

/// Canonical ERC-6538 Singleton Stealth Meta-Address Registry.
pub const ERC6538_REGISTRY_ADDRESS: Address =
    address!("0x6538E6bf4B0eBd30A8Ea093027Ac2422ce5d6538");

/// Canonical ENS Registry (Ethereum mainnet & Sepolia).
pub const ENS_REGISTRY_ADDRESS: Address = address!("0x00000000000C2E074eC69A0dFb2997BA6C7d2e1e");

/// Standard text record key for ERC-5564 stealth meta-address on ENS/GNS/WNS.
pub const ENS_STEALTH_TEXT_KEY: &str = "stealth-address-scheme-1";

/// Maximum CCIP-Read offchain response size (64 KiB).
const MAX_CCIP_RESPONSE_BYTES: usize = 64 * 1024;

sol! {
    interface IERC20Transfer {
        function transfer(address to, uint256 value) external returns (bool);
    }

    interface IERC5564Announcer {
        function announce(
            uint256 schemeId,
            address stealthAddress,
            bytes calldata ephemeralPubKey,
            bytes calldata metadata
        ) external;
    }

    interface IERC6538Registry {
        function registerKeys(
            uint256 schemeId,
            bytes calldata stealthMetaAddress
        ) external;

        function stealthMetaAddressOf(
            address registrant,
            uint256 schemeId
        ) external view returns (bytes memory);
    }

    interface IENSRegistry {
        function resolver(bytes32 node) external view returns (address);
    }

    interface IENSPublicResolver {
        function addr(bytes32 node) external view returns (address);
        function text(bytes32 node, string calldata key) external view returns (string memory);
    }

    /// ERC-3668 OffchainLookup revert error (`0x556f1830`).
    error OffchainLookup(
        address sender,
        string[] urls,
        bytes callData,
        bytes4 callbackFunction,
        bytes extraData
    );
}

/// Canonical ERC-5564 announcer deployment block floor per chain so stealth scans never
/// walk pre-deployment history.
pub fn announcer_deploy_block(chain_id: u64) -> u64 {
    match chain_id {
        1 => 19_856_000,
        11_155_111 => 5_750_000,
        8_453 => 14_150_000,
        42_161 => 208_000_000,
        137 => 56_600_000,
        _ => 0,
    }
}

/// Clamps a requested or observed stealth start block to at least the chain's
/// canonical ERC-5564 announcer deployment block.
pub fn clamp_stealth_start_block(chain_id: u64, requested_block: u64) -> u64 {
    requested_block.max(announcer_deploy_block(chain_id))
}

/// Decoded ERC-5564 Scheme 1 stealth meta-address (`spendingPubKey || viewingPubKey`, 66 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StealthMetaAddress {
    pub spending_pubkey: [u8; 33],
    pub viewing_pubkey: [u8; 33],
}

impl StealthMetaAddress {
    pub fn to_bytes(&self) -> [u8; 66] {
        let mut out = [0u8; 66];
        out[..33].copy_from_slice(&self.spending_pubkey);
        out[33..].copy_from_slice(&self.viewing_pubkey);
        out
    }

    pub fn to_uri(&self, chain_prefix: &str) -> String {
        format!("st:{chain_prefix}:0x{}", hex::encode(self.to_bytes()))
    }

    pub fn parse_uri(uri: &str) -> Result<Self, Failure> {
        let trimmed = uri.trim();
        let hex_part = if let Some(rest) = trimmed.strip_prefix("st:") {
            let Some((_, payload)) = rest.split_once(':') else {
                return Err(Failure::invalid_request(
                    "Stealth meta-address URI must be st:<network>:0x<132-hex>.",
                    "stealth uri",
                ));
            };
            payload
        } else {
            trimmed
        };
        let raw_hex = hex_part
            .strip_prefix("0x")
            .or_else(|| hex_part.strip_prefix("0X"))
            .ok_or_else(|| {
                Failure::invalid_request(
                    "Stealth meta-address payload must be 0x-prefixed hex.",
                    "stealth hex",
                )
            })?;
        if raw_hex.len() != 132 {
            return Err(Failure::invalid_request(
                "ERC-5564 scheme-1 stealth meta-address must be 66 bytes (132 hex chars).",
                "stealth len",
            ));
        }
        let bytes = hex::decode(raw_hex).map_err(|_| {
            Failure::invalid_request("Stealth meta-address hex is malformed.", "stealth decode")
        })?;
        let mut spending_pubkey = [0u8; 33];
        let mut viewing_pubkey = [0u8; 33];
        spending_pubkey.copy_from_slice(&bytes[..33]);
        viewing_pubkey.copy_from_slice(&bytes[33..66]);
        // Validate both compressed points lie on secp256k1.
        let _ = decompress_point(&spending_pubkey)?;
        let _ = decompress_point(&viewing_pubkey)?;
        Ok(Self {
            spending_pubkey,
            viewing_pubkey,
        })
    }
}

/// Wallet-owned ERC-5564 spending & viewing key material (zeroized on drop).
pub struct StealthKeySet {
    pub spending_priv: Zeroizing<[u8; 32]>,
    pub viewing_priv: Zeroizing<[u8; 32]>,
    pub meta_address: StealthMetaAddress,
}

impl StealthKeySet {
    pub fn from_raw_keys(
        spending_priv: Zeroizing<[u8; 32]>,
        viewing_priv: Zeroizing<[u8; 32]>,
    ) -> Result<Self, Failure> {
        let spend_sk = SecretKey::from_slice(spending_priv.as_slice())
            .map_err(|_| Failure::internal("stealth spending_key"))?;
        let view_sk = SecretKey::from_slice(viewing_priv.as_slice())
            .map_err(|_| Failure::internal("stealth viewing_key"))?;
        let spend_compressed = spend_sk.public_key().to_encoded_point(true);
        let view_compressed = view_sk.public_key().to_encoded_point(true);
        let mut spending_pubkey = [0u8; 33];
        let mut viewing_pubkey = [0u8; 33];
        spending_pubkey.copy_from_slice(spend_compressed.as_bytes());
        viewing_pubkey.copy_from_slice(view_compressed.as_bytes());
        Ok(Self {
            spending_priv,
            viewing_priv,
            meta_address: StealthMetaAddress {
                spending_pubkey,
                viewing_pubkey,
            },
        })
    }

    /// Encodes `ERC6538Registry.registerKeys(1, stealthMetaAddress)` calldata.
    pub fn register_keys_calldata(&self) -> Bytes {
        Bytes::from(
            IERC6538Registry::registerKeysCall {
                schemeId: U256::from(ERC5564_SCHEME_ID),
                stealthMetaAddress: Bytes::copy_from_slice(&self.meta_address.to_bytes()),
            }
            .abi_encode(),
        )
    }

    /// Checks whether an ERC-5564 announcement belongs to this wallet using the fast
    /// 1-byte `view_tag` filter before full secp256k1 point addition, returning the
    /// derived stealth private key (`Zeroizing<[u8; 32]>`) if matched.
    pub fn try_derive_stealth_private_key(
        &self,
        ephemeral_pubkey_compressed: &[u8; 33],
        view_tag: u8,
        announced_stealth_address: Address,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, Failure> {
        let view_sk = SecretKey::from_slice(self.viewing_priv.as_slice())
            .map_err(|_| Failure::internal("stealth view_sk"))?;
        let spend_sk = SecretKey::from_slice(self.spending_priv.as_slice())
            .map_err(|_| Failure::internal("stealth spend_sk"))?;
        let eph_point = decompress_point(ephemeral_pubkey_compressed)?;

        // S = p_view * R
        let shared_point = (eph_point * *view_sk.to_nonzero_scalar()).to_affine();
        let shared_compressed = PublicKey::from_affine(shared_point)
            .map_err(|_| Failure::internal("stealth shared"))?
            .to_encoded_point(true);
        let s_hash = keccak256(shared_compressed.as_bytes());
        if s_hash[0] != view_tag {
            return Ok(None);
        }

        let s_scalar = <Scalar as Reduce<k256::U256>>::reduce_bytes(s_hash.as_slice().into());
        let p_stealth_scalar = *spend_sk.to_nonzero_scalar() + s_scalar;
        if bool::from(p_stealth_scalar.is_zero()) {
            return Ok(None);
        }

        let stealth_point = (ProjectivePoint::GENERATOR * p_stealth_scalar).to_affine();
        let derived_addr = affine_to_eth_address(stealth_point)?;
        if derived_addr != announced_stealth_address {
            return Ok(None);
        }
        let mut priv_bytes = Zeroizing::new([0u8; 32]);
        priv_bytes.copy_from_slice(&p_stealth_scalar.to_bytes());
        Ok(Some(priv_bytes))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedStealthOutput {
    pub stealth_address: Address,
    pub ephemeral_pubkey: [u8; 33],
    pub view_tag: u8,
    pub metadata: Vec<u8>,
}

/// Generates a one-time ERC-5564 stealth address + ephemeral public key + metadata.
pub fn generate_stealth_address(
    meta: &StealthMetaAddress,
    token: Option<Address>,
    amount: U256,
) -> Result<GeneratedStealthOutput, Failure> {
    let mut eph_bytes = Zeroizing::new([0u8; 32]);
    let eph_sk = loop {
        SysRng
            .try_fill_bytes(eph_bytes.as_mut())
            .map_err(|_| Failure::internal("stealth rng"))?;
        if let Ok(sk) = SecretKey::from_slice(eph_bytes.as_slice()) {
            break sk;
        }
    };
    generate_stealth_address_with_ephemeral(meta, &eph_sk, token, amount)
}

pub(crate) fn generate_stealth_address_with_ephemeral(
    meta: &StealthMetaAddress,
    eph_sk: &SecretKey,
    token: Option<Address>,
    amount: U256,
) -> Result<GeneratedStealthOutput, Failure> {
    let spend_point = decompress_point(&meta.spending_pubkey)?;
    let view_point = decompress_point(&meta.viewing_pubkey)?;

    // S = r * P_view
    let shared_point = (view_point * *eph_sk.to_nonzero_scalar()).to_affine();
    let shared_compressed = PublicKey::from_affine(shared_point)
        .map_err(|_| Failure::internal("stealth shared_point"))?
        .to_encoded_point(true);
    let s_hash = keccak256(shared_compressed.as_bytes());
    let view_tag = s_hash[0];

    let s_scalar = <Scalar as Reduce<k256::U256>>::reduce_bytes(s_hash.as_slice().into());
    // P_stealth = P_spend + s_h * G
    let stealth_point = (spend_point + (ProjectivePoint::GENERATOR * s_scalar)).to_affine();
    let stealth_address = affine_to_eth_address(stealth_point)?;

    let eph_pub_enc = eph_sk.public_key().to_encoded_point(true);
    let mut ephemeral_pubkey = [0u8; 33];
    ephemeral_pubkey.copy_from_slice(eph_pub_enc.as_bytes());

    // ERC-5564 metadata: 1-byte viewTag || (optional 4-byte selector + 20-byte token + 32-byte amount)
    let mut metadata = Vec::with_capacity(57);
    metadata.push(view_tag);
    match token {
        None => {
            // Native ETH sentinel per ERC-5564 convention (0xeeee...eeee) + amount.
            metadata.extend_from_slice(&[0xeeu8; 20]);
            metadata.extend_from_slice(&amount.to_be_bytes::<32>());
        }
        Some(erc20) => {
            // ERC-20 transfer selector (0xa9059cbb) + token address + amount.
            metadata.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]);
            metadata.extend_from_slice(erc20.as_slice());
            metadata.extend_from_slice(&amount.to_be_bytes::<32>());
        }
    }

    Ok(GeneratedStealthOutput {
        stealth_address,
        ephemeral_pubkey,
        view_tag,
        metadata,
    })
}

/// One call inside an atomic EIP-7702 / Smart Account batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtomicBatchCall {
    pub to: Address,
    pub value: U256,
    pub data: Bytes,
    pub summary: String,
}

/// Builds a strictly atomic 2-call batch (`[transfer, ERC5564Announcer.announce]`)
/// so a stealth transfer can NEVER confirm on-chain without its announcement.
pub fn build_atomic_stealth_send_batch(
    meta: &StealthMetaAddress,
    token: Option<Address>,
    amount: U256,
) -> Result<(GeneratedStealthOutput, Vec<AtomicBatchCall>), Failure> {
    if amount.is_zero() {
        return Err(Failure::invalid_request(
            "Stealth transfer amount must be greater than zero.",
            "stealth amount",
        ));
    }
    let output = generate_stealth_address(meta, token, amount)?;
    let transfer_call = match token {
        None => AtomicBatchCall {
            to: output.stealth_address,
            value: amount,
            data: Bytes::new(),
            summary: format!(
                "Transfer {amount} wei ETH to stealth address {}",
                output.stealth_address
            ),
        },
        Some(erc20) => {
            let calldata = IERC20Transfer::transferCall {
                to: output.stealth_address,
                value: amount,
            }
            .abi_encode();
            AtomicBatchCall {
                to: erc20,
                value: U256::ZERO,
                data: Bytes::from(calldata),
                summary: format!(
                    "Transfer {amount} units of ERC-20 {erc20} to stealth address {}",
                    output.stealth_address
                ),
            }
        }
    };
    let announce_calldata = IERC5564Announcer::announceCall {
        schemeId: U256::from(ERC5564_SCHEME_ID),
        stealthAddress: output.stealth_address,
        ephemeralPubKey: Bytes::copy_from_slice(&output.ephemeral_pubkey),
        metadata: Bytes::copy_from_slice(&output.metadata),
    }
    .abi_encode();
    let announce_call = AtomicBatchCall {
        to: ERC5564_ANNOUNCER_ADDRESS,
        value: U256::ZERO,
        data: Bytes::from(announce_calldata),
        summary: format!(
            "Announce ERC-5564 scheme-1 stealth payment for {}",
            output.stealth_address
        ),
    };
    Ok((output, vec![transfer_call, announce_call]))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StealthAddressReply {
    pub schema_version: String,
    pub chain_id: u64,
    pub scheme_id: u64,
    pub stealth_meta_address_uri: String,
    pub spending_pubkey_hex: String,
    pub viewing_pubkey_hex: String,
    pub stealth_start_block: u64,
    pub announcer_address: String,
    pub registry_address: String,
    pub register_keys_calldata_hex: String,
    pub atomic_announce_enforced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveEnsRequest {
    pub name: String,
    #[serde(default, alias = "ens_registry_override")]
    pub ens_registry_override: Option<String>,
}

/// EIP-137 `namehash` for ENS / GNS / WNS domains (normalized lowercase ASCII labels).
pub fn ens_namehash(name: &str) -> Result<B256, Failure> {
    let trimmed = name.trim().trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(Failure::invalid_request(
            "ENS name is empty or exceeds maximum length.",
            "ens name",
        ));
    }
    let mut node = [0u8; 32];
    for label in trimmed.rsplit('.') {
        if label.is_empty()
            || label.len() > 63
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Failure::invalid_request(
                "ENS label contains unsupported characters.",
                "ens label",
            ));
        }
        let label_hash = keccak256(label.as_bytes());
        let mut combined = [0u8; 64];
        combined[..32].copy_from_slice(&node);
        combined[32..].copy_from_slice(label_hash.as_slice());
        node = keccak256(combined).into();
    }
    Ok(B256::from(node))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedEnsRecord {
    pub schema_version: String,
    pub name: String,
    pub namehash: String,
    pub resolver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stealth_meta_address: Option<String>,
    pub routed_via_isolated_tor: bool,
    pub ccip_used: bool,
}

/// Validates an ERC-3668 CCIP-Read offchain gateway URL strictly against SSRF:
/// HTTPS only, no credentials, no loopback/RFC1918/link-local IP literals.
pub fn validate_ccip_gateway_url(raw: &str) -> Result<Url, Failure> {
    let url = Url::parse(raw).map_err(|_| {
        Failure::rejected(
            "CCIP-Read gateway URL is malformed.",
            "ens ccip_url_invalid",
        )
    })?;
    if url.scheme() != "https" {
        return Err(Failure::rejected(
            "CCIP-Read gateway must use HTTPS (HTTP and non-web schemes are blocked).",
            "ens ccip_non_https",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Failure::rejected(
            "CCIP-Read gateway URL cannot embed credentials.",
            "ens ccip_credentials",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| Failure::rejected("CCIP-Read gateway has no host.", "ens ccip_no_host"))?
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(Failure::rejected(
            "CCIP-Read gateway host targets a local/private domain.",
            "ens ccip_ssrf_host",
        ));
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
        };
        if forbidden {
            return Err(Failure::rejected(
                "CCIP-Read gateway IP literal targets a private/loopback address.",
                "ens ccip_ssrf_ip",
            ));
        }
    }
    Ok(url)
}

/// Resolves an ENS name's `addr(node)` and `text(node, "stealth-address-scheme-1")`
/// strictly through isolated Tor (`QuorumRpc` + Tor-scoped CCIP-Read callback).
pub async fn resolve_ens_over_tor(
    rpc: &QuorumRpc,
    name: &str,
    ens_registry_override: Option<Address>,
) -> Result<ResolvedEnsRecord, Failure> {
    let node = ens_namehash(name)?;
    let registry = ens_registry_override.unwrap_or(ENS_REGISTRY_ADDRESS);
    let at = BlockId::latest();

    let resolver = rpc
        .read_required(registry, IENSRegistry::resolverCall { node }, at)
        .await?;
    if resolver == Address::ZERO {
        return Err(Failure::rejected(
            "No ENS resolver is configured for that name.",
            "ens no_resolver",
        ));
    }

    let mut ccip_used = false;
    let addr_res = call_with_ccip_tor(
        rpc,
        resolver,
        Bytes::from(IENSPublicResolver::addrCall { node }.abi_encode()),
        at,
        &mut ccip_used,
    )
    .await?;
    let resolved_addr = addr_res
        .as_ref()
        .and_then(|raw| IENSPublicResolver::addrCall::abi_decode_returns(raw).ok())
        .filter(|a| *a != Address::ZERO)
        .map(|a| a.to_checksum(None));

    let stealth_res = call_with_ccip_tor(
        rpc,
        resolver,
        Bytes::from(
            IENSPublicResolver::textCall {
                node,
                key: ENS_STEALTH_TEXT_KEY.to_owned(),
            }
            .abi_encode(),
        ),
        at,
        &mut ccip_used,
    )
    .await?;
    let stealth_meta_address = stealth_res
        .as_ref()
        .and_then(|raw| IENSPublicResolver::textCall::abi_decode_returns(raw).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(ref uri) = stealth_meta_address {
        // Validate any published stealth meta-address before returning it to callers.
        let _ = StealthMetaAddress::parse_uri(uri)?;
    }

    Ok(ResolvedEnsRecord {
        schema_version: "cloak-wallet/v1".to_owned(),
        name: name.trim().to_ascii_lowercase(),
        namehash: format!("{node:#x}"),
        resolver: resolver.to_checksum(None),
        address: resolved_addr,
        stealth_meta_address,
        routed_via_isolated_tor: true,
        ccip_used,
    })
}

async fn call_with_ccip_tor(
    rpc: &QuorumRpc,
    resolver: Address,
    calldata: Bytes,
    at: BlockId,
    ccip_used: &mut bool,
) -> Result<Option<Bytes>, Failure> {
    let req = TransactionRequest::default()
        .to(resolver)
        .input(calldata.into());
    match rpc.primary().call(req).block(at).await {
        Ok(out) => Ok(Some(out)),
        Err(err) => {
            // Inspect for ERC-3668 `OffchainLookup` revert data (`0x556f1830`).
            let Some(revert_data) = err.as_error_resp().and_then(|resp| resp.as_revert_data())
            else {
                return Ok(None);
            };
            let Ok(lookup) = OffchainLookup::abi_decode(&revert_data) else {
                return Ok(None);
            };
            if lookup.sender != resolver {
                return Err(Failure::rejected(
                    "ERC-3668 OffchainLookup sender did not match the resolver contract.",
                    "ens ccip_sender_mismatch",
                ));
            }
            let response_bytes = fetch_ccip_over_tor(&lookup).await?;
            *ccip_used = true;
            // Encode `callbackFunction(bytes response, bytes extraData)`
            let mut cb_input =
                Vec::with_capacity(4 + 128 + response_bytes.len() + lookup.extraData.len());
            cb_input.extend_from_slice(lookup.callbackFunction.as_slice());
            let encoded_args = alloy::sol_types::SolValue::abi_encode_params(&(
                Bytes::from(response_bytes),
                lookup.extraData,
            ));
            cb_input.extend_from_slice(&encoded_args);
            let cb_req = TransactionRequest::default()
                .to(resolver)
                .input(Bytes::from(cb_input).into());
            let out = rpc
                .primary()
                .call(cb_req)
                .block(at)
                .await
                .map_err(|_| Failure::network("ens ccip_callback"))?;
            Ok(Some(out))
        }
    }
}

async fn fetch_ccip_over_tor(lookup: &OffchainLookup) -> Result<Vec<u8>, Failure> {
    let sender_hex = format!("{:#x}", lookup.sender);
    let data_hex = format!("0x{}", hex::encode(&lookup.callData));
    let client = http::build_client("ens-ccip", Duration::from_secs(20))?;
    let mut last_err = Failure::network("ens ccip_no_gateway");

    for template in lookup.urls.iter().take(4) {
        let is_get = template.contains("{data}");
        let expanded = template
            .replace("{sender}", &sender_hex)
            .replace("{data}", &data_hex);
        let url = match validate_ccip_gateway_url(&expanded) {
            Ok(u) => u,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let req = if is_get {
            client.get(url)
        } else {
            client.post(url).json(&serde_json::json!({
                "sender": sender_hex,
                "data": data_hex,
            }))
        };
        let Ok(resp) = req.send().await else {
            last_err = Failure::network("ens ccip_http");
            continue;
        };
        if !resp.status().is_success() {
            last_err = Failure::network("ens ccip_status");
            continue;
        }
        let Ok(body) = resp.bytes().await else {
            last_err = Failure::network("ens ccip_body");
            continue;
        };
        if body.len() > MAX_CCIP_RESPONSE_BYTES {
            last_err = Failure::rejected("CCIP-Read response exceeded 64 KiB.", "ens ccip_size");
            continue;
        }
        let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&body) else {
            last_err = Failure::network("ens ccip_json");
            continue;
        };
        let Some(hex_data) = parsed.get("data").and_then(|v| v.as_str()) else {
            last_err = Failure::network("ens ccip_data_field");
            continue;
        };
        let raw = hex::decode(hex_data.strip_prefix("0x").unwrap_or(hex_data))
            .map_err(|_| Failure::network("ens ccip_data_hex"))?;
        return Ok(raw);
    }
    Err(last_err)
}

fn decompress_point(compressed: &[u8; 33]) -> Result<ProjectivePoint, Failure> {
    let ep = EncodedPoint::from_bytes(compressed).map_err(|_| {
        Failure::invalid_request("Invalid compressed secp256k1 point.", "stealth point")
    })?;
    let opt = ProjectivePoint::from_encoded_point(&ep);
    if bool::from(opt.is_none()) {
        return Err(Failure::invalid_request(
            "Compressed public key is not on secp256k1.",
            "stealth curve_point",
        ));
    }
    Ok(opt.unwrap())
}

fn affine_to_eth_address(point: k256::AffinePoint) -> Result<Address, Failure> {
    let pk = PublicKey::from_affine(point).map_err(|_| Failure::internal("stealth affine"))?;
    let uncompressed = pk.to_encoded_point(false);
    let bytes = uncompressed.as_bytes();
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return Err(Failure::internal("stealth uncompressed"));
    }
    let hash = keccak256(&bytes[1..]);
    Ok(Address::from_slice(&hash[12..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::signers::local::PrivateKeySigner;

    #[test]
    fn erc5564_ecdh_generate_view_tag_and_recipient_key_derivation_roundtrip() {
        let spend = Zeroizing::new([0x11u8; 32]);
        let view = Zeroizing::new([0x22u8; 32]);
        let keys = StealthKeySet::from_raw_keys(spend, view).unwrap();

        let uri = keys.meta_address.to_uri("eth");
        assert!(uri.starts_with("st:eth:0x"));
        let parsed = StealthMetaAddress::parse_uri(&uri).unwrap();
        assert_eq!(parsed, keys.meta_address);

        let eph = SecretKey::from_slice(&[0x33u8; 32]).unwrap();
        let generated = generate_stealth_address_with_ephemeral(
            &parsed,
            &eph,
            None,
            U256::from(100_000_000_000_000_000u128),
        )
        .unwrap();

        // Wrong view tag is rejected in O(1) without point addition.
        assert!(
            keys.try_derive_stealth_private_key(
                &generated.ephemeral_pubkey,
                generated.view_tag ^ 0x01,
                generated.stealth_address,
            )
            .unwrap()
            .is_none()
        );

        // Matching announcement derives exact stealth private key whose Ethereum address matches!
        let derived_priv = keys
            .try_derive_stealth_private_key(
                &generated.ephemeral_pubkey,
                generated.view_tag,
                generated.stealth_address,
            )
            .unwrap()
            .expect("recipient must recover stealth private key");
        let signer = PrivateKeySigner::from_slice(derived_priv.as_slice()).unwrap();
        assert_eq!(signer.address(), generated.stealth_address);
    }

    #[test]
    fn atomic_stealth_send_batches_transfer_and_announce_together() {
        let keys = StealthKeySet::from_raw_keys(
            Zeroizing::new([0x44u8; 32]),
            Zeroizing::new([0x55u8; 32]),
        )
        .unwrap();
        let usdc = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
        let (out, batch) = build_atomic_stealth_send_batch(
            &keys.meta_address,
            Some(usdc),
            U256::from(5_000_000u64),
        )
        .unwrap();
        assert_eq!(batch.len(), 2, "must batch transfer + announce atomically");
        assert_eq!(batch[0].to, usdc);
        assert_eq!(batch[0].value, U256::ZERO);
        assert_eq!(&batch[0].data[..4], &[0xa9, 0x05, 0x9c, 0xbb]);
        assert_eq!(batch[1].to, ERC5564_ANNOUNCER_ADDRESS);
        assert_eq!(out.metadata[0], out.view_tag);
    }

    #[test]
    fn ens_namehash_matches_eip137_official_vectors() {
        assert_eq!(
            format!("{:#x}", ens_namehash("eth").unwrap()),
            "0x93cdeb708b7545dc668eb9280176169d1c33cfd8ed6f04690a0bcc88a93fc4ae"
        );
        assert_eq!(
            format!("{:#x}", ens_namehash("foo.eth").unwrap()),
            "0xde9b09fd7c5f901e23a3f19fecc54828e9c848539801e86591bd9801b019f84f"
        );
    }

    #[test]
    fn ccip_gateway_url_validator_blocks_ssrf_and_http() {
        assert!(validate_ccip_gateway_url("https://ccip.ens.xyz/v1/{sender}/{data}.json").is_ok());
        assert_eq!(
            validate_ccip_gateway_url("http://ccip.ens.xyz/a")
                .unwrap_err()
                .place,
            "ens ccip_non_https"
        );
        assert_eq!(
            validate_ccip_gateway_url("https://127.0.0.1:8545/a")
                .unwrap_err()
                .place,
            "ens ccip_ssrf_ip"
        );
        assert_eq!(
            validate_ccip_gateway_url("https://169.254.169.254/latest/meta-data/")
                .unwrap_err()
                .place,
            "ens ccip_ssrf_ip"
        );
        assert_eq!(
            validate_ccip_gateway_url("https://localhost/a")
                .unwrap_err()
                .place,
            "ens ccip_ssrf_host"
        );
    }

    #[test]
    fn stealth_start_block_clamps_to_canonical_announcer_floor() {
        assert_eq!(clamp_stealth_start_block(1, 0), 19_856_000);
        assert_eq!(clamp_stealth_start_block(1, 26_000_000), 26_000_000);
        assert_eq!(clamp_stealth_start_block(11_155_111, 100), 5_750_000);
    }
}
