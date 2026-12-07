//! Standalone stateless `LeanSPHINCS` over Keccak-256, matching
//! `leanEthereum/leanVM` @ `56f4864cba0a9505c0faa607707daf831db704d0`
//! (`PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`, `PUB_KEY_SIZE = 32`, `VERIFY_PERMUTATIONS = 515`).
//!
//! Deliberately self-contained and zero-new-dependency (reuses `alloy::primitives::Keccak256`
//! already locked in `Cargo.lock`). Strictly stateless `lean_sphincs` only — no stateful
//! `lean_xmss` and no block aggregation prover.

use alloy::primitives::Keccak256;
use zeroize::Zeroize;

/// Maximum safe message count exponent (`2^30`) to maintain 127-bit SUF security in the ROM.
pub const LOG_LIFETIME: usize = 30;

/// Secret key (`SK.seed`) length in bytes.
pub const SECRET_KEY_LEN: usize = 32;
pub type SecretKey = [u8; SECRET_KEY_LEN];

/// Domain tag hashed before `SK.seed` so no other scheme derives from the same seed.
pub const SEED_TAG: &[u8] = b"leanSPHINCS";

/// Message digest length in bytes.
pub const MESSAGE_LEN: usize = 32;
pub type Message = [u8; MESSAGE_LEN];

/// `C_max`: maximum encoding counters searched per WOTS+C one-time signature.
const MAX_ENCODING_ATTEMPTS: u64 = 1 << 32;

/// Security parameter `n`: length in bytes of every internal hash value, `PK.seed`, and node.
pub const N: usize = 16;
pub type Digest = [u8; N];
pub type PkSeed = [u8; N];

/// Serialized width of a WOTS+C encoding counter.
pub const COUNTER_LEN: usize = 4;

// WOTS+C one-time signature parameters.
pub const W: usize = 2;
pub const CHAIN_LEN: usize = 1 << W;
pub const V: usize = 64;
pub const TARGET_SUM: usize = 128;

// Hypertree parameters (bottom layer first).
pub const LAYERS: usize = 3;
pub const LAYER_HEIGHTS: [usize; LAYERS] = [8, 8, 10];
pub const H: usize = LAYER_HEIGHTS[0] + LAYER_HEIGHTS[1] + LAYER_HEIGHTS[2];

// FORS few-time signature parameters.
pub const FORS_TREES: usize = 24;
pub const FORS_HEIGHT: usize = 10;

// FIPS 205 Algorithm 19 message digest split.
pub const MD_BYTES: usize = (FORS_TREES * FORS_HEIGHT).div_ceil(8);
pub const TREE_INDEX_BYTES: usize = (H - LAYER_HEIGHTS[0]).div_ceil(8);
pub const LEAF_INDEX_BYTES: usize = LAYER_HEIGHTS[0].div_ceil(8);
pub const DIGEST_BYTES: usize = MD_BYTES + TREE_INDEX_BYTES + LEAF_INDEX_BYTES;
pub const DIGEST_CALLS: usize = DIGEST_BYTES.div_ceil(32);

/// One FORS tree opening: leaf secret + Merkle authentication path.
pub const FORS_OPENING_SIZE: usize = N + FORS_HEIGHT * N;

/// Serialized bytes for one hypertree layer signature of tree height `height`.
pub const fn layer_sig_size(height: usize) -> usize {
    COUNTER_LEN + V * N + height * N
}

/// Public key size (`PK.seed || PK.root`).
pub const PUB_KEY_SIZE: usize = 2 * N;

/// Exact serialized `LeanSPHINCS` signature size (`7,740` bytes).
pub const SIG_SIZE: usize = N
    + FORS_TREES * FORS_OPENING_SIZE
    + layer_sig_size(LAYER_HEIGHTS[0])
    + layer_sig_size(LAYER_HEIGHTS[1])
    + layer_sig_size(LAYER_HEIGHTS[2]);

/// Keccak-256 sponge rate in bytes (`1600 - 2*256` bits).
const KECCAK_RATE: usize = 136;

const fn keccak_permutations(len: usize) -> usize {
    len / KECCAK_RATE + 1
}

/// FIPS 205 address length in bytes (8 big-endian 32-bit words).
pub const ADRS_LEN: usize = 32;
/// `PK.seed || ADRS` byte length.
pub const PREFIX_LEN: usize = N + ADRS_LEN;

/// Exact Keccak-f[1600] permutations required for one verification (`515`).
pub const VERIFY_PERMUTATIONS: usize = DIGEST_CALLS * keccak_permutations(3 * N + MESSAGE_LEN + 4)
    + FORS_TREES
        * (keccak_permutations(PREFIX_LEN + N)
            + FORS_HEIGHT * keccak_permutations(PREFIX_LEN + 2 * N))
    + keccak_permutations(PREFIX_LEN + FORS_TREES * N)
    + LAYERS * keccak_permutations(PREFIX_LEN + N + COUNTER_LEN)
    + LAYERS * (V * (CHAIN_LEN - 1) - TARGET_SUM + keccak_permutations(PREFIX_LEN + V * N))
    + H * keccak_permutations(PREFIX_LEN + 2 * N);

// Compile-time invariants matching upstream `leanEthereum/leanVM` @ `56f4864c`.
const _: () = assert!(W * V == 8 * N);
const _: () = assert!(TARGET_SUM < V * (CHAIN_LEN - 1));
const _: () = assert!(H == 26 && DIGEST_BYTES == 34 && DIGEST_CALLS == 2);
const _: () = assert!(PUB_KEY_SIZE == 32);
const _: () = assert!(SIG_SIZE == 7_740);
const _: () = assert!(VERIFY_PERMUTATIONS == 515);

// FIPS 205 §4.2 address types + WOTS+C encoding type.
const WOTS_HASH: u32 = 0;
const WOTS_PK: u32 = 1;
const TREE: u32 = 2;
const FORS_TREE: u32 = 3;
const FORS_ROOTS: u32 = 4;
const WOTS_PRF: u32 = 5;
const FORS_PRF: u32 = 6;
const WOTS_ENC: u32 = 7;

const CONTEXT: &[u8] = SEED_TAG;
const FRAMED_LEN: usize = 2 + CONTEXT.len() + MESSAGE_LEN;

// MARK: - Keccak-256 Streaming Helper & FIPS 205 Address

#[inline]
fn truncate_n(output: [u8; 32]) -> Digest {
    output[..N].try_into().expect("N <= 32")
}

#[derive(Clone)]
struct StreamKeccak {
    inner: Keccak256,
}

impl StreamKeccak {
    #[inline]
    fn new() -> Self {
        Self {
            inner: Keccak256::new(),
        }
    }

    #[inline]
    fn update(&mut self, data: &[u8]) -> &mut Self {
        self.inner.update(data);
        self
    }

    #[inline]
    fn finalize(self) -> [u8; 32] {
        self.inner.finalize().0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Adrs([u8; ADRS_LEN]);

impl Adrs {
    #[inline]
    fn new(layer: u32, tree: u64) -> Self {
        let mut out = [0u8; ADRS_LEN];
        out[..4].copy_from_slice(&layer.to_be_bytes());
        out[8..16].copy_from_slice(&tree.to_be_bytes());
        Self(out)
    }

    #[inline]
    fn word(mut self, at: usize, value: u32) -> Self {
        self.0[at..at + 4].copy_from_slice(&value.to_be_bytes());
        self
    }

    #[inline]
    fn with_type(mut self, t: u32) -> Self {
        self.0[20..].fill(0);
        self.word(16, t)
    }

    #[inline]
    fn with_key_pair(self, i: u32) -> Self {
        self.word(20, i)
    }

    #[inline]
    fn with_chain(self, i: u32) -> Self {
        self.word(24, i)
    }

    #[inline]
    fn with_tree_height(self, z: u32) -> Self {
        self.word(24, z)
    }

    #[inline]
    fn with_hash(self, j: u32) -> Self {
        self.word(28, j)
    }

    #[inline]
    fn with_tree_index(self, j: u32) -> Self {
        self.word(28, j)
    }

    #[inline]
    fn as_bytes(&self) -> &[u8; ADRS_LEN] {
        &self.0
    }
}

#[inline]
fn prefixed_hasher(pk_seed: &PkSeed, adrs: &Adrs) -> StreamKeccak {
    let mut h = StreamKeccak::new();
    h.update(pk_seed).update(adrs.as_bytes());
    h
}

#[inline]
fn th(pk_seed: &PkSeed, adrs: &Adrs, m: &[u8]) -> Digest {
    let mut h = prefixed_hasher(pk_seed, adrs);
    h.update(m);
    truncate_n(h.finalize())
}

#[inline]
fn th_digests(pk_seed: &PkSeed, adrs: &Adrs, values: &[Digest]) -> Digest {
    th(pk_seed, adrs, values.as_flattened())
}

#[inline]
fn prf(pk_seed: &PkSeed, sk_seed: &SecretKey, adrs: &Adrs) -> Digest {
    th(pk_seed, adrs, sk_seed)
}

fn framed(m: &Message) -> [u8; FRAMED_LEN] {
    let mut out = [0u8; FRAMED_LEN];
    out[1] = CONTEXT.len() as u8;
    out[2..2 + CONTEXT.len()].copy_from_slice(CONTEXT);
    out[2 + CONTEXT.len()..].copy_from_slice(m);
    out
}

fn prf_msg(sk_prf: &[u8; 32], opt_rand: &[u8; N], m: &Message) -> Digest {
    let mut h = StreamKeccak::new();
    h.update(sk_prf).update(opt_rand).update(&framed(m));
    truncate_n(h.finalize())
}

fn h_msg(r: &Digest, pk_seed: &PkSeed, pk_root: &Digest, m: &Message) -> [u8; 32 * DIGEST_CALLS] {
    let mut z = StreamKeccak::new();
    z.update(r).update(pk_seed).update(pk_root).update(m);
    let mut out = [0u8; 32 * DIGEST_CALLS];
    for (i, chunk) in out.chunks_exact_mut(32).enumerate() {
        let mut h = z.clone();
        h.update(&(i as u32).to_be_bytes());
        chunk.copy_from_slice(&h.finalize());
    }
    out
}

fn path_fold(
    leaf: Digest,
    e: usize,
    path: &[Digest],
    node: impl Fn(usize, usize, &[Digest; 2]) -> Digest,
) -> Digest {
    path.iter()
        .enumerate()
        .fold(leaf, |current, (z, &sibling)| {
            let children = if (e >> z) & 1 == 0 {
                [current, sibling]
            } else {
                [sibling, current]
            };
            node(z + 1, (e >> z) >> 1, &children)
        })
}

fn merkle_levels(
    leaves: Vec<Digest>,
    height: usize,
    node: impl Fn(usize, usize, &[Digest; 2]) -> Digest,
) -> Vec<Vec<Digest>> {
    let mut levels = vec![leaves];
    for level in 1..=height {
        let (pairs, _) = levels[level - 1].as_chunks::<2>();
        let up = pairs
            .iter()
            .enumerate()
            .map(|(j, pair)| node(level, j, pair))
            .collect();
        levels.push(up);
    }
    levels
}

// MARK: - Key Expansion (Zeroized on Drop)

struct ExpandedKey {
    sk_seed: SecretKey,
    sk_prf: [u8; 32],
    pk_seed: PkSeed,
}

impl Drop for ExpandedKey {
    fn drop(&mut self) {
        self.sk_seed.zeroize();
        self.sk_prf.zeroize();
    }
}

impl ExpandedKey {
    fn new(sk_seed: &SecretKey) -> Self {
        let derive = |domain: u8| {
            let mut h = StreamKeccak::new();
            h.update(SEED_TAG).update(sk_seed).update(&[domain]);
            h.finalize()
        };
        Self {
            sk_seed: *sk_seed,
            sk_prf: derive(1),
            pk_seed: truncate_n(derive(0)),
        }
    }
}

// MARK: - WOTS+C One-Time Signature

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct OtsKey {
    layer: usize,
    tree: u64,
    leaf: u32,
}

impl OtsKey {
    fn of_index(layer: usize, idx: u64) -> Self {
        let height = LAYER_HEIGHTS[layer];
        let e = idx >> LAYER_HEIGHTS[..layer].iter().sum::<usize>();
        Self {
            layer,
            tree: e >> height,
            leaf: (e & ((1 << height) - 1)) as u32,
        }
    }

    fn tree_adrs(&self) -> Adrs {
        Adrs::new(self.layer as u32, self.tree)
    }

    fn adrs(&self, t: u32) -> Adrs {
        self.tree_adrs().with_type(t).with_key_pair(self.leaf)
    }
}

fn wots_secrets(sk: &ExpandedKey, key: &OtsKey) -> [Digest; V] {
    let adrs = key.adrs(WOTS_PRF);
    core::array::from_fn(|i| prf(&sk.pk_seed, &sk.sk_seed, &adrs.with_chain(i as u32)))
}

fn chain(
    pk_seed: &PkSeed,
    key: &OtsKey,
    i: usize,
    start: usize,
    steps: usize,
    value: Digest,
) -> Digest {
    debug_assert!(start + steps < CHAIN_LEN);
    let adrs = key.adrs(WOTS_HASH).with_chain(i as u32);
    (start..start + steps).fold(value, |current, from| {
        th(pk_seed, &adrs.with_hash(from as u32), &current)
    })
}

fn wots_leaf_hash(pk_seed: &PkSeed, key: &OtsKey, ends: &[Digest; V]) -> Digest {
    th_digests(pk_seed, &key.adrs(WOTS_PK), ends)
}

fn wots_encoder(pk_seed: &PkSeed, key: &OtsKey, message: &Digest) -> StreamKeccak {
    let mut h = prefixed_hasher(pk_seed, &key.adrs(WOTS_ENC));
    h.update(message);
    h
}

fn codeword(digest: &Digest) -> Option<[u8; V]> {
    let d = u128::from_be_bytes(*digest);
    let x: [u8; V] =
        core::array::from_fn(|i| ((d >> (W * (V - 1 - i))) & (CHAIN_LEN as u128 - 1)) as u8);
    (x.iter().map(|&chunk| chunk as usize).sum::<usize>() == TARGET_SUM).then_some(x)
}

fn wots_encode(encoder: &StreamKeccak, c: u32) -> Option<[u8; V]> {
    let mut h = encoder.clone();
    h.update(&c.to_be_bytes());
    codeword(&truncate_n(h.finalize()))
}

fn wots_sign(sk: &ExpandedKey, key: &OtsKey, message: &Digest) -> Option<(u32, [Digest; V])> {
    let pk_seed = &sk.pk_seed;
    let enc = wots_encoder(pk_seed, key, message);
    let (c, x) = (0..MAX_ENCODING_ATTEMPTS)
        .find_map(|c| wots_encode(&enc, c as u32).map(|x| (c as u32, x)))?;
    let mut secrets = wots_secrets(sk, key);
    let signature = core::array::from_fn(|i| chain(pk_seed, key, i, 0, x[i] as usize, secrets[i]));
    for s in &mut secrets {
        s.zeroize();
    }
    Some((c, signature))
}

fn wots_leaf(
    pk_seed: &PkSeed,
    key: &OtsKey,
    message: &Digest,
    c: u32,
    signature: &[Digest; V],
) -> Option<([u8; V], Digest)> {
    let x = wots_encode(&wots_encoder(pk_seed, key, message), c)?;
    let ends = core::array::from_fn(|i| {
        let start = x[i] as usize;
        chain(pk_seed, key, i, start, CHAIN_LEN - 1 - start, signature[i])
    });
    Some((x, wots_leaf_hash(pk_seed, key, &ends)))
}

fn wots_public_leaf(sk: &ExpandedKey, key: &OtsKey) -> Digest {
    let mut secrets = wots_secrets(sk, key);
    let ends = core::array::from_fn(|i| chain(&sk.pk_seed, key, i, 0, CHAIN_LEN - 1, secrets[i]));
    for s in &mut secrets {
        s.zeroize();
    }
    wots_leaf_hash(&sk.pk_seed, key, &ends)
}

// MARK: - FORS Few-Time Signature

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForsTreeOpening {
    secret: Digest,
    path: [Digest; FORS_HEIGHT],
}

type ForsOpening = [ForsTreeOpening; FORS_TREES];

fn fors_adrs(idx: u64, t: u32) -> Adrs {
    OtsKey::of_index(0, idx).adrs(t)
}

fn fors_node_adrs(idx: u64, c: usize, z: usize, j: usize) -> Adrs {
    fors_adrs(idx, FORS_TREE)
        .with_tree_height(z as u32)
        .with_tree_index(((c << (FORS_HEIGHT - z)) + j) as u32)
}

fn fors_secret(sk: &ExpandedKey, idx: u64, c: usize, s: usize) -> Digest {
    let adrs = fors_adrs(idx, FORS_PRF).with_tree_index(((c << FORS_HEIGHT) + s) as u32);
    prf(&sk.pk_seed, &sk.sk_seed, &adrs)
}

fn fors_leaf(pk_seed: &PkSeed, idx: u64, c: usize, s: usize, secret: &Digest) -> Digest {
    th(pk_seed, &fors_node_adrs(idx, c, 0, s), secret)
}

fn fors_node(
    pk_seed: &PkSeed,
    idx: u64,
    c: usize,
    z: usize,
    j: usize,
    children: &[Digest; 2],
) -> Digest {
    th_digests(pk_seed, &fors_node_adrs(idx, c, z, j), children)
}

fn fors_key(pk_seed: &PkSeed, idx: u64, roots: &[Digest; FORS_TREES]) -> Digest {
    th_digests(pk_seed, &fors_adrs(idx, FORS_ROOTS), roots)
}

fn fors_open(sk: &ExpandedKey, idx: u64, leaves: &[usize; FORS_TREES]) -> (Digest, ForsOpening) {
    let pk_seed = &sk.pk_seed;
    let trees: Vec<_> = (0..FORS_TREES)
        .map(|c| {
            let mut secrets: Vec<Digest> = (0..1 << FORS_HEIGHT)
                .map(|s| fors_secret(sk, idx, c, s))
                .collect();
            let leaf_hashes = secrets
                .iter()
                .enumerate()
                .map(|(s, secret)| fors_leaf(pk_seed, idx, c, s, secret))
                .collect();
            let levels = merkle_levels(leaf_hashes, FORS_HEIGHT, |z, j, pair| {
                fors_node(pk_seed, idx, c, z, j, pair)
            });
            let s = leaves[c];
            let opening = ForsTreeOpening {
                secret: secrets[s],
                path: core::array::from_fn(|z| levels[z][(s >> z) ^ 1]),
            };
            for sec in &mut secrets {
                sec.zeroize();
            }
            (levels[FORS_HEIGHT][0], opening)
        })
        .collect();
    let roots = core::array::from_fn(|c| trees[c].0);
    (
        fors_key(pk_seed, idx, &roots),
        core::array::from_fn(|c| trees[c].1),
    )
}

fn fors_recover(
    pk_seed: &PkSeed,
    idx: u64,
    leaves: &[usize; FORS_TREES],
    opening: &ForsOpening,
) -> Digest {
    let roots = core::array::from_fn(|c| {
        let (s, tree) = (leaves[c], &opening[c]);
        let leaf = fors_leaf(pk_seed, idx, c, s, &tree.secret);
        path_fold(leaf, s, &tree.path, |z, j, pair| {
            fors_node(pk_seed, idx, c, z, j, pair)
        })
    });
    fors_key(pk_seed, idx, &roots)
}

// MARK: - Public API (`key_gen`, `sign`, `verify`)

/// A `LeanSPHINCS` public key (`PK.seed || PK.root`, 32 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LeanSphincsPublicKey {
    pk_seed: PkSeed,
    root: Digest,
}

impl LeanSphincsPublicKey {
    pub fn to_bytes(&self) -> [u8; PUB_KEY_SIZE] {
        let mut out = [0u8; PUB_KEY_SIZE];
        out[..N].copy_from_slice(&self.pk_seed);
        out[N..].copy_from_slice(&self.root);
        out
    }

    pub fn from_bytes(bytes: &[u8; PUB_KEY_SIZE]) -> Self {
        Self {
            pk_seed: bytes[..N].try_into().expect("N bytes"),
            root: bytes[N..].try_into().expect("N bytes"),
        }
    }

    pub fn pk_seed(&self) -> &PkSeed {
        &self.pk_seed
    }

    pub fn root(&self) -> &Digest {
        &self.root
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerSignature {
    counter: u32,
    wots: [Digest; V],
}

/// A `LeanSPHINCS` signature (`7,740` bytes serialized).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeanSphincsSignature {
    randomizer: Digest,
    fors: ForsOpening,
    layers: [LayerSignature; LAYERS],
    paths: [Digest; H],
}

fn path_range(layer: usize) -> core::ops::Range<usize> {
    let start = LAYER_HEIGHTS[..layer].iter().sum();
    start..start + LAYER_HEIGHTS[layer]
}

impl LeanSphincsSignature {
    fn path(&self, layer: usize) -> &[Digest] {
        &self.paths[path_range(layer)]
    }

    pub fn to_bytes(&self) -> [u8; SIG_SIZE] {
        let mut out = [0u8; SIG_SIZE];
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            out[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        put(&self.randomizer);
        for tree in &self.fors {
            put(&tree.secret);
            put(tree.path.as_flattened());
        }
        for (layer, signed) in self.layers.iter().enumerate() {
            put(&signed.counter.to_be_bytes());
            put(signed.wots.as_flattened());
            put(self.path(layer).as_flattened());
        }
        debug_assert_eq!(at, SIG_SIZE);
        out
    }

    pub fn from_bytes(bytes: &[u8; SIG_SIZE]) -> Self {
        let mut at = 0;
        let mut take = |len: usize| {
            at += len;
            &bytes[at - len..at]
        };
        let randomizer = take(N).try_into().expect("randomizer");
        let fors = core::array::from_fn(|_| ForsTreeOpening {
            secret: take(N).try_into().expect("fors secret"),
            path: core::array::from_fn(|_| take(N).try_into().expect("fors path")),
        });
        let mut paths = [[0u8; N]; H];
        let layers = core::array::from_fn(|layer| {
            let signed = LayerSignature {
                counter: u32::from_be_bytes(take(COUNTER_LEN).try_into().expect("counter")),
                wots: core::array::from_fn(|_| take(N).try_into().expect("wots digest")),
            };
            for node in &mut paths[path_range(layer)] {
                *node = take(N).try_into().expect("tree path node");
            }
            signed
        });
        debug_assert_eq!(at, SIG_SIZE);
        Self {
            randomizer,
            fors,
            layers,
            paths,
        }
    }
}

fn digest_fields(digest: &[u8; 32 * DIGEST_CALLS]) -> (u64, [usize; FORS_TREES]) {
    let bit = |p: usize| usize::from((digest[p / 8] >> (7 - p % 8)) & 1);
    let leaves = core::array::from_fn(|c| {
        (0..FORS_HEIGHT).fold(0, |v, j| (v << 1) | bit(FORS_HEIGHT * c + j))
    });
    let int = |bytes: &[u8], bits: usize| {
        bytes.iter().fold(0u64, |v, &b| (v << 8) | u64::from(b)) & ((1 << bits) - 1)
    };
    let tree = int(
        &digest[MD_BYTES..MD_BYTES + TREE_INDEX_BYTES],
        H - LAYER_HEIGHTS[0],
    );
    let leaf = int(
        &digest[MD_BYTES + TREE_INDEX_BYTES..DIGEST_BYTES],
        LAYER_HEIGHTS[0],
    );
    ((tree << LAYER_HEIGHTS[0]) | leaf, leaves)
}

fn message_digest(
    pk: &LeanSphincsPublicKey,
    r: &Digest,
    m: &Message,
) -> (u64, [usize; FORS_TREES]) {
    digest_fields(&h_msg(r, &pk.pk_seed, &pk.root, m))
}

fn tree_node(pk_seed: &PkSeed, key: &OtsKey, z: usize, j: usize, children: &[Digest; 2]) -> Digest {
    let adrs = key
        .tree_adrs()
        .with_type(TREE)
        .with_tree_height(z as u32)
        .with_tree_index(j as u32);
    th_digests(pk_seed, &adrs, children)
}

fn tree_levels(sk: &ExpandedKey, key: &OtsKey) -> Vec<Vec<Digest>> {
    let height = LAYER_HEIGHTS[key.layer];
    let leaves = (0..1 << height)
        .map(|leaf| wots_public_leaf(sk, &OtsKey { leaf, ..*key }))
        .collect();
    merkle_levels(leaves, height, |z, j, pair| {
        tree_node(&sk.pk_seed, key, z, j, pair)
    })
}

fn keygen_with_top(sk: &ExpandedKey) -> (LeanSphincsPublicKey, Vec<Vec<Digest>>) {
    let top = tree_levels(sk, &OtsKey::of_index(LAYERS - 1, 0));
    let pk = LeanSphincsPublicKey {
        pk_seed: sk.pk_seed,
        root: top[LAYER_HEIGHTS[LAYERS - 1]][0],
    };
    (pk, top)
}

/// Computes the 32-byte `LeanSPHINCS` public key (`PK.seed || PK.root`) from `SK.seed`.
pub fn key_gen(secret_key: &SecretKey) -> LeanSphincsPublicKey {
    let sk = ExpandedKey::new(secret_key);
    keygen_with_top(&sk).0
}

/// Deterministic, stateless `LeanSPHINCS` signing (`opt_rand = PK.seed`).
pub fn sign(secret_key: &SecretKey, message: &Message) -> LeanSphincsSignature {
    let sk = ExpandedKey::new(secret_key);
    let (pk, mut top) = keygen_with_top(&sk);
    let r = prf_msg(&sk.sk_prf, &sk.pk_seed, message);
    let (idx, leaves) = message_digest(&pk, &r, message);
    let (mut signed, fors) = fors_open(&sk, idx, &leaves);
    let mut layers = [LayerSignature {
        counter: 0,
        wots: [[0u8; N]; V],
    }; LAYERS];
    let mut paths = [[0u8; N]; H];
    for (layer, signature) in layers.iter_mut().enumerate() {
        let key = OtsKey::of_index(layer, idx);
        let (counter, wots) = wots_sign(&sk, &key, &signed)
            .expect("admissible WOTS+C codeword within C_max counters");
        *signature = LayerSignature { counter, wots };
        let levels = if layer == LAYERS - 1 {
            core::mem::take(&mut top)
        } else {
            tree_levels(&sk, &key)
        };
        for (z, node) in paths[path_range(layer)].iter_mut().enumerate() {
            *node = levels[z][(key.leaf as usize >> z) ^ 1];
        }
        signed = levels[LAYER_HEIGHTS[layer]][0];
    }
    LeanSphincsSignature {
        randomizer: r,
        fors,
        layers,
        paths,
    }
}

/// Verifies a `LeanSPHINCS` signature against `pk` and 32-byte `message`.
pub fn verify(
    pk: &LeanSphincsPublicKey,
    message: &Message,
    signature: &LeanSphincsSignature,
) -> bool {
    let pk_seed = &pk.pk_seed;
    let (idx, leaves) = message_digest(pk, &signature.randomizer, message);
    let mut signed = fors_recover(pk_seed, idx, &leaves, &signature.fors);
    for (layer, layer_sig) in signature.layers.iter().enumerate() {
        let key = OtsKey::of_index(layer, idx);
        let Some((_, leaf)) = wots_leaf(pk_seed, &key, &signed, layer_sig.counter, &layer_sig.wots)
        else {
            return false;
        };
        signed = path_fold(leaf, key.leaf as usize, signature.path(layer), |z, j, p| {
            tree_node(pk_seed, &key, z, j, p)
        });
    }
    signed == pk.root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_layout_matches_fips205_and_leanvm() {
        let adrs = Adrs::new(2, 0x0102_0304_0506)
            .with_type(FORS_TREE)
            .with_key_pair(0x0708_090a)
            .with_tree_height(0x0b0c_0d0e)
            .with_tree_index(0x0f10_1112);
        let expected: Vec<u8> = [
            [0u8, 0, 0, 2],
            [0, 0, 0, 0],
            [0, 0, 1, 2],
            [3, 4, 5, 6],
            [0, 0, 0, 3],
            [7, 8, 9, 10],
            [11, 12, 13, 14],
            [15, 16, 17, 18],
        ]
        .concat();
        assert_eq!(adrs.as_bytes()[..], expected[..]);
        assert_eq!(adrs.with_type(WOTS_PK).as_bytes()[20..], [0u8; 12]);
    }
}
