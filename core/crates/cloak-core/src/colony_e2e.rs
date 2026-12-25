//! Pure-Rust Antseed Colony E2EE v3 (`antseed-worker-e2e/v3`), pure-data Join `.command`
//! parsing, cross-platform sealed worker keys, admission gate, and paid-before-served ledger.
//!
//! Byte-compatible with `@antseed/node/worker-e2e` and zero-Swift cross-platform.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rand::RngCore as _;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::colony_crypto;
use crate::credentials::normalize_secp256k1_key_hex;
use crate::integration_kit::TypedStore;
use crate::storage::{
    SecretStore, reject_symlink_path, with_file_lock, write_owner_only_atomically,
};
use crate::vault::{VaultSigner, VaultEntry};

pub const COLONY_E2E_DOMAIN: &str = "antseed-worker-e2e/v3";
pub const COLONY_ROUTE_METHOD: &str = "POST";
pub const COLONY_ROUTE_PATH: &str = "/v1/chat/completions";
pub const COLONY_MAX_RECIPIENTS: usize = 3;
pub const COLONY_MAX_BUFFERED_ANSWER_BYTES: usize = 15 * 1024 * 1024;
pub const COLONY_MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub const COLONY_MAX_SSE_LINE_BYTES: usize = 1024 * 1024;
pub const COLONY_MAX_JOIN_TEXT_BYTES: usize = 64 * 1024;
pub const COLONY_MAX_JOIN_ARCHIVE_BYTES: usize = 256 * 1024;
const COLONY_MAX_JOIN_ZIP_ENTRIES: usize = 64;
const COLONY_MAX_STATIC_SHELL_VARS: usize = 64;
const GCM_TAG_BYTES: usize = 16;
const WORKER_KEYS_ENTROPY: &[u8] = b"cloak-antseed-colony-worker-v1";
const COLONY_WORKER_FILE: &str = "colony-worker.sealed";
const MAX_LEDGER_FILE_BYTES: u64 = 4 * 1024 * 1024;

pub const BASE_MAINNET_CHANNELS: &str = "0xBA66d3b4fbCf472F6F11D6F9F96aaCE96516F09d";
pub const BASE_SEPOLIA_CHANNELS: &str = "0x3b0b94AC27C042CAC17103A897Fb5cEb7D8b4cf7";

pub const BASE_MAINNET_POOL_CODE_HASH: &str =
    "0x2cd3fe0a54bfd531efc875476944b1751e21be522703ee9dc7bd243e289c8c3d";
pub const BASE_SEPOLIA_POOL_CODE_HASH: &str =
    "0x1a89a1f1729fb7a39b3bc8ca5d6d276d53371f0ad6dda646b6f4d776d2d3efc0";
pub const ANVIL_POOL_CODE_HASH: &str =
    "0x72fe6c86ca216139d60dd357ea8bafd72d814713aae660b77eb0f9ddfb6a97af";

pub const DEFAULT_BASE_MAINNET_RPCS: &[&str] = &[
    "https://base.gateway.tenderly.co",
    "https://base.drpc.org",
    "https://base-public.nodies.app",
    "https://mainnet.base.org",
];
pub const DEFAULT_BASE_SEPOLIA_RPCS: &[&str] = &["https://sepolia.base.org"];

pub fn trusted_channels_for_chain(chain_id: u64, override_addr: Option<&str>) -> Option<String> {
    if let Some(ov) = override_addr.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(ov.to_owned());
    }
    match chain_id {
        8453 => Some(BASE_MAINNET_CHANNELS.to_owned()),
        84532 => Some(BASE_SEPOLIA_CHANNELS.to_owned()),
        _ => None,
    }
}

pub fn expected_pool_code_hash(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        8453 => Some(BASE_MAINNET_POOL_CODE_HASH),
        84532 => Some(BASE_SEPOLIA_POOL_CODE_HASH),
        31337 => Some(ANVIL_POOL_CODE_HASH),
        _ => None,
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ColonyE2eError {
    #[error("Unencrypted request refused: this worker only serves end-to-end encrypted requests")]
    NotEncrypted,
    #[error("Unsupported E2E envelope version")]
    UnsupportedVersion,
    #[error("Request is encrypted for another worker")]
    WrongWorker,
    #[error("Malformed E2E request envelope")]
    Malformed,
    #[error("Request model does not match the encrypted body")]
    ModelMismatch,
    #[error("Colony key error: {0}")]
    KeyError(String),
    #[error("Colony crypto error: {0}")]
    Crypto(String),
}

// ── Constant-time NIST P-256 (secp256r1) ECDH (Montgomery + RCB Alg. 4) ──────

mod p256_ecdh {
    use rand::RngCore as _;
    use std::ops::{Add, Mul, Sub};
    use zeroize::Zeroizing;

    const P: [u64; 4] = [
        0xffff_ffff_ffff_ffff,
        0x0000_0000_ffff_ffff,
        0,
        0xffff_ffff_0000_0001,
    ];
    const N: [u64; 4] = [
        0xf3b9_cac2_fc63_2551,
        0xbce6_faad_a717_9e84,
        0xffff_ffff_ffff_ffff,
        0xffff_ffff_0000_0000,
    ];
    const R_MOD_P: [u64; 4] = [1, 0xffff_ffff_0000_0000, 0xffff_ffff_ffff_ffff, 0xffff_fffe];
    const R2_MOD_P: [u64; 4] = [
        3,
        0xffff_fffb_ffff_ffff,
        0xffff_ffff_ffff_fffe,
        0x0000_0004_ffff_fffd,
    ];
    const B_NORM: [u64; 4] = [
        0x3bce_3c3e_27d2_604b,
        0x651d_06b0_cc53_b0f6,
        0xb3eb_bd55_7698_86bc,
        0x5ac6_35d8_aa3a_93e7,
    ];
    const GX_NORM: [u64; 4] = [
        0xf4a1_3945_d898_c296,
        0x7703_7d81_2deb_33a0,
        0xf8bc_e6e5_63a4_40f2,
        0x6b17_d1f2_e12c_4247,
    ];
    const GY_NORM: [u64; 4] = [
        0xcbb6_4068_37bf_51f5,
        0x2bce_3357_6b31_5ece,
        0x8ee7_eb4a_7c0f_9e16,
        0x4fe3_42e2_fe1a_7f9b,
    ];

    #[derive(Clone, Copy)]
    struct Fe([u64; 4]);
    #[derive(Clone, Copy)]
    struct Proj {
        x: Fe,
        y: Fe,
        z: Fe,
    }

    fn from_be_bytes(b: &[u8; 32]) -> [u64; 4] {
        core::array::from_fn(|i| {
            u64::from_be_bytes(b[(3 - i) * 8..(4 - i) * 8].try_into().unwrap_or([0; 8]))
        })
    }
    fn to_be_bytes(a: [u64; 4]) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..4 {
            out[(3 - i) * 8..(4 - i) * 8].copy_from_slice(&a[i].to_be_bytes());
        }
        out
    }
    fn is_zero_limbs(a: &[u64; 4]) -> bool {
        (a[0] | a[1] | a[2] | a[3]) == 0
    }
    fn sub_limbs_borrow(a: [u64; 4], b: [u64; 4]) -> ([u64; 4], u64) {
        let (mut out, mut borrow) = ([0u64; 4], 0u128);
        for i in 0..4 {
            let diff = u128::from(a[i])
                .wrapping_sub(u128::from(b[i]))
                .wrapping_sub(borrow);
            out[i] = diff as u64;
            borrow = (diff >> 127) & 1;
        }
        (out, borrow as u64)
    }
    fn lt_limbs(a: &[u64; 4], b: &[u64; 4]) -> bool {
        sub_limbs_borrow(*a, *b).1 == 1
    }
    fn add_limbs_carry(a: [u64; 4], b: [u64; 4]) -> ([u64; 4], u64) {
        let (mut out, mut carry) = ([0u64; 4], 0u128);
        for i in 0..4 {
            let sum = u128::from(a[i]) + u128::from(b[i]) + carry;
            out[i] = sum as u64;
            carry = sum >> 64;
        }
        (out, carry as u64)
    }
    fn cselect_limbs(a: [u64; 4], b: [u64; 4], choose_b: u64) -> [u64; 4] {
        let mask = 0u64.wrapping_sub(choose_b & 1);
        core::array::from_fn(|i| a[i] ^ (mask & (a[i] ^ b[i])))
    }

    impl Add for Fe {
        type Output = Self;
        fn add(self, rhs: Self) -> Self {
            let (sum, carry) = add_limbs_carry(self.0, rhs.0);
            let (reduced, borrow) = sub_limbs_borrow(sum, P);
            Self(cselect_limbs(reduced, sum, borrow & (carry ^ 1)))
        }
    }
    impl Sub for Fe {
        type Output = Self;
        fn sub(self, rhs: Self) -> Self {
            let (diff, borrow) = sub_limbs_borrow(self.0, rhs.0);
            let (added, _) = add_limbs_carry(diff, P);
            Self(cselect_limbs(diff, added, borrow))
        }
    }
    /// CIOS Montgomery multiplication: `a * b * R^-1 mod p` (`-P^-1 mod 2^64 = 1`).
    impl Mul for Fe {
        type Output = Self;
        fn mul(self, rhs: Self) -> Self {
            let mut t = [0u64; 5];
            for &ai in &self.0 {
                let mut carry = 0u128;
                for (tj, &bj) in t.iter_mut().zip(rhs.0.iter()) {
                    let prod = u128::from(ai) * u128::from(bj) + u128::from(*tj) + carry;
                    *tj = prod as u64;
                    carry = prod >> 64;
                }
                let hi = u128::from(t[4]) + carry;
                t[4] = hi as u64;
                let t5 = (hi >> 64) as u64;
                let m = t[0];
                let mut carry = (u128::from(m) * u128::from(P[0]) + u128::from(t[0])) >> 64;
                for j in 1..4 {
                    let prod = u128::from(m) * u128::from(P[j]) + u128::from(t[j]) + carry;
                    t[j - 1] = prod as u64;
                    carry = prod >> 64;
                }
                let hi = u128::from(t[4]) + carry;
                t[3] = hi as u64;
                t[4] = t5 + (hi >> 64) as u64;
            }
            let low = [t[0], t[1], t[2], t[3]];
            let (reduced, borrow) = sub_limbs_borrow(low, P);
            Self(cselect_limbs(reduced, low, borrow & (t[4] ^ 1)))
        }
    }

    fn to_mont(norm: [u64; 4]) -> Fe {
        Fe(norm) * Fe(R2_MOD_P)
    }
    fn from_mont(m: Fe) -> [u64; 4] {
        (m * Fe([1, 0, 0, 0])).0
    }

    /// Fermat modular inversion: `a^(p-2) mod p` (constant-time).
    fn fe_inv(mut base: Fe) -> Fe {
        const EXP: [u64; 4] = [0xffff_ffff_ffff_fffd, 0xffff_ffff, 0, 0xffff_ffff_0000_0001];
        let mut res = Fe(R_MOD_P);
        for limb in EXP {
            for bit in 0..64 {
                let prod = res * base;
                res = Fe(cselect_limbs(res.0, prod.0, (limb >> bit) & 1));
                base = base * base;
            }
        }
        res
    }

    fn proj_cswap(p: &mut Proj, q: &mut Proj, swap: u64) {
        let mask = 0u64.wrapping_sub(swap & 1);
        for (a, b) in [
            (&mut p.x.0, &mut q.x.0),
            (&mut p.y.0, &mut q.y.0),
            (&mut p.z.0, &mut q.z.0),
        ] {
            for i in 0..4 {
                let t = mask & (a[i] ^ b[i]);
                a[i] ^= t;
                b[i] ^= t;
            }
        }
    }

    /// Complete projective addition for NIST P-256 (`a = -3`), Renes-Costello-Batina 2015 Alg. 4.
    fn proj_add(p: Proj, q: Proj, b_mont: Fe) -> Proj {
        let (t0, t1, t2) = (p.x * q.x, p.y * q.y, p.z * q.z);
        let t3 = (p.x + p.y) * (q.x + q.y) - (t0 + t1);
        let t4 = (p.y + p.z) * (q.y + q.z) - (t1 + t2);
        let y3 = (p.x + p.z) * (q.x + q.z) - (t0 + t2);
        let x3 = y3 - b_mont * t2;
        let x3 = x3 + x3 + x3;
        let (z3, x3) = (t1 - x3, t1 + x3);
        let t2 = t2 + t2 + t2;
        let y3 = b_mont * y3 - t2 - t0;
        let y3 = y3 + y3 + y3;
        let t0 = t0 + t0 + t0 - t2;
        Proj {
            x: t3 * x3 - t4 * y3,
            y: x3 * z3 + t0 * y3,
            z: t4 * z3 + t3 * t0,
        }
    }

    fn scalar_mul_affine(
        scalar_be: &[u8; 32],
        px_norm: [u64; 4],
        py_norm: [u64; 4],
    ) -> Option<([u64; 4], [u64; 4])> {
        if !is_valid_scalar(scalar_be) {
            return None;
        }
        let b_mont = to_mont(B_NORM);
        let mut r0 = Proj {
            x: Fe([0; 4]),
            y: Fe(R_MOD_P),
            z: Fe([0; 4]),
        };
        let mut r1 = Proj {
            x: to_mont(px_norm),
            y: to_mont(py_norm),
            z: Fe(R_MOD_P),
        };
        for byte in scalar_be {
            for shift in (0..8).rev() {
                let bit = u64::from((byte >> shift) & 1);
                proj_cswap(&mut r0, &mut r1, bit);
                r1 = proj_add(r0, r1, b_mont);
                r0 = proj_add(r0, r0, b_mont);
                proj_cswap(&mut r0, &mut r1, bit);
            }
        }
        if is_zero_limbs(&from_mont(r0.z)) {
            return None;
        }
        let z_inv = fe_inv(r0.z);
        Some((from_mont(r0.x * z_inv), from_mont(r0.y * z_inv)))
    }

    pub fn is_valid_scalar(scalar_be: &[u8; 32]) -> bool {
        let s = from_be_bytes(scalar_be);
        !is_zero_limbs(&s) && lt_limbs(&s, &N)
    }

    pub fn generate_scalar() -> Zeroizing<[u8; 32]> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        loop {
            rand::rngs::OsRng.fill_bytes(&mut *bytes);
            if is_valid_scalar(&bytes) {
                return bytes;
            }
        }
    }

    pub fn validate_x963_point(bytes: &[u8]) -> Option<([u64; 4], [u64; 4])> {
        if bytes.len() != 65 || bytes[0] != 0x04 {
            return None;
        }
        let (x, y) = (
            from_be_bytes(&bytes[1..33].try_into().ok()?),
            from_be_bytes(&bytes[33..65].try_into().ok()?),
        );
        if !lt_limbs(&x, &P) || !lt_limbs(&y, &P) {
            return None;
        }
        let (xm, ym, bm) = (to_mont(x), to_mont(y), to_mont(B_NORM));
        (from_mont(ym * ym) == from_mont(xm * xm * xm - (xm + xm + xm) + bm)).then_some((x, y))
    }

    pub fn public_key_x963(scalar_be: &[u8; 32]) -> Option<[u8; 65]> {
        let (x, y) = scalar_mul_affine(scalar_be, GX_NORM, GY_NORM)?;
        let mut out = [0u8; 65];
        out[0] = 0x04;
        out[1..33].copy_from_slice(&to_be_bytes(x));
        out[33..65].copy_from_slice(&to_be_bytes(y));
        Some(out)
    }

    pub fn ecdh_shared_secret(
        scalar_be: &[u8; 32],
        peer_x963: &[u8],
    ) -> Option<Zeroizing<[u8; 32]>> {
        let (px, py) = validate_x963_point(peer_x963)?;
        let (sx, _) = scalar_mul_affine(scalar_be, px, py)?;
        Some(Zeroizing::new(to_be_bytes(sx)))
    }
}

// ── Colony Plan & Pure-Data Join `.command` Parser ───────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ColonyChain {
    #[default]
    #[serde(rename = "base-mainnet")]
    BaseMainnet,
    #[serde(rename = "base-sepolia")]
    BaseSepolia,
}

impl ColonyChain {
    pub const fn default_chain_id(self) -> u64 {
        match self {
            Self::BaseMainnet => 8453,
            Self::BaseSepolia => 84532,
        }
    }
    pub fn default_rpcs(self) -> &'static [&'static str] {
        match self {
            Self::BaseMainnet => DEFAULT_BASE_MAINNET_RPCS,
            Self::BaseSepolia => DEFAULT_BASE_SEPOLIA_RPCS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ColonyPlan {
    #[serde(default)]
    pub pool: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub pin: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub local_base_url: String,
    #[serde(default)]
    pub chain: ColonyChain,
    #[serde(default)]
    pub free_per_hour: u32,
    #[serde(default)]
    pub custom_rpc: String,
    #[serde(default)]
    pub channels_override: String,
}

pub fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]" | "::1"
    )
}

pub fn is_valid_evm_address(raw: &str) -> bool {
    let t = raw.trim();
    let Some(hex_part) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) else {
        return false;
    };
    hex_part.len() == 40
        && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
        && !hex_part.bytes().all(|b| b == b'0')
}

fn is_valid_pin(pin: &str) -> bool {
    let Some((repo, rev)) = pin.split_once('@') else {
        return false;
    };
    !repo.is_empty()
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
        && rev.len() == 40
        && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_service_name(svc: &str) -> bool {
    !svc.is_empty()
        && svc != "nothing"
        && svc
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && svc
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
}

fn trimmed_non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl ColonyPlan {
    pub fn normalized_pool_url(raw: &str) -> String {
        let trimmed = raw.trim();
        let Ok(mut url) = url::Url::parse(trimmed) else {
            return trimmed.to_owned();
        };
        if url.path() == "/" {
            url.set_path("");
        }
        url.to_string().trim_end_matches('/').to_owned()
    }

    pub fn pool_problem(&self) -> Option<String> {
        let p = self.pool.trim();
        if p.is_empty() {
            return Some(
                "Enter a pool wss:// address and service name, or import a Join file.".into(),
            );
        }
        if self.pool.contains(['\n', '\r']) || p.contains('%') || p.contains('\\') {
            return Some(
                "Use a public wss:// address without credentials, query, or fragment.".into(),
            );
        }
        let Ok(u) = url::Url::parse(p) else {
            return Some("Enter a valid wss:// pool URL (or ws:// on localhost).".into());
        };
        let Some(host) = u.host_str().filter(|h| !h.is_empty()) else {
            return Some("Pool URL is missing a host.".into());
        };
        if !is_loopback_host(host)
            && crate::integration_kit::IntegrationHttp::is_private_or_local_host(host)
        {
            return Some(
                "Private, internal, or link-local pool addresses are blocked. \
                 Use a public wss:// pool or explicit localhost ws://."
                    .into(),
            );
        }
        let ok = (u.scheme() == "wss" || (u.scheme() == "ws" && is_loopback_host(host)))
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none();
        (!ok).then(|| "Use a public wss:// address without credentials, query, or fragment. Only local pools can use ws://.".into())
    }

    pub fn service_problem(&self) -> Option<String> {
        (self.service.contains(['\n', '\r']) || !is_valid_service_name(self.service.trim()))
            .then(|| "Enter one valid service name from the pool operator.".into())
    }

    pub fn pin_problem(&self) -> Option<String> {
        let rev = self.pin.trim();
        (self.pin.contains(['\n', '\r']) || (!rev.is_empty() && !is_valid_pin(rev)))
            .then(|| "Pinned model must be formatted as repository@<40-hex-commit>.".into())
    }

    pub fn rpc_problem(&self) -> Option<String> {
        let rpc = self.custom_rpc.trim();
        if rpc.is_empty() {
            return None;
        }
        if self.custom_rpc.contains(['\n', '\r']) {
            return Some("Custom RPC must be a single-line https:// URL.".into());
        }
        let bad = || "Custom RPC must be an https:// URL (or http:// on localhost).".to_owned();
        let Ok(u) = url::Url::parse(rpc) else {
            return Some(bad());
        };
        let Some(host) = u.host_str().filter(|h| !h.is_empty()) else {
            return Some("Custom RPC URL is missing a host.".into());
        };
        if !is_loopback_host(host)
            && crate::integration_kit::IntegrationHttp::is_private_or_local_host(host)
        {
            return Some(
                "Private, internal, or link-local RPC addresses are blocked. \
                 Use a public https:// RPC or explicit localhost http://."
                    .into(),
            );
        }
        let ok = (u.scheme() == "https" || (u.scheme() == "http" && is_loopback_host(host)))
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none();
        (!ok).then(bad)
    }

    pub fn channels_problem(&self) -> Option<String> {
        let ch = self.channels_override.trim();
        (!ch.is_empty() && !is_valid_evm_address(ch))
            .then(|| "Channels contract override must be a non-zero 40-hex 0x address.".into())
    }

    pub fn local_model_problem(&self) -> Option<String> {
        let (base, model) = (self.local_base_url.trim(), self.model_id.trim());
        if base.is_empty() || model.is_empty() {
            return Some("Choose a running local model server (127.0.0.1) to serve Colony.".into());
        }
        let Ok(u) = url::Url::parse(base) else {
            return Some("Local model server URL must be http://127.0.0.1:<port>.".into());
        };
        if u.scheme() != "http" || !u.host_str().is_some_and(is_loopback_host) || u.port().is_none()
        {
            return Some("Local model server must be an http:// loopback URL with a port.".into());
        }
        model
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | '='))
            .then(|| "Local model name must not contain spaces, commas, or equals signs.".into())
    }

    fn pool_plan_problem(&self) -> Option<String> {
        self.pool_problem()
            .or_else(|| self.service_problem())
            .or_else(|| self.pin_problem())
            .or_else(|| self.rpc_problem())
            .or_else(|| self.channels_problem())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.pool_plan_problem()
            .or_else(|| self.local_model_problem())
            .map_or(Ok(()), Err)
    }

    pub fn is_pool_plan_ready(&self) -> bool {
        self.pool_plan_problem().is_none()
    }

    pub fn resolved_rpcs(&self) -> Vec<String> {
        let custom = self.custom_rpc.trim();
        if !custom.is_empty() {
            vec![custom.to_owned()]
        } else {
            self.chain
                .default_rpcs()
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColonyJoinImport {
    pub pool: Option<String>,
    pub rpc_url: Option<String>,
    pub channels_override: Option<String>,
    pub service: Option<String>,
    pub pin: Option<String>,
    pub chain: Option<ColonyChain>,
    pub free_per_hour: Option<u32>,
}

fn is_shell_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= 64
        && (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn contains_unsafe_shell_syntax(val: &str) -> bool {
    val.contains("$(") || val.contains(['`', ';', '|'])
}

/// Parses a static literal shell assignment (`POOL='wss://...'`, `export RPC="https://..."`,
/// `CHANNELS=0x...`). Never reads host environment variables and rejects dynamic substitutions.
fn parse_static_shell_assignment(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix("export")
        .filter(|r| r.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let (lhs, rhs_raw) = rest.split_once('=')?;
    if !is_shell_ident(lhs) {
        return None;
    }
    let rhs = rhs_raw.trim_start();
    let val = if let Some(after) = rhs.strip_prefix('\'') {
        let end = after.find('\'')?;
        let trailing = after[end + 1..].trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return None;
        }
        after[..end].to_owned()
    } else if let Some(after) = rhs.strip_prefix('"') {
        let end = after.find('"')?;
        let trailing = after[end + 1..].trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return None;
        }
        let inner = &after[..end];
        if inner.contains('\\') {
            return None;
        }
        inner.to_owned()
    } else {
        let bare = rhs.split_whitespace().next().unwrap_or("");
        if bare.contains(['\'', '"', '\\', '(', ')', '&', '<', '>']) {
            return None;
        }
        bare.to_owned()
    };
    if val.len() > 4096 || val.contains(['$', '`', ';', '|', '\r', '\n', '\0']) {
        return None;
    }
    Some((lhs.to_owned(), val))
}

fn expand_static_shell_vars(raw: &str, vars: &HashMap<String, String>) -> String {
    if vars.is_empty() || !raw.contains('$') || contains_unsafe_shell_syntax(raw) {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(rel_end) = raw[i + 2..].find('}') {
                    let name = &raw[i + 2..i + 2 + rel_end];
                    if is_shell_ident(name)
                        && let Some(val) = vars.get(name)
                    {
                        out.push_str(val);
                        i = i + 2 + rel_end + 1;
                        continue;
                    }
                }
            } else if i + 1 < bytes.len()
                && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
            {
                let mut end = i + 2;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if let Some(val) = vars.get(&raw[i + 1..end]) {
                    out.push_str(val);
                    i = end;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn normalize_shell_tokens(raw_tokens: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw_tokens.len());
    for tok in raw_tokens {
        if tok.contains("$(") {
            out.push(tok);
            continue;
        }
        let mut s = tok.as_str();
        if let Some((lhs, rhs)) = s.split_once("=(")
            && is_shell_ident(lhs)
        {
            s = rhs;
        }
        s = s.trim_start_matches('(').trim_end_matches(')');
        if !s.is_empty() {
            out.push(s.to_owned());
        }
    }
    out
}

fn tokenize_shell_line(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote, mut escaped) = (Vec::new(), String::new(), None, false);
    for ch in line.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    normalize_shell_tokens(out)
}

fn read_le_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_le_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn is_safe_zip_entry_path(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\0', ':'])
        && !name.starts_with(['/', '\\'])
        && !name.split(['/', '\\']).any(|seg| seg == "..")
}

/// Pure-Rust bounded extractor for Antseed Colony Join `.zip` archives.
/// Enforces size, CRC-32, traversal, encryption, and symlink checks in memory; never executes shell.
pub fn extract_join_command_from_zip(raw: &[u8]) -> Result<String, String> {
    if raw.len() < 22 {
        return Err("Join zip archive is truncated.".into());
    }
    if raw.len() > COLONY_MAX_JOIN_ARCHIVE_BYTES {
        return Err("Join zip archive exceeds the 256 KiB limit.".into());
    }
    let search_start = raw.len().saturating_sub(22 + 65_535);
    let eocd_off = (search_start..=raw.len() - 22)
        .rev()
        .find(|&i| read_le_u32(raw, i) == Some(0x0605_4b50))
        .ok_or_else(|| "File is not a valid ZIP archive.".to_owned())?;
    let entry_count = usize::from(read_le_u16(raw, eocd_off + 10).unwrap_or(0));
    let cd_size = read_le_u32(raw, eocd_off + 12).unwrap_or(0) as usize;
    let cd_offset = read_le_u32(raw, eocd_off + 16).unwrap_or(0) as usize;
    if entry_count == 0 || entry_count > COLONY_MAX_JOIN_ZIP_ENTRIES {
        return Err("Join zip archive has an unsupported number of entries.".into());
    }
    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > eocd_off)
    {
        return Err("Join zip archive central directory is malformed.".into());
    }

    struct ZipCand {
        priority: u8,
        method: u16,
        crc32: u32,
        comp: usize,
        uncomp: usize,
        local_off: usize,
    }
    let (mut chosen, mut cmd_count, mut pos) = (None::<ZipCand>, 0usize, cd_offset);
    for _ in 0..entry_count {
        if read_le_u32(raw, pos) != Some(0x0201_4b50) {
            return Err("Join zip archive central directory entry is malformed.".into());
        }
        let ver_made = read_le_u16(raw, pos + 4).unwrap_or(0);
        let flags = read_le_u16(raw, pos + 8).unwrap_or(0);
        let method = read_le_u16(raw, pos + 10).unwrap_or(0);
        let crc32 = read_le_u32(raw, pos + 16).unwrap_or(0);
        let comp = read_le_u32(raw, pos + 20).unwrap_or(0) as usize;
        let uncomp = read_le_u32(raw, pos + 24).unwrap_or(0) as usize;
        let name_len = usize::from(read_le_u16(raw, pos + 28).unwrap_or(0));
        let extra_len = usize::from(read_le_u16(raw, pos + 30).unwrap_or(0));
        let comment_len = usize::from(read_le_u16(raw, pos + 32).unwrap_or(0));
        let ext_attrs = read_le_u32(raw, pos + 38).unwrap_or(0);
        let local_off = read_le_u32(raw, pos + 42).unwrap_or(0) as usize;
        let name_start = pos + 46;
        let next_pos = name_start
            .checked_add(name_len)
            .and_then(|v| v.checked_add(extra_len))
            .and_then(|v| v.checked_add(comment_len))
            .filter(|&end| end <= cd_offset + cd_size)
            .ok_or_else(|| "Join zip archive entry bounds are invalid.".to_owned())?;
        let name = std::str::from_utf8(&raw[name_start..name_start + name_len])
            .map_err(|_| "Join zip archive contains non-UTF-8 entry names.".to_owned())?;
        pos = next_pos;

        if !is_safe_zip_entry_path(name) {
            return Err("Rejected unsafe path entry inside Join zip archive.".into());
        }
        let base = name.rsplit('/').next().unwrap_or(name);
        if name.ends_with('/') || name.starts_with("__MACOSX/") || base.starts_with("._") {
            continue;
        }
        if (ver_made >> 8) == 3 && ((ext_attrs >> 16) & 0o170_000) == 0o120_000 {
            return Err("Rejected symlink entry inside Join zip archive.".into());
        }
        let low = base.to_ascii_lowercase();
        let priority = if low.ends_with(".command") {
            cmd_count += 1;
            if cmd_count > 1 {
                return Err("Join zip archive contains multiple .command files.".into());
            }
            1
        } else if low.ends_with(".sh") || low.ends_with(".txt") {
            2
        } else {
            continue;
        };
        if (flags & 0x0001) != 0 {
            return Err("Encrypted Join zip archives are not supported.".into());
        }
        if method != 0 && method != 8 {
            return Err(format!("Unsupported ZIP compression method ({method})."));
        }
        if comp > COLONY_MAX_JOIN_ARCHIVE_BYTES || uncomp > COLONY_MAX_JOIN_TEXT_BYTES {
            return Err("Join script inside zip exceeds the 64 KiB safety limit.".into());
        }
        if chosen.as_ref().is_none_or(|c| priority < c.priority) {
            chosen = Some(ZipCand {
                priority,
                method,
                crc32,
                comp,
                uncomp,
                local_off,
            });
        }
    }

    let cand =
        chosen.ok_or_else(|| "No .command Join file found inside that .zip archive.".to_owned())?;
    if read_le_u32(raw, cand.local_off) != Some(0x0403_4b50) {
        return Err("Join zip local file header is malformed.".into());
    }
    let l_name_len = usize::from(read_le_u16(raw, cand.local_off + 26).unwrap_or(0));
    let l_extra_len = usize::from(read_le_u16(raw, cand.local_off + 28).unwrap_or(0));
    let data_start = cand
        .local_off
        .checked_add(30)
        .and_then(|v| v.checked_add(l_name_len))
        .and_then(|v| v.checked_add(l_extra_len))
        .ok_or_else(|| "Join zip local entry header overflows bounds.".to_owned())?;
    let data_end = data_start
        .checked_add(cand.comp)
        .filter(|&end| end <= raw.len())
        .ok_or_else(|| "Join zip entry payload exceeds archive bounds.".to_owned())?;
    let payload = &raw[data_start..data_end];
    let out = if cand.method == 0 {
        payload.to_vec()
    } else {
        let mut buf = Vec::with_capacity(cand.uncomp.min(COLONY_MAX_JOIN_TEXT_BYTES));
        flate2::read::DeflateDecoder::new(payload)
            .take((COLONY_MAX_JOIN_TEXT_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|_| "Could not decompress Join script from zip archive.".to_owned())?;
        buf
    };
    if out.len() > COLONY_MAX_JOIN_TEXT_BYTES || out.len() != cand.uncomp {
        return Err("Join script size inside zip did not match its header.".into());
    }
    let mut crc = flate2::Crc::new();
    crc.update(&out);
    if crc.sum() != cand.crc32 {
        return Err("Join script inside zip failed CRC-32 integrity verification.".into());
    }
    String::from_utf8(out).map_err(|_| "Join script inside zip is not valid UTF-8 text.".into())
}

/// Extracts bounded UTF-8 Join text from raw `.command`/`.sh`/`.txt` bytes or a `.zip` archive.
pub fn read_join_text_from_bytes(raw: &[u8]) -> Result<String, String> {
    if raw.is_empty() {
        return Err("The Join file is empty.".into());
    }
    if raw.len() > COLONY_MAX_JOIN_ARCHIVE_BYTES {
        return Err("Join file exceeds the 256 KiB safety limit.".into());
    }
    if raw.starts_with(b"PK\x03\x04") || raw.starts_with(b"PK\x05\x06") {
        return extract_join_command_from_zip(raw);
    }
    if raw.len() > COLONY_MAX_JOIN_TEXT_BYTES {
        return Err("Join text file exceeds the 64 KiB safety limit.".into());
    }
    std::str::from_utf8(raw).map(str::to_owned).map_err(|_| {
        "Join file must be UTF-8 text (.command/.sh/.txt) or a .zip archive.".to_owned()
    })
}

/// Parses raw bytes from a Colony Join `.command`/`.sh`/`.txt` file or a `.zip` containing one.
pub fn parse_join_bytes(raw: &[u8]) -> Result<ColonyJoinImport, String> {
    let text = read_join_text_from_bytes(raw)?;
    parse_join_command(&text)
}

/// Pure-data parser for Antseed `.command` join files or pasted CLI flags.
/// Resolves static literal variable assignments (`POOL='...'`) purely as data; never executes
/// shell code, never reads host environment variables, and rejects command substitution syntax.
pub fn parse_join_command(raw_text: &str) -> Result<ColonyJoinImport, String> {
    let joined = raw_text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut static_vars: HashMap<String, String> = HashMap::new();
    let mut tokens = Vec::new();
    for line in joined
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if static_vars.len() < COLONY_MAX_STATIC_SHELL_VARS
            && let Some((k, v)) = parse_static_shell_assignment(line)
        {
            static_vars.insert(k, v);
        }
        tokens.extend(tokenize_shell_line(line));
    }
    if tokens.is_empty() {
        return Err("The Join file or input contains no join configuration.".into());
    }
    let (mut res, mut idx) = (ColonyJoinImport::default(), 0usize);
    while idx < tokens.len() {
        let tok = &tokens[idx];
        let (flag, inline) = tok
            .split_once('=')
            .map_or((tok.as_str(), None), |(f, v)| (f, Some(v)));
        let mut take_val = || -> Option<String> {
            inline
                .map(str::to_owned)
                .or_else(|| {
                    (idx + 1 < tokens.len()).then(|| {
                        idx += 1;
                        tokens[idx].clone()
                    })
                })
                .map(|v| expand_static_shell_vars(&v, &static_vars))
        };
        match flag {
            "--pool" => res.pool = take_val().or(res.pool),
            "--rpc" => res.rpc_url = take_val().or(res.rpc_url),
            "--channels" => res.channels_override = take_val().or(res.channels_override),
            "--service" => res.service = take_val().or(res.service),
            "--services" => {
                if let Some(first) = take_val().and_then(|v| v.split(',').next().map(str::to_owned))
                {
                    res.service = Some(
                        first
                            .split_once('=')
                            .map_or(first.as_str(), |(s, _)| s)
                            .to_owned(),
                    );
                }
            }
            "--model" => res.pin = take_val().or(res.pin),
            "--models" => {
                if let Some((svc, pin)) = take_val().and_then(|v| {
                    v.split(',')
                        .next()
                        .and_then(|f| f.split_once('='))
                        .map(|(s, p)| (s.to_owned(), p.to_owned()))
                }) {
                    if res.service.is_none() {
                        res.service = Some(svc);
                    }
                    res.pin = Some(pin);
                }
            }
            "--chain-id" => {
                if let Some(low) = take_val().map(|v| v.to_ascii_lowercase()) {
                    if low.contains("sepolia") || low == "84532" {
                        res.chain = Some(ColonyChain::BaseSepolia);
                    } else if low.contains("base") || low == "8453" {
                        res.chain = Some(ColonyChain::BaseMainnet);
                    }
                }
            }
            "--free-per-hour" => {
                if let Some(n) = take_val()
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|&n| n <= 10_000)
                {
                    res.free_per_hour = Some(n);
                }
            }
            "--no-serve-free" => res.free_per_hour = Some(0),
            _ => {
                let expanded = expand_static_shell_vars(tok, &static_vars);
                if res.pool.is_none()
                    && ["wss://", "ws://127.0.0.1", "ws://localhost"]
                        .iter()
                        .any(|p| expanded.starts_with(p))
                {
                    res.pool = Some(expanded);
                }
            }
        }
        idx += 1;
    }

    for (slot, key) in [
        (&mut res.pool, "POOL"),
        (&mut res.rpc_url, "RPC"),
        (&mut res.channels_override, "CHANNELS"),
        (&mut res.service, "SERVICE"),
        (&mut res.pin, "MODEL"),
    ] {
        if trimmed_non_empty(slot).is_none()
            && let Some(v) = static_vars.get(key)
            && !v.trim().is_empty()
        {
            *slot = Some(v.clone());
        }
    }

    if [
        &res.pool,
        &res.rpc_url,
        &res.channels_override,
        &res.service,
        &res.pin,
    ]
    .into_iter()
    .flatten()
    .any(|v| contains_unsafe_shell_syntax(v))
    {
        return Err("Rejected unsupported shell expansion syntax inside Join config.".into());
    }
    let pool_raw = trimmed_non_empty(&res.pool)
        .ok_or_else(|| "No wss:// pool address found in Join config.".to_owned())?;
    let mut probe = ColonyPlan {
        pool: pool_raw.clone(),
        ..Default::default()
    };
    if let Some(err) = probe.pool_problem() {
        return Err(err);
    }
    res.pool = Some(pool_raw);

    let mut check_opt = |slot: &mut Option<String>,
                         map: fn(&str) -> String,
                         check: fn(&mut ColonyPlan, String) -> Option<String>,
                         is_sepolia: fn(&str) -> bool|
     -> Result<(), String> {
        if let Some(val) = trimmed_non_empty(slot).map(|s| map(&s)) {
            if let Some(err) = check(&mut probe, val.clone()) {
                return Err(err);
            }
            if res.chain.is_none() && is_sepolia(&val) {
                res.chain = Some(ColonyChain::BaseSepolia);
            }
            *slot = Some(val);
        } else {
            *slot = None;
        }
        Ok(())
    };
    check_opt(
        &mut res.rpc_url,
        str::to_owned,
        |p, v| {
            p.custom_rpc = v;
            p.rpc_problem()
        },
        |v| v.to_ascii_lowercase().contains("sepolia"),
    )?;
    check_opt(
        &mut res.channels_override,
        str::to_owned,
        |p, v| {
            p.channels_override = v;
            p.channels_problem()
        },
        |v| v.eq_ignore_ascii_case(BASE_SEPOLIA_CHANNELS),
    )?;
    check_opt(
        &mut res.service,
        str::to_owned,
        |p, v| {
            p.service = v;
            p.service_problem()
        },
        |_| false,
    )?;
    check_opt(
        &mut res.pin,
        |v| v.split_once('#').map_or(v, |(p, _)| p).to_owned(),
        |p, v| {
            p.pin = v;
            p.pin_problem()
        },
        |_| false,
    )?;
    Ok(res)
}

// ── Cross-Platform Sealed Colony Worker Identity Keys ────────────────────────

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedWorkerKeyBlob {
    schema_version: u32,
    eth_private_key_hex: String,
    enc_private_key_hex: String,
    att_pkcs8_b64: String,
}

pub struct ColonyWorkerKeys {
    eth_private_key_hex: Zeroizing<String>,
    pub address: String,
    enc_scalar: Zeroizing<[u8; 32]>,
    enc_public_x963: [u8; 65],
    att_pkcs8: Zeroizing<Vec<u8>>,
    att_public_x963: Vec<u8>,
}

pub fn colony_worker_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("antseed").join(COLONY_WORKER_FILE)
}

fn check_worker_key_paths(data_dir: &Path) -> Result<PathBuf, ColonyE2eError> {
    let path = colony_worker_key_path(data_dir);
    reject_symlink_path(&path)
        .map_err(|e| ColonyE2eError::KeyError(format!("Invalid Colony worker key path: {e}")))?;
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => {
            return Err(ColonyE2eError::KeyError(
                "Cannot read Colony worker key file.".into(),
            ));
        }
    }
    Ok(path)
}

fn build_worker_blob(eth_private_key_hex: String) -> Result<SealedWorkerKeyBlob, ColonyE2eError> {
    let enc_scalar = p256_ecdh::generate_scalar();
    let att_doc =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
            .map_err(|_| ColonyE2eError::KeyError("P-256 attestation keygen failed".into()))?;
    Ok(SealedWorkerKeyBlob {
        schema_version: 1,
        eth_private_key_hex,
        enc_private_key_hex: hex::encode(*enc_scalar),
        att_pkcs8_b64: BASE64.encode(att_doc.as_ref()),
    })
}

/// Side-effect-free check for an existing sealed Colony worker key file.
pub fn colony_worker_key_exists(data_dir: &Path) -> Result<bool, ColonyE2eError> {
    let path = check_worker_key_paths(data_dir)?;
    path.try_exists()
        .map_err(|e| ColonyE2eError::KeyError(format!("Cannot inspect Colony worker key: {e}")))
}

/// Exports `<data_dir>/antseed/colony-worker.sealed` as a `.cloakvault`
/// `VaultSigner::AntseedColony` entry. Side-effect free when absent.
pub fn export_colony_worker_entry_in(
    data_dir: &Path,
) -> Result<Option<VaultEntry<VaultSigner>>, ColonyE2eError> {
    let Some(keys) = ColonyWorkerKeys::load_existing(data_dir)? else {
        return Ok(None);
    };
    let (clean, address) = normalize_secp256k1_key_hex(keys.eth_private_key_hex())
        .map_err(|m| ColonyE2eError::KeyError(format!("corrupt eth worker key: {m}")))?;
    Ok(Some(VaultEntry {
        kind: VaultSigner::AntseedColony,
        address,
        private_key_hex: format!("0x{}", clean.as_str()),
        chain_id: VaultSigner::AntseedColony.chain_id(),
    }))
}

pub(crate) fn verify_payout_address(data_dir: &Path, address: &str) -> Result<(), ColonyE2eError> {
    let ledger = crate::antseed_mcp::read_antseed_colony_ledger_readonly(data_dir)
        .map_err(ColonyE2eError::KeyError)?;
    if let Some(previous) = ledger.settlement.worker_address
        && !previous.eq_ignore_ascii_case(address)
    {
        return Err(ColonyE2eError::KeyError(
            "Choose the backup for your earlier Colony payout address.".into(),
        ));
    }
    Ok(())
}

/// Restores a `.cloakvault` `VaultSigner::AntseedColony` entry into
/// `<data_dir>/antseed/colony-worker.sealed` without overwriting a different existing
/// worker. Returns `Ok(true)` if newly written or `Ok(false)` if the same address exists.
pub fn import_colony_worker_entry_in(
    data_dir: &Path,
    entry: &VaultEntry<VaultSigner>,
) -> Result<bool, ColonyE2eError> {
    if entry.kind != VaultSigner::AntseedColony
        || !VaultSigner::AntseedColony.accepts_chain_id(entry.chain_id)
    {
        return Err(ColonyE2eError::KeyError(
            "Vault entry is not an Antseed Colony worker key.".into(),
        ));
    }
    let (clean, derived) = normalize_secp256k1_key_hex(&entry.private_key_hex)
        .map_err(|m| ColonyE2eError::KeyError(format!("Invalid Colony worker key: {m}")))?;
    if !derived.eq_ignore_ascii_case(&entry.address) {
        return Err(ColonyE2eError::KeyError(
            "Colony worker key does not match its address.".into(),
        ));
    }
    let path = check_worker_key_paths(data_dir)?;
    with_file_lock::<Result<bool, ColonyE2eError>, std::io::Error>(&path, || {
        Ok((|| {
            if let Some(existing) = ColonyWorkerKeys::load_existing(data_dir)? {
                if existing.address.eq_ignore_ascii_case(&derived) {
                    return Ok(false);
                }
                return Err(ColonyE2eError::KeyError(
                    "A different Colony worker key already exists; refusing to overwrite.".into(),
                ));
            }
            verify_payout_address(data_dir, &derived)?;
            let blob = build_worker_blob(format!("0x{}", clean.as_str()))?;
            let store = SecretStore::new(data_dir);
            store
                .save_sealed_json(&path, &blob, WORKER_KEYS_ENTROPY)
                .map_err(|e| {
                    ColonyE2eError::KeyError(format!("Could not seal Colony worker key: {e}"))
                })?;
            if !ColonyWorkerKeys::load_existing(data_dir)?
                .is_some_and(|key| key.address.eq_ignore_ascii_case(&derived))
            {
                return Err(ColonyE2eError::KeyError(
                    "Derived Colony worker address mismatch.".into(),
                ));
            }
            Ok(true)
        })())
    })
    .map_err(|e| ColonyE2eError::KeyError(format!("Could not lock Colony worker key: {e}")))?
}

impl ColonyWorkerKeys {
    /// Loads existing worker keys from `<data_dir>/antseed/colony-worker.sealed` without
    /// creating directories, lock files, or new keys when absent.
    pub fn load_existing(data_dir: &Path) -> Result<Option<Self>, ColonyE2eError> {
        let path = check_worker_key_paths(data_dir)?;
        if !path.try_exists().map_err(|e| {
            ColonyE2eError::KeyError(format!("Cannot inspect Colony worker key: {e}"))
        })? {
            return Ok(None);
        }
        let store = SecretStore::new(data_dir);
        let Some(blob) = store
            .load_sealed_json::<SealedWorkerKeyBlob>(&path, WORKER_KEYS_ENTROPY)
            .map_err(|e| {
                ColonyE2eError::KeyError(format!(
                    "Stored Colony worker key is locked or unreadable (left intact): {e}"
                ))
            })?
        else {
            return Err(ColonyE2eError::KeyError(
                "The saved worker key could not be read.".into(),
            ));
        };
        Self::from_blob(blob).map(Some)
    }

    fn from_blob(blob: SealedWorkerKeyBlob) -> Result<Self, ColonyE2eError> {
        let key_err = |msg: &str| ColonyE2eError::KeyError(msg.into());
        let eth_priv = Zeroizing::new(blob.eth_private_key_hex);
        let address = colony_crypto::address_from_private_key(&eth_priv)
            .map_err(|e| ColonyE2eError::KeyError(format!("corrupt eth worker key: {e}")))?;
        let enc_raw = Zeroizing::new(
            hex::decode(blob.enc_private_key_hex.trim())
                .map_err(|_| key_err("corrupt P-256 encryption key hex"))?,
        );
        let scalar = Zeroizing::new(
            <[u8; 32]>::try_from(enc_raw.as_slice())
                .map_err(|_| key_err("corrupt P-256 encryption key length"))?,
        );
        let enc_public_x963 = p256_ecdh::public_key_x963(&scalar)
            .ok_or_else(|| key_err("invalid P-256 encryption scalar"))?;
        let att_pkcs8 = Zeroizing::new(
            BASE64
                .decode(blob.att_pkcs8_b64.trim())
                .map_err(|_| key_err("corrupt P-256 attestation key"))?,
        );
        let kp = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_ASN1_SIGNING,
            &att_pkcs8,
            &SystemRandom::new(),
        )
        .map_err(|_| key_err("invalid P-256 attestation PKCS#8"))?;
        Ok(Self {
            eth_private_key_hex: eth_priv,
            address,
            enc_scalar: scalar,
            enc_public_x963,
            att_public_x963: kp.public_key().as_ref().to_vec(),
            att_pkcs8,
        })
    }

    pub fn eth_private_key_hex(&self) -> &str {
        &self.eth_private_key_hex
    }
    pub fn encryption_key_hex(&self) -> String {
        hex::encode(self.enc_public_x963)
    }
    pub fn attestation_key_hex(&self) -> String {
        hex::encode(&self.att_public_x963)
    }

    pub fn sign_attestation_der(&self, message: &[u8]) -> Result<Vec<u8>, ColonyE2eError> {
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.att_pkcs8, &rng)
            .map_err(|_| ColonyE2eError::Crypto("attestation key load failed".into()))?;
        let sig = kp
            .sign(&rng, message)
            .map_err(|_| ColonyE2eError::Crypto("attestation P-256 sign failed".into()))?;
        Ok(sig.as_ref().to_vec())
    }
}

// ── Antseed Colony E2EE v3 Messages, Envelope Inspection, Decryption & Sealing ─

pub fn worker_auth_message(pool: &str, nonce: &str) -> String {
    format!("antseed-colony-pool/v1\npool:{pool}\nnonce:{nonce}")
}

pub fn key_certificate_message(
    pool_seller: &str,
    enc_key_hex: &str,
    expires: u64,
    att_key_hex: &str,
) -> String {
    format!(
        "antseed-worker-key/v2\npool:{}\nkey:{}\nexpires:{expires}\nattestation-key:{}",
        pool_seller.to_ascii_lowercase(),
        enc_key_hex.to_ascii_lowercase(),
        att_key_hex.to_ascii_lowercase()
    )
}

/// Builds an honest `WorkerAttestation` v1 statement (`engineConfidential = false` for external
/// loopback servers, omitting hardware serial/UDID).
pub fn build_signed_attestation(
    keys: &ColonyWorkerKeys,
    nonce: &str,
    issued_unix: u64,
) -> Result<Value, ColonyE2eError> {
    let os_label = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let msg = format!(
        "antseed-worker-attestation/v1\nworker:{}\nkey:{}\nteam:\nsigning-id:sh.regents.cloak\n\
         cdhash:\nsip:0\nhardened-runtime:0\ndebugger-denied:0\nkey-app-bound:0\n\
         os:{os_label}\nserial:\nudid:\nissued:{issued_unix}\nnonce:{nonce}",
        keys.address.to_ascii_lowercase(),
        keys.encryption_key_hex().to_ascii_lowercase()
    );
    let sig_der = keys.sign_attestation_der(msg.as_bytes())?;
    Ok(json!({
        "v": 1, "teamId": Value::Null, "signingId": "sh.regents.cloak", "cdhash": Value::Null,
        "sip": false, "hardenedRuntime": false, "debuggerDenied": false, "keyAppBound": false,
        "os": os_label, "serial": Value::Null, "udid": Value::Null, "models": {},
        "issued": issued_unix, "nonce": nonce, "signature": BASE64.encode(sig_der),
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColonyPaymentProof {
    pub cumulative_amount: String,
    pub metadata_hex: String,
    pub signature_hex: String,
}

impl ColonyPaymentProof {
    pub fn parse(val: Option<&Value>) -> Option<Self> {
        let obj = val?.as_object()?;
        let (amount, meta) = (
            obj.get("cumulativeAmount")?.as_str()?,
            obj.get("metadata")?.as_str()?,
        );
        let sig = obj.get("signature")?.as_str()?;
        if amount.is_empty() || !meta.starts_with("0x") || !sig.starts_with("0x") {
            return None;
        }
        Some(Self {
            cumulative_amount: amount.to_owned(),
            metadata_hex: meta.to_owned(),
            signature_hex: sig.to_owned(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct SealedColonyRequest {
    pub worker_address: String,
    pub model: String,
    pub recipients: Vec<String>,
    pub buyer: Option<String>,
    pub channel: Option<String>,
    pub expires: Option<u64>,
    pub binding_hex: Option<String>,
    pub payment: Option<ColonyPaymentProof>,
    pub body_bytes: usize,
    epk_x963: [u8; 65],
    wrapped_key: Vec<u8>,
    ciphertext: Vec<u8>,
}

pub struct OpenedColonyRequest {
    pub model: String,
    pub body: Vec<u8>,
    pub sealer: ColonyResponseSealer,
    pub recipients: Vec<String>,
    pub buyer: Option<String>,
    pub channel: Option<String>,
    pub expires: Option<u64>,
    pub binding_hex: Option<String>,
    pub payment: Option<ColonyPaymentProof>,
}

pub fn is_sealed_request_body(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("antseed_e2e").map(Value::is_object))
        .unwrap_or(false)
}

fn req_b64_field(obj: &Map<String, Value>, key: &str) -> Result<Vec<u8>, ColonyE2eError> {
    let raw = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or(ColonyE2eError::Malformed)?;
    BASE64.decode(raw).map_err(|_| ColonyE2eError::Malformed)
}

/// Inspects the cleartext `antseed_e2e` v3 envelope and verifies buyer EIP-191 binding before
/// performing any ECDH or decryption.
pub fn inspect_sealed_request(
    body: &[u8],
    worker_address: &str,
) -> Result<SealedColonyRequest, ColonyE2eError> {
    let outer: Value = serde_json::from_slice(body).map_err(|_| ColonyE2eError::NotEncrypted)?;
    let envelope = outer
        .get("antseed_e2e")
        .and_then(Value::as_object)
        .ok_or(ColonyE2eError::NotEncrypted)?;
    if envelope.get("v").and_then(Value::as_u64) != Some(3) {
        return Err(ColonyE2eError::UnsupportedVersion);
    }
    let model = outer
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(ColonyE2eError::Malformed)?
        .to_owned();
    let entries = envelope
        .get("recipients")
        .and_then(Value::as_array)
        .filter(|a| (1..=COLONY_MAX_RECIPIENTS).contains(&a.len()))
        .ok_or(ColonyE2eError::Malformed)?;
    let ct = req_b64_field(envelope, "ct")?;
    if ct.len() < GCM_TAG_BYTES {
        return Err(ColonyE2eError::Malformed);
    }

    let (mut recipients, mut seen, mut mine) =
        (Vec::with_capacity(entries.len()), HashSet::new(), None);
    for entry in entries {
        let obj = entry.as_object().ok_or(ColonyE2eError::Malformed)?;
        let worker = obj
            .get("worker")
            .and_then(Value::as_str)
            .ok_or(ColonyE2eError::Malformed)?;
        if !is_valid_evm_address(worker) || !seen.insert(worker.to_ascii_lowercase()) {
            return Err(ColonyE2eError::Malformed);
        }
        recipients.push(worker.to_owned());
        if worker.eq_ignore_ascii_case(worker_address) {
            let epk_bytes = req_b64_field(obj, "epk")?;
            if epk_bytes.len() != 65 || p256_ecdh::validate_x963_point(&epk_bytes).is_none() {
                return Err(ColonyE2eError::Malformed);
            }
            let epk_arr: [u8; 65] = epk_bytes
                .try_into()
                .map_err(|_| ColonyE2eError::Malformed)?;
            let wk = req_b64_field(obj, "wk")?;
            if wk.len() != 32 + GCM_TAG_BYTES {
                return Err(ColonyE2eError::Malformed);
            }
            mine = Some((epk_arr, wk));
        }
    }
    let (epk_x963, wrapped_key) = mine.ok_or(ColonyE2eError::WrongWorker)?;

    let (mut buyer, mut channel, mut expires, mut binding_hex) = (None, None, None, None);
    if let (Some(claimed), Some(ch), Some(exp), Some(sig)) = (
        envelope.get("buyer").and_then(Value::as_str),
        envelope.get("channel").and_then(Value::as_str),
        envelope.get("exp").and_then(Value::as_u64),
        envelope.get("sig").and_then(Value::as_str),
    ) {
        let verified = colony_crypto::verify_buyer_binding(&recipients, ch, exp, &ct, sig, claimed);
        if verified.valid {
            (buyer, channel, expires, binding_hex) = (
                Some(claimed.to_owned()),
                Some(ch.to_owned()),
                Some(exp),
                verified.binding_hex,
            );
        }
    }
    Ok(SealedColonyRequest {
        worker_address: worker_address.to_owned(),
        model,
        recipients,
        buyer,
        channel,
        expires,
        binding_hex,
        payment: ColonyPaymentProof::parse(envelope.get("pay")),
        body_bytes: ct.len() - GCM_TAG_BYTES,
        epk_x963,
        wrapped_key,
        ciphertext: ct,
    })
}

struct ExactLen(usize);
impl hkdf::KeyType for ExactLen {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf_sha256(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    len: usize,
) -> Result<Vec<u8>, ColonyE2eError> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    let infos = [info];
    let okm = prk
        .expand(&infos, ExactLen(len))
        .map_err(|_| ColonyE2eError::Crypto("HKDF expand failed".into()))?;
    let mut out = vec![0u8; len];
    okm.fill(&mut out)
        .map_err(|_| ColonyE2eError::Crypto("HKDF fill failed".into()))?;
    Ok(out)
}

fn gcm_nonce(seq: u64) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[4..12].copy_from_slice(&seq.to_be_bytes());
    Nonce::assume_unique_for_key(bytes)
}

fn gcm_key(key_bytes: &[u8], err: ColonyE2eError) -> Result<LessSafeKey, ColonyE2eError> {
    UnboundKey::new(&AES_256_GCM, key_bytes)
        .map(LessSafeKey::new)
        .map_err(|_| err)
}

fn open_gcm(
    key_bytes: &[u8],
    seq: u64,
    aad: &[u8],
    combined: &[u8],
) -> Result<Vec<u8>, ColonyE2eError> {
    if combined.len() < GCM_TAG_BYTES {
        return Err(ColonyE2eError::Malformed);
    }
    let key = gcm_key(key_bytes, ColonyE2eError::Malformed)?;
    let mut buf = combined.to_vec();
    let plain = key
        .open_in_place(gcm_nonce(seq), Aad::from(aad), &mut buf)
        .map_err(|_| ColonyE2eError::Malformed)?;
    Ok(plain.to_vec())
}

fn seal_gcm(
    key_bytes: &[u8],
    seq: u64,
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, ColonyE2eError> {
    let key = gcm_key(
        key_bytes,
        ColonyE2eError::Crypto("AES-GCM key init failed".into()),
    )?;
    let mut buf = plaintext.to_vec();
    key.seal_in_place_append_tag(gcm_nonce(seq), Aad::from(aad), &mut buf)
        .map_err(|_| ColonyE2eError::Crypto("AES-GCM seal failed".into()))?;
    Ok(buf)
}

pub fn decrypt_sealed_request(
    sealed: SealedColonyRequest,
    keys: &ColonyWorkerKeys,
) -> Result<OpenedColonyRequest, ColonyE2eError> {
    let shared = p256_ecdh::ecdh_shared_secret(&keys.enc_scalar, &sealed.epk_x963)
        .ok_or(ColonyE2eError::Malformed)?;
    let mut salt = Vec::with_capacity(130);
    salt.extend_from_slice(&sealed.epk_x963);
    salt.extend_from_slice(&keys.enc_public_x963);
    let derived = Zeroizing::new(hkdf_sha256(
        &*shared,
        &salt,
        COLONY_E2E_DOMAIN.as_bytes(),
        64,
    )?);
    let mut resp_base = [0u8; 32];
    resp_base.copy_from_slice(&derived[32..64]);

    let worker_list = sealed
        .recipients
        .iter()
        .map(|w| w.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(",");
    let wrap_aad = format!("{COLONY_E2E_DOMAIN}|wrap|{worker_list}|{}", sealed.model);
    let req_aad = format!(
        "{COLONY_E2E_DOMAIN}|req|{COLONY_ROUTE_METHOD} {COLONY_ROUTE_PATH}|{worker_list}|{}",
        sealed.model
    );
    let content_key = Zeroizing::new(open_gcm(
        &derived[0..32],
        0,
        wrap_aad.as_bytes(),
        &sealed.wrapped_key,
    )?);
    let plaintext = open_gcm(&content_key, 0, req_aad.as_bytes(), &sealed.ciphertext)?;
    let inner: Value = serde_json::from_slice(&plaintext).map_err(|_| ColonyE2eError::Malformed)?;
    if inner.get("model").and_then(Value::as_str) != Some(sealed.model.as_str()) {
        return Err(ColonyE2eError::ModelMismatch);
    }
    let sealer = ColonyResponseSealer::new(&resp_base, sealed.worker_address)?;
    Ok(OpenedColonyRequest {
        model: sealed.model,
        body: plaintext,
        sealer,
        recipients: sealed.recipients,
        buyer: sealed.buyer,
        channel: sealed.channel,
        expires: sealed.expires,
        binding_hex: sealed.binding_hex,
        payment: sealed.payment,
    })
}

pub struct ColonyResponseSealer {
    key: Zeroizing<[u8; 32]>,
    salt: [u8; 16],
    worker: String,
    seq: u64,
}

impl ColonyResponseSealer {
    pub fn new(base_key: &[u8; 32], worker: String) -> Result<Self, ColonyE2eError> {
        let mut salt = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        let derived = Zeroizing::new(hkdf_sha256(
            base_key,
            &salt,
            format!("{COLONY_E2E_DOMAIN}|resp-key").as_bytes(),
            32,
        )?);
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&derived);
        Ok(Self {
            key,
            salt,
            worker,
            seq: 0,
        })
    }

    fn response_aad(status: u16, seq: u64, end: bool) -> String {
        if end {
            format!("{COLONY_E2E_DOMAIN}|resp|{status}|{seq}|end")
        } else {
            format!("{COLONY_E2E_DOMAIN}|resp|{status}|{seq}")
        }
    }

    fn encode_record(
        env: Value,
        usage: Option<&Value>,
        label: &str,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        let mut rec = Map::new();
        rec.insert("antseed_e2e".into(), env);
        if let Some(u) = usage {
            rec.insert("usage".into(), u.clone());
        }
        serde_json::to_vec(&Value::Object(rec))
            .map_err(|e| ColonyE2eError::Crypto(format!("serialize {label}: {e}")))
    }

    fn seal_sse_frame(
        &mut self,
        payload: &[u8],
        status: u16,
        end: bool,
        usage: Option<&Value>,
        label: &str,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        let current = self.seq;
        self.seq = self.seq.saturating_add(1);
        let ct = seal_gcm(
            &*self.key,
            current,
            Self::response_aad(status, current, end).as_bytes(),
            payload,
        )?;
        let mut env = Map::new();
        env.insert("v".into(), json!(3));
        env.insert("seq".into(), json!(current));
        if end {
            env.insert("end".into(), json!(true));
        }
        env.insert("ct".into(), json!(BASE64.encode(ct)));
        if current == 0 {
            env.insert("salt".into(), json!(BASE64.encode(self.salt)));
            env.insert("worker".into(), json!(self.worker));
        }
        let json_bytes = Self::encode_record(Value::Object(env), usage, label)?;
        let mut out = Vec::with_capacity(8 + json_bytes.len());
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(b"\n\n");
        Ok(out)
    }

    pub fn seal_body(
        &self,
        plaintext: &[u8],
        status: u16,
        usage: Option<&Value>,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        let ct = seal_gcm(
            &*self.key,
            0,
            Self::response_aad(status, 0, true).as_bytes(),
            plaintext,
        )?;
        let env = json!({ "v": 3, "ct": BASE64.encode(ct), "salt": BASE64.encode(self.salt), "worker": self.worker });
        Self::encode_record(env, usage, "sealed body")
    }

    pub fn seal_event(
        &mut self,
        event: &str,
        status: u16,
        usage: Option<&Value>,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        self.seal_sse_frame(event.as_bytes(), status, false, usage, "sealed event")
    }

    pub fn finish(&mut self, status: u16) -> Result<Vec<u8>, ColonyE2eError> {
        self.seal_sse_frame(&[], status, true, None, "finish frame")
    }
}

pub fn chunk_response_frames(sealed: &[u8], id: &str) -> Vec<Value> {
    sealed
        .chunks(COLONY_MAX_CHUNK_BYTES)
        .map(|piece| json!({ "t": "response-chunk", "id": id, "data": BASE64.encode(piece) }))
        .collect()
}

// ── Pricing, Usage Counting, Admission Gate, and Paid-Before-Served Ledger ───

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColonyServicePrice {
    pub input: f64,
    pub output: f64,
    pub cached_input: Option<f64>,
}

impl ColonyServicePrice {
    pub fn parse(val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let non_neg = |v: &Value| v.as_f64().filter(|x| x.is_finite() && *x >= 0.0);
        let (input, output) = (
            non_neg(obj.get("inputUsdPerMillion")?)?,
            non_neg(obj.get("outputUsdPerMillion")?)?,
        );
        let cached_input = match obj.get("cachedInputUsdPerMillion") {
            Some(v) if !v.is_null() => Some(non_neg(v)?),
            _ => None,
        };
        Some(Self {
            input,
            output,
            cached_input,
        })
    }

    pub fn is_chargeable(&self) -> bool {
        self.input > 0.0 || self.output > 0.0 || self.cached_input.unwrap_or(0.0) > 0.0
    }

    /// USDC base units (`1e-6` USD) matching Antseed `computeCostUsdc`, rejecting NaN/Inf.
    pub fn cost_units(&self, prompt: u64, cached: u64, completion: u64) -> u64 {
        let fresh = prompt.saturating_sub(cached) as f64;
        let units = (fresh * self.input
            + (cached as f64) * self.cached_input.unwrap_or(self.input)
            + (completion as f64) * self.output)
            .round();
        if !units.is_finite() || units <= 0.0 {
            0
        } else if units >= u64::MAX as f64 {
            u64::MAX
        } else {
            units as u64
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColonyUsageCounts {
    pub prompt: u64,
    pub cached: u64,
    pub completion: u64,
}

impl ColonyUsageCounts {
    pub fn from_usage_json(raw: &Value) -> Self {
        let Some(obj) = raw.as_object() else {
            return Self::default();
        };
        let u = |k: &str| obj.get(k).and_then(Value::as_u64);
        let detail_cached = |k: &str| {
            obj.get(k)
                .and_then(|v| v.get("cached_tokens"))
                .and_then(Value::as_u64)
        };
        let cached = detail_cached("prompt_tokens_details")
            .or_else(|| detail_cached("input_tokens_details"))
            .or_else(|| u("prompt_cache_hit_tokens"))
            .or_else(|| u("cache_read_input_tokens"))
            .unwrap_or(0);
        let prompt = u("prompt_tokens").unwrap_or_else(|| match u("input_tokens") {
            Some(i) if obj.get("input_tokens_details").is_some() => i,
            Some(i) => i
                .saturating_add(u("cache_creation_input_tokens").unwrap_or(0))
                .saturating_add(u("cache_read_input_tokens").unwrap_or(0)),
            None => 0,
        });
        let completion = u("completion_tokens")
            .or_else(|| u("output_tokens"))
            .unwrap_or(0);
        Self {
            prompt,
            cached: cached.min(prompt),
            completion,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NonChannelCheck<'a> {
    pub buyer: Option<&'a str>,
    pub channel: Option<&'a str>,
    pub pool_check: bool,
    pub body_bytes: usize,
    pub price: Option<&'a ColonyServicePrice>,
    pub free_per_hour: u32,
    pub now_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonChannelAdmission {
    Check { max_tokens: u32 },
    Free,
    Refused(String),
}

#[derive(Default)]
pub struct ColonyRequestGate {
    active: HashSet<String>,
    check_times: Vec<u64>,
    free_times: Vec<u64>,
    served_bindings: HashMap<String, u64>,
}

fn prune_hour(times: &mut Vec<u64>, now_unix: u64) {
    times.retain(|t| now_unix.saturating_sub(*t) < 3600);
}

impl ColonyRequestGate {
    pub const MAX_CONCURRENCY: usize = 1;
    pub const CHECK_BODY_BYTES: usize = 8 * 1024;
    pub const CHECK_MAX_TOKENS: u32 = 16;
    pub const CHECKS_PER_HOUR: usize = 240;
    pub const MAX_REQUEST_LIFETIME_SECS: u64 = 660;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn reserve(&mut self, id: &str) -> Result<(), String> {
        if self.active.contains(id) {
            return Err("Duplicate request id".into());
        }
        if self.active.len() >= Self::MAX_CONCURRENCY {
            return Err(format!(
                "Worker busy: {} request at a time",
                Self::MAX_CONCURRENCY
            ));
        }
        self.active.insert(id.to_owned());
        Ok(())
    }

    pub fn release(&mut self, id: &str) {
        self.active.remove(id);
    }

    pub fn claim_once(
        &mut self,
        binding_hex: &str,
        expires_unix: u64,
        now_unix: u64,
    ) -> Result<(), String> {
        if expires_unix < now_unix {
            return Err("Request has expired".into());
        }
        if expires_unix.saturating_sub(now_unix) > Self::MAX_REQUEST_LIFETIME_SECS {
            return Err("Request expiry is too far ahead".into());
        }
        let key = binding_hex.to_ascii_lowercase();
        if self.served_bindings.contains_key(&key) {
            return Err("Request was already served".into());
        }
        self.served_bindings.retain(|_, exp| *exp >= now_unix);
        self.served_bindings.insert(key, expires_unix);
        Ok(())
    }

    pub fn admit_non_channel(&mut self, req: &NonChannelCheck<'_>) -> Option<NonChannelAdmission> {
        let refuse = |msg: &str| Some(NonChannelAdmission::Refused(msg.into()));
        if req.pool_check {
            if req.buyer.is_some() {
                return refuse("A pool check carries no buyer binding");
            }
            if req.body_bytes > Self::CHECK_BODY_BYTES {
                return refuse("Check request too large");
            }
            prune_hour(&mut self.check_times, req.now_unix);
            if self.check_times.len() >= Self::CHECKS_PER_HOUR {
                return refuse("Check rate limit exceeded");
            }
            self.check_times.push(req.now_unix);
            return Some(NonChannelAdmission::Check {
                max_tokens: Self::CHECK_MAX_TOKENS,
            });
        }
        let (Some(_), Some(ch)) = (req.buyer, req.channel) else {
            return refuse(
                "Buyer requests must be signed by the buyer and bound to a payment channel",
            );
        };
        if ch.chars().all(|c| matches!(c, '0' | 'x' | 'X')) {
            if req.price.is_none_or(|p| p.is_chargeable()) {
                return refuse(
                    "The pool prices this model above zero: buyer requests must use a payment channel",
                );
            }
            if req.free_per_hour == 0 {
                return refuse("Free requests are disabled in this worker's settings");
            }
            prune_hour(&mut self.free_times, req.now_unix);
            if self.free_times.len() >= req.free_per_hour as usize {
                return Some(NonChannelAdmission::Refused(format!(
                    "Hourly free request limit ({}/hr) reached",
                    req.free_per_hour
                )));
            }
            return Some(NonChannelAdmission::Free);
        }
        None
    }

    pub fn record_free_accepted(&mut self, now_unix: u64) {
        prune_hour(&mut self.free_times, now_unix);
        self.free_times.push(now_unix);
    }

    pub fn reset(&mut self) {
        self.active.clear();
        self.check_times.clear();
        self.free_times.clear();
        self.served_bindings.clear();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ChannelCheckpoint {
    cumulative: u64,
    attributed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ChannelAccount {
    paid: u64,
    credited: u64,
    settled_cost: u64,
    owed: VecDeque<u64>,
    provisional: VecDeque<u64>,
    checkpoints: Vec<ChannelCheckpoint>,
    interrupted: Vec<u64>,
    #[serde(skip)]
    running: usize,
    closed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ChannelLedgerSnapshot {
    channels: HashMap<String, ChannelAccount>,
    order: Vec<String>,
}

pub struct ColonyPaymentLedger {
    file: Option<PathBuf>,
    accounts: HashMap<String, ChannelAccount>,
    order: Vec<String>,
    pending_deliveries: HashMap<String, (String, u64)>,
    early_deliveries: HashSet<String>,
}

impl ColonyPaymentLedger {
    const MAX_UNPAID_ANSWERS: usize = 2;
    const MAX_INTERRUPTED_ANSWERS: usize = 2;
    const INTERRUPTED_WINDOW_SECS: u64 = 30 * 60;
    const MAX_CHANNELS: usize = 10_000;
    const MAX_CHECKPOINTS: usize = 16;
    const MAX_PROVISIONAL: usize = 64;

    pub fn open(file: Option<PathBuf>) -> Self {
        let snap: ChannelLedgerSnapshot = file
            .as_deref()
            .and_then(|p| {
                TypedStore::with_options(p, MAX_LEDGER_FILE_BYTES, "colony-channels")
                    .load_opt_read_only()
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();
        let order = snap
            .order
            .into_iter()
            .filter(|k| snap.channels.contains_key(k))
            .collect();
        Self {
            file,
            accounts: snap.channels,
            order,
            pending_deliveries: HashMap::new(),
            early_deliveries: HashSet::new(),
        }
    }

    pub fn redeemable(
        attributed: u64,
        cumulative: u64,
        settled: u64,
        credited: u64,
        held: u64,
    ) -> u64 {
        if cumulative < settled {
            return attributed.min(credited);
        }
        credited
            .checked_add(cumulative - settled)
            .and_then(|p| p.checked_add(held))
            .map_or(attributed, |cap| attributed.min(cap))
    }

    pub fn awaiting_delivery(&self, id: &str) -> bool {
        self.pending_deliveries.contains_key(id)
    }

    fn apply(credited: u64, acc: &mut ChannelAccount) {
        acc.credited = acc.credited.max(credited);
        acc.paid = acc.paid.max(acc.credited);
        while let Some(&first) = acc.owed.front() {
            let Some(settled) = acc
                .settled_cost
                .checked_add(first)
                .filter(|&s| s <= acc.paid)
            else {
                break;
            };
            acc.settled_cost = settled;
            acc.owed.pop_front();
            acc.provisional.push_back(first);
            if acc.provisional.len() > Self::MAX_PROVISIONAL {
                acc.provisional.pop_front();
            }
        }
        let pending = acc
            .provisional
            .iter()
            .fold(0u64, |s, &c| s.saturating_add(c));
        let mut finalized = acc.settled_cost.saturating_sub(pending);
        while let Some(&first) = acc.provisional.front() {
            let Some(cov) = finalized.checked_add(first).filter(|&c| c <= acc.credited) else {
                break;
            };
            finalized = cov;
            acc.provisional.pop_front();
        }
    }

    fn evict_one(&mut self) -> bool {
        let Some(idx) = self.order.iter().position(|k| {
            self.accounts
                .get(k)
                .is_none_or(|a| a.running == 0 && !a.closed)
        }) else {
            return false;
        };
        let key = self.order.remove(idx);
        self.accounts.remove(&key);
        true
    }

    pub fn admit(
        &mut self,
        channel: &str,
        attributed: u64,
        cumulative: u64,
        credited: u64,
        now_unix: u64,
    ) -> Result<(), String> {
        let key = channel.to_ascii_lowercase();
        let mut acc = if let Some(existing) = self.accounts.remove(&key) {
            self.order.retain(|k| k != &key);
            existing
        } else {
            if self.accounts.len() >= Self::MAX_CHANNELS && !self.evict_one() {
                return Err("Worker is tracking too many active channels to admit another".into());
            }
            let covered = attributed.max(credited);
            ChannelAccount {
                paid: covered,
                credited,
                settled_cost: covered,
                ..Default::default()
            }
        };
        self.order.push(key.clone());

        let outcome = if acc.closed {
            Err("Channel is closed".into())
        } else {
            if attributed > acc.paid {
                acc.paid = attributed;
                acc.checkpoints.push(ChannelCheckpoint {
                    cumulative,
                    attributed,
                });
                if acc.checkpoints.len() > Self::MAX_CHECKPOINTS {
                    acc.checkpoints.remove(0);
                }
            }
            Self::apply(credited, &mut acc);
            let cutoff = now_unix.saturating_sub(Self::INTERRUPTED_WINDOW_SECS);
            if acc.owed.len() + acc.running + 1 > Self::MAX_UNPAID_ANSWERS {
                Err(format!(
                    "Payment for earlier answers on this channel has not arrived ({} unpaid)",
                    acc.owed.len()
                ))
            } else {
                acc.interrupted.retain(|&t| t > cutoff);
                if acc.interrupted.len() >= Self::MAX_INTERRUPTED_ANSWERS {
                    let retry_in = acc.interrupted[0].saturating_sub(cutoff).max(1);
                    Err(format!(
                        "{} answers on this channel were cut off recently; retry in {retry_in}s",
                        acc.interrupted.len()
                    ))
                } else {
                    acc.running += 1;
                    Ok(())
                }
            }
        };
        self.accounts.insert(key, acc);
        self.save();
        outcome
    }

    pub fn reconcile(&mut self, channel: &str, settled: u64, credited: u64, held: u64) {
        let Some(acc) = self.accounts.get_mut(&channel.to_ascii_lowercase()) else {
            return;
        };
        acc.credited = acc.credited.max(credited);
        let cur = acc.credited;
        let short = acc.checkpoints.iter().any(|cp| {
            Self::redeemable(cp.attributed, cp.cumulative, settled, cur, held) < cp.attributed
        });
        acc.checkpoints.retain(|cp| cp.cumulative >= settled);
        if short {
            let best = acc
                .checkpoints
                .iter()
                .map(|cp| Self::redeemable(cp.attributed, cp.cumulative, settled, cur, held))
                .fold(cur, u64::max);
            if best < acc.paid {
                acc.paid = best;
                while acc.settled_cost > best {
                    let Some(c) = acc.provisional.pop_back() else {
                        break;
                    };
                    acc.settled_cost = acc.settled_cost.saturating_sub(c);
                    acc.owed.push_front(c);
                }
                if acc.settled_cost > best {
                    acc.owed.push_front(acc.settled_cost - best);
                    acc.settled_cost = best;
                }
            }
        }
        Self::apply(cur, acc);
        self.save();
    }

    pub fn mark_closed(&mut self, channel: &str) {
        if let Some(acc) = self.accounts.get_mut(&channel.to_ascii_lowercase())
            && !acc.closed
        {
            acc.closed = true;
            self.save();
        }
    }

    pub fn sent(&mut self, id: &str, channel: &str, cost: u64) {
        if self.early_deliveries.remove(id) {
            self.served(channel, cost);
        } else {
            self.pending_deliveries
                .insert(id.to_owned(), (channel.to_owned(), cost));
        }
    }

    pub fn delivered(&mut self, id: &str, running: bool) {
        if let Some((ch, cost)) = self.pending_deliveries.remove(id) {
            self.served(&ch, cost);
        } else if running {
            self.early_deliveries.insert(id.to_owned());
        }
    }

    pub fn cancelled(&mut self, id: &str, now_unix: u64) {
        self.early_deliveries.remove(id);
        if let Some((ch, _)) = self.pending_deliveries.remove(id) {
            self.interrupted(&ch, now_unix);
        }
    }

    pub fn finished(&mut self, id: &str) {
        self.early_deliveries.remove(id);
    }

    pub fn connection_ended(&mut self, now_unix: u64) {
        let pending: Vec<String> = self
            .pending_deliveries
            .drain()
            .map(|(_, (ch, _))| ch)
            .collect();
        self.early_deliveries.clear();
        for ch in pending {
            self.interrupted(&ch, now_unix);
        }
        let mut mutated = false;
        for acc in self.accounts.values_mut() {
            if acc.running > 0 {
                acc.running = 0;
                mutated = true;
            }
        }
        if mutated {
            self.save();
        }
    }

    pub fn served(&mut self, channel: &str, cost: u64) {
        if let Some(acc) = self.accounts.get_mut(&channel.to_ascii_lowercase()) {
            acc.running = acc.running.saturating_sub(1);
            if cost > 0 {
                acc.owed.push_back(cost);
            }
            self.save();
        }
    }

    pub fn interrupted(&mut self, channel: &str, now_unix: u64) {
        if let Some(acc) = self.accounts.get_mut(&channel.to_ascii_lowercase()) {
            acc.running = acc.running.saturating_sub(1);
            acc.interrupted.push(now_unix);
            if acc.interrupted.len() > Self::MAX_INTERRUPTED_ANSWERS {
                acc.interrupted.remove(0);
            }
            self.save();
        }
    }

    pub fn released(&mut self, channel: &str) {
        if let Some(acc) = self.accounts.get_mut(&channel.to_ascii_lowercase()) {
            acc.running = acc.running.saturating_sub(1);
        }
    }

    pub fn pending_owed_micro_usd(&self) -> u64 {
        self.accounts.values().fold(0u64, |sum, acc| {
            sum.saturating_add(acc.owed.iter().copied().fold(0u64, u64::saturating_add))
        })
    }

    fn save(&self) {
        let Some(path) = &self.file else { return };
        if reject_symlink_path(path).is_err() {
            return;
        }
        let snap = ChannelLedgerSnapshot {
            channels: self.accounts.clone(),
            order: self.order.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&snap) {
            let _ = write_owner_only_atomically(path, &bytes);
        }
    }
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}
