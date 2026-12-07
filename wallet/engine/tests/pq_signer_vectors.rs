//! Deterministic test vectors, tamper rejection, keystore round-trip, and
//! Apple Silicon latency + peak RSS benchmarks for Cloak's Keccak-256 `LeanSPHINCS` signer.

mod support;

use std::{fs, time::Instant};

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
use support::temp_dir;

#[cfg(target_os = "macos")]
fn peak_rss_mib() -> f64 {
    #[repr(C)]
    struct TimeVal { tv_sec: i64, tv_usec: i32, _pad: i32 }
    #[repr(C)]
    struct RUsage {
        ru_utime: TimeVal, ru_stime: TimeVal, ru_maxrss: i64, _rest: [i64; 13],
    }
    unsafe extern "C" { fn getrusage(who: i32, usage: *mut RUsage) -> i32; }
    let mut u: RUsage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { getrusage(0, &mut u) }, 0, "getrusage failed");
    u.ru_maxrss as f64 / (1024.0 * 1024.0)
}

#[cfg(not(target_os = "macos"))]
fn peak_rss_mib() -> f64 { 0.0 }

#[test]
fn lean_sphincs_deterministic_vectors_and_tamper_matrix() {
    assert_eq!((PUB_KEY_SIZE, SIG_SIZE, VERIFY_PERMUTATIONS), (32, 7_740, 515));

    let sk_seed = [0x42u8; 32];
    let message = keccak256(b"cloak-lean-sphincs-vector-v5-2026-12-06").0;

    let pk_a = lean_sphincs::key_gen(&sk_seed);
    assert_eq!(pk_a.to_bytes(), lean_sphincs::key_gen(&sk_seed).to_bytes());
    assert_eq!(LeanSphincsPublicKey::from_bytes(&pk_a.to_bytes()), pk_a);

    let sig_a = lean_sphincs::sign(&sk_seed, &message);
    let sig_bytes = sig_a.to_bytes();
    assert_eq!(sig_bytes, lean_sphincs::sign(&sk_seed, &message).to_bytes());
    assert_eq!(sig_bytes.len(), 7_740);
    assert_eq!(LeanSphincsSignature::from_bytes(&sig_bytes), sig_a);
    assert!(lean_sphincs::verify(&pk_a, &message, &sig_a));

    let mut bad_msg = message;
    bad_msg[0] ^= 0x01;
    assert!(!lean_sphincs::verify(&pk_a, &bad_msg, &sig_a));

    for (idx, mask) in [(0usize, 0x80u8), (31, 0x01)] {
        let mut bad_pk = pk_a.to_bytes();
        bad_pk[idx] ^= mask;
        assert!(!lean_sphincs::verify(&LeanSphincsPublicKey::from_bytes(&bad_pk), &message, &sig_a));
    }

    for offset in [0usize, 16, 32, 4_240, 4_244, 5_395, 7_739] {
        let mut tampered = sig_bytes;
        tampered[offset] ^= 0x01;
        assert!(!lean_sphincs::verify(&pk_a, &message, &LeanSphincsSignature::from_bytes(&tampered)));
    }

    let factory: Address = DAISUGI_NATIVE_FACTORY.parse().unwrap();
    let init_hash = daisugi_account_init_code_hash();
    let signer = LeanSphincsAccountSigner::from_seed(sk_seed, factory, init_hash);
    assert_eq!(signer.routing_address(), compute_pq_create2_address(factory, PqPublicKey32(pk_a.to_bytes()), init_hash));
    assert_eq!(signer.identity().authorized_pq_pubkey, Some(PqPublicKey32(pk_a.to_bytes())));

    let tagged = signer.sign_digest(&message, &SignatureScheme::pinned_lean_sphincs()).unwrap();
    assert_eq!((tagged.signature_bytes.len(), tagged.public_key_bytes.len()), (7_740, 32));
    assert!(signer.verify_digest(&message, &tagged).unwrap() && verify_lean_sphincs_tagged(&message, &tagged).unwrap());

    let wrong_ver = SignatureScheme::LeanSphincs {
        protocol_version: PINNED_LEAN_VM_PROTOCOL_VERSION - 1,
        param_profile: LeanSphincsParamProfile::KeccakN16W2V64T128H8810F24A10,
    };
    let sign_err = signer.sign_digest(&message, &wrong_ver).unwrap_err();
    assert!(matches!(sign_err.code, Code::Rejected) && sign_err.place == "pq signer protocol_mismatch");

    let mut bad_tagged = tagged.clone();
    bad_tagged.scheme = wrong_ver;
    assert_eq!(verify_lean_sphincs_tagged(&message, &bad_tagged).unwrap_err().place, "pq signer protocol_mismatch");

    let mut short_tagged = tagged;
    short_tagged.signature_bytes.pop();
    assert_eq!(verify_lean_sphincs_tagged(&message, &short_tagged).unwrap_err().place, "pq signer invalid_length");
    assert_eq!(signer.sign_digest(&message, &SignatureScheme::Secp256k1Ecdsa).unwrap_err().place, "pq signer protocol_mismatch");

    let dir = temp_dir("cloak-pq-vec-keystore");
    let ks = LeanSphincsKeystore::new(&dir, DAISUGI_DEVNET_CHAIN_ID, &[0x99u8; 32]).unwrap();
    ks.save(&signer.to_sealed_record(1_796_600_000)).unwrap();
    let loaded = ks.load().unwrap().expect("loaded record");
    let restored = LeanSphincsAccountSigner::from_sealed_record(&loaded).unwrap();
    assert_eq!((restored.routing_address(), restored.public_key()), (signer.routing_address(), signer.public_key()));

    let mut tampered_rec = loaded;
    tampered_rec.authorized_pq_pubkey.0[0] ^= 0xff;
    let rec_err = LeanSphincsAccountSigner::from_sealed_record(&tampered_rec).err().expect("tampered pubkey");
    assert!(matches!(rec_err.code, Code::StateUnreadable) && rec_err.place == "pq keystore pubkey_mismatch");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lean_sphincs_apple_silicon_latency_and_peak_rss_benchmark() {
    let sk_seed = [0x77u8; 32];
    let (msg_1, msg_2) = (B256::repeat_byte(0x11).0, B256::repeat_byte(0x22).0);
    let _ = lean_sphincs::key_gen(&sk_seed);

    let kg_start = Instant::now();
    let mut pk = lean_sphincs::key_gen(&sk_seed);
    for _ in 0..2 {
        pk = lean_sphincs::key_gen(&sk_seed);
    }
    let kg_avg_ms = kg_start.elapsed().as_secs_f64() * 1000.0 / 3.0;

    let sign_start = Instant::now();
    let (sig_1, sig_2, sig_3) = (
        lean_sphincs::sign(&sk_seed, &msg_1),
        lean_sphincs::sign(&sk_seed, &msg_2),
        lean_sphincs::sign(&sk_seed, &msg_1),
    );
    let sign_avg_ms = sign_start.elapsed().as_secs_f64() * 1000.0 / 3.0;
    assert_eq!(sig_1.to_bytes(), sig_3.to_bytes());
    assert_ne!(sig_1.to_bytes(), sig_2.to_bytes());

    let ver_start = Instant::now();
    for i in 0..100 {
        assert!(if i % 2 == 0 { lean_sphincs::verify(&pk, &msg_1, &sig_1) } else { lean_sphincs::verify(&pk, &msg_2, &sig_2) });
    }
    let ver_avg_us = ver_start.elapsed().as_secs_f64() * 1_000_000.0 / 100.0;
    println!(
        "LEAN_SPHINCS_BENCH arch={} pk_hex=0x{} sig_bytes={} keygen_avg_ms={:.2} sign_avg_ms={:.2} verify_avg_us={:.1} peak_rss_mib={:.2}",
        std::env::consts::ARCH, hex::encode(pk.to_bytes()), SIG_SIZE, kg_avg_ms, sign_avg_ms, ver_avg_us, peak_rss_mib()
    );
    assert_eq!(sig_1.to_bytes().len(), 7_740);
}
