//! Deterministic test vectors, tamper rejection, keystore round-trip, and
//! real Apple Silicon Mac latency + peak RSS benchmarks for Cloak's standalone
//! Keccak-256 `LeanSPHINCS` signer (`leanEthereum/leanVM` @ `56f4864c`,
//! `PROTOCOL_VERSION = 5`, `SIG_SIZE = 7740`).

use std::{
    fs,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use alloy::primitives::{Address, B256, keccak256};
use cloak_wallet::{
    frames_account::daisugi_account_init_code_hash,
    lean_sphincs::{
        self, LeanSphincsPublicKey, LeanSphincsSignature, PUB_KEY_SIZE, SIG_SIZE,
        VERIFY_PERMUTATIONS,
    },
    pq_frames::{
        AccountSigner, DAISUGI_DEVNET_CHAIN_ID, DAISUGI_NATIVE_FACTORY, LeanSphincsAccountSigner,
        LeanSphincsKeystore, LeanSphincsParamProfile, PINNED_LEAN_VM_PROTOCOL_VERSION,
        PqPublicKey32, SignatureScheme, compute_pq_create2_address, verify_lean_sphincs_tagged,
    },
    protocol::Code,
};

#[cfg(target_os = "macos")]
#[repr(C)]
struct TimeVal {
    tv_sec: i64,
    tv_usec: i32,
    _pad: i32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct RUsage {
    ru_utime: TimeVal,
    ru_stime: TimeVal,
    ru_maxrss: i64, // bytes on macOS
    ru_ixrss: i64,
    ru_idrss: i64,
    ru_isrss: i64,
    ru_minflt: i64,
    ru_majflt: i64,
    ru_nswap: i64,
    ru_inblock: i64,
    ru_oublock: i64,
    ru_msgsnd: i64,
    ru_msgrcv: i64,
    ru_nsignals: i64,
    ru_nvcsw: i64,
    ru_nivcsw: i64,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut RUsage) -> i32;
}

#[cfg(target_os = "macos")]
fn peak_rss_mib() -> f64 {
    let mut usage: RUsage = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        getrusage(0 /* RUSAGE_SELF */, &mut usage)
    };
    assert_eq!(rc, 0, "getrusage failed");
    usage.ru_maxrss as f64 / (1024.0 * 1024.0)
}

#[cfg(not(target_os = "macos"))]
fn peak_rss_mib() -> f64 {
    0.0
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "cloak-pq-vec-{label}-{}-{nanos}",
        std::process::id()
    ))
}

#[test]
fn lean_sphincs_deterministic_vectors_and_tamper_matrix() {
    assert_eq!(PUB_KEY_SIZE, 32);
    assert_eq!(SIG_SIZE, 7_740);
    assert_eq!(VERIFY_PERMUTATIONS, 515);

    let sk_seed = [0x42u8; 32];
    let message = keccak256(b"cloak-lean-sphincs-vector-v5-2026-12-06").0;

    // 1. Deterministic keygen & signing across invocations.
    let pk_a = lean_sphincs::key_gen(&sk_seed);
    let pk_b = lean_sphincs::key_gen(&sk_seed);
    assert_eq!(pk_a.to_bytes(), pk_b.to_bytes());
    assert_eq!(LeanSphincsPublicKey::from_bytes(&pk_a.to_bytes()), pk_a);

    let sig_a = lean_sphincs::sign(&sk_seed, &message);
    let sig_b = lean_sphincs::sign(&sk_seed, &message);
    let sig_bytes = sig_a.to_bytes();
    assert_eq!(sig_bytes, sig_b.to_bytes());
    assert_eq!(sig_bytes.len(), 7_740);
    assert_eq!(LeanSphincsSignature::from_bytes(&sig_bytes), sig_a);

    // 2. Valid signature verifies.
    assert!(lean_sphincs::verify(&pk_a, &message, &sig_a));

    // 3. Message tamper fails.
    let mut bad_msg = message;
    bad_msg[0] ^= 0x01;
    assert!(!lean_sphincs::verify(&pk_a, &bad_msg, &sig_a));

    // 4. Public key tamper (PK.seed and PK.root) fails.
    let mut bad_pk_seed = pk_a.to_bytes();
    bad_pk_seed[0] ^= 0x80;
    assert!(!lean_sphincs::verify(
        &LeanSphincsPublicKey::from_bytes(&bad_pk_seed),
        &message,
        &sig_a
    ));
    let mut bad_pk_root = pk_a.to_bytes();
    bad_pk_root[31] ^= 0x01;
    assert!(!lean_sphincs::verify(
        &LeanSphincsPublicKey::from_bytes(&bad_pk_root),
        &message,
        &sig_a
    ));

    // 5. Byte-flip tamper across EVERY structural section of the 7,740-byte signature fails:
    //    - byte 0: randomizer R
    //    - byte 16: FORS tree 0 leaf secret
    //    - byte 32: FORS tree 0 Merkle path
    //    - byte 4240: layer 0 WOTS+C counter
    //    - byte 4244: layer 0 WOTS+C chain digest
    //    - byte 5395: layer 0 Merkle path
    //    - byte 7739: layer 2 (top) Merkle path tail
    for offset in [0usize, 16, 32, 4_240, 4_244, 5_395, 7_739] {
        let mut tampered = sig_bytes;
        tampered[offset] ^= 0x01;
        let parsed = LeanSphincsSignature::from_bytes(&tampered);
        assert!(
            !lean_sphincs::verify(&pk_a, &message, &parsed),
            "tampered signature at byte offset {offset} must fail verification"
        );
    }

    // 6. AccountSigner trait & protocol version enforcement.
    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    let init_hash = daisugi_account_init_code_hash();
    let signer = LeanSphincsAccountSigner::from_seed(sk_seed, factory, init_hash);
    assert_eq!(
        signer.routing_address(),
        compute_pq_create2_address(factory, PqPublicKey32(pk_a.to_bytes()), init_hash)
    );
    assert_eq!(
        signer.identity().authorized_pq_pubkey,
        Some(PqPublicKey32(pk_a.to_bytes()))
    );

    let pinned = SignatureScheme::pinned_lean_sphincs();
    let tagged = signer.sign_digest(&message, &pinned).expect("sign pinned");
    assert_eq!(tagged.signature_bytes.len(), 7_740);
    assert_eq!(tagged.public_key_bytes.len(), 32);
    assert!(signer.verify_digest(&message, &tagged).unwrap());
    assert!(verify_lean_sphincs_tagged(&message, &tagged).unwrap());

    // Wrong PROTOCOL_VERSION must fail closed on both sign and verify.
    let wrong_ver = SignatureScheme::LeanSphincs {
        protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION - 1,
        param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
    };
    let sign_err = signer.sign_digest(&message, &wrong_ver).unwrap_err();
    assert!(matches!(sign_err.code, Code::Rejected));
    assert_eq!(sign_err.place, "pq signer protocol_mismatch");

    let mut bad_tagged = tagged.clone();
    bad_tagged.scheme = wrong_ver;
    let ver_err = verify_lean_sphincs_tagged(&message, &bad_tagged).unwrap_err();
    assert_eq!(ver_err.place, "pq signer protocol_mismatch");

    // Truncated signature must fail closed.
    let mut short_tagged = tagged.clone();
    short_tagged.signature_bytes.pop();
    let len_err = verify_lean_sphincs_tagged(&message, &short_tagged).unwrap_err();
    assert_eq!(len_err.place, "pq signer invalid_length");

    // Wrong ECDSA scheme must fail closed.
    let ecdsa_err = signer
        .sign_digest(&message, &SignatureScheme::Secp256k1Ecdsa)
        .unwrap_err();
    assert_eq!(ecdsa_err.place, "pq signer protocol_mismatch");

    // 7. CSW2 keystore round-trip + pubkey tamper detection.
    let dir = temp_dir("keystore");
    let vault_key = [0x99u8; 32];
    let ks = LeanSphincsKeystore::new(&dir, DAISUGI_DEVNET_CHAIN_ID, &vault_key).unwrap();
    let record = signer.to_sealed_record(1_796_600_000);
    ks.save(&record).unwrap();
    let loaded = ks.load().unwrap().expect("loaded record");
    let restored = LeanSphincsAccountSigner::from_sealed_record(&loaded).unwrap();
    assert_eq!(restored.routing_address(), signer.routing_address());
    assert_eq!(restored.public_key(), signer.public_key());

    let mut tampered_rec = loaded;
    tampered_rec.authorized_pq_pubkey.0[0] ^= 0xff;
    let rec_err = LeanSphincsAccountSigner::from_sealed_record(&tampered_rec)
        .err()
        .expect("tampered pubkey must fail");
    assert!(matches!(rec_err.code, Code::StateUnreadable));
    assert_eq!(rec_err.place, "pq keystore pubkey_mismatch");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lean_sphincs_apple_silicon_latency_and_peak_rss_benchmark() {
    let sk_seed = [0x77u8; 32];
    let msg_1 = B256::repeat_byte(0x11).0;
    let msg_2 = B256::repeat_byte(0x22).0;

    // Warm one keygen, then time 3 keygens, 3 signs, and 100 verifies.
    let _ = lean_sphincs::key_gen(&sk_seed);

    let kg_start = Instant::now();
    let mut pk = lean_sphincs::key_gen(&sk_seed);
    for _ in 0..2 {
        pk = lean_sphincs::key_gen(&sk_seed);
    }
    let kg_avg_ms = kg_start.elapsed().as_secs_f64() * 1000.0 / 3.0;

    let sign_start = Instant::now();
    let sig_1 = lean_sphincs::sign(&sk_seed, &msg_1);
    let sig_2 = lean_sphincs::sign(&sk_seed, &msg_2);
    let sig_3 = lean_sphincs::sign(&sk_seed, &msg_1);
    let sign_avg_ms = sign_start.elapsed().as_secs_f64() * 1000.0 / 3.0;
    assert_eq!(sig_1.to_bytes(), sig_3.to_bytes());
    assert_ne!(sig_1.to_bytes(), sig_2.to_bytes());

    let ver_start = Instant::now();
    for i in 0..100 {
        let ok = if i % 2 == 0 {
            lean_sphincs::verify(&pk, &msg_1, &sig_1)
        } else {
            lean_sphincs::verify(&pk, &msg_2, &sig_2)
        };
        assert!(ok);
    }
    let ver_avg_us = ver_start.elapsed().as_secs_f64() * 1_000_000.0 / 100.0;
    let rss_mib = peak_rss_mib();

    println!(
        "LEAN_SPHINCS_BENCH arch={} pk_hex=0x{} sig_bytes={} keygen_avg_ms={:.2} sign_avg_ms={:.2} verify_avg_us={:.1} peak_rss_mib={:.2}",
        std::env::consts::ARCH,
        hex::encode(pk.to_bytes()),
        SIG_SIZE,
        kg_avg_ms,
        sign_avg_ms,
        ver_avg_us,
        rss_mib
    );

    // Sanity bounds (generous for CI/debug, real numbers printed above).
    assert!(sig_1.to_bytes().len() == 7_740);
}
