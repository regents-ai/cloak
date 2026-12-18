//! Recovery phrases, RAILGUN keys, shareable viewing keys and the wallet's identity.

use std::sync::Arc;

use alloy::{
    primitives::U256,
    signers::local::{
        MnemonicBuilder, PrivateKeySigner,
        coins_bip39::{English, Entropy, Mnemonic},
    },
};
use ark_bn254::Fr;
use ark_ff::{BigInteger, Field, PrimeField};
use hmac::{Hmac, KeyInit, Mac};
use kohaku_railgun::{
    account::{
        chain::ChainId,
        signer::{self, RailgunSigner, RailgunSignerError},
    },
    crypto::keys::{ByteKey, SpendingKey, SpendingPublicKey, SpendingSignature, ViewingKey},
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use zeroize::{Zeroize, Zeroizing};

/// Hardened path components of the RAILGUN spending key, `m/44'/1984'/0'/0'/0'`.
const SPENDING_PATH: [u32; 5] = [44, 1984, 0, 0, 0];
/// Hardened path components of the RAILGUN viewing key, `m/420'/1984'/0'/0'/0'`.
const VIEWING_PATH: [u32; 5] = [420, 1984, 0, 0, 0];

/// The keys of an open wallet.
pub struct Keys {
    /// Signs private transactions, or refuses to for a viewing-key wallet.
    pub railgun: Arc<dyn RailgunSigner>,
    /// The public account, absent for a viewing-key wallet.
    pub public: Option<PrivateKeySigner>,
    /// Dedicated domain-separated 32-byte root for monotonic single-use ephemeral
    /// Private AI funding HD addresses (`m/44'/60'/1984'/1'/<index>`), zeroized on drop.
    pub ephemeral_root: Option<Zeroizing<[u8; 32]>>,
    /// Raw 64-byte BIP-39 PBKDF2-HMAC-SHA512 seed for hash-only ERC-8499 post-quantum key
    /// derivation (never passes through BIP-32 or elliptic-curve arithmetic), zeroized on drop.
    pub erc8499_bip39_seed: Option<Zeroizing<[u8; 64]>>,
    pub viewing: ViewingKey,
    pub wallet_id: String,
}

impl Keys {
    /// Derives a fresh, single-use secp256k1 signer along the isolated ephemeral path
    /// `m/44'/60'/1984'/1'/<index>`, strictly disjoint from the user's main EOA.
    pub fn derive_ephemeral_signer(&self, index: u32) -> Option<PrivateKeySigner> {
        let root = self.ephemeral_root.as_ref()?;
        let mut mac = Hmac::<Sha256>::new_from_slice(root.as_slice())
            .expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(b"cloak-ephemeral-ai-fund:m/44'/60'/1984'/1'/");
        mac.update(&index.to_be_bytes());
        let child = Zeroizing::new(mac.finalize().into_bytes());
        PrivateKeySigner::from_slice(&child).ok()
    }

    /// Derives deterministic, domain-separated ERC-5564 Scheme 1 secp256k1 stealth spending
    /// and viewing keys (zeroized on drop). Refuses view-only wallets.
    pub fn stealth_keys(&self) -> Result<crate::stealth::StealthKeySet, crate::protocol::Failure> {
        let root = self.ephemeral_root.as_ref().ok_or_else(|| {
            crate::protocol::Failure::new(
                crate::protocol::Code::ViewOnly,
                "Stealth key derivation requires a spending recovery phrase.",
                "stealth view_only",
            )
        })?;
        let spend_raw = crate::state::csw2::derive_hmac_domain_key(
            root,
            b"cloak-erc5564-scheme1:spending:v1",
        );
        let view_raw = crate::state::csw2::derive_hmac_domain_key(
            root,
            b"cloak-erc5564-scheme1:viewing:v1",
        );
        crate::stealth::StealthKeySet::from_raw_keys(spend_raw, view_raw)
    }

    /// Exports the canonical RAILGUN shareable viewing key (hex of a MessagePack map
    /// holding `vpriv` and packed `spub`) that round-trips cleanly with `from_viewing_key`.
    pub fn export_viewing_key(&self) -> Result<Zeroizing<String>, crate::protocol::Failure> {
        #[derive(Serialize)]
        struct Shared<'a> { vpriv: &'a str, spub: &'a str }
        let vpriv = Zeroizing::new(hex::encode(self.viewing.as_bytes()));
        let spub = hex::encode(pack_spending_public_key(&self.railgun.spending_public_key()));
        let bytes = Zeroizing::new(
            rmp_serde::to_vec_named(&Shared { vpriv: &vpriv, spub: &spub })
                .map_err(|_| crate::protocol::Failure::internal("export viewing key"))?,
        );
        Ok(Zeroizing::new(hex::encode(bytes.as_slice())))
    }
}

/// Why a secret was refused.
#[derive(Debug)]
pub struct InvalidSecret;

/// A new 12-word recovery phrase from the system's secure random source.
pub fn new_phrase() -> Result<Zeroizing<String>, rand::rngs::SysError> {
    let mut entropy = Zeroizing::new([0u8; 16]);
    SysRng.try_fill_bytes(entropy.as_mut())?;
    let mnemonic = Mnemonic::<English>::new_from_entropy(Entropy::from(*entropy));
    Ok(mnemonic.to_phrase())
}

fn bip39_seed(phrase: &str) -> Result<Zeroizing<[u8; 64]>, InvalidSecret> {
    let mnemonic = Mnemonic::<English>::new_from_phrase(phrase).map_err(|_| InvalidSecret)?;
    let raw = Zeroizing::new(mnemonic.to_seed(None).map_err(|_| InvalidSecret)?);
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&raw[..64]);
    Ok(out)
}

/// Keys for a wallet restored from its recovery phrase.
pub fn from_phrase(phrase: &str) -> Result<Keys, InvalidSecret> {
    let phrase = normalize(phrase)?;
    let erc8499_seed = bip39_seed(&phrase)?;
    let (spending, viewing) = railgun_keys_from_seed(erc8499_seed.as_ref());
    let public = MnemonicBuilder::<English>::default()
        .phrase(phrase.as_str()).build().map_err(|_| InvalidSecret)?;
    let mut eph_hash = Sha256::new();
    eph_hash.update(b"cloak-ephemeral-root-v1:");
    eph_hash.update(spending.as_bytes());
    eph_hash.update(viewing.as_bytes());
    let eph_digest = Zeroizing::new(eph_hash.finalize());
    let mut eph_root = Zeroizing::new([0u8; 32]);
    eph_root.copy_from_slice(&eph_digest);
    Ok(Keys {
        wallet_id: wallet_id(&viewing, &spending.public_key()),
        railgun: signer::PrivateKeySigner::new(spending, viewing, ChainId::All),
        public: Some(public), ephemeral_root: Some(eph_root),
        erc8499_bip39_seed: Some(erc8499_seed), viewing,
    })
}

/// Keys for a view-only wallet from a RAILGUN shareable viewing key: hex of a MessagePack map
/// holding `vpriv` (the viewing private key) and `spub` (the packed spending public key).
pub fn from_viewing_key(encoded: &str) -> Result<Keys, InvalidSecret> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Shared {
        vpriv: String,
        spub: String,
    }
    impl Drop for Shared {
        fn drop(&mut self) {
            self.vpriv.zeroize();
        }
    }

    let encoded = encoded
        .strip_prefix("0x")
        .or_else(|| encoded.strip_prefix("0X"))
        .unwrap_or(encoded);
    if encoded.len() > 1024 {
        return Err(InvalidSecret);
    }
    let bytes = Zeroizing::new(hex::decode(encoded).map_err(|_| InvalidSecret)?);
    // Serde would also read a struct from a MessagePack array; the export is always a map.
    if !matches!(bytes.first(), Some(0x82 | 0xde | 0xdf)) {
        return Err(InvalidSecret);
    }
    let mut decoder = rmp_serde::Deserializer::new(std::io::Cursor::new(bytes.as_slice()));
    let shared = Shared::deserialize(&mut decoder).map_err(|_| InvalidSecret)?;
    if decoder.position() != bytes.len() as u64 {
        return Err(InvalidSecret);
    }
    let viewing = ViewingKey::from_bytes(*hex32(&shared.vpriv)?);
    let spending_public = unpack_spending_public_key(*hex32(&shared.spub)?)?;
    Ok(Keys {
        wallet_id: wallet_id(&viewing, &spending_public),
        railgun: Arc::new(ViewOnly {
            viewing,
            spending_public,
        }),
        public: None,
        ephemeral_root: None,
        erc8499_bip39_seed: None,
        viewing,
    })
}

/// Lower-cases the words and joins them with single spaces; only 12-word English phrases.
fn normalize(phrase: &str) -> Result<Zeroizing<String>, InvalidSecret> {
    let mut normal = Zeroizing::new(String::with_capacity(phrase.len()));
    let mut words = 0;
    for word in phrase.split_whitespace() {
        if words > 0 {
            normal.push(' ');
        }
        normal.extend(word.chars().flat_map(char::to_lowercase));
        words += 1;
    }
    if words == 12 {
        Ok(normal)
    } else {
        Err(InvalidSecret)
    }
}

fn railgun_keys_from_seed(seed: &[u8]) -> (SpendingKey, ViewingKey) {
    (SpendingKey::from_bytes(*derive(seed, SPENDING_PATH)), ViewingKey::from_bytes(*derive(seed, VIEWING_PATH)))
}

/// The RAILGUN spending and viewing keys at index 0, derived as the official engine does.
pub fn railgun_keys(phrase: &str) -> Result<(SpendingKey, ViewingKey), InvalidSecret> {
    let seed = bip39_seed(phrase)?;
    Ok(railgun_keys_from_seed(seed.as_ref()))
}

/// RAILGUN's BIP-32 variant: the master node is HMAC-SHA512 keyed with `babyjubjub seed`, and
/// every child is hardened.
fn derive(seed: &[u8], path: [u32; 5]) -> Zeroizing<[u8; 32]> {
    let (mut key, mut chain_code) = split(hmac_sha512(b"babyjubjub seed", &[seed]));
    for index in path {
        (key, chain_code) = split(hmac_sha512(
            chain_code.as_ref(),
            &[&[0], key.as_ref(), &(index | 0x8000_0000).to_be_bytes()],
        ));
    }
    key
}

fn hmac_sha512(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 64]> {
    let mut mac = Hmac::<Sha512>::new_from_slice(key).expect("HMAC takes keys of any length");
    for part in parts {
        mac.update(part);
    }
    let mut digest = mac.finalize().into_bytes();
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&digest);
    digest[..].zeroize();
    out
}

fn split(node: Zeroizing<[u8; 64]>) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let mut key = Zeroizing::new([0u8; 32]);
    let mut chain_code = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&node[..32]);
    chain_code.copy_from_slice(&node[32..]);
    (key, chain_code)
}

fn hex32(text: &str) -> Result<Zeroizing<[u8; 32]>, InvalidSecret> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    hex::decode_to_slice(text, bytes.as_mut()).map_err(|_| InvalidSecret)?;
    Ok(bytes)
}

/// SHA-256 over the viewing public key, then the packed spending public key.
fn wallet_id(viewing: &ViewingKey, spending_public: &SpendingPublicKey) -> String {
    let mut hash = Sha256::new();
    hash.update(viewing.public_key().as_bytes());
    hash.update(pack_spending_public_key(spending_public));
    hex::encode(hash.finalize())
}

/// Circom's packed Baby Jubjub point: y little-endian, with the top bit set when x is in the
/// upper half of the field.
pub fn pack_spending_public_key(key: &SpendingPublicKey) -> [u8; 32] {
    let mut packed = key.y_u256().to_le_bytes::<32>();
    let x = Fr::from_be_bytes_mod_order(&key.x_u256().to_be_bytes::<32>());
    if x.into_bigint() > Fr::MODULUS_MINUS_ONE_DIV_TWO {
        packed[31] |= 0x80;
    }
    packed
}

// Adapted from railgun-rust/core/crypto/railgun.rs at f5b1821 (MIT).
fn unpack_spending_public_key(mut packed: [u8; 32]) -> Result<SpendingPublicKey, InvalidSecret> {
    let upper = packed[31] & 0x80 != 0;
    packed[31] &= 0x7f;
    let y = Fr::from_le_bytes_mod_order(&packed);
    if y.into_bigint().to_bytes_le() != packed {
        return Err(InvalidSecret);
    }
    let y2 = y.square();
    let denominator = (Fr::from(168_700u32) - Fr::from(168_696u32) * y2)
        .inverse()
        .ok_or(InvalidSecret)?;
    let mut x = ((Fr::ONE - y2) * denominator).sqrt().ok_or(InvalidSecret)?;
    if (x.into_bigint() > Fr::MODULUS_MINUS_ONE_DIV_TWO) != upper {
        x = -x;
    }
    Ok(SpendingPublicKey::new(be32(x), be32(y)))
}

fn be32(value: Fr) -> [u8; 32] {
    U256::from_le_slice(&value.into_bigint().to_bytes_le()).to_be_bytes::<32>()
}

/// A RAILGUN signer for a viewing-key wallet: it reads, and refuses to sign.
struct ViewOnly {
    viewing: ViewingKey,
    spending_public: SpendingPublicKey,
}

#[async_trait::async_trait]
impl RailgunSigner for ViewOnly {
    fn chain_id(&self) -> ChainId {
        ChainId::All
    }

    fn viewing_key(&self) -> ViewingKey {
        self.viewing
    }

    fn spending_public_key(&self) -> SpendingPublicKey {
        self.spending_public
    }

    async fn sign(&self, _inputs: U256) -> Result<SpendingSignature, RailgunSignerError> {
        Err(RailgunSignerError::new("a viewing-key wallet cannot sign"))
    }
}

#[cfg(test)]
mod tests {
    use kohaku_railgun::crypto::keys::HexKey;

    use super::*;

    const TEST_PHRASE: &str = "test test test test test test test test test test test junk";

    // Index 0 of railgun/core/tests/fixtures/engine-interoperability/vectors.json in Kohaku,
    // produced by @railgun-community/engine 9.6.0.
    #[test]
    fn derivation_matches_the_official_engine() {
        let (spending, viewing) = railgun_keys(TEST_PHRASE).unwrap();
        assert_eq!(
            spending.to_hex(),
            "b0958f8bc286ae0832fa83b01b719a225a07ce7b861ff311323f221667b3bd50"
        );
        assert_eq!(
            viewing.to_hex(),
            "9da4b4f0b5493a6ba3f7df0611c3e0842f7e2bb3d640f313b235f1b75c1d80b9"
        );
        let keys = from_phrase(TEST_PHRASE).unwrap();
        assert_eq!(
            keys.railgun.address().to_string(),
            "0zk1qyk9nn28x0u3rwn5pknglda68wrn7gw6anjw8gg94mcj6eq5u48tlrv7j6fe3z53lama02nutwtcqc979wnce0qwly4y7w4rls5cq040g7z8eagshxrw5ajy990"
        );
    }

    #[test]
    fn public_account_is_the_standard_ethereum_path() {
        let keys = from_phrase(TEST_PHRASE).unwrap();
        assert_eq!(
            keys.public.unwrap().address().to_checksum(None),
            "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266"
        );
    }
}
