//! Pure-Rust Antseed Colony E2EE v3 (`antseed-worker-e2e/v3`), pure-data Join `.command`
//! parsing, cross-platform sealed worker keys, admission gate, and paid-before-served ledger.
//!
//! Byte-compatible with `@antseed/node/worker-e2e` and zero-Swift cross-platform.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read as _;
use std::path::Path;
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
use crate::storage::{
    SecretStore, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};

pub const COLONY_E2E_DOMAIN: &str = "antseed-worker-e2e/v3";
pub const COLONY_ROUTE_METHOD: &str = "POST";
pub const COLONY_ROUTE_PATH: &str = "/v1/chat/completions";
pub const COLONY_MAX_RECIPIENTS: usize = 3;
pub const COLONY_MAX_BUFFERED_ANSWER_BYTES: usize = 15 * 1024 * 1024;
pub const COLONY_MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;
pub const COLONY_MAX_JOIN_TEXT_BYTES: usize = 64 * 1024;
pub const COLONY_MAX_JOIN_ARCHIVE_BYTES: usize = 256 * 1024;
const COLONY_MAX_JOIN_ZIP_ENTRIES: usize = 64;
const COLONY_MAX_STATIC_SHELL_VARS: usize = 64;
const GCM_TAG_BYTES: usize = 16;
const WORKER_KEYS_ENTROPY: &[u8] = b"cloak-antseed-colony-worker-v1";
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

// ---------------------------------------------------------------------------
// Constant-time NIST P-256 (secp256r1) ECDH (Montgomery + Renes-Costello-Batina)
// ---------------------------------------------------------------------------

mod p256_ecdh {
    use rand::RngCore as _;
    use zeroize::Zeroizing;

    // p = 2^256 - 2^224 + 2^192 + 2^96 - 1 (little-endian u64 limbs)
    const P: [u64; 4] = [
        0xffff_ffff_ffff_ffff,
        0x0000_0000_ffff_ffff,
        0x0000_0000_0000_0000,
        0xffff_ffff_0000_0001,
    ];
    // Curve order n
    const N: [u64; 4] = [
        0xf3b9_cac2_fc63_2551,
        0xbce6_faad_a717_9e84,
        0xffff_ffff_ffff_ffff,
        0xffff_ffff_0000_0000,
    ];
    // R mod p = 2^256 mod p
    const R_MOD_P: [u64; 4] = [
        0x0000_0000_0000_0001,
        0xffff_ffff_0000_0000,
        0xffff_ffff_ffff_ffff,
        0x0000_0000_ffff_fffe,
    ];
    // R^2 mod p = (2^256)^2 mod p
    const R2_MOD_P: [u64; 4] = [
        0x0000_0000_0000_0003,
        0xffff_fffb_ffff_ffff,
        0xffff_ffff_ffff_fffe,
        0x0000_0004_ffff_fffd,
    ];
    // b in normal form
    const B_NORM: [u64; 4] = [
        0x3bce_3c3e_27d2_604b,
        0x651d_06b0_cc53_b0f6,
        0xb3eb_bd55_7698_86bc,
        0x5ac6_35d8_aa3a_93e7,
    ];
    // Generator G = (GX, GY) in normal form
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
        [
            u64::from_be_bytes(b[24..32].try_into().unwrap_or([0; 8])),
            u64::from_be_bytes(b[16..24].try_into().unwrap_or([0; 8])),
            u64::from_be_bytes(b[8..16].try_into().unwrap_or([0; 8])),
            u64::from_be_bytes(b[0..8].try_into().unwrap_or([0; 8])),
        ]
    }

    fn to_be_bytes(a: [u64; 4]) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..8].copy_from_slice(&a[3].to_be_bytes());
        out[8..16].copy_from_slice(&a[2].to_be_bytes());
        out[16..24].copy_from_slice(&a[1].to_be_bytes());
        out[24..32].copy_from_slice(&a[0].to_be_bytes());
        out
    }

    fn is_zero_limbs(a: &[u64; 4]) -> bool {
        (a[0] | a[1] | a[2] | a[3]) == 0
    }

    fn lt_limbs(a: &[u64; 4], b: &[u64; 4]) -> bool {
        let mut borrow = 0u128;
        for i in 0..4 {
            let diff = u128::from(a[i])
                .wrapping_sub(u128::from(b[i]))
                .wrapping_sub(borrow);
            borrow = (diff >> 127) & 1;
        }
        borrow == 1
    }

    fn sub_limbs_borrow(a: [u64; 4], b: [u64; 4]) -> ([u64; 4], u64) {
        let mut out = [0u64; 4];
        let mut borrow = 0u128;
        for i in 0..4 {
            let diff = u128::from(a[i])
                .wrapping_sub(u128::from(b[i]))
                .wrapping_sub(borrow);
            out[i] = diff as u64;
            borrow = (diff >> 127) & 1;
        }
        (out, borrow as u64)
    }

    fn add_limbs_carry(a: [u64; 4], b: [u64; 4]) -> ([u64; 4], u64) {
        let mut out = [0u64; 4];
        let mut carry = 0u128;
        for i in 0..4 {
            let sum = u128::from(a[i]) + u128::from(b[i]) + carry;
            out[i] = sum as u64;
            carry = sum >> 64;
        }
        (out, carry as u64)
    }

    fn cselect_limbs(a: [u64; 4], b: [u64; 4], choose_b: u64) -> [u64; 4] {
        let mask = 0u64.wrapping_sub(choose_b & 1);
        [
            a[0] ^ (mask & (a[0] ^ b[0])),
            a[1] ^ (mask & (a[1] ^ b[1])),
            a[2] ^ (mask & (a[2] ^ b[2])),
            a[3] ^ (mask & (a[3] ^ b[3])),
        ]
    }

    fn fe_add(a: Fe, b: Fe) -> Fe {
        let (sum, carry) = add_limbs_carry(a.0, b.0);
        let (reduced, borrow) = sub_limbs_borrow(sum, P);
        // Use `reduced` when carry == 1 OR borrow == 0.
        let use_sum = borrow & (carry ^ 1);
        Fe(cselect_limbs(reduced, sum, use_sum))
    }

    fn fe_sub(a: Fe, b: Fe) -> Fe {
        let (diff, borrow) = sub_limbs_borrow(a.0, b.0);
        let (added, _) = add_limbs_carry(diff, P);
        Fe(cselect_limbs(diff, added, borrow))
    }

    /// CIOS Montgomery multiplication: computes `a * b * R^-1 mod p`.
    /// Because `P[0] = 0xffff_ffff_ffff_ffff`, `-P^-1 mod 2^64 = 1`.
    fn fe_mul(a: Fe, b: Fe) -> Fe {
        let mut t = [0u64; 5];
        for &ai in &a.0 {
            let mut carry = 0u128;
            for (tj, &bj) in t.iter_mut().zip(b.0.iter()) {
                let prod = u128::from(ai) * u128::from(bj) + u128::from(*tj) + carry;
                *tj = prod as u64;
                carry = prod >> 64;
            }
            let hi = u128::from(t[4]) + carry;
            t[4] = hi as u64;
            let t5 = (hi >> 64) as u64;

            // m = t[0] * (-P^-1 mod 2^64) = t[0] * 1 = t[0]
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
        let use_low = borrow & (t[4] ^ 1);
        Fe(cselect_limbs(reduced, low, use_low))
    }

    fn fe_sqr(a: Fe) -> Fe {
        fe_mul(a, a)
    }

    fn to_mont(norm: [u64; 4]) -> Fe {
        fe_mul(Fe(norm), Fe(R2_MOD_P))
    }

    fn from_mont(m: Fe) -> [u64; 4] {
        fe_mul(m, Fe([1, 0, 0, 0])).0
    }

    /// Fermat modular inversion: `a^(p-2) mod p` (constant-time).
    fn fe_inv(a: Fe) -> Fe {
        // p - 2 = 0xffffffff00000001000000000000000000000000fffffffffffffffffffffffd
        let exp: [u64; 4] = [
            0xffff_ffff_ffff_fffd,
            0x0000_0000_ffff_ffff,
            0x0000_0000_0000_0000,
            0xffff_ffff_0000_0001,
        ];
        let mut res = Fe(R_MOD_P); // 1 in Montgomery form
        let mut base = a;
        for limb in exp {
            for bit in 0..64 {
                let prod = fe_mul(res, base);
                res = Fe(cselect_limbs(res.0, prod.0, (limb >> bit) & 1));
                base = fe_sqr(base);
            }
        }
        res
    }

    fn proj_cswap(p: &mut Proj, q: &mut Proj, swap: u64) {
        let mask = 0u64.wrapping_sub(swap & 1);
        for i in 0..4 {
            let tx = mask & (p.x.0[i] ^ q.x.0[i]);
            p.x.0[i] ^= tx;
            q.x.0[i] ^= tx;
            let ty = mask & (p.y.0[i] ^ q.y.0[i]);
            p.y.0[i] ^= ty;
            q.y.0[i] ^= ty;
            let tz = mask & (p.z.0[i] ^ q.z.0[i]);
            p.z.0[i] ^= tz;
            q.z.0[i] ^= tz;
        }
    }

    /// Complete projective addition for NIST P-256 (`a = -3`), Renes-Costello-Batina 2015 Alg. 4.
    /// Works uniformly for addition, doubling, inverse, and identity with zero special cases.
    fn proj_add(p: Proj, q: Proj, b_mont: Fe) -> Proj {
        let t0 = fe_mul(p.x, q.x);
        let t1 = fe_mul(p.y, q.y);
        let t2 = fe_mul(p.z, q.z);
        let t3 = fe_add(p.x, p.y);
        let t4 = fe_add(q.x, q.y);
        let t3 = fe_mul(t3, t4);
        let t4 = fe_add(t0, t1);
        let t3 = fe_sub(t3, t4);
        let t4 = fe_add(p.y, p.z);
        let x3 = fe_add(q.y, q.z);
        let t4 = fe_mul(t4, x3);
        let x3 = fe_add(t1, t2);
        let t4 = fe_sub(t4, x3);
        let x3 = fe_add(p.x, p.z);
        let y3 = fe_add(q.x, q.z);
        let x3 = fe_mul(x3, y3);
        let y3 = fe_add(t0, t2);
        let y3 = fe_sub(x3, y3);
        let z3 = fe_mul(b_mont, t2);
        let x3 = fe_sub(y3, z3);
        let z3 = fe_add(x3, x3);
        let x3 = fe_add(x3, z3);
        let z3 = fe_sub(t1, x3);
        let x3 = fe_add(t1, x3);
        let y3 = fe_mul(b_mont, y3);
        let t1 = fe_add(t2, t2);
        let t2 = fe_add(t1, t2);
        let y3 = fe_sub(y3, t2);
        let y3 = fe_sub(y3, t0);
        let t1 = fe_add(y3, y3);
        let y3 = fe_add(t1, y3);
        let t1 = fe_add(t0, t0);
        let t0 = fe_add(t1, t0);
        let t0 = fe_sub(t0, t2);
        let t1 = fe_mul(t4, y3);
        let t2 = fe_mul(t0, y3);
        let y3 = fe_mul(x3, z3);
        let y3 = fe_add(y3, t2);
        let x3 = fe_mul(t3, x3);
        let x3 = fe_sub(x3, t1);
        let z3 = fe_mul(t4, z3);
        let t1 = fe_mul(t3, t0);
        let z3 = fe_add(z3, t1);
        Proj {
            x: x3,
            y: y3,
            z: z3,
        }
    }

    fn scalar_mul_affine(
        scalar_be: &[u8; 32],
        px_norm: [u64; 4],
        py_norm: [u64; 4],
    ) -> Option<([u64; 4], [u64; 4])> {
        let s = from_be_bytes(scalar_be);
        if is_zero_limbs(&s) || !lt_limbs(&s, &N) {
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
        let ax = from_mont(fe_mul(r0.x, z_inv));
        let ay = from_mont(fe_mul(r0.y, z_inv));
        Some((ax, ay))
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
        let xb: [u8; 32] = bytes[1..33].try_into().ok()?;
        let yb: [u8; 32] = bytes[33..65].try_into().ok()?;
        let x = from_be_bytes(&xb);
        let y = from_be_bytes(&yb);
        if !lt_limbs(&x, &P) || !lt_limbs(&y, &P) {
            return None;
        }
        let xm = to_mont(x);
        let ym = to_mont(y);
        let bm = to_mont(B_NORM);
        let lhs = fe_sqr(ym);
        let x2 = fe_sqr(xm);
        let x3 = fe_mul(x2, xm);
        let three_x = fe_add(fe_add(xm, xm), xm);
        let rhs = fe_add(fe_sub(x3, three_x), bm);
        if from_mont(lhs) != from_mont(rhs) {
            return None;
        }
        Some((x, y))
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

// ---------------------------------------------------------------------------
// Colony Plan & Pure-Data Join `.command` Parser
// ---------------------------------------------------------------------------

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
        let scheme_ok = u.scheme() == "wss" || (u.scheme() == "ws" && is_loopback_host(host));
        if !scheme_ok
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
        {
            return Some(
                "Use a public wss:// address without credentials, query, or fragment. Only local pools can use ws://.".into(),
            );
        }
        None
    }

    pub fn service_problem(&self) -> Option<String> {
        let s = self.service.trim();
        if self.service.contains(['\n', '\r']) || !is_valid_service_name(s) {
            return Some("Enter one valid service name from the pool operator.".into());
        }
        None
    }

    pub fn pin_problem(&self) -> Option<String> {
        let rev = self.pin.trim();
        if self.pin.contains(['\n', '\r']) || (!rev.is_empty() && !is_valid_pin(rev)) {
            return Some("Pinned model must be formatted as repository@<40-hex-commit>.".into());
        }
        None
    }

    pub fn rpc_problem(&self) -> Option<String> {
        let rpc = self.custom_rpc.trim();
        if rpc.is_empty() {
            return None;
        }
        if self.custom_rpc.contains(['\n', '\r']) {
            return Some("Custom RPC must be a single-line https:// URL.".into());
        }
        let Ok(u) = url::Url::parse(rpc) else {
            return Some("Custom RPC must be an https:// URL (or http:// on localhost).".into());
        };
        let Some(host) = u.host_str().filter(|h| !h.is_empty()) else {
            return Some("Custom RPC URL is missing a host.".into());
        };
        let scheme_ok = u.scheme() == "https" || (u.scheme() == "http" && is_loopback_host(host));
        if !scheme_ok
            || !u.username().is_empty()
            || u.password().is_some()
            || u.fragment().is_some()
        {
            return Some("Custom RPC must be an https:// URL (or http:// on localhost).".into());
        }
        None
    }

    pub fn channels_problem(&self) -> Option<String> {
        let ch = self.channels_override.trim();
        if ch.is_empty() {
            return None;
        }
        if !is_valid_evm_address(ch) {
            return Some("Channels contract override must be a non-zero 40-hex 0x address.".into());
        }
        None
    }

    pub fn local_model_problem(&self) -> Option<String> {
        let base = self.local_base_url.trim();
        let model = self.model_id.trim();
        if base.is_empty() || model.is_empty() {
            return Some("Choose a running local model server (127.0.0.1) to serve Colony.".into());
        }
        let Ok(u) = url::Url::parse(base) else {
            return Some("Local model server URL must be http://127.0.0.1:<port>.".into());
        };
        let host_ok = u.host_str().is_some_and(is_loopback_host);
        if u.scheme() != "http" || !host_ok || u.port().is_none() {
            return Some("Local model server must be an http:// loopback URL with a port.".into());
        }
        if model
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | '='))
        {
            return Some(
                "Local model name must not contain spaces, commas, or equals signs.".into(),
            );
        }
        None
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(e) = self.pool_problem() {
            return Err(e);
        }
        if let Some(e) = self.service_problem() {
            return Err(e);
        }
        if let Some(e) = self.pin_problem() {
            return Err(e);
        }
        if let Some(e) = self.rpc_problem() {
            return Err(e);
        }
        if let Some(e) = self.channels_problem() {
            return Err(e);
        }
        if let Some(e) = self.local_model_problem() {
            return Err(e);
        }
        Ok(())
    }

    pub fn is_pool_plan_ready(&self) -> bool {
        self.pool_problem().is_none()
            && self.service_problem().is_none()
            && self.pin_problem().is_none()
            && self.rpc_problem().is_none()
            && self.channels_problem().is_none()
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
    val.contains("$(") || val.contains('`') || val.contains(';') || val.contains('|')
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
        if bare.contains(|c: char| matches!(c, '\'' | '"' | '\\' | '(' | ')' | '&' | '<' | '>')) {
            return None;
        }
        bare.to_owned()
    };
    if val.len() > 4096
        || val.contains('$')
        || val.contains('`')
        || val.contains(';')
        || val.contains('|')
        || val.contains('\r')
        || val.contains('\n')
        || val.contains('\0')
    {
        return None;
    }
    Some((lhs.to_owned(), val))
}

/// Substitutes `$VAR` / `${VAR}` purely from the file's static assignment table.
/// Leaves unsafe syntax untouched so the caller's rejection check still catches it.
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
                let name = &raw[i + 1..end];
                if let Some(val) = vars.get(name) {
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
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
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
    if name.is_empty() || name.contains('\0') || name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    if name.contains(':') {
        return false;
    }
    !name.split(['/', '\\']).any(|seg| seg == "..")
}

/// Pure-Rust bounded extractor for Antseed Colony Join `.zip` archives.
/// Reads only the single `.command` (or fallback `.sh`/`.txt`) entry in memory with strict size,
/// CRC-32, traversal, encryption, and symlink guards; never writes to disk or runs shell code.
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

    struct ZipCandidate {
        priority: u8,
        method: u16,
        crc32: u32,
        comp_size: usize,
        uncomp_size: usize,
        local_off: usize,
    }

    let mut chosen: Option<ZipCandidate> = None;
    let mut command_count = 0usize;
    let mut pos = cd_offset;
    for _ in 0..entry_count {
        if read_le_u32(raw, pos) != Some(0x0201_4b50) {
            return Err("Join zip archive central directory entry is malformed.".into());
        }
        let ver_made = read_le_u16(raw, pos + 4).unwrap_or(0);
        let flags = read_le_u16(raw, pos + 8).unwrap_or(0);
        let method = read_le_u16(raw, pos + 10).unwrap_or(0);
        let crc32 = read_le_u32(raw, pos + 16).unwrap_or(0);
        let comp_size = read_le_u32(raw, pos + 20).unwrap_or(0) as usize;
        let uncomp_size = read_le_u32(raw, pos + 24).unwrap_or(0) as usize;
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
        let unix_mode = (ext_attrs >> 16) & 0o170_000;
        if (ver_made >> 8) == 3 && unix_mode == 0o120_000 {
            return Err("Rejected symlink entry inside Join zip archive.".into());
        }
        let low = base.to_ascii_lowercase();
        let priority = if low.ends_with(".command") {
            command_count += 1;
            if command_count > 1 {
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
        if comp_size > COLONY_MAX_JOIN_ARCHIVE_BYTES || uncomp_size > COLONY_MAX_JOIN_TEXT_BYTES {
            return Err("Join script inside zip exceeds the 64 KiB safety limit.".into());
        }
        if chosen.as_ref().is_none_or(|c| priority < c.priority) {
            chosen = Some(ZipCandidate {
                priority,
                method,
                crc32,
                comp_size,
                uncomp_size,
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
        .checked_add(cand.comp_size)
        .filter(|&end| end <= raw.len())
        .ok_or_else(|| "Join zip entry payload exceeds archive bounds.".to_owned())?;
    let payload = &raw[data_start..data_end];

    let out = if cand.method == 0 {
        payload.to_vec()
    } else {
        let mut buf = Vec::with_capacity(cand.uncomp_size.min(COLONY_MAX_JOIN_TEXT_BYTES));
        let mut dec = flate2::read::DeflateDecoder::new(payload)
            .take((COLONY_MAX_JOIN_TEXT_BYTES + 1) as u64);
        dec.read_to_end(&mut buf)
            .map_err(|_| "Could not decompress Join script from zip archive.".to_owned())?;
        buf
    };
    if out.len() > COLONY_MAX_JOIN_TEXT_BYTES || out.len() != cand.uncomp_size {
        return Err("Join script size inside zip did not match its header.".into());
    }
    let mut crc = flate2::Crc::new();
    crc.update(&out);
    if crc.sum() != cand.crc32 {
        return Err("Join script inside zip failed CRC-32 integrity verification.".into());
    }
    String::from_utf8(out).map_err(|_| "Join script inside zip is not valid UTF-8 text.".into())
}

/// Parses raw bytes from a Colony Join `.command`/`.sh`/`.txt` file or a `.zip` containing one.
pub fn parse_join_bytes(raw: &[u8]) -> Result<ColonyJoinImport, String> {
    if raw.is_empty() {
        return Err("The Join file is empty.".into());
    }
    if raw.len() > COLONY_MAX_JOIN_ARCHIVE_BYTES {
        return Err("Join file exceeds the 256 KiB safety limit.".into());
    }
    if raw.starts_with(b"PK\x03\x04") || raw.starts_with(b"PK\x05\x06") {
        let text = extract_join_command_from_zip(raw)?;
        return parse_join_command(&text);
    }
    if raw.len() > COLONY_MAX_JOIN_TEXT_BYTES {
        return Err("Join text file exceeds the 64 KiB safety limit.".into());
    }
    let text = std::str::from_utf8(raw).map_err(|_| {
        "Join file must be UTF-8 text (.command/.sh/.txt) or a .zip archive.".to_owned()
    })?;
    parse_join_command(text)
}

/// Pure-data parser for Antseed `.command` join files or pasted CLI flags.
/// Resolves static literal variable assignments (`POOL='...'`) purely as data; never executes
/// shell code, never reads host environment variables, and rejects command substitution syntax.
pub fn parse_join_command(raw_text: &str) -> Result<ColonyJoinImport, String> {
    let joined = raw_text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut static_vars: HashMap<String, String> = HashMap::new();
    let mut tokens = Vec::new();
    for raw_line in joined.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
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
    let mut res = ColonyJoinImport::default();
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        let (flag, inline_val) = match tok.split_once('=') {
            Some((f, v)) => (f, Some(v.to_owned())),
            None => (tok.as_str(), None),
        };
        let take_val = |idx: &mut usize| -> Option<String> {
            let raw = if let Some(v) = inline_val.clone() {
                Some(v)
            } else if *idx + 1 < tokens.len() {
                *idx += 1;
                Some(tokens[*idx].clone())
            } else {
                None
            };
            raw.map(|v| expand_static_shell_vars(&v, &static_vars))
        };
        match flag {
            "--pool" => {
                if let Some(v) = take_val(&mut idx) {
                    res.pool = Some(v);
                }
            }
            "--rpc" => {
                if let Some(v) = take_val(&mut idx) {
                    res.rpc_url = Some(v);
                }
            }
            "--channels" => {
                if let Some(v) = take_val(&mut idx) {
                    res.channels_override = Some(v);
                }
            }
            "--service" => {
                if let Some(v) = take_val(&mut idx) {
                    res.service = Some(v);
                }
            }
            "--services" => {
                if let Some(v) = take_val(&mut idx)
                    && let Some(first) = v.split(',').next()
                {
                    let svc = first.split_once('=').map_or(first, |(s, _)| s);
                    res.service = Some(svc.to_owned());
                }
            }
            "--model" => {
                if let Some(v) = take_val(&mut idx) {
                    res.pin = Some(v);
                }
            }
            "--models" => {
                if let Some(v) = take_val(&mut idx)
                    && let Some(first) = v.split(',').next()
                    && let Some((svc, pin)) = first.split_once('=')
                {
                    if res.service.is_none() {
                        res.service = Some(svc.to_owned());
                    }
                    res.pin = Some(pin.to_owned());
                }
            }
            "--chain-id" => {
                if let Some(v) = take_val(&mut idx) {
                    let low = v.to_ascii_lowercase();
                    if low.contains("sepolia") || low == "84532" {
                        res.chain = Some(ColonyChain::BaseSepolia);
                    } else if low.contains("base") || low == "8453" {
                        res.chain = Some(ColonyChain::BaseMainnet);
                    }
                }
            }
            "--free-per-hour" => {
                if let Some(v) = take_val(&mut idx)
                    && let Ok(n) = v.parse::<u32>()
                    && n <= 10_000
                {
                    res.free_per_hour = Some(n);
                }
            }
            "--no-serve-free" => {
                res.free_per_hour = Some(0);
            }
            _ => {
                let expanded = expand_static_shell_vars(tok, &static_vars);
                if res.pool.is_none()
                    && (expanded.starts_with("wss://")
                        || expanded.starts_with("ws://127.0.0.1")
                        || expanded.starts_with("ws://localhost"))
                {
                    res.pool = Some(expanded);
                }
            }
        }
        idx += 1;
    }

    if res.pool.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Some(v) = static_vars.get("POOL")
        && !v.trim().is_empty()
    {
        res.pool = Some(v.clone());
    }
    if res.rpc_url.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Some(v) = static_vars.get("RPC")
        && !v.trim().is_empty()
    {
        res.rpc_url = Some(v.clone());
    }
    if res
        .channels_override
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        && let Some(v) = static_vars.get("CHANNELS")
        && !v.trim().is_empty()
    {
        res.channels_override = Some(v.clone());
    }
    if res.service.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Some(v) = static_vars.get("SERVICE")
        && !v.trim().is_empty()
    {
        res.service = Some(v.clone());
    }
    if res.pin.as_deref().is_none_or(|s| s.trim().is_empty())
        && let Some(v) = static_vars.get("MODEL")
        && !v.trim().is_empty()
    {
        res.pin = Some(v.clone());
    }

    for val in [
        res.pool.as_deref(),
        res.rpc_url.as_deref(),
        res.channels_override.as_deref(),
        res.service.as_deref(),
        res.pin.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if contains_unsafe_shell_syntax(val) {
            return Err("Rejected unsupported shell expansion syntax inside Join config.".into());
        }
    }

    let pool_raw = res
        .pool
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "No wss:// pool address found in Join config.".to_owned())?
        .to_owned();

    let mut probe = ColonyPlan {
        pool: pool_raw.clone(),
        ..Default::default()
    };
    if let Some(err) = probe.pool_problem() {
        return Err(err);
    }
    res.pool = Some(pool_raw);

    if let Some(rpc) = res
        .rpc_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        probe.custom_rpc = rpc.clone();
        if let Some(err) = probe.rpc_problem() {
            return Err(err);
        }
        if res.chain.is_none() && rpc.to_ascii_lowercase().contains("sepolia") {
            res.chain = Some(ColonyChain::BaseSepolia);
        }
        res.rpc_url = Some(rpc);
    } else {
        res.rpc_url = None;
    }
    if let Some(ch) = res
        .channels_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        probe.channels_override = ch.clone();
        if let Some(err) = probe.channels_problem() {
            return Err(err);
        }
        if res.chain.is_none() && ch.eq_ignore_ascii_case(BASE_SEPOLIA_CHANNELS) {
            res.chain = Some(ColonyChain::BaseSepolia);
        }
        res.channels_override = Some(ch);
    } else {
        res.channels_override = None;
    }
    if let Some(svc) = res
        .service
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        probe.service = svc.clone();
        if let Some(err) = probe.service_problem() {
            return Err(err);
        }
        res.service = Some(svc);
    } else {
        res.service = None;
    }
    if let Some(pin) = res
        .pin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        let clean = pin
            .split_once('#')
            .map_or(pin.as_str(), |(p, _)| p)
            .to_owned();
        probe.pin = clean.clone();
        if let Some(err) = probe.pin_problem() {
            return Err(err);
        }
        res.pin = Some(clean);
    } else {
        res.pin = None;
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// Cross-Platform Sealed Colony Worker Identity Keys
// ---------------------------------------------------------------------------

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

impl ColonyWorkerKeys {
    /// Loads existing worker keys from `<data_dir>/antseed/colony-worker.sealed` via `SecretStore`,
    /// or creates and seals a new identity once. Never overwrites corrupt/unreadable key files.
    pub fn load_or_create(data_dir: &Path) -> Result<Self, ColonyE2eError> {
        let dir = data_dir.join("antseed");
        let path = dir.join("colony-worker.sealed");
        if std::fs::symlink_metadata(&dir).is_ok() {
            reject_symlink_path(&dir)
                .map_err(|e| ColonyE2eError::KeyError(format!("symlink antseed dir: {e}")))?;
        }
        if std::fs::symlink_metadata(&path).is_ok() {
            reject_symlink_path(&path)
                .map_err(|e| ColonyE2eError::KeyError(format!("symlink worker key file: {e}")))?;
        }
        let store = SecretStore::new(data_dir);
        if let Some(blob) = store
            .load_sealed_json::<SealedWorkerKeyBlob>(&path, WORKER_KEYS_ENTROPY)
            .map_err(|e| {
                ColonyE2eError::KeyError(format!(
                    "Stored Colony worker key is locked or unreadable (left intact): {e}"
                ))
            })?
        {
            return Self::from_blob(blob);
        }

        let eth = colony_crypto::generate_worker_key();
        let enc_scalar = p256_ecdh::generate_scalar();
        let rng = SystemRandom::new();
        let att_doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| ColonyE2eError::KeyError("P-256 attestation keygen failed".into()))?;
        let blob = SealedWorkerKeyBlob {
            schema_version: 1,
            eth_private_key_hex: eth.private_key_hex,
            enc_private_key_hex: hex::encode(*enc_scalar),
            att_pkcs8_b64: BASE64.encode(att_doc.as_ref()),
        };
        store
            .save_sealed_json(&path, &blob, WORKER_KEYS_ENTROPY)
            .map_err(|e| {
                ColonyE2eError::KeyError(format!("Could not seal Colony worker key: {e}"))
            })?;
        Self::from_blob(blob)
    }

    fn from_blob(blob: SealedWorkerKeyBlob) -> Result<Self, ColonyE2eError> {
        let eth_priv = Zeroizing::new(blob.eth_private_key_hex);
        let address = colony_crypto::address_from_private_key(&eth_priv)
            .map_err(|e| ColonyE2eError::KeyError(format!("corrupt eth worker key: {e}")))?;
        let enc_raw =
            Zeroizing::new(hex::decode(blob.enc_private_key_hex.trim()).map_err(|_| {
                ColonyE2eError::KeyError("corrupt P-256 encryption key hex".into())
            })?);
        if enc_raw.len() != 32 {
            return Err(ColonyE2eError::KeyError(
                "corrupt P-256 encryption key length".into(),
            ));
        }
        let mut scalar = Zeroizing::new([0u8; 32]);
        scalar.copy_from_slice(&enc_raw);
        let enc_public_x963 = p256_ecdh::public_key_x963(&scalar)
            .ok_or_else(|| ColonyE2eError::KeyError("invalid P-256 encryption scalar".into()))?;
        let att_pkcs8 = Zeroizing::new(
            BASE64
                .decode(blob.att_pkcs8_b64.trim())
                .map_err(|_| ColonyE2eError::KeyError("corrupt P-256 attestation key".into()))?,
        );
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &att_pkcs8, &rng)
            .map_err(|_| ColonyE2eError::KeyError("invalid P-256 attestation PKCS#8".into()))?;
        let att_public_x963 = kp.public_key().as_ref().to_vec();
        Ok(Self {
            eth_private_key_hex: eth_priv,
            address,
            enc_scalar: scalar,
            enc_public_x963,
            att_pkcs8,
            att_public_x963,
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

// ---------------------------------------------------------------------------
// Antseed Colony E2EE v3 Messages, Envelope Inspection, Decryption & Sealing
// ---------------------------------------------------------------------------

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
    let enc_hex = keys.encryption_key_hex();
    let msg = format!(
        "antseed-worker-attestation/v1\n\
         worker:{}\n\
         key:{}\n\
         team:\n\
         signing-id:sh.regents.cloak\n\
         cdhash:\n\
         sip:0\n\
         hardened-runtime:0\n\
         debugger-denied:0\n\
         key-app-bound:0\n\
         os:{os_label}\n\
         serial:\n\
         udid:\n\
         issued:{issued_unix}\n\
         nonce:{nonce}",
        keys.address.to_ascii_lowercase(),
        enc_hex.to_ascii_lowercase()
    );
    let sig_der = keys.sign_attestation_der(msg.as_bytes())?;
    Ok(json!({
        "v": 1,
        "teamId": Value::Null,
        "signingId": "sh.regents.cloak",
        "cdhash": Value::Null,
        "sip": false,
        "hardenedRuntime": false,
        "debuggerDenied": false,
        "keyAppBound": false,
        "os": os_label,
        "serial": Value::Null,
        "udid": Value::Null,
        "models": {},
        "issued": issued_unix,
        "nonce": nonce,
        "signature": BASE64.encode(sig_der),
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
        let amount = obj.get("cumulativeAmount")?.as_str()?;
        let meta = obj.get("metadata")?.as_str()?;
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
    let ct_b64 = envelope
        .get("ct")
        .and_then(Value::as_str)
        .ok_or(ColonyE2eError::Malformed)?;
    let ct = BASE64
        .decode(ct_b64)
        .map_err(|_| ColonyE2eError::Malformed)?;
    if ct.len() < GCM_TAG_BYTES {
        return Err(ColonyE2eError::Malformed);
    }

    let mut recipients = Vec::with_capacity(entries.len());
    let mut seen = HashSet::new();
    let mut mine: Option<([u8; 65], Vec<u8>)> = None;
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
            let epk_b64 = obj
                .get("epk")
                .and_then(Value::as_str)
                .ok_or(ColonyE2eError::Malformed)?;
            let epk_bytes = BASE64
                .decode(epk_b64)
                .map_err(|_| ColonyE2eError::Malformed)?;
            if epk_bytes.len() != 65 || p256_ecdh::validate_x963_point(&epk_bytes).is_none() {
                return Err(ColonyE2eError::Malformed);
            }
            let mut epk_arr = [0u8; 65];
            epk_arr.copy_from_slice(&epk_bytes);
            let wk_b64 = obj
                .get("wk")
                .and_then(Value::as_str)
                .ok_or(ColonyE2eError::Malformed)?;
            let wk = BASE64
                .decode(wk_b64)
                .map_err(|_| ColonyE2eError::Malformed)?;
            if wk.len() != 32 + GCM_TAG_BYTES {
                return Err(ColonyE2eError::Malformed);
            }
            mine = Some((epk_arr, wk));
        }
    }
    let (epk_x963, wrapped_key) = mine.ok_or(ColonyE2eError::WrongWorker)?;

    let mut buyer = None;
    let mut channel = None;
    let mut expires = None;
    let mut binding_hex = None;
    if let (Some(claimed_buyer), Some(ch), Some(exp), Some(sig)) = (
        envelope.get("buyer").and_then(Value::as_str),
        envelope.get("channel").and_then(Value::as_str),
        envelope.get("exp").and_then(Value::as_u64),
        envelope.get("sig").and_then(Value::as_str),
    ) {
        let verified =
            colony_crypto::verify_buyer_binding(&recipients, ch, exp, &ct, sig, claimed_buyer);
        if verified.valid {
            buyer = Some(claimed_buyer.to_owned());
            channel = Some(ch.to_owned());
            expires = Some(exp);
            binding_hex = verified.binding_hex;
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
    let info_slices = [info];
    let okm = prk
        .expand(&info_slices, ExactLen(len))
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

fn open_gcm(
    key_bytes: &[u8],
    seq: u64,
    aad: &[u8],
    combined: &[u8],
) -> Result<Vec<u8>, ColonyE2eError> {
    if combined.len() < GCM_TAG_BYTES {
        return Err(ColonyE2eError::Malformed);
    }
    let unbound =
        UnboundKey::new(&AES_256_GCM, key_bytes).map_err(|_| ColonyE2eError::Malformed)?;
    let key = LessSafeKey::new(unbound);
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
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| ColonyE2eError::Crypto("AES-GCM key init failed".into()))?;
    let key = LessSafeKey::new(unbound);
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
    let wrap_key = &derived[0..32];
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
        wrap_key,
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
        let info = format!("{COLONY_E2E_DOMAIN}|resp-key");
        let derived = Zeroizing::new(hkdf_sha256(base_key, &salt, info.as_bytes(), 32)?);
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

    pub fn seal_body(
        &self,
        plaintext: &[u8],
        status: u16,
        usage: Option<&Value>,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        let aad = Self::response_aad(status, 0, true);
        let ct = seal_gcm(&*self.key, 0, aad.as_bytes(), plaintext)?;
        let mut body = Map::new();
        body.insert(
            "antseed_e2e".into(),
            json!({
                "v": 3,
                "ct": BASE64.encode(ct),
                "salt": BASE64.encode(self.salt),
                "worker": self.worker,
            }),
        );
        if let Some(u) = usage {
            body.insert("usage".into(), u.clone());
        }
        serde_json::to_vec(&Value::Object(body))
            .map_err(|e| ColonyE2eError::Crypto(format!("serialize sealed body: {e}")))
    }

    pub fn seal_event(
        &mut self,
        event: &str,
        status: u16,
        usage: Option<&Value>,
    ) -> Result<Vec<u8>, ColonyE2eError> {
        let current = self.seq;
        self.seq = self.seq.saturating_add(1);
        let aad = Self::response_aad(status, current, false);
        let ct = seal_gcm(&*self.key, current, aad.as_bytes(), event.as_bytes())?;
        let mut env = Map::new();
        env.insert("v".into(), json!(3));
        env.insert("seq".into(), json!(current));
        env.insert("ct".into(), json!(BASE64.encode(ct)));
        if current == 0 {
            env.insert("salt".into(), json!(BASE64.encode(self.salt)));
            env.insert("worker".into(), json!(self.worker));
        }
        let mut record = Map::new();
        record.insert("antseed_e2e".into(), Value::Object(env));
        if let Some(u) = usage {
            record.insert("usage".into(), u.clone());
        }
        let json_bytes = serde_json::to_vec(&Value::Object(record))
            .map_err(|e| ColonyE2eError::Crypto(format!("serialize sealed event: {e}")))?;
        let mut out = Vec::with_capacity(8 + json_bytes.len());
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(b"\n\n");
        Ok(out)
    }

    pub fn finish(&mut self, status: u16) -> Result<Vec<u8>, ColonyE2eError> {
        let current = self.seq;
        self.seq = self.seq.saturating_add(1);
        let aad = Self::response_aad(status, current, true);
        let ct = seal_gcm(&*self.key, current, aad.as_bytes(), &[])?;
        let mut env = Map::new();
        env.insert("v".into(), json!(3));
        env.insert("seq".into(), json!(current));
        env.insert("end".into(), json!(true));
        env.insert("ct".into(), json!(BASE64.encode(ct)));
        if current == 0 {
            env.insert("salt".into(), json!(BASE64.encode(self.salt)));
            env.insert("worker".into(), json!(self.worker));
        }
        let json_bytes = serde_json::to_vec(&json!({ "antseed_e2e": Value::Object(env) }))
            .map_err(|e| ColonyE2eError::Crypto(format!("serialize finish frame: {e}")))?;
        let mut out = Vec::with_capacity(8 + json_bytes.len());
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(b"\n\n");
        Ok(out)
    }
}

pub fn chunk_response_frames(sealed: &[u8], id: &str) -> Vec<Value> {
    if sealed.is_empty() {
        return Vec::new();
    }
    sealed
        .chunks(COLONY_MAX_CHUNK_BYTES)
        .map(|piece| {
            json!({
                "t": "response-chunk",
                "id": id,
                "data": BASE64.encode(piece),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Pricing, Usage Counting, Request Admission Gate, and Paid-Before-Served Ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColonyServicePrice {
    pub input: f64,
    pub output: f64,
    pub cached_input: Option<f64>,
}

impl ColonyServicePrice {
    pub fn parse(val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let i = obj.get("inputUsdPerMillion")?.as_f64()?;
        let o = obj.get("outputUsdPerMillion")?.as_f64()?;
        if !i.is_finite() || !o.is_finite() || i < 0.0 || o < 0.0 {
            return None;
        }
        let c = match obj.get("cachedInputUsdPerMillion") {
            Some(v) if !v.is_null() => {
                let cv = v.as_f64()?;
                if !cv.is_finite() || cv < 0.0 {
                    return None;
                }
                Some(cv)
            }
            _ => None,
        };
        Some(Self {
            input: i,
            output: o,
            cached_input: c,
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
        let get_u64 = |k: &str| obj.get(k).and_then(Value::as_u64);
        let cached_details = obj
            .get("prompt_tokens_details")
            .and_then(|v| v.get("cached_tokens"))
            .and_then(Value::as_u64)
            .or_else(|| {
                obj.get("input_tokens_details")
                    .and_then(|v| v.get("cached_tokens"))
                    .and_then(Value::as_u64)
            });
        let cached = cached_details
            .or_else(|| get_u64("prompt_cache_hit_tokens"))
            .or_else(|| get_u64("cache_read_input_tokens"))
            .unwrap_or(0);
        let prompt = if let Some(p) = get_u64("prompt_tokens") {
            p
        } else if let Some(i) = get_u64("input_tokens") {
            if obj.get("input_tokens_details").is_some() {
                i
            } else {
                i.saturating_add(get_u64("cache_creation_input_tokens").unwrap_or(0))
                    .saturating_add(get_u64("cache_read_input_tokens").unwrap_or(0))
            }
        } else {
            0
        };
        let completion = get_u64("completion_tokens")
            .or_else(|| get_u64("output_tokens"))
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

pub struct ColonyRequestGate {
    active: HashSet<String>,
    check_times: Vec<u64>,
    free_times: Vec<u64>,
    served_bindings: HashMap<String, u64>,
}

impl Default for ColonyRequestGate {
    fn default() -> Self {
        Self::new()
    }
}

impl ColonyRequestGate {
    pub const MAX_CONCURRENCY: usize = 1;
    pub const CHECK_BODY_BYTES: usize = 8 * 1024;
    pub const CHECK_MAX_TOKENS: u32 = 16;
    pub const CHECKS_PER_HOUR: usize = 240;
    pub const MAX_REQUEST_LIFETIME_SECS: u64 = 660;

    pub fn new() -> Self {
        Self {
            active: HashSet::new(),
            check_times: Vec::new(),
            free_times: Vec::new(),
            served_bindings: HashMap::new(),
        }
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
        if req.pool_check {
            if req.buyer.is_some() {
                return Some(NonChannelAdmission::Refused(
                    "A pool check carries no buyer binding".into(),
                ));
            }
            if req.body_bytes > Self::CHECK_BODY_BYTES {
                return Some(NonChannelAdmission::Refused(
                    "Check request too large".into(),
                ));
            }
            self.check_times
                .retain(|t| req.now_unix.saturating_sub(*t) < 3600);
            if self.check_times.len() >= Self::CHECKS_PER_HOUR {
                return Some(NonChannelAdmission::Refused(
                    "Check rate limit exceeded".into(),
                ));
            }
            self.check_times.push(req.now_unix);
            return Some(NonChannelAdmission::Check {
                max_tokens: Self::CHECK_MAX_TOKENS,
            });
        }
        let (Some(_buyer), Some(ch)) = (req.buyer, req.channel) else {
            return Some(NonChannelAdmission::Refused(
                "Buyer requests must be signed by the buyer and bound to a payment channel".into(),
            ));
        };
        if ch.chars().all(|c| matches!(c, '0' | 'x' | 'X')) {
            let is_zero = req.price.is_some_and(|p| !p.is_chargeable());
            if !is_zero {
                return Some(NonChannelAdmission::Refused(
                    "The pool prices this model above zero: buyer requests must use a payment channel".into(),
                ));
            }
            if req.free_per_hour == 0 {
                return Some(NonChannelAdmission::Refused(
                    "Free requests are disabled in this worker's settings".into(),
                ));
            }
            self.free_times
                .retain(|t| req.now_unix.saturating_sub(*t) < 3600);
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
        self.free_times
            .retain(|t| now_unix.saturating_sub(*t) < 3600);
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
    file: Option<std::path::PathBuf>,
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

    pub fn open(file: Option<std::path::PathBuf>) -> Self {
        let snap = file
            .as_deref()
            .and_then(|p| {
                read_bounded_regular_file_if_present(p, MAX_LEDGER_FILE_BYTES, "colony-channels")
                    .ok()
                    .flatten()
            })
            .and_then(|b| serde_json::from_slice::<ChannelLedgerSnapshot>(&b).ok())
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
        match credited
            .checked_add(cumulative - settled)
            .and_then(|p| p.checked_add(held))
        {
            Some(cap) => attributed.min(cap),
            None => attributed,
        }
    }

    pub fn awaiting_delivery(&self, id: &str) -> bool {
        self.pending_deliveries.contains_key(id)
    }

    fn apply(credited: u64, acc: &mut ChannelAccount) {
        acc.credited = acc.credited.max(credited);
        acc.paid = acc.paid.max(acc.credited);
        while let Some(&first) = acc.owed.front() {
            let Some(settled) = acc.settled_cost.checked_add(first) else {
                break;
            };
            if settled > acc.paid {
                break;
            }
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
            .fold(0u64, |sum, &c| sum.saturating_add(c));
        let mut finalized = acc.settled_cost.saturating_sub(pending);
        while let Some(&first) = acc.provisional.front() {
            let Some(cov) = finalized.checked_add(first) else {
                break;
            };
            if cov > acc.credited {
                break;
            }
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
        if acc.closed {
            self.accounts.insert(key, acc);
            self.save();
            return Err("Channel is closed".into());
        }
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
        if acc.owed.len() + acc.running + 1 > Self::MAX_UNPAID_ANSWERS {
            let unpaid = acc.owed.len();
            self.accounts.insert(key, acc);
            self.save();
            return Err(format!(
                "Payment for earlier answers on this channel has not arrived ({unpaid} unpaid)"
            ));
        }
        let cutoff = now_unix.saturating_sub(Self::INTERRUPTED_WINDOW_SECS);
        acc.interrupted.retain(|&t| t > cutoff);
        if acc.interrupted.len() >= Self::MAX_INTERRUPTED_ANSWERS {
            let retry_in = acc.interrupted[0].saturating_sub(cutoff).max(1);
            let cnt = acc.interrupted.len();
            self.accounts.insert(key, acc);
            self.save();
            return Err(format!(
                "{cnt} answers on this channel were cut off recently; retry in {retry_in}s"
            ));
        }
        acc.running += 1;
        self.accounts.insert(key, acc);
        self.save();
        Ok(())
    }

    pub fn reconcile(&mut self, channel: &str, settled: u64, credited: u64, held: u64) {
        let key = channel.to_ascii_lowercase();
        let Some(acc) = self.accounts.get_mut(&key) else {
            return;
        };
        acc.credited = acc.credited.max(credited);
        let cur_credited = acc.credited;
        let short = acc.checkpoints.iter().any(|cp| {
            Self::redeemable(cp.attributed, cp.cumulative, settled, cur_credited, held)
                < cp.attributed
        });
        acc.checkpoints.retain(|cp| cp.cumulative >= settled);
        if short {
            let best = acc
                .checkpoints
                .iter()
                .map(|cp| {
                    Self::redeemable(cp.attributed, cp.cumulative, settled, cur_credited, held)
                })
                .fold(cur_credited, u64::max);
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
        Self::apply(cur_credited, acc);
        self.save();
    }

    pub fn mark_closed(&mut self, channel: &str) {
        let key = channel.to_ascii_lowercase();
        if let Some(acc) = self.accounts.get_mut(&key)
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
        let key = channel.to_ascii_lowercase();
        if let Some(acc) = self.accounts.get_mut(&key) {
            acc.running = acc.running.saturating_sub(1);
            if cost > 0 {
                acc.owed.push_back(cost);
            }
            self.save();
        }
    }

    pub fn interrupted(&mut self, channel: &str, now_unix: u64) {
        let key = channel.to_ascii_lowercase();
        if let Some(acc) = self.accounts.get_mut(&key) {
            acc.running = acc.running.saturating_sub(1);
            acc.interrupted.push(now_unix);
            if acc.interrupted.len() > Self::MAX_INTERRUPTED_ANSWERS {
                acc.interrupted.remove(0);
            }
            self.save();
        }
    }

    pub fn released(&mut self, channel: &str) {
        let key = channel.to_ascii_lowercase();
        if let Some(acc) = self.accounts.get_mut(&key) {
            acc.running = acc.running.saturating_sub(1);
        }
    }

    pub fn pending_owed_micro_usd(&self) -> u64 {
        self.accounts.values().fold(0u64, |sum, acc| {
            let owed: u64 = acc.owed.iter().copied().fold(0u64, u64::saturating_add);
            sum.saturating_add(owed)
        })
    }

    fn save(&self) {
        let Some(path) = &self.file else {
            return;
        };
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
