//! Atomic ERC-5564 / ERC-6538 Stealth Addresses (Scheme 1: `SECP256K1_WITH_VIEW_TAGS`)
//! and Tor-isolated ENS + ERC-3668 CCIP-Read resolution.

use std::{
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, Bytes, U256, address, keccak256},
    providers::Provider,
    rpc::types::TransactionRequest,
    sol,
    sol_types::{SolCall, SolError},
    transports::http::reqwest::{Response, Url},
};
use k256::{
    ProjectivePoint, PublicKey, Scalar, Sec1Point, SecretKey,
    elliptic_curve::{ops::Reduce, sec1::{FromSec1Point, ToSec1Point}},
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{chain::{Erc20, QuorumRpc}, http, protocol::Failure};

pub const ERC5564_SCHEME_ID: u64 = 1;
pub const ERC5564_ANNOUNCER_ADDRESS: Address = address!("0x55649E01B5Df198D18F95b5cc5051630cfD45564");
pub const ERC6538_REGISTRY_ADDRESS: Address = address!("0x6538E6bf4B0eBd30A8Ea093027Ac2422ce5d6538");
pub const ENS_REGISTRY_ADDRESS: Address = address!("0x00000000000C2E074eC69A0dFb2997BA6C7d2e1e");
pub const ENS_STEALTH_TEXT_KEY: &str = "stealth-address-scheme-1";
pub const EXTENDED_RESOLVER_INTERFACE_ID: [u8; 4] = [0x90, 0x61, 0xb9, 0x23];
pub const MAX_ENS_WILDCARD_DEPTH: usize = 8;
pub const MAX_CCIP_RESPONSE_BYTES: usize = 64 * 1024;

sol! {
    interface IERC5564Announcer {
        function announce(uint256 schemeId, address stealthAddress, bytes calldata ephemeralPubKey, bytes calldata metadata) external;
    }
    interface IERC6538Registry {
        function registerKeys(uint256 schemeId, bytes calldata stealthMetaAddress) external;
        function stealthMetaAddressOf(address registrant, uint256 schemeId) external view returns (bytes memory);
    }
    interface IENSRegistry { function resolver(bytes32 node) external view returns (address); }
    interface IERC165 { function supportsInterface(bytes4 interfaceID) external view returns (bool); }
    interface IExtendedResolver { function resolve(bytes calldata name, bytes calldata data) external view returns (bytes memory); }
    interface IENSPublicResolver {
        function addr(bytes32 node) external view returns (address);
        function text(bytes32 node, string calldata key) external view returns (string memory);
    }
    error OffchainLookup(address sender, string[] urls, bytes callData, bytes4 callbackFunction, bytes extraData);
}

pub fn announcer_deploy_block(chain_id: u64) -> u64 {
    match chain_id { 1 => 19_856_000, 11_155_111 => 5_750_000, 8_453 => 14_150_000, 42_161 => 208_000_000, 137 => 56_600_000, _ => 0 }
}

pub fn clamp_stealth_start_block(chain_id: u64, requested_block: u64) -> u64 {
    requested_block.max(announcer_deploy_block(chain_id))
}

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
            rest.split_once(':').map(|(_, p)| p)
                .ok_or_else(|| Failure::invalid_request("Stealth meta-address URI must be st:<network>:0x<132-hex>.", "stealth uri"))?
        } else { trimmed };
        let raw_hex = hex_part.strip_prefix("0x").or_else(|| hex_part.strip_prefix("0X"))
            .ok_or_else(|| Failure::invalid_request("Stealth meta-address payload must be 0x-prefixed hex.", "stealth hex"))?;
        if raw_hex.len() != 132 {
            return Err(Failure::invalid_request("ERC-5564 scheme-1 stealth meta-address must be 66 bytes (132 hex chars).", "stealth len"));
        }
        let bytes = hex::decode(raw_hex).map_err(|_| Failure::invalid_request("Stealth meta-address hex is malformed.", "stealth decode"))?;
        let (mut spending_pubkey, mut viewing_pubkey) = ([0u8; 33], [0u8; 33]);
        spending_pubkey.copy_from_slice(&bytes[..33]);
        viewing_pubkey.copy_from_slice(&bytes[33..66]);
        let _ = decompress_point(&spending_pubkey)?;
        let _ = decompress_point(&viewing_pubkey)?;
        Ok(Self { spending_pubkey, viewing_pubkey })
    }
}

pub struct StealthKeySet {
    pub spending_priv: Zeroizing<[u8; 32]>,
    pub viewing_priv: Zeroizing<[u8; 32]>,
    pub meta_address: StealthMetaAddress,
}

impl StealthKeySet {
    pub fn from_raw_keys(spending_priv: Zeroizing<[u8; 32]>, viewing_priv: Zeroizing<[u8; 32]>) -> Result<Self, Failure> {
        let spend_sk = SecretKey::from_slice(spending_priv.as_slice()).map_err(|_| Failure::internal("stealth spending_key"))?;
        let view_sk = SecretKey::from_slice(viewing_priv.as_slice()).map_err(|_| Failure::internal("stealth viewing_key"))?;
        let (mut spending_pubkey, mut viewing_pubkey) = ([0u8; 33], [0u8; 33]);
        spending_pubkey.copy_from_slice(spend_sk.public_key().to_sec1_point(true).as_bytes());
        viewing_pubkey.copy_from_slice(view_sk.public_key().to_sec1_point(true).as_bytes());
        Ok(Self { spending_priv, viewing_priv, meta_address: StealthMetaAddress { spending_pubkey, viewing_pubkey } })
    }

    pub fn register_keys_calldata(&self) -> Bytes {
        Bytes::from(IERC6538Registry::registerKeysCall {
            schemeId: U256::from(ERC5564_SCHEME_ID),
            stealthMetaAddress: Bytes::copy_from_slice(&self.meta_address.to_bytes()),
        }.abi_encode())
    }

    pub fn try_derive_stealth_private_key(
        &self,
        ephemeral_pubkey_compressed: &[u8; 33],
        view_tag: u8,
        announced_stealth_address: Address,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, Failure> {
        let view_sk = SecretKey::from_slice(self.viewing_priv.as_slice()).map_err(|_| Failure::internal("stealth view_sk"))?;
        let spend_sk = SecretKey::from_slice(self.spending_priv.as_slice()).map_err(|_| Failure::internal("stealth spend_sk"))?;
        let shared = (decompress_point(ephemeral_pubkey_compressed)? * *view_sk.to_nonzero_scalar()).to_affine();
        let s_hash = keccak256(PublicKey::from_affine(shared).map_err(|_| Failure::internal("stealth shared"))?.to_sec1_point(true).as_bytes());
        if s_hash[0] != view_tag { return Ok(None); }
        let p_stealth = *spend_sk.to_nonzero_scalar() + <Scalar as Reduce<k256::FieldBytes>>::reduce((&s_hash.0).into());
        if bool::from(p_stealth.is_zero()) { return Ok(None); }
        if affine_to_eth_address((ProjectivePoint::GENERATOR * p_stealth).to_affine())? != announced_stealth_address { return Ok(None); }
        let mut priv_bytes = Zeroizing::new([0u8; 32]);
        priv_bytes.copy_from_slice(&p_stealth.to_bytes());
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

pub fn generate_stealth_address(meta: &StealthMetaAddress, token: Option<Address>, amount: U256) -> Result<GeneratedStealthOutput, Failure> {
    let mut eph_bytes = Zeroizing::new([0u8; 32]);
    let eph_sk = loop {
        SysRng.try_fill_bytes(eph_bytes.as_mut()).map_err(|_| Failure::internal("stealth rng"))?;
        if let Ok(sk) = SecretKey::from_slice(eph_bytes.as_slice()) { break sk; }
    };
    generate_stealth_address_with_ephemeral(meta, &eph_sk, token, amount)
}

pub(crate) fn generate_stealth_address_with_ephemeral(
    meta: &StealthMetaAddress,
    eph_sk: &SecretKey,
    token: Option<Address>,
    amount: U256,
) -> Result<GeneratedStealthOutput, Failure> {
    let spend_pt = decompress_point(&meta.spending_pubkey)?;
    let shared = (decompress_point(&meta.viewing_pubkey)? * *eph_sk.to_nonzero_scalar()).to_affine();
    let s_hash = keccak256(PublicKey::from_affine(shared).map_err(|_| Failure::internal("stealth shared_point"))?.to_sec1_point(true).as_bytes());
    let view_tag = s_hash[0];
    let s_scalar = <Scalar as Reduce<k256::FieldBytes>>::reduce((&s_hash.0).into());
    let stealth_address = affine_to_eth_address((spend_pt + (ProjectivePoint::GENERATOR * s_scalar)).to_affine())?;
    let mut ephemeral_pubkey = [0u8; 33];
    ephemeral_pubkey.copy_from_slice(eph_sk.public_key().to_sec1_point(true).as_bytes());
    let mut metadata = Vec::with_capacity(57);
    metadata.push(view_tag);
    match token {
        None => { metadata.extend_from_slice(&[0xeeu8; 20]); metadata.extend_from_slice(&amount.to_be_bytes::<32>()); }
        Some(erc20) => { metadata.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]); metadata.extend_from_slice(erc20.as_slice()); metadata.extend_from_slice(&amount.to_be_bytes::<32>()); }
    }
    Ok(GeneratedStealthOutput { stealth_address, ephemeral_pubkey, view_tag, metadata })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtomicBatchCall {
    pub to: Address,
    pub value: U256,
    pub data: Bytes,
    pub summary: String,
}

pub fn build_atomic_stealth_send_batch(
    meta: &StealthMetaAddress,
    token: Option<Address>,
    amount: U256,
) -> Result<(GeneratedStealthOutput, Vec<AtomicBatchCall>), Failure> {
    if amount.is_zero() {
        return Err(Failure::invalid_request("Stealth transfer amount must be greater than zero.", "stealth amount"));
    }
    let output = generate_stealth_address(meta, token, amount)?;
    let transfer_call = match token {
        None => AtomicBatchCall {
            to: output.stealth_address, value: amount, data: Bytes::new(),
            summary: format!("Transfer {amount} wei ETH to stealth address {}", output.stealth_address),
        },
        Some(erc20) => AtomicBatchCall {
            to: erc20, value: U256::ZERO,
            data: Bytes::from(Erc20::transferCall { to: output.stealth_address, value: amount }.abi_encode()),
            summary: format!("Transfer {amount} units of ERC-20 {erc20} to stealth address {}", output.stealth_address),
        },
    };
    let announce_call = AtomicBatchCall {
        to: ERC5564_ANNOUNCER_ADDRESS, value: U256::ZERO,
        data: Bytes::from(IERC5564Announcer::announceCall {
            schemeId: U256::from(ERC5564_SCHEME_ID), stealthAddress: output.stealth_address,
            ephemeralPubKey: Bytes::copy_from_slice(&output.ephemeral_pubkey), metadata: Bytes::copy_from_slice(&output.metadata),
        }.abi_encode()),
        summary: format!("Announce ERC-5564 scheme-1 stealth payment for {}", output.stealth_address),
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

pub fn ens_namehash(name: &str) -> Result<B256, Failure> {
    let trimmed = name.trim().trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(Failure::invalid_request("ENS name is empty or exceeds maximum length.", "ens name"));
    }
    let mut node = [0u8; 32];
    for label in trimmed.rsplit('.') {
        if label.is_empty() || label.len() > 63 || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(Failure::invalid_request("ENS label contains unsupported characters.", "ens label"));
        }
        let mut combined = [0u8; 64];
        combined[..32].copy_from_slice(&node);
        combined[32..].copy_from_slice(keccak256(label.as_bytes()).as_slice());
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
    #[serde(default)]
    pub wildcard_used: bool,
}

/// Encodes a validated ENS name into RFC-1035 / ENSIP-10 DNS wire format (`\x05alice\x04base\x03eth\x00`).
pub fn dns_encode_ens_name(name: &str) -> Result<Vec<u8>, Failure> {
    let trimmed = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let _ = validate_resolvable_ens_name(&trimmed)?;
    let mut out = Vec::with_capacity(trimmed.len() + 2);
    for label in trimmed.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0u8);
    Failure::reject_if(out.len() > 255, "ENS DNS wire name exceeds 255 bytes.", "ens dns_len")?;
    Ok(out)
}

pub fn validate_resolvable_ens_name(name: &str) -> Result<B256, Failure> {
    let trimmed = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = trimmed.split('.').collect();
    if labels.len() < 2 {
        return Err(Failure::invalid_request("Enter a full ENS name (e.g. name.eth).", "ens name"));
    }
    if labels.iter().any(|l| l.starts_with('-') || l.ends_with('-')) {
        return Err(Failure::invalid_request("ENS labels cannot start or end with a hyphen.", "ens label"));
    }
    ens_namehash(&trimmed)
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (64..=127).contains(&o[1]);
    let is_reserved = o[0] == 0
        || o[0] >= 240
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (18..=19).contains(&o[1]));
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_documentation()
        || is_cgnat
        || is_reserved
}

pub fn validate_ccip_gateway_url(raw: &str) -> Result<Url, Failure> {
    let url = Url::parse(raw).map_err(|_| Failure::rejected("CCIP-Read gateway URL is malformed.", "ens ccip_url_invalid"))?;
    Failure::reject_any(&[
        (url.scheme() != "https", "CCIP-Read gateway must use HTTPS (HTTP and non-web schemes are blocked).", "ens ccip_non_https"),
        (!url.username().is_empty() || url.password().is_some(), "CCIP-Read gateway URL cannot embed credentials.", "ens ccip_credentials"),
    ])?;
    let raw_host = url.host_str().ok_or_else(|| Failure::rejected("CCIP-Read gateway has no host.", "ens ccip_no_host"))?.to_ascii_lowercase();
    let host = raw_host.trim_end_matches('.');
    Failure::reject_if(host.is_empty(), "CCIP-Read gateway has no host.", "ens ccip_no_host")?;
    Failure::reject_if(
        host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".home.arpa"),
        "CCIP-Read gateway host targets a local/private domain.",
        "ens ccip_ssrf_host",
    )?;
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => is_forbidden_ipv4(v4),
            IpAddr::V6(v6) => {
                let s = v6.segments();
                let is_site_local = (s[0] & 0xffc0) == 0xfec0;
                let is_doc = s[0] == 0x2001 && s[1] == 0x0db8;
                let nat64_v4 = (s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0; 4])
                    .then(|| Ipv4Addr::from(((s[6] as u32) << 16) | (s[7] as u32)));
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
                    || is_site_local
                    || is_doc
                    || v6.to_ipv4_mapped().is_some_and(is_forbidden_ipv4)
                    || v6.to_ipv4().is_some_and(is_forbidden_ipv4)
                    || nat64_v4.is_some_and(is_forbidden_ipv4)
            }
        };
        Failure::reject_if(forbidden, "CCIP-Read gateway IP literal targets a private/loopback address.", "ens ccip_ssrf_ip")?;
    }
    Ok(url)
}

async fn resolve_ens_call(
    rpc: &QuorumRpc,
    resolver: Address,
    dns_name: Option<&Bytes>,
    inner_calldata: Bytes,
    at: BlockId,
    ccip_used: &mut bool,
) -> Result<Option<Bytes>, Failure> {
    if let Some(dns) = dns_name {
        let wrapped = Bytes::from(
            IExtendedResolver::resolveCall {
                name: dns.clone(),
                data: inner_calldata,
            }
            .abi_encode(),
        );
        let Some(raw) = call_with_ccip_tor(rpc, resolver, wrapped, at, ccip_used).await? else {
            return Ok(None);
        };
        Ok(IExtendedResolver::resolveCall::abi_decode_returns(&raw).ok())
    } else {
        call_with_ccip_tor(rpc, resolver, inner_calldata, at, ccip_used).await
    }
}

pub async fn resolve_ens_over_tor(
    rpc: &QuorumRpc,
    name: &str,
    ens_registry_override: Option<Address>,
) -> Result<ResolvedEnsRecord, Failure> {
    let normalized = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let node = validate_resolvable_ens_name(&normalized)?;
    let labels: Vec<&str> = normalized.split('.').collect();
    Failure::reject_if(
        labels.len() > MAX_ENS_WILDCARD_DEPTH,
        "ENS name exceeds maximum supported subdomain depth.",
        "ens wildcard_depth",
    )?;
    let at = BlockId::latest();
    let registry = ens_registry_override.unwrap_or(ENS_REGISTRY_ADDRESS);
    let mut found: Option<(Address, bool)> = None;
    for offset in 0..labels.len() {
        let candidate_node = if offset == 0 {
            node
        } else {
            ens_namehash(&labels[offset..].join("."))?
        };
        let r = rpc.read_required(registry, IENSRegistry::resolverCall { node: candidate_node }, at).await?;
        if r != Address::ZERO {
            found = Some((r, offset > 0));
            break;
        }
    }
    let Some((resolver, wildcard_used)) = found else {
        return Err(Failure::rejected("No ENS resolver is configured for that name.", "ens no_resolver"));
    };
    let dns_name = if wildcard_used {
        let check = Bytes::from(
            IERC165::supportsInterfaceCall { interfaceID: EXTENDED_RESOLVER_INTERFACE_ID.into() }.abi_encode(),
        );
        let supported = match rpc.primary().call(TransactionRequest::default().to(resolver).input(check.into())).block(at).await {
            Ok(out) => IERC165::supportsInterfaceCall::abi_decode_returns(&out).unwrap_or(false),
            Err(err) if err.as_error_resp().is_some() => false,
            Err(_) => return Err(Failure::network("ens rpc")),
        };
        Failure::reject_if(
            !supported,
            "Parent ENS resolver does not implement ENSIP-10 wildcard resolution.",
            "ens wildcard_unsupported",
        )?;
        Some(Bytes::from(dns_encode_ens_name(&normalized)?))
    } else {
        None
    };
    let mut ccip_used = false;
    let resolved_addr = resolve_ens_call(
        rpc,
        resolver,
        dns_name.as_ref(),
        Bytes::from(IENSPublicResolver::addrCall { node }.abi_encode()),
        at,
        &mut ccip_used,
    )
    .await?
    .as_ref()
    .and_then(|raw| IENSPublicResolver::addrCall::abi_decode_returns(raw).ok())
    .filter(|a| *a != Address::ZERO)
    .map(|a| a.to_checksum(None));
    let stealth_meta_address = resolve_ens_call(
        rpc,
        resolver,
        dns_name.as_ref(),
        Bytes::from(IENSPublicResolver::textCall { node, key: ENS_STEALTH_TEXT_KEY.to_owned() }.abi_encode()),
        at,
        &mut ccip_used,
    )
    .await?
    .as_ref()
    .and_then(|raw| IENSPublicResolver::textCall::abi_decode_returns(raw).ok())
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty());
    if let Some(ref uri) = stealth_meta_address {
        let _ = StealthMetaAddress::parse_uri(uri)?;
    }
    Ok(ResolvedEnsRecord {
        schema_version: "cloak-wallet/v1".to_owned(),
        name: normalized,
        namehash: format!("{node:#x}"),
        resolver: resolver.to_checksum(None),
        address: resolved_addr,
        stealth_meta_address,
        routed_via_isolated_tor: crate::http::has_active_proxy(),
        ccip_used,
        wildcard_used,
    })
}

async fn call_with_ccip_tor(rpc: &QuorumRpc, resolver: Address, calldata: Bytes, at: BlockId, ccip_used: &mut bool) -> Result<Option<Bytes>, Failure> {
    match rpc.primary().call(TransactionRequest::default().to(resolver).input(calldata.into())).block(at).await {
        Ok(out) => Ok(Some(out)),
        Err(err) => {
            let Some(resp) = err.as_error_resp() else {
                return Err(Failure::network("ens rpc"));
            };
            let Some(revert) = resp.as_revert_data() else { return Ok(None); };
            let Ok(lookup) = OffchainLookup::abi_decode(&revert) else { return Ok(None); };
            if lookup.sender != resolver {
                return Err(Failure::rejected("ERC-3668 OffchainLookup sender did not match the resolver contract.", "ens ccip_sender_mismatch"));
            }
            let response_bytes = fetch_ccip_over_tor(&lookup).await?;
            *ccip_used = true;
            let mut cb_input = Vec::with_capacity(4 + 128 + response_bytes.len() + lookup.extraData.len());
            cb_input.extend_from_slice(lookup.callbackFunction.as_slice());
            cb_input.extend_from_slice(&alloy::sol_types::SolValue::abi_encode_params(&(Bytes::from(response_bytes), lookup.extraData)));
            let out = rpc.primary().call(TransactionRequest::default().to(resolver).input(Bytes::from(cb_input).into())).block(at)
                .await.map_err(|_| Failure::network("ens ccip_callback"))?;
            Ok(Some(out))
        }
    }
}

pub async fn read_bounded_ccip_body(mut resp: Response) -> Result<Vec<u8>, Failure> {
    if resp.content_length().is_some_and(|n| n > MAX_CCIP_RESPONSE_BYTES as u64) {
        return Err(Failure::rejected("CCIP-Read response exceeded 64 KiB.", "ens ccip_size"));
    }
    let cap = resp.content_length().map_or(0, |n| (n as usize).min(MAX_CCIP_RESPONSE_BYTES));
    let mut body = Vec::with_capacity(cap);
    while let Some(chunk) = resp.chunk().await.map_err(|_| Failure::network("ens ccip_body"))? {
        if body.len().saturating_add(chunk.len()) > MAX_CCIP_RESPONSE_BYTES {
            return Err(Failure::rejected("CCIP-Read response exceeded 64 KiB.", "ens ccip_size"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn fetch_ccip_over_tor(lookup: &OffchainLookup) -> Result<Vec<u8>, Failure> {
    let (sender_hex, data_hex) = (format!("{:#x}", lookup.sender), format!("0x{}", hex::encode(&lookup.callData)));
    let client = http::build_client("ens-ccip", Duration::from_secs(20))?;
    let mut last_err = Failure::network("ens ccip_no_gateway");
    for template in lookup.urls.iter().take(4) {
        let is_get = template.contains("{data}");
        let url = match validate_ccip_gateway_url(&template.replace("{sender}", &sender_hex).replace("{data}", &data_hex)) {
            Ok(u) => u, Err(e) => { last_err = e; continue; }
        };
        let req = if is_get { client.get(url) } else { client.post(url).json(&serde_json::json!({"sender": sender_hex, "data": data_hex})) };
        let Ok(resp) = req.send().await else { last_err = Failure::network("ens ccip_http"); continue; };
        if !resp.status().is_success() { last_err = Failure::network("ens ccip_status"); continue; }
        let body = match read_bounded_ccip_body(resp).await {
            Ok(b) => b, Err(e) => { last_err = e; continue; }
        };
        let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&body) else { last_err = Failure::network("ens ccip_json"); continue; };
        let Some(hex_data) = parsed.get("data").and_then(|v| v.as_str()) else { last_err = Failure::network("ens ccip_data_field"); continue; };
        return hex::decode(hex_data.strip_prefix("0x").unwrap_or(hex_data)).map_err(|_| Failure::network("ens ccip_data_hex"));
    }
    Err(last_err)
}

fn decompress_point(compressed: &[u8; 33]) -> Result<ProjectivePoint, Failure> {
    let ep = Sec1Point::from_bytes(compressed).map_err(|_| Failure::invalid_request("Invalid compressed secp256k1 point.", "stealth point"))?;
    let opt = ProjectivePoint::from_sec1_point(&ep);
    if bool::from(opt.is_none()) { return Err(Failure::invalid_request("Compressed public key is not on secp256k1.", "stealth curve_point")); }
    Ok(opt.unwrap())
}

fn affine_to_eth_address(point: k256::AffinePoint) -> Result<Address, Failure> {
    let pk = PublicKey::from_affine(point).map_err(|_| Failure::internal("stealth affine"))?;
    let bytes = pk.to_sec1_point(false);
    let raw = bytes.as_bytes();
    if raw.len() != 65 || raw[0] != 0x04 { return Err(Failure::internal("stealth uncompressed")); }
    Ok(Address::from_slice(&keccak256(&raw[1..])[12..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::signers::local::PrivateKeySigner;

    #[test]
    fn erc5564_ecdh_generate_view_tag_and_recipient_key_derivation_roundtrip() {
        let keys = StealthKeySet::from_raw_keys(Zeroizing::new([0x11u8; 32]), Zeroizing::new([0x22u8; 32])).unwrap();
        let uri = keys.meta_address.to_uri("eth");
        assert!(uri.starts_with("st:eth:0x"));
        let parsed = StealthMetaAddress::parse_uri(&uri).unwrap();
        assert_eq!(parsed, keys.meta_address);
        let eph = SecretKey::from_slice(&[0x33u8; 32]).unwrap();
        let out = generate_stealth_address_with_ephemeral(&parsed, &eph, None, U256::from(100_000_000_000_000_000u128)).unwrap();
        assert!(keys.try_derive_stealth_private_key(&out.ephemeral_pubkey, out.view_tag ^ 0x01, out.stealth_address).unwrap().is_none());
        let priv_k = keys.try_derive_stealth_private_key(&out.ephemeral_pubkey, out.view_tag, out.stealth_address).unwrap().unwrap();
        assert_eq!(PrivateKeySigner::from_slice(priv_k.as_slice()).unwrap().address(), out.stealth_address);
    }

    #[test]
    fn atomic_stealth_send_batches_transfer_and_announce_together() {
        let keys = StealthKeySet::from_raw_keys(Zeroizing::new([0x44u8; 32]), Zeroizing::new([0x55u8; 32])).unwrap();
        let usdc = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
        let (out, batch) = build_atomic_stealth_send_batch(&keys.meta_address, Some(usdc), U256::from(5_000_000u64)).unwrap();
        assert_eq!((batch.len(), batch[0].to, batch[0].value, &batch[0].data[..4], batch[1].to, out.metadata[0]),
            (2, usdc, U256::ZERO, [0xa9, 0x05, 0x9c, 0xbb].as_slice(), ERC5564_ANNOUNCER_ADDRESS, out.view_tag));
    }

    #[test]
    fn ens_namehash_and_ccip_ssrf_and_start_block() {
        assert_eq!(format!("{:#x}", ens_namehash("eth").unwrap()), "0x93cdeb708b7545dc668eb9280176169d1c33cfd8ed6f04690a0bcc88a93fc4ae");
        assert_eq!(format!("{:#x}", ens_namehash("foo.eth").unwrap()), "0xde9b09fd7c5f901e23a3f19fecc54828e9c848539801e86591bd9801b019f84f");
        assert!(validate_ccip_gateway_url("https://ccip.ens.xyz/v1/{sender}/{data}.json").is_ok());
        assert_eq!(validate_ccip_gateway_url("http://ccip.ens.xyz/a").unwrap_err().place, "ens ccip_non_https");
        assert_eq!(validate_ccip_gateway_url("https://127.0.0.1:8545/a").unwrap_err().place, "ens ccip_ssrf_ip");
        assert_eq!(validate_ccip_gateway_url("https://169.254.169.254/latest/meta-data/").unwrap_err().place, "ens ccip_ssrf_ip");
        assert_eq!(validate_ccip_gateway_url("https://localhost/a").unwrap_err().place, "ens ccip_ssrf_host");
        assert_eq!((clamp_stealth_start_block(1, 0), clamp_stealth_start_block(1, 26_000_000), clamp_stealth_start_block(11_155_111, 100)), (19_856_000, 26_000_000, 5_750_000));
    }
}
