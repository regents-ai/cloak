//! NEAR AI Cloud hardware attestation verification (Intel TDX quotes + Intel
//! Trust Authority GPU verdicts) and E2EE v4 chat requests; and Phala's
//! private inference gateway (ACI `aci/1`): its proof, chat requests and
//! signed receipts.

mod chat;
#[cfg(test)]
mod chaos;
mod e2ee;
mod fetch;
#[cfg(test)]
mod gate;
mod gpu;
mod helper;
mod phala;
mod signature;
mod verify;

use std::net::SocketAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub use chat::{
    ask, ask_with_options, ask_with_policy, check, check_with_policy, Answered, Kept, Passed, Stop,
};
pub use dcap_qvl::{QuoteCollateralV3, TcbStatus};
pub use fetch::{
    fetch_collateral, fetch_ita_keys, fetch_ita_tokens, fetch_models, fetch_report, FetchError,
    Fetched, TlsSession,
};
pub use gpu::{verify_gpu, GpuRefusal};
pub use helper::respond;
pub use phala::{
    fetch_phala_attestation, fetch_phala_collateral, phala_ask, phala_check, phala_models,
    verify_phala, PhalaAnswered, PhalaPassed, PhalaPins, PhalaProof, PhalaRefusal, Receipt,
    Upstream,
};
pub use signature::{
    expected_signature_text, verify_response_signature, SignatureError, SignatureKind,
    SignatureOutcome, VerifiedSignature,
};
pub use verify::{verify_intel, Refusal, Who};

/// `N` bytes from the system's secure random source; None if it fails.
fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    rustls::crypto::aws_lc_rs::default_provider().secure_random.fill(&mut bytes).ok()?;
    Some(bytes)
}

#[derive(Clone, Copy, Debug)]
pub struct Proxy<'a> {
    pub addr: SocksAddr<'a>,
    pub user: &'a str,
    pub password: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub enum SocksAddr<'a> {
    Tcp(SocketAddr),
    Unix(&'a Path),
}

#[derive(Clone, Copy, Debug)]
pub enum Route<'a> {
    Direct,
    Tor(Proxy<'a>),
}

#[derive(Clone, Copy, Debug)]
pub struct Routes<'a> {
    pub service: Route<'a>,
    pub intel: Route<'a>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Collateral {
    pub fmspc: String,
    pub ca: String,
    pub intel: QuoteCollateralV3,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Pins {
    pub gateway: Vec<GatewayMeasurements>,
    pub model: Vec<ModelMeasurements>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measurements {
    pub mrtd: Vec<u8>,
    pub rtmr0: Vec<u8>,
    pub rtmr1: Vec<u8>,
    pub rtmr2: Vec<u8>,
    pub mrconfigid: Vec<u8>,
    pub app_id: Vec<u8>,
    pub key_provider: Vec<u8>,
    pub mr_kms: Vec<u8>,
    pub os_image_hash: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayMeasurements {
    #[serde(with = "hex")] pub mrtd: Vec<u8>,
    #[serde(with = "hex")] pub rtmr0: Vec<u8>,
    #[serde(with = "hex")] pub rtmr1: Vec<u8>,
    #[serde(with = "hex")] pub rtmr2: Vec<u8>,
    #[serde(with = "hex")] pub app_id: Vec<u8>,
    #[serde(with = "hex")] pub key_provider: Vec<u8>,
    #[serde(with = "hex")] pub mr_kms: Vec<u8>,
    #[serde(with = "hex")] pub os_image_hash: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelMeasurements {
    #[serde(with = "hex")] pub mrtd: Vec<u8>,
    #[serde(with = "hex")] pub rtmr0: Vec<u8>,
    #[serde(with = "hex")] pub rtmr1: Vec<u8>,
    #[serde(with = "hex")] pub rtmr2: Vec<u8>,
    #[serde(with = "hex")] pub compose_sha256_without_label: Vec<u8>,
    #[serde(with = "hex")] pub app_id: Vec<u8>,
    #[serde(with = "hex")] pub key_provider: Vec<u8>,
    #[serde(with = "hex")] pub mr_kms: Vec<u8>,
    #[serde(with = "hex")] pub os_image_hash: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Proof {
    pub intel: IntelProof,
    pub gpu: GpuProof,
}

#[derive(Clone, Debug)]
pub struct IntelProof {
    pub gateway_key: [u8; 32],
    pub gateway_tls_key: [u8; 32],
    pub gateway_mrconfigid: Vec<u8>,
    pub model_key: [u8; 32],
    pub instances: usize,
    pub gateway_tcb: TcbStatus,
    pub model_tcb: Vec<TcbStatus>,
}

#[derive(Clone, Debug)]
pub struct GpuProof {
    pub gpus: usize,
}
