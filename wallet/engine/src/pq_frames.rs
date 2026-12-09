//! Experimental Post-Quantum (`LeanSPHINCS`) Account Signer, Versioned `Frames`
//! (EIP-8141) Encoder, Capability Registry, and Native `CSW2` Transaction Journal.
//!
//! Strictly dev-gated (`-DCLOAK_SHIELDED_WALLET_DEV`, zero Production symbols/artifacts).
//! Layer 1 (Account Authorization & Tx Encoding) only; zero networking inside this module.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use alloy::{
    primitives::{Address, B256, U256, keccak256},
    signers::{SignerSync, local::PrivateKeySigner},
};
use cloak_lean_interop::{
    daisugi_rlp::{rlp_bytes, rlp_list, rlp_u64, rlp_u128, rlp_u256_be},
    spec_profile,
};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    lean_sphincs::{self, LeanSphincsPublicKey, LeanSphincsSignature, PUB_KEY_SIZE, SIG_SIZE},
    protocol::{Code, Failure},
    state::csw2,
};

// MARK: - Frozen Upstream Pins (Verified 2026-12-06)

pub const PINNED_LEAN_VM_COMMIT: &str = "56f4864cba0a9505c0faa607707daf831db704d0";
pub const PINNED_LEAN_VM_PROTOCOL_VERSION: u32 = 5;
pub const LEAN_SPHINCS_SECRET_KEY_LEN: usize = 32;
pub const LEAN_SPHINCS_PUBLIC_KEY_LEN: usize = 32;
pub const LEAN_SPHINCS_MESSAGE_LEN: usize = 32;
pub const LEAN_SPHINCS_SIGNATURE_LEN: usize = 7_740;
pub const LEAN_SPHINCS_LOG_LIFETIME: usize = 30;

pub const PINNED_EIP8141_COMMIT: &str = "7188434ff8a816c192663fb8b150ae344ad52fa3";
pub const EIP8141_FRAME_TX_TYPE: u8 = 0x06;
pub const EIP8141_ATOMIC_BATCH_FLAG: u8 = 0x04;
pub const EIP8141_PROOF_COMMIT_FLAG: u8 = 0x08;
pub const EIP8141_RESERVED_FLAG_MASK: u8 = 0xF0;

pub const DAISUGI_DEVNET_CHAIN_ID: u64 = 701_563_864;
pub const DAISUGI_RPC_URL: &str = "https://rpc.daisugi-devnet-0.ethpandaops.io";
pub const DAISUGI_GENESIS_HASH: &str =
    "0x3c3a46744395b7beae03e0f994ec80c46d1b8d7646aced7e7b0501dcded7765d";
pub const DAISUGI_ENTRY_POINT: &str = "0x00000000000000000000000000000000000e4337";
pub const EIP8141_EXPIRY_VERIFIER: &str = spec_profile::EIP8141_EXPIRY_VERIFIER;
pub const EIP8250_NONCE_MANAGER: &str = spec_profile::EIP8250_NONCE_MANAGER;
pub const DAISUGI_NATIVE_VERIFIER: &str = spec_profile::DAISUGI_NATIVE_LEAN_SPHINCS_VERIFIER;
pub const DAISUGI_NATIVE_FACTORY: &str = "0x605C0B9e96313679805deF28e5CBDf11Bc6d7579";
pub const DAISUGI_NATIVE_IMPLEMENTATION: &str = "0x80983a0815Bd01709E14515bD02C58DB48Af184D";

pub const DAISUGI_FACTORY_PREDICT_SELECTOR: [u8; 4] = [0xd3, 0xa3, 0x96, 0x86];
pub const DAISUGI_FACTORY_DEPLOY_SELECTOR: [u8; 4] = [0x18, 0x38, 0x15, 0xc8];
pub const DAISUGI_FACTORY_RUNTIME_CODE_SELECTOR: [u8; 4] = [0x82, 0x91, 0x33, 0xee];
pub const DAISUGI_VERIFIER_VERIFY_SELECTOR: [u8; 4] = [0xde, 0x12, 0xc6, 0x40];

pub const PQ_HONEST_SECURITY_LABEL: &str =
    "Experimental post-quantum account signing (disposable software-held devnet keys)";

// MARK: - Algorithm-Aware AccountSigner Trait & Identity Model (Stage B)

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeanSphincsParamProfile {
    KeccakN16W2V64T128H8810F24A10,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SignatureScheme {
    Secp256k1Ecdsa,
    LeanSphincs {
        protocol_version: u32,
        param_profile: LeanSphincsParamProfile,
    },
}

impl SignatureScheme {
    pub fn pinned_lean_sphincs() -> Self {
        Self::LeanSphincs {
            protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
            param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
        }
    }

    pub fn expected_signature_len(self) -> usize {
        match self {
            SignatureScheme::Secp256k1Ecdsa => 65,
            SignatureScheme::LeanSphincs { .. } => LEAN_SPHINCS_SIGNATURE_LEN,
        }
    }
}

/// Full 32-byte authorized `LeanSPHINCS` public key (`PK.seed || PK.root`),
/// kept strictly distinct from the 20-byte EVM routing [`Address`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PqPublicKey32(pub [u8; LEAN_SPHINCS_PUBLIC_KEY_LEN]);

impl PqPublicKey32 {
    pub fn to_hex(self) -> String {
        format!("0x{}", hex::encode(self.0))
    }

    pub fn fingerprint_sha256(self) -> String {
        hex::encode(Sha256::digest(self.0))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountIdentity {
    pub routing_address: String,
    pub authorized_pq_pubkey: Option<PqPublicKey32>,
    pub scheme: SignatureScheme,
}

/// Variable-length, algorithm-tagged signature (never assumes 65-byte ECDSA).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaggedSignature {
    pub scheme: SignatureScheme,
    pub public_key_bytes: Vec<u8>,
    pub signature_bytes: Vec<u8>,
}

pub trait AccountSigner: Send + Sync {
    fn identity(&self) -> AccountIdentity;
    fn scheme(&self) -> SignatureScheme;
    fn sign_digest(
        &self,
        digest: &[u8; 32],
        expected_scheme: &SignatureScheme,
    ) -> Result<TaggedSignature, Failure>;
    fn verify_digest(&self, digest: &[u8; 32], tagged: &TaggedSignature) -> Result<bool, Failure>;
}

pub struct EcdsaAccountSigner {
    signer: PrivateKeySigner,
}

impl EcdsaAccountSigner {
    pub fn new(signer: PrivateKeySigner) -> Self {
        Self { signer }
    }
}

impl AccountSigner for EcdsaAccountSigner {
    fn identity(&self) -> AccountIdentity {
        AccountIdentity {
            routing_address: self.signer.address().to_checksum(None),
            authorized_pq_pubkey: None,
            scheme: SignatureScheme::Secp256k1Ecdsa,
        }
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::Secp256k1Ecdsa
    }

    fn sign_digest(
        &self,
        digest: &[u8; 32],
        expected_scheme: &SignatureScheme,
    ) -> Result<TaggedSignature, Failure> {
        if *expected_scheme != SignatureScheme::Secp256k1Ecdsa {
            return Err(Failure::rejected(
                "Requested signature scheme does not match ECDSA signer.",
                "pq signer protocol_mismatch",
            ));
        }
        let sig = self
            .signer
            .sign_hash_sync(&B256::from_slice(digest))
            .map_err(|_| Failure::internal("ecdsa sign"))?;
        Ok(TaggedSignature {
            scheme: SignatureScheme::Secp256k1Ecdsa,
            public_key_bytes: self.signer.address().as_slice().to_vec(),
            signature_bytes: sig.as_bytes().to_vec(),
        })
    }

    fn verify_digest(&self, digest: &[u8; 32], tagged: &TaggedSignature) -> Result<bool, Failure> {
        if tagged.scheme != SignatureScheme::Secp256k1Ecdsa || tagged.signature_bytes.len() != 65 {
            return Err(Failure::rejected(
                "Invalid scheme or length for ECDSA signature verification.",
                "pq signer protocol_mismatch",
            ));
        }
        let sig = alloy::primitives::Signature::try_from(tagged.signature_bytes.as_slice())
            .map_err(|_| Failure::invalid_request("Malformed ECDSA signature.", "ecdsa verify"))?;
        let recovered = sig
            .recover_address_from_prehash(&B256::from_slice(digest))
            .map_err(|_| Failure::invalid_request("ECDSA recovery failed.", "ecdsa verify"))?;
        Ok(recovered == self.signer.address())
    }
}

fn create2_address(factory: Address, salt: B256, init_code_hash: B256) -> Address {
    let mut preimage = [0u8; 85];
    preimage[0] = 0xff;
    preimage[1..21].copy_from_slice(factory.as_slice());
    preimage[21..53].copy_from_slice(salt.as_slice());
    preimage[53..85].copy_from_slice(init_code_hash.as_slice());
    Address::from_slice(&keccak256(preimage).as_slice()[12..32])
}

/// Deterministic EIP-1014 `CREATE2` smart-account routing address with `salt = keccak256(pubkey)`.
pub fn compute_pq_create2_address(
    factory: Address,
    authorized_pq_pubkey: PqPublicKey32,
    init_code_hash: B256,
) -> Address {
    create2_address(factory, keccak256(authorized_pq_pubkey.0), init_code_hash)
}

/// Exact 77-byte (`0x4d`) EIP-1167 runtime clone bytecode deployed by live Daisugi `nativeFactory`.
pub fn daisugi_clone_runtime_code(
    implementation: Address,
    authorized_pq_pubkey: PqPublicKey32,
) -> [u8; 77] {
    const PREFIX: [u8; 10] = [0x36, 0x3d, 0x3d, 0x37, 0x3d, 0x3d, 0x3d, 0x36, 0x3d, 0x73];
    const SUFFIX: [u8; 15] = [
        0x5a, 0xf4, 0x3d, 0x82, 0x80, 0x3e, 0x90, 0x3d, 0x91, 0x60, 0x2b, 0x57, 0xfd, 0x5b, 0xf3,
    ];
    let mut out = [0u8; 77];
    out[0..10].copy_from_slice(&PREFIX);
    out[10..30].copy_from_slice(implementation.as_slice());
    out[30..45].copy_from_slice(&SUFFIX);
    out[45..77].copy_from_slice(&authorized_pq_pubkey.0);
    out
}

/// Exact 87-byte (`0x57`) `CREATE2` creation bytecode used by live Daisugi `nativeFactory`.
pub fn daisugi_clone_init_code(
    implementation: Address,
    authorized_pq_pubkey: PqPublicKey32,
) -> [u8; 87] {
    const DEPLOY_PREFIX: [u8; 10] = [0x3d, 0x60, 0x4d, 0x80, 0x60, 0x0a, 0x3d, 0x39, 0x81, 0xf3];
    let mut out = [0u8; 87];
    out[0..10].copy_from_slice(&DEPLOY_PREFIX);
    out[10..87].copy_from_slice(&daisugi_clone_runtime_code(implementation, authorized_pq_pubkey));
    out
}

/// Exact live Daisugi devnet `CREATE2` smart-account address matching `nativeFactory.0xd3a39686`.
pub fn compute_daisugi_create2_address(
    factory: Address,
    implementation: Address,
    authorized_pq_pubkey: PqPublicKey32,
    salt: B256,
) -> Address {
    create2_address(
        factory,
        salt,
        keccak256(daisugi_clone_init_code(implementation, authorized_pq_pubkey)),
    )
}

fn encode_factory_calldata(selector: [u8; 4], pubkey: PqPublicKey32, salt: B256) -> [u8; 68] {
    let mut out = [0u8; 68];
    out[0..4].copy_from_slice(&selector);
    out[4..36].copy_from_slice(&pubkey.0);
    out[36..68].copy_from_slice(salt.as_slice());
    out
}

pub fn encode_daisugi_predict_calldata(pubkey: PqPublicKey32, salt: B256) -> [u8; 68] {
    encode_factory_calldata(DAISUGI_FACTORY_PREDICT_SELECTOR, pubkey, salt)
}

pub fn encode_daisugi_deploy_calldata(pubkey: PqPublicKey32, salt: B256) -> [u8; 68] {
    encode_factory_calldata(DAISUGI_FACTORY_DEPLOY_SELECTOR, pubkey, salt)
}

/// Encodes `nativeVerifier.0xde12c640(bytes32 pubkey, bytes32 sigHash, bytes signature)`.
pub fn encode_daisugi_verify_calldata(
    pubkey: PqPublicKey32,
    sig_hash: &[u8; 32],
    signature: &[u8; LEAN_SPHINCS_SIGNATURE_LEN],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 32 * 4 + LEAN_SPHINCS_SIGNATURE_LEN);
    out.extend_from_slice(&DAISUGI_VERIFIER_VERIFY_SELECTOR);
    out.extend_from_slice(&pubkey.0);
    out.extend_from_slice(sig_hash);
    let mut word = [0u8; 32];
    word[31] = 0x60;
    out.extend_from_slice(&word);
    word = [0u8; 32];
    word[24..32].copy_from_slice(&(LEAN_SPHINCS_SIGNATURE_LEN as u64).to_be_bytes());
    out.extend_from_slice(&word);
    out.extend_from_slice(signature);
    out
}

/// Standalone verifier for an algorithm-tagged `LeanSPHINCS` signature (`PROTOCOL_VERSION = 5`).
pub fn verify_lean_sphincs_tagged(
    digest: &[u8; 32],
    tagged: &TaggedSignature,
) -> Result<bool, Failure> {
    if tagged.scheme != SignatureScheme::pinned_lean_sphincs() {
        return Err(Failure::rejected(
            "LeanSPHINCS signature scheme or PROTOCOL_VERSION does not match pinned leanVM build.",
            "pq signer protocol_mismatch",
        ));
    }
    if tagged.public_key_bytes.len() != PUB_KEY_SIZE || tagged.signature_bytes.len() != SIG_SIZE {
        return Err(Failure::rejected(
            "Malformed LeanSPHINCS public key or signature length (expected 32B pubkey and 7740B sig).",
            "pq signer invalid_length",
        ));
    }
    let pk_arr: [u8; PUB_KEY_SIZE] = tagged.public_key_bytes.as_slice().try_into().expect("32B pk");
    let sig_arr: [u8; SIG_SIZE] = tagged.signature_bytes.as_slice().try_into().expect("7740B sig");
    Ok(lean_sphincs::verify(
        &LeanSphincsPublicKey::from_bytes(&pk_arr),
        digest,
        &LeanSphincsSignature::from_bytes(&sig_arr),
    ))
}

pub struct LeanSphincsAccountSigner {
    sk_seed: Zeroizing<[u8; LEAN_SPHINCS_SECRET_KEY_LEN]>,
    public_key: PqPublicKey32,
    routing_address: Address,
    scheme: SignatureScheme,
}

impl LeanSphincsAccountSigner {
    fn from_seed_with_address(
        sk_seed: [u8; LEAN_SPHINCS_SECRET_KEY_LEN],
        derive_address: impl FnOnce(PqPublicKey32) -> Address,
    ) -> Self {
        let public_key = PqPublicKey32(lean_sphincs::key_gen(&sk_seed).to_bytes());
        Self {
            sk_seed: Zeroizing::new(sk_seed),
            public_key,
            routing_address: derive_address(public_key),
            scheme: SignatureScheme::pinned_lean_sphincs(),
        }
    }

    pub fn from_seed(
        sk_seed: [u8; LEAN_SPHINCS_SECRET_KEY_LEN],
        factory: Address,
        init_code_hash: B256,
    ) -> Self {
        Self::from_seed_with_address(sk_seed, |pk| {
            compute_pq_create2_address(factory, pk, init_code_hash)
        })
    }

    pub fn from_seed_daisugi(sk_seed: [u8; LEAN_SPHINCS_SECRET_KEY_LEN], salt: B256) -> Self {
        let factory: Address = DAISUGI_NATIVE_FACTORY.parse().expect("daisugi factory");
        let implementation: Address = DAISUGI_NATIVE_IMPLEMENTATION
            .parse()
            .expect("daisugi implementation");
        Self::from_seed_with_address(sk_seed, |pk| {
            compute_daisugi_create2_address(factory, implementation, pk, salt)
        })
    }

    pub fn from_sealed_record(record: &SealedLeanSphincsRecord) -> Result<Self, Failure> {
        if record.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION
            || record.param_profile != LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10
        {
            return Err(Failure::rejected(
                "Sealed LeanSPHINCS record PROTOCOL_VERSION or parameter profile mismatch.",
                "pq signer protocol_mismatch",
            ));
        }
        let derived_pk = PqPublicKey32(lean_sphincs::key_gen(&record.sk_seed).to_bytes());
        if derived_pk != record.authorized_pq_pubkey {
            return Err(Failure::new(
                Code::StateUnreadable,
                "Sealed LeanSPHINCS public key does not match re-derived SK.seed public key.",
                "pq keystore pubkey_mismatch",
            ));
        }
        let routing_address: Address = record
            .predicted_routing_address
            .parse()
            .map_err(|_| Failure::state_unreadable("pq keystore routing_address"))?;
        Ok(Self {
            sk_seed: Zeroizing::new(record.sk_seed),
            public_key: derived_pk,
            routing_address,
            scheme: SignatureScheme::pinned_lean_sphincs(),
        })
    }

    pub fn to_sealed_record(&self, created_at_unix: i64) -> SealedLeanSphincsRecord {
        SealedLeanSphincsRecord {
            protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
            param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
            sk_seed: *self.sk_seed,
            predicted_routing_address: self.routing_address.to_checksum(None),
            authorized_pq_pubkey: self.public_key,
            created_at_unix,
        }
    }

    pub fn routing_address(&self) -> Address {
        self.routing_address
    }

    pub fn public_key(&self) -> PqPublicKey32 {
        self.public_key
    }
}

impl AccountSigner for LeanSphincsAccountSigner {
    fn identity(&self) -> AccountIdentity {
        AccountIdentity {
            routing_address: self.routing_address.to_checksum(None),
            authorized_pq_pubkey: Some(self.public_key),
            scheme: self.scheme,
        }
    }

    fn scheme(&self) -> SignatureScheme {
        self.scheme
    }

    fn sign_digest(
        &self,
        digest: &[u8; 32],
        expected_scheme: &SignatureScheme,
    ) -> Result<TaggedSignature, Failure> {
        if *expected_scheme != self.scheme {
            return Err(Failure::rejected(
                "Requested signature scheme or PROTOCOL_VERSION does not match LeanSPHINCS signer.",
                "pq signer protocol_mismatch",
            ));
        }
        let sig = lean_sphincs::sign(&self.sk_seed, digest);
        let pk = LeanSphincsPublicKey::from_bytes(&self.public_key.0);
        if !lean_sphincs::verify(&pk, digest, &sig) {
            return Err(Failure::internal("lean_sphincs self_verify"));
        }
        Ok(TaggedSignature {
            scheme: self.scheme,
            public_key_bytes: self.public_key.0.to_vec(),
            signature_bytes: sig.to_bytes().to_vec(),
        })
    }

    fn verify_digest(&self, digest: &[u8; 32], tagged: &TaggedSignature) -> Result<bool, Failure> {
        if tagged.scheme != self.scheme {
            return Err(Failure::rejected(
                "Invalid scheme or PROTOCOL_VERSION for LeanSPHINCS signature verification.",
                "pq signer protocol_mismatch",
            ));
        }
        if tagged.public_key_bytes.as_slice() != self.public_key.0.as_slice() {
            return Ok(false);
        }
        verify_lean_sphincs_tagged(digest, tagged)
    }
}

// MARK: - Encrypted CSW2 Disposable LeanSPHINCS Software Keystore (0o600, Zero Plaintext)

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedLeanSphincsRecord {
    pub protocol_version: u32,
    pub param_profile: LeanSphincsParamProfile,
    pub sk_seed: [u8; LEAN_SPHINCS_SECRET_KEY_LEN],
    pub predicted_routing_address: String,
    pub authorized_pq_pubkey: PqPublicKey32,
    pub created_at_unix: i64,
}

pub struct LeanSphincsKeystore {
    path: PathBuf,
    aad: Vec<u8>,
    enc_key: Zeroizing<[u8; 32]>,
}

impl LeanSphincsKeystore {
    pub fn new(
        directory: &Path,
        chain_id: u64,
        vault_secret_key: &[u8; 32],
    ) -> Result<Self, Failure> {
        csw2::prepare_owner_dir(directory, "pq keystore")?;
        let enc_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-pq-leansphincs-enc-v1");
        let mac_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-pq-leansphincs-mac-v1");
        let tag = csw2::hmac_tag(&mac_key, b"cloak-pq-keyfile-v1", &chain_id.to_be_bytes());
        Ok(Self {
            path: directory.join(format!("pq-key-{tag}.state2")),
            aad: format!("cloak-pq-key-csw2:{chain_id}:{tag}").into_bytes(),
            enc_key,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn generate_sk_seed() -> Result<Zeroizing<[u8; LEAN_SPHINCS_SECRET_KEY_LEN]>, Failure> {
        let mut seed = Zeroizing::new([0u8; LEAN_SPHINCS_SECRET_KEY_LEN]);
        SysRng
            .try_fill_bytes(seed.as_mut_slice())
            .map_err(|_| Failure::internal("pq sk_seed rng"))?;
        Ok(seed)
    }

    pub fn save(&self, record: &SealedLeanSphincsRecord) -> Result<(), Failure> {
        if record.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::rejected(
                "Refusing to persist LeanSPHINCS key with mismatched PROTOCOL_VERSION.",
                "pq signer protocol_mismatch",
            ));
        }
        let sealed = csw2::encrypt(&self.enc_key, &self.aad, record, "pq keystore")?;
        csw2::write_atomic(&self.path, &sealed, "pq keystore")
    }

    pub fn load(&self) -> Result<Option<SealedLeanSphincsRecord>, Failure> {
        let Some(record) =
            csw2::load_optional::<SealedLeanSphincsRecord>(&self.path, &self.enc_key, &self.aad, "pq keystore")?
        else {
            return Ok(None);
        };
        if record.protocol_version != PINNED_LEAN_VM_PROTOCOL_VERSION {
            return Err(Failure::rejected(
                "Persisted LeanSPHINCS key PROTOCOL_VERSION does not match pinned leanVM version.",
                "pq signer protocol_mismatch",
            ));
        }
        Ok(Some(record))
    }
}

// MARK: - Versioned Frames Profiles & AccountCapabilityRegistry

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FramesProfile {
    DaisugiDemo,
    Eip8141ProofFrame,
    StandardEip1559,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaisugiProfileManifest {
    pub chain_id: u64,
    pub network_name: &'static str,
    pub native_account_scheme: &'static str,
    pub eip8288_format: &'static str,
    pub entry_point: &'static str,
    pub eip8141_expiry_verifier: &'static str,
    pub eip8250_nonce_manager: &'static str,
    pub native_verifier: &'static str,
    pub native_factory: &'static str,
    pub native_implementation: &'static str,
    pub pinned_lean_vm_commit: &'static str,
    pub pinned_protocol_version: u32,
}

pub fn daisugi_demo_manifest() -> DaisugiProfileManifest {
    DaisugiProfileManifest {
        chain_id: DAISUGI_DEVNET_CHAIN_ID,
        network_name: "Daisugi Devnet",
        native_account_scheme: "lean-sphincs",
        eip8288_format: "eip8288-lean",
        entry_point: DAISUGI_ENTRY_POINT,
        eip8141_expiry_verifier: EIP8141_EXPIRY_VERIFIER,
        eip8250_nonce_manager: EIP8250_NONCE_MANAGER,
        native_verifier: DAISUGI_NATIVE_VERIFIER,
        native_factory: DAISUGI_NATIVE_FACTORY,
        native_implementation: DAISUGI_NATIVE_IMPLEMENTATION,
        pinned_lean_vm_commit: PINNED_LEAN_VM_COMMIT,
        pinned_protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCapabilities {
    pub chain_id: u64,
    pub scheme: SignatureScheme,
    pub native_frames: bool,
    pub allowed_frames_profiles: Vec<FramesProfile>,
    pub message_signing: bool,
    pub erc1271_validation: bool,
    pub first_use_deployment: bool,
    pub atomic_batching: bool,
    pub sponsorship: bool,
    pub pool_compatibility: bool,
    pub honest_label: &'static str,
}

pub struct AccountCapabilityRegistry;

impl AccountCapabilityRegistry {
    pub fn capabilities(chain_id: u64, scheme: SignatureScheme) -> AccountCapabilities {
        let mut base = AccountCapabilities {
            chain_id,
            scheme,
            native_frames: false,
            allowed_frames_profiles: Vec::new(),
            message_signing: false,
            erc1271_validation: false,
            first_use_deployment: false,
            atomic_batching: false,
            sponsorship: false,
            pool_compatibility: false,
            honest_label: PQ_HONEST_SECURITY_LABEL,
        };
        match (chain_id, scheme) {
            (DAISUGI_DEVNET_CHAIN_ID, SignatureScheme::LeanSphincs { .. }) => {
                base.native_frames = true;
                base.allowed_frames_profiles = vec![FramesProfile::DaisugiDemo];
                base.first_use_deployment = true;
                base.atomic_batching = true;
            }
            (1 | 8_453 | 11_155_111, SignatureScheme::Secp256k1Ecdsa) => {
                base.allowed_frames_profiles = vec![FramesProfile::StandardEip1559];
                base.message_signing = true;
                base.pool_compatibility = true;
                base.honest_label = "Standard secp256k1 ECDSA account";
            }
            _ => {}
        }
        base
    }

    pub fn validate_frames_activation(
        chain_id: u64,
        profile: FramesProfile,
        scheme: SignatureScheme,
    ) -> Result<(), Failure> {
        if matches!(
            profile,
            FramesProfile::DaisugiDemo | FramesProfile::Eip8141ProofFrame
        ) && matches!(chain_id, 1 | 8_453 | 11_155_111)
        {
            return Err(Failure::rejected(
                "Native EIP-8141 Frames is disabled on Ethereum Mainnet, Base, and Sepolia until verified network activation.",
                "frames profile_not_activated",
            ));
        }
        if let SignatureScheme::LeanSphincs { .. } = scheme
            && scheme != SignatureScheme::pinned_lean_sphincs()
        {
            return Err(Failure::rejected(
                "LeanSPHINCS PROTOCOL_VERSION or parameter profile does not match pinned leanVM build.",
                "pq signer protocol_mismatch",
            ));
        }
        if !Self::capabilities(chain_id, scheme)
            .allowed_frames_profiles
            .contains(&profile)
        {
            return Err(Failure::rejected(
                "Requested Frames profile is not enabled for this (chain_id, signature_scheme) pair.",
                "frames profile_chain_mismatch",
            ));
        }
        Ok(())
    }
}

// MARK: - Pure, Network-Free EIP-8141 (`EIPs#12714`) Encoder, SigHash, TxHash & Receipts

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum FrameMode {
    Default = 0,
    Verify = 1,
    Sender = 2,
    Proof = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameGasLimits {
    pub execution: u64,
    pub state: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8141Frame {
    pub mode: FrameMode,
    pub flags: u8,
    pub target: Address,
    pub limits: FrameGasLimits,
    pub value: U256,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eip8141FrameTx {
    pub chain_id: u64,
    pub nonce: u64,
    pub sender: Address,
    pub frames: Vec<Eip8141Frame>,
    pub max_fee_per_gas: u128,
    pub max_priority_fee_per_gas: u128,
    pub blob_versioned_hashes: Vec<[u8; 32]>,
}

impl Eip8141FrameTx {
    pub fn validate_static(&self) -> Result<(), Failure> {
        if self.frames.is_empty() {
            return Err(Failure::rejected(
                "EIP-8141 frame transaction must contain at least one frame.",
                "frames empty",
            ));
        }
        if self.max_fee_per_gas < self.max_priority_fee_per_gas {
            return Err(Failure::rejected(
                "EIP-8141 max_fee_per_gas must be >= max_priority_fee_per_gas.",
                "frames invalid_fees",
            ));
        }

        for (i, frame) in self.frames.iter().enumerate() {
            if frame.flags & EIP8141_RESERVED_FLAG_MASK != 0 {
                return Err(Failure::rejected(
                    "Reserved EIP-8141 frame flag bits (4..) must be zero.",
                    "frames reserved_flags",
                ));
            }
            if frame.mode != FrameMode::Sender && !frame.value.is_zero() {
                return Err(Failure::rejected(
                    "Only SENDER frames may carry non-zero ETH value.",
                    "frames invalid_value",
                ));
            }
            let atomic_batch = (frame.flags & EIP8141_ATOMIC_BATCH_FLAG) != 0;
            let proof_commit = (frame.flags & EIP8141_PROOF_COMMIT_FLAG) != 0;
            if atomic_batch {
                if !matches!(frame.mode, FrameMode::Default | FrameMode::Sender) {
                    return Err(Failure::rejected(
                        "ATOMIC_BATCH_FLAG is only valid on DEFAULT or SENDER frames.",
                        "frames invalid_batch_flag",
                    ));
                }
                if self.frames.get(i + 1).is_some_and(|n| n.mode == FrameMode::Verify) {
                    return Err(Failure::rejected(
                        "Atomic frame batches must never contain VERIFY frames.",
                        "frames batch_contains_verify",
                    ));
                }
            }
            if proof_commit && frame.mode != FrameMode::Proof {
                return Err(Failure::rejected(
                    "PROOF_COMMIT_FLAG is only valid on PROOF frames.",
                    "frames invalid_proof_commit_flag",
                ));
            }
            if frame.mode == FrameMode::Proof {
                if frame.flags & 0x03 != 0 {
                    return Err(Failure::rejected(
                        "Approval scope flags are invalid on PROOF frames.",
                        "frames proof_approval_scope",
                    ));
                }
                if i > 0 && self.frames[i - 1].mode != FrameMode::Proof {
                    return Err(Failure::rejected(
                        "All EIP-8141 PROOF frames must be leading frames.",
                        "frames proof_not_leading",
                    ));
                }
                if frame.limits.state != 0 {
                    return Err(Failure::rejected(
                        "EIP-8141 PROOF frames must have zero state gas limit.",
                        "frames proof_state_limit",
                    ));
                }
                if frame.data.len() < 64 {
                    return Err(Failure::rejected(
                        "EIP-8141 PROOF frame data must carry 32-byte key || 32-byte msg || proof.",
                        "frames proof_data_short",
                    ));
                }
                if frame.data[0..32].iter().all(|&b| b == 0) {
                    return Err(Failure::rejected(
                        "EIP-8141 PROOF frame key must be non-zero.",
                        "frames proof_zero_key",
                    ));
                }
                if proof_commit && frame.data[32..64].iter().all(|&b| b == 0) {
                    return Err(Failure::rejected(
                        "PROOF_COMMIT_FLAG requires an explicit non-zero 32-byte msg.",
                        "frames proof_commit_zero_msg",
                    ));
                }
            }
        }
        Ok(())
    }

    fn encode_typed(&self, elide_proofs: bool) -> Result<Vec<u8>, Failure> {
        self.validate_static()?;
        let rlp_payload = self.rlp_encode_payload(elide_proofs);
        let mut out = Vec::with_capacity(1 + rlp_payload.len());
        out.push(EIP8141_FRAME_TX_TYPE);
        out.extend_from_slice(&rlp_payload);
        Ok(out)
    }

    pub fn encode_eip2718(&self) -> Result<Vec<u8>, Failure> {
        self.encode_typed(false)
    }

    pub fn compute_sig_hash(&self) -> Result<B256, Failure> {
        Ok(keccak256(self.encode_typed(true)?))
    }

    pub fn compute_tx_hash(&self) -> Result<B256, Failure> {
        let sig_hash = self.compute_sig_hash()?;
        let mut proof_digests = Vec::new();
        for frame in &self.frames {
            if frame.mode == FrameMode::Proof {
                proof_digests.extend_from_slice(keccak256(&frame.data[64..]).as_slice());
            }
        }
        let witness_hash = keccak256(&proof_digests);
        let pair_rlp = rlp_list(&[
            rlp_bytes(sig_hash.as_slice()),
            rlp_bytes(witness_hash.as_slice()),
        ]);
        let mut preimage = Vec::with_capacity(1 + pair_rlp.len());
        preimage.push(EIP8141_FRAME_TX_TYPE);
        preimage.extend_from_slice(&pair_rlp);
        Ok(keccak256(&preimage))
    }

    fn rlp_encode_payload(&self, elide_proofs: bool) -> Vec<u8> {
        let frames_rlp: Vec<Vec<u8>> = self
            .frames
            .iter()
            .map(|f| {
                let data_field = if elide_proofs && f.mode == FrameMode::Proof {
                    let (claim, proof) = f.data.split_at(64);
                    if (f.flags & EIP8141_PROOF_COMMIT_FLAG) != 0 {
                        let digest = keccak256(proof);
                        rlp_list(&[
                            rlp_bytes(claim),
                            rlp_u64(proof.len() as u64),
                            rlp_bytes(digest.as_slice()),
                        ])
                    } else {
                        rlp_list(&[rlp_bytes(claim), rlp_u64(proof.len() as u64)])
                    }
                } else {
                    rlp_bytes(&f.data)
                };
                rlp_list(&[
                    rlp_u64(f.mode as u64),
                    rlp_u64(u64::from(f.flags)),
                    rlp_bytes(f.target.as_slice()),
                    rlp_list(&[rlp_u64(f.limits.execution), rlp_u64(f.limits.state)]),
                    rlp_u256_be(&f.value.to_be_bytes()),
                    data_field,
                ])
            })
            .collect();
        let blob_hashes_rlp: Vec<Vec<u8>> = self
            .blob_versioned_hashes
            .iter()
            .map(|h| rlp_bytes(h.as_slice()))
            .collect();
        rlp_list(&[
            rlp_u64(self.chain_id),
            rlp_u64(self.nonce),
            rlp_bytes(self.sender.as_slice()),
            rlp_list(&frames_rlp),
            rlp_list(&[
                rlp_u128(self.max_fee_per_gas),
                rlp_u128(self.max_priority_fee_per_gas),
            ]),
            rlp_list(&blob_hashes_rlp),
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameReceiptStatus {
    Reverted,
    Succeeded,
    SkippedAtomicBatch,
}

impl FrameReceiptStatus {
    pub fn from_code(code: u8) -> Result<Self, Failure> {
        match code {
            0x00 => Ok(Self::Reverted),
            0x01 => Ok(Self::Succeeded),
            0x02 => Ok(Self::SkippedAtomicBatch),
            _ => Err(Failure::invalid_request(
                "Unknown EIP-8141 per-frame receipt status code.",
                "frames receipt_status",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum FramesExecutionOutcome {
    AllSucceeded {
        frame_count: usize,
    },
    PartialRevert {
        succeeded_indices: Vec<usize>,
        reverted_indices: Vec<usize>,
        skipped_indices: Vec<usize>,
    },
    AllFailed {
        reverted_indices: Vec<usize>,
        skipped_indices: Vec<usize>,
    },
}

pub fn interpret_frame_receipts(
    statuses: &[FrameReceiptStatus],
) -> Result<FramesExecutionOutcome, Failure> {
    if statuses.is_empty() {
        return Err(Failure::invalid_request(
            "Frame receipt list cannot be empty.",
            "frames empty_receipts",
        ));
    }
    let (mut succeeded, mut reverted, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for (idx, status) in statuses.iter().enumerate() {
        match status {
            FrameReceiptStatus::Succeeded => succeeded.push(idx),
            FrameReceiptStatus::Reverted => reverted.push(idx),
            FrameReceiptStatus::SkippedAtomicBatch => skipped.push(idx),
        }
    }
    Ok(if reverted.is_empty() && skipped.is_empty() {
        FramesExecutionOutcome::AllSucceeded {
            frame_count: statuses.len(),
        }
    } else if succeeded.is_empty() {
        FramesExecutionOutcome::AllFailed {
            reverted_indices: reverted,
            skipped_indices: skipped,
        }
    } else {
        FramesExecutionOutcome::PartialRevert {
            succeeded_indices: succeeded,
            reverted_indices: reverted,
            skipped_indices: skipped,
        }
    })
}

// MARK: - Native CSW2 PQ Transaction Journal (0o600 AEAD+AAD, Nonce & Intent Safety)

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PqJournalEntryStatus {
    Reserved,
    Submitted,
    ConfirmedAllSucceeded,
    ConfirmedPartialRevert,
    ConfirmedAllFailed,
    Aborted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqJournalEntry {
    pub op_id: String,
    pub chain_id: u64,
    pub frames_profile: FramesProfile,
    pub protocol_version: u32,
    pub routing_address: String,
    pub nonce: u64,
    pub approved_intent_sha256: String,
    pub attempts: u32,
    pub tx_hash: Option<String>,
    pub status: PqJournalEntryStatus,
    pub created_at_unix: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqJournalState {
    pub entries: BTreeMap<String, PqJournalEntry>,
}

pub struct PqTxJournal {
    path: PathBuf,
    aad: Vec<u8>,
    enc_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
    state: PqJournalState,
}

impl PqTxJournal {
    pub fn open(
        directory: &Path,
        chain_id: u64,
        vault_secret_key: &[u8; 32],
    ) -> Result<Self, Failure> {
        csw2::prepare_owner_dir(directory, "pq journal")?;
        let enc_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-pq-journal-enc-v1");
        let mac_key = csw2::derive_hmac_domain_key(vault_secret_key, b"cloak-pq-journal-mac-v1");
        let tag = csw2::hmac_tag(&mac_key, b"cloak-pq-journal-file-v1", &chain_id.to_be_bytes());
        let path = directory.join(format!("pq-journal-{tag}.state2"));
        let aad = format!("cloak-pq-journal-csw2:{chain_id}:{tag}").into_bytes();
        let state = csw2::load_optional(&path, &enc_key, &aad, "pq journal")?.unwrap_or_default();
        Ok(Self {
            path,
            aad,
            enc_key,
            mac_key,
            state,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entry_key(&self, op_id: &str) -> String {
        csw2::hmac_tag(&self.mac_key, b"cloak-pq-journal-entry-v1", op_id.as_bytes())
    }

    pub fn get(&self, op_id: &str) -> Option<&PqJournalEntry> {
        self.state.entries.get(&self.entry_key(op_id))
    }

    fn get_mut_or_err(&mut self, op_id: &str, msg: &'static str) -> Result<&mut PqJournalEntry, Failure> {
        let key = self.entry_key(op_id);
        self.state
            .entries
            .get_mut(&key)
            .ok_or_else(|| Failure::rejected(msg, "pq journal missing_entry"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reserve_nonce(
        &mut self,
        op_id: &str,
        chain_id: u64,
        frames_profile: FramesProfile,
        protocol_version: u32,
        routing_address: &str,
        nonce: u64,
        approved_intent_sha256: &str,
        now_unix: i64,
    ) -> Result<(), Failure> {
        let collision = self.state.entries.values().any(|e| {
            e.chain_id == chain_id
                && e.routing_address.eq_ignore_ascii_case(routing_address)
                && e.nonce == nonce
                && matches!(
                    e.status,
                    PqJournalEntryStatus::Reserved | PqJournalEntryStatus::Submitted
                )
        });
        if collision {
            return Err(Failure::rejected(
                "An active PQ transaction already reserves this (account, nonce); reconcile before submitting another.",
                "pq journal nonce_reserved",
            ));
        }
        let key = self.entry_key(op_id);
        if let Some(existing) = self.state.entries.get(&key)
            && existing.status != PqJournalEntryStatus::Aborted
        {
            return Err(Failure::rejected(
                "A PQ journal entry with this operation ID already exists.",
                "pq journal duplicate_op_id",
            ));
        }
        self.state.entries.insert(
            key,
            PqJournalEntry {
                op_id: op_id.to_owned(),
                chain_id,
                frames_profile,
                protocol_version,
                routing_address: routing_address.to_owned(),
                nonce,
                approved_intent_sha256: approved_intent_sha256.to_owned(),
                attempts: 0,
                tx_hash: None,
                status: PqJournalEntryStatus::Reserved,
                created_at_unix: now_unix,
            },
        );
        self.flush()
    }

    pub fn record_attempt(
        &mut self,
        op_id: &str,
        rebuilt_intent_sha256: &str,
        tx_hash: &str,
    ) -> Result<(), Failure> {
        let entry = self.get_mut_or_err(op_id, "No reserved PQ journal entry for this operation ID.")?;
        if !matches!(
            entry.status,
            PqJournalEntryStatus::Reserved | PqJournalEntryStatus::Submitted
        ) {
            return Err(Failure::rejected(
                "Cannot record a submission attempt on a finalized or aborted PQ journal entry.",
                "pq journal invalid_transition",
            ));
        }
        if entry.approved_intent_sha256 != rebuilt_intent_sha256 {
            return Err(Failure::rejected(
                "Rebuilt PQ Frames intent differs from owner-approved intent SHA-256; renewed review required.",
                "pq journal intent_changed_review_required",
            ));
        }
        entry.attempts = entry.attempts.saturating_add(1);
        entry.tx_hash = Some(tx_hash.to_owned());
        entry.status = PqJournalEntryStatus::Submitted;
        self.flush()
    }

    pub fn abort_rejected(&mut self, op_id: &str) -> Result<(), Failure> {
        let entry = self.get_mut_or_err(op_id, "No PQ journal entry found to abort.")?;
        match entry.status {
            PqJournalEntryStatus::Reserved | PqJournalEntryStatus::Submitted => {
                entry.status = PqJournalEntryStatus::Aborted;
                self.flush()
            }
            PqJournalEntryStatus::Aborted => Ok(()),
            PqJournalEntryStatus::ConfirmedAllSucceeded
            | PqJournalEntryStatus::ConfirmedPartialRevert
            | PqJournalEntryStatus::ConfirmedAllFailed => Err(Failure::rejected(
                "Cannot abort a PQ journal entry that already confirmed on-chain.",
                "pq journal already_confirmed",
            )),
        }
    }

    pub fn reconcile_outcome(
        &mut self,
        op_id: &str,
        outcome: &FramesExecutionOutcome,
    ) -> Result<PqJournalEntryStatus, Failure> {
        let entry = self.get_mut_or_err(op_id, "No PQ journal entry found to reconcile.")?;
        if entry.status != PqJournalEntryStatus::Submitted {
            return Err(Failure::rejected(
                "Only a Submitted PQ journal entry can be reconciled to a confirmed outcome.",
                "pq journal invalid_transition",
            ));
        }
        entry.status = match outcome {
            FramesExecutionOutcome::AllSucceeded { .. } => PqJournalEntryStatus::ConfirmedAllSucceeded,
            FramesExecutionOutcome::PartialRevert { .. } => PqJournalEntryStatus::ConfirmedPartialRevert,
            FramesExecutionOutcome::AllFailed { .. } => PqJournalEntryStatus::ConfirmedAllFailed,
        };
        let status = entry.status;
        self.flush()?;
        Ok(status)
    }

    fn flush(&self) -> Result<(), Failure> {
        let sealed = csw2::encrypt(&self.enc_key, &self.aad, &self.state, "pq journal")?;
        csw2::write_atomic(&self.path, &sealed, "pq journal")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "cloak-pq-frames-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn capability_registry_blocks_native_frames_on_mainnet_base_sepolia_and_checks_protocol_version()
    {
        let pq_scheme = SignatureScheme::pinned_lean_sphincs();
        for chain_id in [1u64, 8_453, 11_155_111] {
            for profile in [FramesProfile::DaisugiDemo, FramesProfile::Eip8141ProofFrame] {
                let err = AccountCapabilityRegistry::validate_frames_activation(
                    chain_id, profile, pq_scheme,
                )
                .unwrap_err();
                assert_eq!(err.place, "frames profile_not_activated");
            }
        }
        assert!(
            AccountCapabilityRegistry::validate_frames_activation(
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                pq_scheme
            )
            .is_ok()
        );
        let mismatch = AccountCapabilityRegistry::validate_frames_activation(
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::Eip8141ProofFrame,
            pq_scheme,
        )
        .unwrap_err();
        assert_eq!(mismatch.place, "frames profile_chain_mismatch");

        let wrong_ver = AccountCapabilityRegistry::validate_frames_activation(
            DAISUGI_DEVNET_CHAIN_ID,
            FramesProfile::DaisugiDemo,
            SignatureScheme::LeanSphincs {
                protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION + 1,
                param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
            },
        )
        .unwrap_err();
        assert_eq!(wrong_ver.place, "pq signer protocol_mismatch");
    }

    #[test]
    fn eip8141_proof_frame_sighash_elides_proof_bytes_and_validates_constraints() {
        let sender: Address = "0x1111111111111111111111111111111111111111".parse().unwrap();
        let verifier: Address = DAISUGI_NATIVE_VERIFIER.parse().unwrap();
        let recipient: Address = "0x2222222222222222222222222222222222222222".parse().unwrap();

        let mut proof_data_a = vec![0u8; 64 + LEAN_SPHINCS_SIGNATURE_LEN];
        proof_data_a[..32].fill(0xaa);
        proof_data_a[64..].fill(0x11);
        let mut proof_data_b = proof_data_a.clone();
        proof_data_b[64..].fill(0x22);

        let make_tx = |proof_data: Vec<u8>, proof_flags: u8| Eip8141FrameTx {
            chain_id: DAISUGI_DEVNET_CHAIN_ID,
            nonce: 0,
            sender,
            frames: vec![
                Eip8141Frame {
                    mode: FrameMode::Proof,
                    flags: proof_flags,
                    target: verifier,
                    limits: FrameGasLimits { execution: 500_000, state: 0 },
                    value: U256::ZERO,
                    data: proof_data,
                },
                Eip8141Frame {
                    mode: FrameMode::Sender,
                    flags: EIP8141_ATOMIC_BATCH_FLAG,
                    target: recipient,
                    limits: FrameGasLimits { execution: 21_000, state: 0 },
                    value: U256::from(1_000_000u64),
                    data: Vec::new(),
                },
            ],
            max_fee_per_gas: 2_000_000_000,
            max_priority_fee_per_gas: 100_000_000,
            blob_versioned_hashes: Vec::new(),
        };

        let tx_a = make_tx(proof_data_a, 0);
        let tx_b = make_tx(proof_data_b, 0);
        assert_eq!(tx_a.compute_sig_hash().unwrap(), tx_b.compute_sig_hash().unwrap());
        assert_ne!(tx_a.compute_tx_hash().unwrap(), tx_b.compute_tx_hash().unwrap());
        assert_eq!(tx_a.encode_eip2718().unwrap()[0], EIP8141_FRAME_TX_TYPE);

        let mut bad_order = tx_a.clone();
        bad_order.frames.swap(0, 1);
        assert_eq!(bad_order.validate_static().unwrap_err().place, "frames proof_not_leading");

        let mut bad_commit = tx_a.clone();
        bad_commit.frames[0].flags = EIP8141_PROOF_COMMIT_FLAG;
        assert_eq!(bad_commit.validate_static().unwrap_err().place, "frames proof_commit_zero_msg");
    }

    #[test]
    fn frame_receipt_interpreter_distinguishes_full_success_from_partial_revert() {
        assert_eq!(
            interpret_frame_receipts(&[FrameReceiptStatus::Succeeded, FrameReceiptStatus::Succeeded])
                .unwrap(),
            FramesExecutionOutcome::AllSucceeded { frame_count: 2 }
        );
        assert_eq!(
            interpret_frame_receipts(&[
                FrameReceiptStatus::Succeeded,
                FrameReceiptStatus::Reverted,
                FrameReceiptStatus::SkippedAtomicBatch,
            ])
            .unwrap(),
            FramesExecutionOutcome::PartialRevert {
                succeeded_indices: vec![0],
                reverted_indices: vec![1],
                skipped_indices: vec![2],
            }
        );
    }

    #[test]
    fn csw2_keystore_and_pq_journal_enforce_nonce_reservation_intent_pinning_and_tamper_detection()
    {
        let dir = temp_test_dir("csw2-journal");
        let secret_key = [0x42u8; 32];

        let ks = LeanSphincsKeystore::new(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key).unwrap();
        let sk_seed = LeanSphincsKeystore::generate_sk_seed().unwrap();
        let rec = SealedLeanSphincsRecord {
            protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION,
            param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
            sk_seed: *sk_seed,
            predicted_routing_address: "0x1111111111111111111111111111111111111111".to_owned(),
            authorized_pq_pubkey: PqPublicKey32([0x77u8; 32]),
            created_at_unix: 1_765_000_000,
        };
        ks.save(&rec).unwrap();
        assert_eq!(ks.load().unwrap().unwrap(), rec);

        let mut bad_rec = rec.clone();
        bad_rec.protocol_version = 999;
        assert_eq!(ks.save(&bad_rec).unwrap_err().place, "pq signer protocol_mismatch");

        let mut journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key).unwrap();
        journal
            .reserve_nonce(
                "pq-op-1",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                &rec.predicted_routing_address,
                0,
                "intent-sha-aaa",
                1_765_000_000,
            )
            .unwrap();

        let dup_err = journal
            .reserve_nonce(
                "pq-op-2",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                &rec.predicted_routing_address,
                0,
                "intent-sha-bbb",
                1_765_000_001,
            )
            .unwrap_err();
        assert_eq!(dup_err.place, "pq journal nonce_reserved");

        let drift_err = journal
            .record_attempt("pq-op-1", "intent-sha-TAMPERED", "0xdead")
            .unwrap_err();
        assert_eq!(drift_err.place, "pq journal intent_changed_review_required");

        journal.record_attempt("pq-op-1", "intent-sha-aaa", "0xabc123").unwrap();
        drop(journal);

        let mut journal2 = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key).unwrap();
        let recovered = journal2.get("pq-op-1").unwrap();
        assert_eq!(recovered.status, PqJournalEntryStatus::Submitted);
        assert_eq!(recovered.tx_hash.as_deref(), Some("0xabc123"));

        let final_status = journal2
            .reconcile_outcome(
                "pq-op-1",
                &FramesExecutionOutcome::PartialRevert {
                    succeeded_indices: vec![0],
                    reverted_indices: vec![1],
                    skipped_indices: vec![],
                },
            )
            .unwrap();
        assert_eq!(final_status, PqJournalEntryStatus::ConfirmedPartialRevert);

        let jpath = journal2.path().to_path_buf();
        let mut raw = fs::read(&jpath).unwrap();
        *raw.last_mut().unwrap() ^= 0xff;
        fs::write(&jpath, raw).unwrap();
        let tamper_err = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key)
            .err()
            .expect("tampered CSW2 journal must fail closed");
        assert!(matches!(tamper_err.code, Code::StateUnreadable));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn account_signer_ecdsa_roundtrip_and_scheme_mismatch_fail_closed() {
        let pk: PrivateKeySigner =
            "0x6677889900112233445566778899001122334455667788990011223344556677"
                .parse()
                .unwrap();
        let signer = EcdsaAccountSigner::new(pk);
        let digest = [0xab_u8; 32];
        let tagged = signer.sign_digest(&digest, &SignatureScheme::Secp256k1Ecdsa).unwrap();
        assert_eq!(tagged.signature_bytes.len(), 65);
        assert!(signer.verify_digest(&digest, &tagged).unwrap());

        let mut wrong_digest = digest;
        wrong_digest[0] ^= 0xff;
        assert!(!signer.verify_digest(&wrong_digest, &tagged).unwrap());

        let mismatch = signer
            .sign_digest(&digest, &SignatureScheme::pinned_lean_sphincs())
            .unwrap_err();
        assert_eq!(mismatch.place, "pq signer protocol_mismatch");
    }

    #[test]
    fn csw2_pq_journal_abort_rejected_releases_reserved_nonce_and_survives_restart() {
        let dir = temp_test_dir("csw2-abort");
        let secret_key = [0x99u8; 32];
        let routing = "0x3333333333333333333333333333333333333333";

        let mut journal = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key).unwrap();
        journal
            .reserve_nonce(
                "pq-abort-1",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                routing,
                7,
                "intent-sha-1",
                1_765_000_100,
            )
            .unwrap();
        journal.abort_rejected("pq-abort-1").unwrap();
        assert_eq!(journal.get("pq-abort-1").unwrap().status, PqJournalEntryStatus::Aborted);
        drop(journal);

        let mut reopened = PqTxJournal::open(&dir, DAISUGI_DEVNET_CHAIN_ID, &secret_key).unwrap();
        assert_eq!(reopened.get("pq-abort-1").unwrap().status, PqJournalEntryStatus::Aborted);
        reopened
            .reserve_nonce(
                "pq-abort-2",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                routing,
                7,
                "intent-sha-2",
                1_765_000_101,
            )
            .unwrap();
        assert_eq!(reopened.get("pq-abort-2").unwrap().status, PqJournalEntryStatus::Reserved);

        // Strict state-machine transition guards:
        // 1) Duplicate active op_id cannot overwrite an existing entry.
        let dup_id_err = reopened
            .reserve_nonce(
                "pq-abort-2",
                DAISUGI_DEVNET_CHAIN_ID,
                FramesProfile::DaisugiDemo,
                PINNED_LEAN_VM_PROTOCOL_VERSION,
                routing,
                8,
                "intent-sha-3",
                1_765_000_102,
            )
            .unwrap_err();
        assert_eq!(dup_id_err.place, "pq journal duplicate_op_id");

        // 2) Cannot reconcile a Reserved entry before submission.
        let rec_reserved = reopened
            .reconcile_outcome("pq-abort-2", &FramesExecutionOutcome::AllSucceeded { frame_count: 1 })
            .unwrap_err();
        assert_eq!(rec_reserved.place, "pq journal invalid_transition");

        // 3) Cannot record_attempt or reconcile an Aborted entry.
        let att_aborted = reopened.record_attempt("pq-abort-1", "intent-sha-1", "0x1").unwrap_err();
        assert_eq!(att_aborted.place, "pq journal invalid_transition");
        let rec_aborted = reopened
            .reconcile_outcome("pq-abort-1", &FramesExecutionOutcome::AllSucceeded { frame_count: 1 })
            .unwrap_err();
        assert_eq!(rec_aborted.place, "pq journal invalid_transition");

        // 4) Cannot overwrite a Confirmed entry via record_attempt or reconcile_outcome.
        reopened.record_attempt("pq-abort-2", "intent-sha-2", "0x2").unwrap();
        reopened
            .reconcile_outcome("pq-abort-2", &FramesExecutionOutcome::AllSucceeded { frame_count: 1 })
            .unwrap();
        assert_eq!(
            reopened.record_attempt("pq-abort-2", "intent-sha-2", "0x3").unwrap_err().place,
            "pq journal invalid_transition"
        );
        assert_eq!(
            reopened
                .reconcile_outcome(
                    "pq-abort-2",
                    &FramesExecutionOutcome::AllFailed { reverted_indices: vec![0], skipped_indices: vec![] },
                )
                .unwrap_err()
                .place,
            "pq journal invalid_transition"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
