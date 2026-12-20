use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Instant;

use cloak_core::memory_governor::{HeavyModelKind, MemoryGovernor};
#[cfg(target_os = "macos")]
use cloak_core::privacy_shield::{PrivacyShield, RedactionMap};
#[cfg(target_os = "macos")]
use cloak_core::seal::{check_prover_memory_with_reserved, review_draft};
use cloak_core::seal::{
    BACKUP_WARNING, MAX_CLI_OUTPUT_BYTES, PROVER_MIN_HEADROOM_BYTES, SEAL_ADDRESS_LEN,
    SEAL_MAINNET_AUDITED, SEPOLIA_CHAIN_ID, SEPOLIA_DEFAULT_RPC_URL, SEPOLIA_DEPLOYMENT_BLOCK,
    SEPOLIA_POOL, SEPOLIA_RFQ_ADAPTER, SealAction, build_cli_invocation,
    build_loopback_rpc_seatbelt_profile, build_seatbelt_profile, canonical_sepolia_config_json,
    check_prover_memory, enforce_network_policy, parse_balance_envelope, parse_cli_envelope,
    redact_seal_secrets, registry_snapshot, reject_http_redirect_status,
    validate_deployment_config, validate_endpoint_url, validate_seal_address,
    write_encrypted_backup_atomic,
};
#[cfg(target_os = "macos")]
use cloak_core::seal_exec::{
    SealExecuteRequest, cancel_work_dir_executions, execute_confined, verify_backup_file,
};
use cloak_core::seal_exec::{
    prepare_owner_only_dir, rpc_method_allowed, sweep_stale_ephemeral_files, verify_pinned_binary,
};
use cloak_core::security_profile::SecurityProfile;
use serde_json::json;
use sha2::{Digest as _, Sha256};

// Official upstream SPEC §4.13 valid test vector ("abandon ... art" synthetic test account, zero funds).
const VALID_SEAL_ADDRESS: &str = "SEAL_AMMrbCLypqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUOYDGxellJGVbtUewSCxeCCHDPhPtqoBwoIPYcdkRcmuSTgnqrpomURUoIAwVBqtONXayzkMvLKgVPDqiGITFNyhCIQNfCPyHIIZvgBaOWbmDyFwZgAtEASfxNgnRnmLfnvuUGJmtBsnbvGZEkTJHNxSXdDFTSkBtjObVMKqSXzAVhJljiaXsXOrMmHypmvfGzWwFvgLMyHyMMfwGGnYNhMfhgpiibLOZflhpQyTtFXmGAPJwgRyZJHOcqOlTuKfSBeqntEOHhQKvKFyRmPIlVWhRqRYKArNYyuPLSHvMXDsRQivYXqAdTRwALTfUpjMvQcDMAgSSrYvmrUvvgIGEmRwDscTMhfQZDPBynpmmJkcBhgCHbhRWpRmrWgroWrzOutrgWnKWnVmbovujGrfDCokrWnFLCMfRfxzvffeAXNXXqzDefVlIoMFwTUWIGAeuHRUieGtCXBgWgaHIwwGNCayaxHKWXIntiWYQDIUGnefrnSOyBPCpBnnAFGDrUmMjLXOGQpdvrrwKkbcxboaiuSPZqCXWdSkImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCMxLvVFMNOENcFlfXKncePWhkICskhbJBiUsRbnJUMbkXlJnidmCDy";

// Upstream rejected vector: low-order X25519 key (passes prefix, length, alphabet, Luhn, block, suite, checksum, field, ML-KEM).
const REJECTED_LOW_ORDER_X25519: &str = "SEAL_AMMrbCLypqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUOYDGxellJGVbtUewSCxeCCHDPhPtqoBwoIPYcdkRcmuSTgnqrpomURUoIAwVBqtONXayzkMvLKgVPDqiGITFNyhCIQNfCPyHIIZvgBaOWbmDyFwZgAtEASfxNgnRnmLfnvuUGJmtBsnbvGZEkTJHNxSXdDFTSkBtjObVMKqSXzAVhJljiaXsXOrMmHypmvfGzWwFvgLMyHyMMfwGGnYNhMfhgpiibLOZflhpQyTtFXmGAPJwgRyZJHOcqOlTuKfSBeqntEOHhQKvKFyRmPIlVWhRqRYKArNYyuPLSHvMXDsRQivYXqAdTRwALTfUpjMvQcDMAgSSrYvmrUvvgIGEmRwDscTMhfQZDPBynpmmJkcBhgCHbhRWpRmrWgroWrzOutrgWnKWnVmbovujGrfDCokrWnFLCMfRfxzvffeAXNXXqzDefVlIoMFwTUWIGAeuHRUieGtCXBgWgaHIwwGNCayaxHKWXIntiWYQDIUGnefrnSOyBPCpBnnAFGDrUmMjLXOGQpdvrrwKkbcxboaiuSPZqCXWdSkImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABndLQCHO";

// Upstream rejected vector: pk limb equal to KoalaBear p (0x7f000001).
const REJECTED_PK_FIELD: &str = "SEAL_ANHUzVIyZqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUOYDGxellJGVbtUewSCxeCCHDPhPtqoBwoIPYcdkRcmuSTgnqrpomURUoIAwVBqtONXayzkMvLKgVPDqiGITFNyhCIQNfCPyHIIZvgBaOWbmDyFwZgAtEASfxNgnRnmLfnvuUGJmtBsnbvGZEkTJHNxSXdDFTSkBtjObVMKqSXzAVhJljiaXsXOrMmHypmvfGzWwFvgLMyHyMMfwGGnYNhMfhgpiibLOZflhpQyTtFXmGAPJwgRyZJHOcqOlTuKfSBeqntEOHhQKvKFyRmPIlVWhRqRYKArNYyuPLSHvMXDsRQivYXqAdTRwALTfUpjMvQcDMAgSSrYvmrUvvgIGEmRwDscTMhfQZDPBynpmmJkcBhgCHbhRWpRmrWgroWrzOutrgWnKWnVmbovujGrfDCokrWnFLCMfRfxzvffeAXNXXqzDefVlIoMFwTUWIGAeuHRUieGtCXBgWgaHIwwGNCayaxHKWXIntiWYQDIUGnefrnSOyBPCpBnnAFGDrUmMjLXOGQpdvrrwKkbcxboaiuSPZqCXWdSkImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCMxLvVFMNOENcFlfXKncePWhkICskhbJBiUsRbnJUMbkXlJfdnOELs";

// Upstream rejected vector: packed ML-KEM polynomial >= 3329^256.
const REJECTED_MLKEM_POLY: &str = "SEAL_AMMrbCLypqOBCipoVJeNLbPaNDTGnuCjbLDtVoXFXEebLFUmWnZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvuCXQiWsvZvtAOSGNccImvVwfvwJVCxMgBkPDNHCWufstPFhiHePMQNRNVAMelbLlpIiPKsigLbcxkJEddFjMExukZeHROvXCFBZgdRyRLRUZNvtsfIMWWxBoCgHaTXJvWYlhwunCZFRhTMzFKviUFzuuWAWVcOCmusaqvAsiURknDsMOhaTkbvgpwMUmVjZZPaRkDUOeytFYoeiQSuiuZhkhSmEzJEEpWUsvYdixVUtuZlLxyhpWhsYOAgJyFZUuZIPLTEtvXHqkAtcoQnscuhVbjCCbbwIFOmBWntgoCLTzQTsrwhGNTYXJRxEDzINYGxEtVvNoAebSYDUQurHelZUoVDtHNsdSATwLsMBJzcplLXewWEGQSPEJwLBIOlKnRBXwNSDSAnZFjMFdaOmlCtlfKuJwciqYNLZAPNjQbNksXMsRaIUiPiKyRoFvyquxITEppqdmciPtipFmAOYTFlEMJfVOjjHWcFsiBZbXNOzZIKhMZbFjzTFNYaTGElRjpoNnKtFxrCeYruelZNohPqKyxNTzplLDwVoTSYXbIcjAFVKynnFyVRbxUoNdWzMtHGJvjCoKhrkkVnGvKGrGRaKibCKbNNEsDyRSveppOuWbYSbQcyGkOzyBlUQcVcDYzJbKbMbaEQzfRbNDAKNMmYOeHUYQLtxuyYIuZWVRNFMVqWFNGnIQMynFWPBuKsWVfLDqZiNOxzjnPDFDhJvMDgDtKiShAceusIKOiBmQWkVrOFZYZRJTsVZrWfrTNvIlGEktylgjHUIrZCbrlTxSNmCgBSWcTEMlKbCOnkYODrZFXuHTPFDEJcEKQTGHSyBtfZdUpXRsrLcTWQPIRjIduJYadvGTfWTjkzcNDDgVFHEPVDZgqudugHGNIENJpYsCUXXefSXeSOXqUNYKnJzYkXXWgWkGyDcxFoRtwIVXDYAvfMjyLXyjHqBhVVgFwePmelzStnsvZoygDrZtHjNrTkPNJhpxYBzLAgumNXRkNrdjedhoFRxEmzYESDZdWLjcPNKsZOylusEyxkClYGNShVnPXebRLSoMOnHZBMtedawUUeAcvniVUbHVIvRJzzSBMGqDfzHviXKvRmGCNzwiGiUjWCfPEhFODfYIwEwCMxLvVFMNOENcFlfXKncePWhkICskhbJBiUsRbnJUMbkXlJBZtsCwz";

fn valid_sepolia_config_json() -> String {
    let pins: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../reference/seal-sepolia-pins.v1.json"
    ))
    .unwrap();
    json!({
        "version": 1,
        "deploymentId": pins["deploymentId"],
        "chainId": SEPOLIA_CHAIN_ID,
        "rpcUrl": SEPOLIA_DEFAULT_RPC_URL,
        "relayerUrl": pins["relayerUrl"],
        "rpcPolicy": {
            "checkpoint": {
                "number": SEPOLIA_DEPLOYMENT_BLOCK,
                "hash": pins["checkpointHash"]
            }
        },
        "pool": SEPOLIA_POOL,
        "sealPool": {
            "chainId": SEPOLIA_CHAIN_ID,
            "fromBlock": SEPOLIA_DEPLOYMENT_BLOCK,
            "pool": SEPOLIA_POOL,
            "codeHashes": pins["codeHashes"]
        }
    })
    .to_string()
}

fn valid_relayer_pins_json() -> String {
    let cfg: serde_json::Value = serde_json::from_str(&valid_sepolia_config_json()).unwrap();
    json!({
        "version": 1,
        "chainId": SEPOLIA_CHAIN_ID,
        "pool": SEPOLIA_POOL,
        "codeHashes": cfg["sealPool"]["codeHashes"]
    })
    .to_string()
}

#[test]
fn sepolia_config_and_relayer_pins_validate_and_mainnet_is_hard_blocked() {
    const {
        assert!(!SEAL_MAINNET_AUDITED);
    }
    let summary = validate_deployment_config(
        &valid_sepolia_config_json(),
        Some(&valid_relayer_pins_json()),
    )
    .unwrap();
    assert_eq!(summary.chain_id, SEPOLIA_CHAIN_ID);
    assert_eq!(summary.from_block, SEPOLIA_DEPLOYMENT_BLOCK);
    assert!(summary.relayer_pins_verified);
    assert_eq!(summary.rpc_host, "ethereum-sepolia.publicnode.com");
    assert_eq!(summary.relayer_host.as_deref(), Some("intent.sealpool.app"));

    // Mainnet hard-block
    let mainnet_cfg = valid_sepolia_config_json().replace("11155111", "1");
    let err = validate_deployment_config(&mainnet_cfg, None).unwrap_err();
    assert_eq!(err.code, "seal_mainnet_blocked");

    // Arbitrary other chain blocked
    let arb_cfg = valid_sepolia_config_json().replace("11155111", "8453");
    assert_eq!(
        validate_deployment_config(&arb_cfg, None).unwrap_err().code,
        "seal_unsupported_chain"
    );

    // Tampered codeHash blocked
    let bad_hash = valid_sepolia_config_json().replace(
        "0x4244f17c23e290c0a910833e01bce82a93856505f818885e7bd726a5ed572830",
        "0x0000000000000000000000000000000000000000000000000000000000000001",
    );
    assert_eq!(
        validate_deployment_config(&bad_hash, None)
            .unwrap_err()
            .code,
        "seal_pin_mismatch"
    );

    // Tampered relayer pins blocked
    let bad_pins = valid_relayer_pins_json().replace(
        "0x7e217d2e1ebc11a2aed039dc513c67ba21ed950b172b9261c6dc1974021867a6",
        "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
    );
    assert_eq!(
        validate_deployment_config(&valid_sepolia_config_json(), Some(&bad_pins))
            .unwrap_err()
            .code,
        "seal_pin_mismatch"
    );
}

#[test]
fn upstream_spec_413_seal_address_vectors_validate_and_reject_exact_failure_classes() {
    let ok = validate_seal_address(VALID_SEAL_ADDRESS).unwrap();
    assert_eq!(ok.suite, 0x02);
    assert_eq!(ok.length, SEAL_ADDRESS_LEN);
    assert_eq!(
        ok.pk_hex,
        "0x53757ca4405e8a7773deb44f7571d2ae13f1023a1a7fcfa23b8271e40625df1f"
    );
    assert!(ok.fingerprint.starts_with("SEAL "));

    // Prefix checks
    assert_eq!(
        validate_seal_address(&VALID_SEAL_ADDRESS[5..])
            .unwrap_err()
            .code,
        "seal_address_prefix"
    );
    assert_eq!(
        validate_seal_address(&VALID_SEAL_ADDRESS.replacen("SEAL_", "seal_", 1))
            .unwrap_err()
            .code,
        "seal_address_prefix"
    );
    // Length checks
    assert_eq!(
        validate_seal_address(&VALID_SEAL_ADDRESS[..SEAL_ADDRESS_LEN - 1])
            .unwrap_err()
            .code,
        "seal_address_length"
    );
    assert_eq!(
        validate_seal_address(&format!("{VALID_SEAL_ADDRESS} "))
            .unwrap_err()
            .code,
        "seal_address_length"
    );
    // Alphabet / bidi checks
    let mut bad_alpha = VALID_SEAL_ADDRESS.to_string();
    bad_alpha.replace_range(10..11, "7");
    assert_eq!(
        validate_seal_address(&bad_alpha).unwrap_err().code,
        "seal_address_alphabet"
    );
    assert_eq!(
        validate_seal_address(&format!("SEAL_\u{202E}{}", &VALID_SEAL_ADDRESS[5..]))
            .unwrap_err()
            .code,
        "seal_address_alphabet"
    );
    // Check letter (Luhn mod 52) typo detection
    let mut bad_luhn = VALID_SEAL_ADDRESS.to_string();
    bad_luhn.replace_range(SEAL_ADDRESS_LEN - 1..SEAL_ADDRESS_LEN, "z");
    assert_eq!(
        validate_seal_address(&bad_luhn).unwrap_err().code,
        "seal_address_check"
    );
    // Canonical KoalaBear pk field element check
    assert_eq!(
        validate_seal_address(REJECTED_PK_FIELD).unwrap_err().code,
        "seal_address_field"
    );
    // Packed ML-KEM polynomial out-of-range check
    assert_eq!(
        validate_seal_address(REJECTED_MLKEM_POLY).unwrap_err().code,
        "seal_address_key"
    );
    // Low-order X25519 key check
    assert_eq!(
        validate_seal_address(REJECTED_LOW_ORDER_X25519)
            .unwrap_err()
            .code,
        "seal_address_key"
    );
}

#[test]
fn network_ssrf_tor_offline_and_redirect_guards_fail_closed() {
    // LocalOnly & Offline hard-block
    assert_eq!(
        enforce_network_policy(
            SecurityProfile::LocalOnly,
            false,
            Some("socks5h://127.0.0.1:9050"),
            SEPOLIA_DEFAULT_RPC_URL
        )
        .unwrap_err()
        .code,
        "seal_offline_blocked"
    );
    assert_eq!(
        enforce_network_policy(
            SecurityProfile::PrivateCloud,
            true,
            Some("socks5h://127.0.0.1:9050"),
            SEPOLIA_DEFAULT_RPC_URL
        )
        .unwrap_err()
        .code,
        "seal_offline_blocked"
    );
    // Missing or non-loopback Tor blocked
    assert_eq!(
        enforce_network_policy(
            SecurityProfile::AnonCloud,
            false,
            None,
            SEPOLIA_DEFAULT_RPC_URL
        )
        .unwrap_err()
        .code,
        "seal_needs_tor"
    );
    assert_eq!(
        enforce_network_policy(
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://evil.example:9050"),
            SEPOLIA_DEFAULT_RPC_URL
        )
        .unwrap_err()
        .code,
        "seal_needs_tor"
    );
    // SSRF, credentials, clearnet HTTP, IP literals, unpinned hosts all blocked
    for bad in [
        "http://ethereum-sepolia-rpc.publicnode.com",
        "https://user:pass@ethereum-sepolia-rpc.publicnode.com",
        "https://127.0.0.1:8545",
        "https://169.254.169.254/latest/meta-data",
        "https://[::ffff:127.0.0.1]/rpc",
        "https://100.64.0.1/rpc",
        "https://evil-sepolia-rpc.example.com",
    ] {
        let code = validate_endpoint_url(bad, false).unwrap_err().code;
        assert!(
            matches!(code, "seal_invalid_url" | "seal_ssrf_blocked"),
            "{bad} -> {code}"
        );
    }
    // Redirect refusal
    for status in [301, 302, 303, 307, 308] {
        assert_eq!(
            reject_http_redirect_status(status).unwrap_err().code,
            "seal_redirect_blocked"
        );
    }
    assert!(reject_http_redirect_status(200).is_ok());
}

#[test]
fn json_envelope_parser_handles_malformed_oversized_and_redacts_secrets() {
    // Oversized rejected
    let huge = " ".repeat(MAX_CLI_OUTPUT_BYTES + 1);
    assert_eq!(
        parse_cli_envelope(&huge).unwrap_err().code,
        "seal_output_too_large"
    );

    // Malformed / wrong schema / ambiguous rejected
    assert_eq!(
        parse_cli_envelope("").unwrap_err().code,
        "seal_invalid_envelope"
    );
    assert_eq!(
        parse_cli_envelope("{not json").unwrap_err().code,
        "seal_invalid_envelope"
    );
    assert_eq!(
        parse_cli_envelope(r#"{"schemaVersion":2,"ok":true,"data":{}}"#)
            .unwrap_err()
            .code,
        "seal_unsupported_schema"
    );
    assert_eq!(
        parse_cli_envelope(
            r#"{"schemaVersion":1,"ok":true,"data":{},"error":{"code":"x","message":"y"}}"#
        )
        .unwrap_err()
        .code,
        "seal_invalid_envelope"
    );

    // Strips `words` field if ever emitted by `account new`
    let stripped = parse_cli_envelope(r#"{"schemaVersion":1,"ok":true,"data":{"address":"0x1234","words":"abandon abandon abandon"}}"#).unwrap();
    assert!(stripped.get("words").is_none());
    assert_eq!(stripped["address"], "0x1234");

    // Secret redaction on CLI errors: private key hex, env vars, 24-word mnemonic, bidi
    let leaked_key = r#"{"schemaVersion":1,"ok":false,"error":{"code":"command_failed","message":"bad key 0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa in SEAL_SENDER_PRIVATE_KEY=secret"}}"#;
    let err = parse_cli_envelope(leaked_key).unwrap_err();
    assert_eq!(err.code, "seal_cli_error");
    assert!(!err.message.contains("aaaaaaaaaaaaaaaa"));
    assert!(!err.message.contains("SEAL_SENDER_PRIVATE_KEY"));

    let leaked_mnemonic = redact_seal_secrets(
        "failed importing abandon ability able about above absent absorb abstract absurd abuse access accident account accuse achieve acid acoustic acquire across act action actor actress actual",
    );
    assert!(!leaked_mnemonic.contains("abandon"));
    assert!(leaked_mnemonic.to_ascii_lowercase().contains("redacted"));

    // Balance envelope splits idle vs Aave V3 earn and tracks reserved notes & payments
    let bal_json = json!({
        "schemaVersion": 1,
        "ok": true,
        "data": {
            "block": "12315600",
            "blockHash": "0xabcd",
            "balances": [
                { "position": { "id": "0x00", "token": "0x00", "symbol": "ETH", "decimals": 18, "mode": "idle" }, "shares": "100000000000000000", "assets": "100000000000000000" },
                { "position": { "id": "0x01", "token": "0x94a9", "symbol": "USDC", "decimals": 6, "mode": "aave" }, "shares": "50000000", "assets": "50250000" }
            ],
            "notes": [
                { "position": "0x00", "commitment": "1", "shares": "100", "reserved": false },
                { "position": "0x01", "commitment": "2", "shares": "50", "reserved": true }
            ],
            "payments": [
                { "direction": "outgoing", "status": "pending", "commitment": "99", "position": "0x01", "shares": "1000000", "source": "sent" }
            ]
        }
    })
    .to_string();
    let snap = parse_balance_envelope(&bal_json).unwrap();
    assert_eq!(snap.idle_balances.len(), 1);
    assert_eq!(snap.aave_earn_balances.len(), 1);
    assert_eq!(snap.aave_earn_balances[0].mode, "aave");
    assert_eq!(snap.note_count, 2);
    assert_eq!(snap.reserved_note_count, 1);
    assert_eq!(snap.payments.len(), 1);
}

#[test]
fn cli_builder_touch_id_seatbelt_memory_governor_and_backup_o_nofollow() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    fs::create_dir_all(&work).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&work, fs::Permissions::from_mode(0o700)).unwrap();
    let cfg = work.join("testnet-config.json");
    let db = work.join("seal-wallet.json");
    let kf = work.join("signer.key");
    let out = work.join("payment.json");
    let backup = work.join("account-backup.json");

    // --execute rejected without Touch ID
    let no_tid = build_cli_invocation(
        &SealAction::PaymentSend {
            position: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave".into(),
            shares: "1000000".into(),
            recipient_seal: VALID_SEAL_ADDRESS.into(),
            output_path: out.to_str().unwrap().into(),
            direct_final: true,
            execute: true,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        cfg.to_str().unwrap(),
        db.to_str().unwrap(),
        kf.to_str().unwrap(),
        work.to_str().unwrap(),
        false,
        16 * (1 << 30),
    )
    .unwrap_err();
    assert_eq!(no_tid.code, "seal_touch_id_required");

    // Confirmed direct payment produces exact arg-array with --direct and --execute
    let inv = build_cli_invocation(
        &SealAction::PaymentSend {
            position: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave".into(),
            shares: "1000000".into(),
            recipient_seal: VALID_SEAL_ADDRESS.into(),
            output_path: out.to_str().unwrap().into(),
            direct_final: true,
            execute: true,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        cfg.to_str().unwrap(),
        db.to_str().unwrap(),
        kf.to_str().unwrap(),
        work.to_str().unwrap(),
        true,
        16 * (1 << 30),
    )
    .unwrap();
    assert_eq!(inv.argv[0], "--json");
    assert!(inv.argv.contains(&"--direct".to_string()));
    assert!(inv.argv.contains(&"--execute".to_string()));
    assert!(inv.disclosures.iter().any(|d| d.contains(BACKUP_WARNING)));
    #[cfg(unix)]
    {
        assert!(inv.seatbelt_profile.contains("(deny network*)"));
        assert!(inv.seatbelt_profile.contains("(deny file-write*)"));
    }

    // Real macOS Seatbelt profile execution check
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", &inv.seatbelt_profile, "/usr/bin/true"])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "Seatbelt profile failed: {}",
            inv.seatbelt_profile
        );
    }

    // Wrong RFQ adapter rejected
    let bad_rfq = build_cli_invocation(
        &SealAction::RfqLegPreview {
            sell_position: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave".into(),
            buy_position: "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0:aave".into(),
            shares: "5000000".into(),
            to_precommitment: "0x1111111111111111111111111111111111111111111111111111111111111111"
                .into(),
            trade_hash: "0x2222222222222222222222222222222222222222222222222222222222222222".into(),
            adapter: "0x0000000000000000000000000000000000000001".into(),
            deadline: 1_900_000_000,
            execute: false,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        cfg.to_str().unwrap(),
        db.to_str().unwrap(),
        kf.to_str().unwrap(),
        work.to_str().unwrap(),
        false,
        16 * (1 << 30),
    )
    .unwrap_err();
    assert_eq!(bad_rfq.code, "seal_pin_mismatch");

    // Pinned Sepolia RFQ dry-run succeeds with honest maker disclosure
    let ok_rfq = build_cli_invocation(
        &SealAction::RfqLegPreview {
            sell_position: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave".into(),
            buy_position: "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0:aave".into(),
            shares: "5000000".into(),
            to_precommitment: "0x1111111111111111111111111111111111111111111111111111111111111111"
                .into(),
            trade_hash: "0x2222222222222222222222222222222222222222222222222222222222222222".into(),
            adapter: SEPOLIA_RFQ_ADAPTER.into(),
            deadline: 1_900_000_000,
            execute: false,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        cfg.to_str().unwrap(),
        db.to_str().unwrap(),
        kf.to_str().unwrap(),
        work.to_str().unwrap(),
        false,
        16 * (1 << 30),
    )
    .unwrap();
    assert!(
        ok_rfq
            .disclosures
            .iter()
            .any(|d| d.contains("RFQ Maker Visibility"))
    );

    // Valid upstream AES-256-GCM seal-account envelope: 12-byte base64 nonce + >=17-byte base64 ciphertext
    let payload = br#"{"format":"seal-account","stack":"hash-based","nonce":"AQIDBAUGBwgJCgsM","ciphertext":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="}"#;
    #[cfg(unix)]
    {
        // Symlink backup target MUST be rejected fail-closed
        let real_target = work.join("real.txt");
        fs::write(&real_target, b"untouched").unwrap();
        let sym_dest = work.join("symlink-backup.json");
        symlink(&real_target, &sym_dest).unwrap();
        let sym_err = write_encrypted_backup_atomic(sym_dest.to_str().unwrap(), payload).unwrap_err();
        assert_eq!(sym_err.code, "seal_symlink_rejected");
        assert_eq!(fs::read(&real_target).unwrap(), b"untouched");
    }

    // Placeholder / non-AES-GCM / extra-field backup payloads MUST be rejected fail-closed
    for bad_backup in [
        br#"{"format":"plaintext"}"#.as_slice(),
        br#"{"format":"seal-account","stack":"hash-based","nonce":"pending-cli-export","ciphertext":"require-staged-seal-cli"}"#,
        br#"{"format":"seal-account","stack":"hash-based","nonce":"AAAA","ciphertext":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="}"#,
        br#"{"format":"seal-account","stack":"hash-based","nonce":"AQIDBAUGBwgJCgsM","ciphertext":"short"}"#,
        br#"{"format":"seal-account","stack":"hash-based","nonce":"AQIDBAUGBwgJCgsM","ciphertext":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","extra":1}"#,
    ] {
        assert_eq!(
            write_encrypted_backup_atomic(backup.to_str().unwrap(), bad_backup)
                .unwrap_err()
                .code,
            "seal_invalid_backup"
        );
    }

    // Valid encrypted backup written atomically with 0600 permissions
    let receipt = write_encrypted_backup_atomic(backup.to_str().unwrap(), payload).unwrap();
    assert_eq!(receipt.mode_octal, "0600");
    assert_eq!(receipt.format, "seal-account");
    #[cfg(unix)]
    {
        let perms = fs::symlink_metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(perms, 0o600);
    }

    // Seatbelt always rejects backslashes on every OS (SBPL injection protection)
    assert_eq!(
        build_seatbelt_profile(r"C:\tmp\bad", "socks5h://127.0.0.1:9050")
            .unwrap_err()
            .code,
        "seal_unsafe_path"
    );
    // Seatbelt rejects plain socks5:// (DNS leak risk) and allows socks5h:// only
    #[cfg(unix)]
    {
        assert_eq!(
            build_seatbelt_profile(work.to_str().unwrap(), "socks5://127.0.0.1:9050")
                .unwrap_err()
                .code,
            "seal_needs_tor"
        );
        assert!(
            build_seatbelt_profile(work.to_str().unwrap(), "socks5h://127.0.0.1:9050").is_ok()
        );
    }

    // Post-canonicalization Seatbelt metacharacter guard: symlink target containing `"` or `)` rejected
    #[cfg(unix)]
    {
        let evil_target = work.join(r#"bad"quote)dir"#);
        fs::create_dir_all(&evil_target).unwrap();
        let benign_link = work.join("tor-link.sock");
        symlink(&evil_target, &benign_link).unwrap();
        assert_eq!(
            build_seatbelt_profile(
                work.to_str().unwrap(),
                &format!("unix:{}", benign_link.display())
            )
            .unwrap_err()
            .code,
            "seal_unsafe_path"
        );
    }

    // Local AccountExport succeeds under LocalOnly with a zero-network (deny network*) Seatbelt profile
    let export_inv = build_cli_invocation(
        &SealAction::AccountExport {
            output_path: backup.to_str().unwrap().into(),
        },
        SecurityProfile::LocalOnly,
        true,
        None,
        SEPOLIA_DEFAULT_RPC_URL,
        cfg.to_str().unwrap(),
        db.to_str().unwrap(),
        kf.to_str().unwrap(),
        work.to_str().unwrap(),
        true,
        16 * (1 << 30),
    )
    .unwrap();
    assert!(export_inv.tor_proxy_env.is_empty());
    #[cfg(unix)]
    {
        assert!(export_inv.seatbelt_profile.contains("(deny network*)"));
        assert!(
            !export_inv
                .seatbelt_profile
                .contains("allow network-outbound")
        );
    }

    // MemoryGovernor headroom check recommends unloading active heavy LLM
    let gov = MemoryGovernor::default();
    gov.set_memory_budget(2 * (1 << 30), 0, 0, 0);
    let _ = gov.acquire_heavy(
        HeavyModelKind::LocalChat,
        "qwen",
        1_600_000_000,
        Instant::now(),
    );
    let mem = check_prover_memory(&gov, 8 * (1 << 30), None);
    assert!(mem.recommend_unload_local_models);
    assert!(!mem.sufficient);
    assert_eq!(mem.required_headroom_bytes, PROVER_MIN_HEADROOM_BYTES);

    // Registry snapshot check
    let snap = registry_snapshot(16 * (1 << 30));
    assert_eq!(snap.pins.chain_id, SEPOLIA_CHAIN_ID);
    assert_eq!(snap.pins.pool, SEPOLIA_POOL);
    assert_eq!(snap.pins.rfq_adapter, SEPOLIA_RFQ_ADAPTER);
    assert_eq!(snap.pins.deployment_block, SEPOLIA_DEPLOYMENT_BLOCK);
    assert_eq!(snap.pins.default_rpc_url, SEPOLIA_DEFAULT_RPC_URL);
    assert_eq!(snap.pins.positions.len(), 12);
    assert_eq!(snap.pinned_code_hash_count, 21);
    let disclosure = snap.security_disclosure.to_ascii_lowercase();
    for separator in ['-', ' '] {
        assert!(!disclosure.contains(&format!("fail{separator}closed")));
    }
    assert!(snap.prover_memory.sufficient);
}

#[test]
fn cli_accepts_only_registered_sepolia_token_modes() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap();
    let plan = |position: &str| {
        build_cli_invocation(
            &SealAction::Consolidate {
                position: position.into(),
                execute: false,
            },
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://127.0.0.1:9050"),
            SEPOLIA_DEFAULT_RPC_URL,
            &format!("{base}/testnet-config.json"),
            &format!("{base}/seal-wallet.json"),
            &format!("{base}/signer.key"),
            base,
            false,
            16 * (1 << 30),
        )
    };
    for position in [
        "eth",
        "eth:idle",
        "eth:aave",
        "0x0000000000000000000000000000000000000000",
        "0x0000000000000000000000000000000000000000:idle",
        "0x0000000000000000000000000000000000000000:aave",
        "0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14:idle",
        "0x9468dda60B134d973B65774e031AB154F0122C86:idle",
        "0x9468dda60B134d973B65774e031AB154F0122C86:aave",
        "0x95cF5b68cFD1AF166987BD07f76d7811f6AF4f04:idle",
        "0x95cF5b68cFD1AF166987BD07f76d7811f6AF4f04:aave",
    ] {
        let expected = if position == "eth:idle" {
            "eth"
        } else {
            position
        };
        let inv = plan(position).unwrap();
        assert_eq!(inv.argv.last().map(String::as_str), Some(expected));
    }
    for removed in [
        "0xFF34B3d4Aee8ddCd6F9AFFFB6Fe49bD371b8a357:idle",
        "0xFF34B3d4Aee8ddCd6F9AFFFB6Fe49bD371b8a357:aave",
        "0x29f2D40B0605204364af54EC677bD022dA425d03:aave",
    ] {
        assert_eq!(plan(removed).unwrap_err().code, "seal_invalid_position");
    }
}

#[test]
fn canonical_sepolia_config_and_two_step_minimum_guards() {
    let cfg = canonical_sepolia_config_json().expect("canonical Sepolia config");
    let summary = validate_deployment_config(&cfg, None).expect("pinned Sepolia config validates");
    assert_eq!(summary.chain_id, SEPOLIA_CHAIN_ID);
    assert_eq!(summary.from_block, SEPOLIA_DEPLOYMENT_BLOCK);
    assert_eq!(summary.verified_code_hashes, 21);

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_str().unwrap();
    assert_eq!(
        build_loopback_rpc_seatbelt_profile(r"C:\tmp\bad", 43210)
            .unwrap_err()
            .code,
        "seal_unsafe_path"
    );
    #[cfg(unix)]
    {
        let sbpl = build_loopback_rpc_seatbelt_profile(base, 43210).expect("loopback seatbelt");
        assert!(sbpl.contains(r#"(deny network*)"#));
        assert!(sbpl.contains(r#"(remote tcp "localhost:43210")"#));
    }

    let usdc_idle = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:idle";
    let usdc_aave = "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave";

    // Deposit / Withdraw / Convert with execute=true MUST require reviewed minShares / minAssets
    for action in [
        SealAction::Deposit {
            position: usdc_aave.into(),
            amount_atomic: "1000000".into(),
            min_shares: None,
            execute: true,
        },
        SealAction::Withdraw {
            position: usdc_aave.into(),
            shares: "1000000".into(),
            recipient_evm: None,
            min_assets: None,
            execute: true,
        },
        SealAction::Convert {
            source: usdc_idle.into(),
            destination: usdc_aave.into(),
            shares: "1000000".into(),
            min_shares: None,
            execute: true,
        },
    ] {
        let err = build_cli_invocation(
            &action,
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://127.0.0.1:9050"),
            SEPOLIA_DEFAULT_RPC_URL,
            &format!("{base}/testnet-config.json"),
            &format!("{base}/seal-wallet.json"),
            &format!("{base}/signer.key"),
            base,
            true,
            16 * (1 << 30),
        )
        .unwrap_err();
        assert_eq!(err.code, "seal_min_required", "{action:?}");
    }

    // AccountNew, AccountImportBackup, AccountImportWords, RfqPrecommitment all require Touch ID
    for action in [
        SealAction::AccountNew {
            words_out: format!("{base}/words.txt"),
        },
        SealAction::AccountImportBackup {
            input_path: format!("{base}/backup.json"),
        },
        SealAction::AccountImportWords {
            words_file: format!("{base}/words.txt"),
        },
        SealAction::RfqPrecommitment {
            position: usdc_aave.into(),
        },
    ] {
        let err = build_cli_invocation(
            &action,
            SecurityProfile::AnonCloud,
            false,
            Some("socks5h://127.0.0.1:9050"),
            SEPOLIA_DEFAULT_RPC_URL,
            &format!("{base}/testnet-config.json"),
            &format!("{base}/seal-wallet.json"),
            &format!("{base}/signer.key"),
            base,
            false,
            16 * (1 << 30),
        )
        .unwrap_err();
        assert_eq!(err.code, "seal_touch_id_required", "{action:?}");
    }
}

#[test]
fn verify_pinned_binary_and_work_dir_reject_tampering_and_loose_perms() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let bin = dir.path().join("mock-seal");
    let body = b"#!/bin/sh\necho ok\n";
    fs::write(&bin, body).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let sha = hex::encode(Sha256::digest(body));

    let verified = verify_pinned_binary(bin.to_str().unwrap(), &sha).expect("valid pinned binary");
    assert_eq!(verified.sha256_hex, sha);
    assert_eq!(verified.size_bytes, body.len() as u64);

    // Wrong SHA-256 rejected
    let mismatch = verify_pinned_binary(bin.to_str().unwrap(), &"0".repeat(64)).unwrap_err();
    assert_eq!(mismatch.code, "seal_binary_pin_mismatch");

    #[cfg(unix)]
    {
        // Symlink binary rejected
        let link = dir.path().join("link-seal");
        symlink(&bin, &link).unwrap();
        let sym_err = verify_pinned_binary(link.to_str().unwrap(), &sha).unwrap_err();
        assert_eq!(sym_err.code, "seal_symlink_rejected");

        // World-writable binary rejected
        let world = dir.path().join("world-seal");
        fs::write(&world, body).unwrap();
        fs::set_permissions(&world, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            verify_pinned_binary(world.to_str().unwrap(), &sha)
                .unwrap_err()
                .code,
            "seal_unsafe_path"
        );

        // Non-executable binary rejected
        let noexec = dir.path().join("noexec-seal");
        fs::write(&noexec, body).unwrap();
        fs::set_permissions(&noexec, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            verify_pinned_binary(noexec.to_str().unwrap(), &sha)
                .unwrap_err()
                .code,
            "seal_binary_unreadable"
        );

        // Existing loose 0755 work directory rejected
        let loose = dir.path().join("loose-work");
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            prepare_owner_only_dir(&loose).unwrap_err().code,
            "seal_unsafe_path"
        );
    }

    let fresh = dir.path().join("fresh-work");
    prepare_owner_only_dir(&fresh).expect("fresh work dir created");
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_offline_export_enforces_loopback_chain_id_only_and_wipes_key() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    let backup_dest = dir.path().join("exported-seal-backup.json");
    let state = prepare_owner_only_dir(&work.join("state")).unwrap();
    let legacy_wallet = state.join("seal-wallet.json");
    fs::write(&legacy_wallet, b"legacy wallet").unwrap();

    // Mock `seal` executable that verifies:
    // 1. --config exists and parses as Sepolia chainId 11155111
    // 2. --key-file exists with 0600 mode and holds the 32-byte signer key
    // 3. POST --rpc-url eth_chainId returns 0xaa36a7 offline
    // 4. POST --rpc-url eth_sendRawTransaction is rejected 403 by offline bridge
    // 5. POST with wrong bearer token is rejected 403
    // 6. Writes a valid 4-key AES-256-GCM seal-account backup to the export output path
    let mock_script = r#"#!/usr/bin/env python3
import json, os, stat, sys, urllib.error, urllib.request
args = sys.argv[1:]
cfg_path = args[args.index("--config") + 1]
rpc_url = args[args.index("--rpc-url") + 1]
key_path = args[args.index("--key-file") + 1]
out_path = args[args.index("export") + 1]
db_name = "seal-wallet-sepolia-0x94dcf8e3daf36cc4521f87cc1e2667c343990b93.json"
assert args[args.index("--db") + 1] == os.path.join(os.path.dirname(cfg_path), "state", db_name)

cfg = json.load(open(cfg_path))
assert cfg["chainId"] == 11155111
assert (os.stat(key_path).st_mode & 0o777) == 0o600
assert open(key_path).read().strip().startswith("0x")

def post(url, payload):
    req = urllib.request.Request(url, data=json.dumps(payload).encode(), headers={"Content-Type": "application/json"}, method="POST")
    return urllib.request.urlopen(req, timeout=5)

with post(rpc_url, {"jsonrpc": "2.0", "id": 7, "method": "eth_chainId", "params": []}) as r:
    res = json.loads(r.read().decode())
    assert res["result"] == "0xaa36a7", res
    assert res["id"] == 7

for bad_url, payload in [
    (rpc_url, {"jsonrpc": "2.0", "id": 8, "method": "eth_sendRawTransaction", "params": ["0x"]}),
    (rpc_url.rsplit("/", 1)[0] + "/wrongtoken", {"jsonrpc": "2.0", "id": 9, "method": "eth_chainId", "params": []}),
]:
    try:
        post(bad_url, payload)
        raise SystemExit("expected HTTP 403")
    except urllib.error.HTTPError as e:
        assert e.code == 403, e.code

backup = {
    "format": "seal-account",
    "stack": "hash-based",
    "nonce": "AQIDBAUGBwgJCgsM",
    "ciphertext": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
}
with open(out_path, "w") as f:
    json.dump(backup, f)
print(json.dumps({"schemaVersion": 1, "ok": True, "data": {"file": out_path}}))
"#;
    let mock_bin = dir.path().join("mock-seal-export");
    fs::write(&mock_bin, mock_script).unwrap();
    fs::set_permissions(&mock_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let sha = hex::encode(Sha256::digest(mock_script.as_bytes()));
    let dummy_key = format!("0x{}", "ab".repeat(32));

    // Must succeed 100% offline even under LocalOnly + offline_session_enforced + no Tor!
    let res = execute_confined(SealExecuteRequest {
        action: SealAction::AccountExport {
            output_path: String::new(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        tor_socks_proxy: None,
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: Some(backup_dest.to_string_lossy().into_owned()),
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(20),
    })
    .await
    .expect("offline account export succeeds inside sandbox-exec");

    assert_eq!(fs::read(&legacy_wallet).unwrap(), b"legacy wallet");
    let receipt = res.backup_receipt.expect("backup receipt");
    assert_eq!(receipt.mode_octal, "0600");
    assert_eq!(receipt.format, "seal-account");
    assert_eq!(
        fs::metadata(&backup_dest).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let verified = verify_backup_file(backup_dest.to_str().unwrap()).expect("verify_backup_file");
    assert_eq!(verified.sha256_hex, receipt.sha256_hex);

    // Ephemeral signer key, staged binary, and staging export must all be cleaned up!
    let leftovers: Vec<String> = fs::read_dir(&work)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".cloak-seal-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "leftover ephemeral files: {leftovers:?}"
    );
    assert!(work.join("testnet-config.json").exists());

    // TOCTOU tamper test: mutating binary after initial staging must fail BEFORE exec
    fs::write(&mock_bin, b"#!/bin/sh\necho pwned\n").unwrap();
    let tamper_err = execute_confined(SealExecuteRequest {
        action: SealAction::AccountExport {
            output_path: String::new(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        tor_socks_proxy: None,
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key),
        recovery_words: None,
        backup_dest_path: Some(backup_dest.to_string_lossy().into_owned()),
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(tamper_err.code, "seal_binary_pin_mismatch");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_enforces_stdout_cap_memory_guard_and_words_validation() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    let backup_dest = dir.path().join("b.json");
    let dummy_key = format!("0x{}", "cd".repeat(32));

    // > 1 MiB stdout killed with seal_output_too_large
    let spam_body = b"#!/bin/sh\ndd if=/dev/zero bs=65536 count=32 2>/dev/null | tr '\\0' 'A'\n";
    let spam_bin = dir.path().join("spam-seal");
    fs::write(&spam_bin, spam_body).unwrap();
    fs::set_permissions(&spam_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let spam_sha = hex::encode(Sha256::digest(spam_body));
    let overflow = execute_confined(SealExecuteRequest {
        action: SealAction::AccountExport {
            output_path: String::new(),
        },
        binary_path: spam_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: spam_sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        tor_socks_proxy: None,
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: Some(backup_dest.to_string_lossy().into_owned()),
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(overflow.code, "seal_output_too_large");

    // Low-RAM prover headroom blocked BEFORE spawning
    let low_ram = execute_confined(SealExecuteRequest {
        action: SealAction::PaymentSend {
            position: "eth".into(),
            shares: "100".into(),
            recipient_seal: VALID_SEAL_ADDRESS.into(),
            output_path: String::new(),
            direct_final: false,
            execute: true,
        },
        binary_path: spam_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: spam_sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(512 * 1_048_576),
        active_governor_bytes: None,
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(low_ram.code, "seal_insufficient_memory");

    // Non-24-word recovery import blocked fail-closed
    let bad_words = execute_confined(SealExecuteRequest {
        action: SealAction::AccountImportWords {
            words_file: String::new(),
        },
        binary_path: spam_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: spam_sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key),
        recovery_words: Some("only three words".into()),
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(bad_words.code, "seal_invalid_words");
}

#[test]
fn rpc_method_allowlist_blocks_broadcast_on_read_only_and_offline_modes() {
    // Offline export allows ONLY eth_chainId
    assert!(rpc_method_allowed("eth_chainId", true, false));
    assert!(!rpc_method_allowed("eth_call", true, false));
    assert!(!rpc_method_allowed("eth_sendRawTransaction", true, false));
    assert!(!rpc_method_allowed("eth_sendRawTransaction", true, true));

    // Read-only / dry-run live Tor mode allows reads/estimates, NEVER eth_sendRawTransaction
    for read_method in [
        "eth_chainId",
        "eth_getBlockByNumber",
        "eth_getLogs",
        "eth_call",
        "eth_estimateGas",
        "eth_getTransactionCount",
        "eth_gasPrice",
        "eth_getTransactionReceipt",
    ] {
        assert!(
            rpc_method_allowed(read_method, false, false),
            "{read_method}"
        );
        assert!(
            rpc_method_allowed(read_method, false, true),
            "{read_method}"
        );
    }
    assert!(!rpc_method_allowed("eth_sendRawTransaction", false, false));
    assert!(rpc_method_allowed("eth_sendRawTransaction", false, true));

    // Arbitrary / dangerous JSON-RPC methods always blocked regardless of mode
    for forbidden in [
        "eth_accounts",
        "personal_sign",
        "debug_traceTransaction",
        "admin_nodeInfo",
    ] {
        assert!(!rpc_method_allowed(forbidden, false, false));
        assert!(!rpc_method_allowed(forbidden, false, true));
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_blocks_eth_send_raw_tx_on_positions_and_dry_run_deposit() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");

    // Mock `seal` executable that tries to broadcast via eth_sendRawTransaction during read-only /
    // dry-run actions and asserts the loopback bridge rejects it with HTTP 403 BEFORE dialing Tor.
    let mock_script = r#"#!/usr/bin/env python3
import json, sys, urllib.error, urllib.request
args = sys.argv[1:]
rpc_url = args[args.index("--rpc-url") + 1]
is_positions = "positions" in args
if is_positions:
    assert "--key-file" not in args, "Positions must never receive --key-file"
    assert "--db" not in args, "Positions must never receive --db"
req = urllib.request.Request(
    rpc_url,
    data=json.dumps({"jsonrpc": "2.0", "id": 42, "method": "eth_sendRawTransaction", "params": ["0x02"]}).encode(),
    headers={"Content-Type": "application/json"},
    method="POST",
)
try:
    urllib.request.urlopen(req, timeout=5)
    raise SystemExit("expected HTTP 403 for eth_sendRawTransaction without --execute")
except urllib.error.HTTPError as e:
    assert e.code == 403, e.code
    body = json.loads(e.read().decode())
    assert "Touch ID --execute" in body["error"]["message"], body
print(json.dumps({"schemaVersion": 1, "ok": True, "data": {"blockedBroadcast": True}}))
"#;
    let mock_bin = dir.path().join("mock-seal-readonly");
    fs::write(&mock_bin, mock_script).unwrap();
    fs::set_permissions(&mock_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let sha = hex::encode(Sha256::digest(mock_script.as_bytes()));

    // 1. Read-only `Positions`: succeeds with signer_key_hex=None, omits --key-file, blocks broadcast 403
    let pos_res = execute_confined(SealExecuteRequest {
        action: SealAction::Positions,
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: None,
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("Positions read-only run must block eth_sendRawTransaction with 403");
    assert_eq!(pos_res.data["blockedBroadcast"], true);

    // 2. Dry-run `Deposit { execute: false }`: blocks eth_sendRawTransaction with 403
    let dry_res = execute_confined(SealExecuteRequest {
        action: SealAction::Deposit {
            position: "eth".into(),
            amount_atomic: "1000".into(),
            min_shares: None,
            execute: false,
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(format!("0x{}", "ef".repeat(32))),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("Dry-run Deposit must block eth_sendRawTransaction with 403");
    assert_eq!(dry_res.data["blockedBroadcast"], true);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_account_new_import_backup_import_words_and_unique_send_paths() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    let dummy_key = format!("0x{}", "12".repeat(32));
    let twenty_four_words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    // Multi-command mock `seal` validating exact argv, 0600 temp files, and JSON envelopes.
    let mock_script = format!(
        r#"#!/usr/bin/env python3
import json, os, stat, sys
args = sys.argv[1:]
if "new" in args:
    out_file = args[args.index("--words-out") + 1]
    with open(out_file, "w") as f:
        f.write("{twenty_four_words}\n")
    os.chmod(out_file, 0o600)
    print(json.dumps({{"schemaVersion":1,"ok":True,"data":{{"paymentAddress":"{VALID_SEAL_ADDRESS}","wordsFile":out_file}}}}))
elif "import" in args and "--words" in args:
    wf = args[args.index("--words-file") + 1]
    assert (os.stat(wf).st_mode & 0o777) == 0o600
    assert len(open(wf).read().split()) == 24
    print(json.dumps({{"schemaVersion":1,"ok":True,"data":{{"block":"12315610","blockHash":"0x11","balances":[{{"position":{{"id":"0x00","token":"0x00","symbol":"ETH","decimals":18,"mode":"idle"}},"shares":"500","assets":"500"}}],"notes":[],"payments":[]}}}}))
elif "import" in args:
    inp = args[args.index("import") + 1]
    doc = json.load(open(inp))
    assert doc["format"] == "seal-account" and doc["stack"] == "hash-based"
    print(json.dumps({{"schemaVersion":1,"ok":True,"data":{{"block":"12315611","blockHash":"0x22","balances":[{{"position":{{"id":"0x01","token":"0x94a9","symbol":"USDC","decimals":6,"mode":"aave"}},"shares":"1000000","assets":"1005000"}}],"notes":[],"payments":[],"imported":True}}}}))
elif "send" in args:
    out_p = args[args.index("--output") + 1]
    assert not os.path.exists(out_p), f"payment output collision: {{out_p}}"
    with open(out_p, "w") as f:
        json.dump({{"format":"seal-payment"}}, f)
    print(json.dumps({{"schemaVersion":1,"ok":True,"data":{{"txHash":"0xdeadbeef","file":out_p}}}}))
elif "rfq" in args and "leg" in args:
    import urllib.error, urllib.request
    rpc = args[args.index("--rpc-url") + 1]
    req = urllib.request.Request(rpc, data=b'{{"jsonrpc":"2.0","id":1,"method":"eth_sendRawTransaction","params":["0x"]}}', headers={{"Content-Type":"application/json"}}, method="POST")
    try:
        urllib.request.urlopen(req, timeout=5)
        raise SystemExit("RFQ leg must never allow eth_sendRawTransaction")
    except urllib.error.HTTPError as e:
        assert e.code == 403
    print(json.dumps({{"schemaVersion":1,"ok":True,"data":{{"proved":True}}}}))
else:
    raise SystemExit(f"unexpected args: {{args}}")
"#
    );
    let mock_bin = dir.path().join("mock-seal-lifecycle");
    fs::write(&mock_bin, &mock_script).unwrap();
    fs::set_permissions(&mock_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let sha = hex::encode(Sha256::digest(mock_script.as_bytes()));

    // 1. AccountNew: extracts 24 words once, strips `wordsFile` from `data`, wipes temp words file
    let created = execute_confined(SealExecuteRequest {
        action: SealAction::AccountNew {
            words_out: String::new(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("AccountNew succeeds");
    assert_eq!(created.recovery_words.as_deref(), Some(twenty_four_words));
    assert!(created.data.get("wordsFile").is_none());
    let state_words_leftovers: Vec<_> = fs::read_dir(work.join("state"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("words-"))
        .collect();
    assert!(state_words_leftovers.is_empty());

    // 2. AccountImportWords: stages 0600 file, parses balances, wipes ephemeral file
    let restored = execute_confined(SealExecuteRequest {
        action: SealAction::AccountImportWords {
            words_file: String::new(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: Some(twenty_four_words.into()),
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("AccountImportWords succeeds");
    assert_eq!(restored.balances.as_ref().unwrap().idle_balances.len(), 1);

    // 3. AccountImportBackup: rejects corrupt placeholder & symlink BEFORE exec; imports valid AES-256-GCM
    let bad_backup = dir.path().join("bad-backup.json");
    fs::write(
        &bad_backup,
        r#"{"format":"seal-account","stack":"hash-based","nonce":"fake","ciphertext":"fake"}"#,
    )
    .unwrap();
    let bad_err = execute_confined(SealExecuteRequest {
        action: SealAction::AccountImportBackup {
            input_path: bad_backup.to_string_lossy().into_owned(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .unwrap_err();
    assert_eq!(bad_err.code, "seal_invalid_backup");

    let good_backup = dir.path().join("good-backup.json");
    fs::write(
        &good_backup,
        r#"{"format":"seal-account","stack":"hash-based","nonce":"AQIDBAUGBwgJCgsM","ciphertext":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="}"#,
    )
    .unwrap();
    let sym_backup = dir.path().join("sym-backup.json");
    symlink(&good_backup, &sym_backup).unwrap();
    let sym_err = execute_confined(SealExecuteRequest {
        action: SealAction::AccountImportBackup {
            input_path: sym_backup.to_string_lossy().into_owned(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .unwrap_err();
    assert_eq!(sym_err.code, "seal_symlink_rejected");

    let imported = execute_confined(SealExecuteRequest {
        action: SealAction::AccountImportBackup {
            input_path: good_backup.to_string_lossy().into_owned(),
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("valid backup import succeeds");
    assert_eq!(
        imported.balances.as_ref().unwrap().aave_earn_balances.len(),
        1
    );

    // 4. Two sequential PaymentSend calls produce distinct unique payment-<uuid>.json paths
    let mut paths = Vec::new();
    for _ in 0..2 {
        let sent = execute_confined(SealExecuteRequest {
            action: SealAction::PaymentSend {
                position: "eth".into(),
                shares: "100".into(),
                recipient_seal: VALID_SEAL_ADDRESS.into(),
                output_path: String::new(),
                direct_final: false,
                execute: true,
            },
            binary_path: mock_bin.to_string_lossy().into_owned(),
            expected_binary_sha256: sha.clone(),
            work_dir: work.to_string_lossy().into_owned(),
            security_profile: SecurityProfile::AnonCloud,
            offline_session_enforced: false,
            tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
            rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
            signer_key_hex: Some(dummy_key.clone()),
            recovery_words: None,
            backup_dest_path: None,
            touch_id_confirmed: true,
            host_ram_bytes: Some(16 * (1 << 30)),
            active_governor_bytes: None,
            timeout_secs: Some(15),
        })
        .await
        .expect("PaymentSend succeeds");
        paths.push(sent.payment_file_path.expect("unique payment path"));
    }
    assert_ne!(paths[0], paths[1]);

    // 5. RfqLegPreview { execute: true } proves off-chain and still blocks eth_sendRawTransaction 403
    let rfq = execute_confined(SealExecuteRequest {
        action: SealAction::RfqLegPreview {
            sell_position: "0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave".into(),
            buy_position: "0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0:aave".into(),
            shares: "1000".into(),
            to_precommitment: format!("0x{}", "11".repeat(32)),
            trade_hash: format!("0x{}", "22".repeat(32)),
            adapter: SEPOLIA_RFQ_ADAPTER.into(),
            deadline: 2_000_000_000,
            execute: true,
        },
        binary_path: mock_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("RFQ leg proving succeeds while blocking broadcast");
    assert_eq!(rfq.data["proved"], true);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_rpc_bridge_blocks_http_smuggling_and_timeout_wipes_key() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    let dummy_key = format!("0x{}", "34".repeat(32));

    // Mock worker testing HTTP smuggling / protocol attacks against the loopback JSON-RPC bridge.
    let smuggle_script = r#"#!/usr/bin/env python3
import json, socket, sys, urllib.parse
args = sys.argv[1:]
u = urllib.parse.urlparse(args[args.index("--rpc-url") + 1])

def raw_req(payload: bytes) -> str:
    with socket.create_connection((u.hostname, u.port), timeout=5) as s:
        s.sendall(payload)
        return s.recv(4096).decode("utf-8", "replace")

p = u.path.encode()
assert raw_req(b"GET " + p + b" HTTP/1.1\r\nHost: localhost\r\n\r\n").startswith("HTTP/1.1 405")
assert raw_req(b"POST " + p + b" HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n").startswith("HTTP/1.1 400")
assert raw_req(b"POST " + p + b" HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}").startswith("HTTP/1.1 400")
batch = b'[{"jsonrpc":"2.0","id":1,"method":"eth_chainId"}]'
assert raw_req(b"POST " + p + b" HTTP/1.1\r\nContent-Length: " + str(len(batch)).encode() + b"\r\n\r\n" + batch).startswith("HTTP/1.1 400")
assert raw_req(b"POST " + p + b" HTTP/1.1\r\nContent-Length: 2000000\r\n\r\n").startswith("HTTP/1.1 413")
print(json.dumps({"schemaVersion": 1, "ok": True, "data": {"smugglingBlocked": True}}))
"#;
    let smuggle_bin = dir.path().join("mock-seal-smuggle");
    fs::write(&smuggle_bin, smuggle_script).unwrap();
    fs::set_permissions(&smuggle_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let smuggle_sha = hex::encode(Sha256::digest(smuggle_script.as_bytes()));
    let smuggle_res = execute_confined(SealExecuteRequest {
        action: SealAction::Positions,
        binary_path: smuggle_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: smuggle_sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: None,
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("HTTP smuggling assertions pass");
    assert_eq!(smuggle_res.data["smugglingBlocked"], true);

    // Timeout kills hanging worker and wipes ephemeral signer key & staged binary
    let hang_body = b"#!/bin/sh\nsleep 30\n";
    let hang_bin = dir.path().join("hang-seal");
    fs::write(&hang_bin, hang_body).unwrap();
    fs::set_permissions(&hang_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let hang_sha = hex::encode(Sha256::digest(hang_body));
    let timeout_err = execute_confined(SealExecuteRequest {
        action: SealAction::AccountExport {
            output_path: String::new(),
        },
        binary_path: hang_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: hang_sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        tor_socks_proxy: None,
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key),
        recovery_words: None,
        backup_dest_path: Some(
            dir.path()
                .join("timeout-backup.json")
                .to_string_lossy()
                .into_owned(),
        ),
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(5),
    })
    .await
    .unwrap_err();
    assert_eq!(timeout_err.code, "seal_worker_timeout");
    let leftovers: Vec<String> = fs::read_dir(&work)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".cloak-seal-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "timeout leaked ephemeral files: {leftovers:?}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_surfaces_redacted_stderr_on_nonzero_and_reaps_grandchild_pipes() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let nested_work = dir.path().join("nested").join("work");
    let backup_dest = dir.path().join("err-backup.json");
    let dummy_key = format!("0x{}", "56".repeat(32));

    // Nested newly-created parent & leaf dirs must both be 0700 (no 0755 umask gap).
    let prepared = prepare_owner_only_dir(&nested_work).expect("nested work dir created 0700");
    assert_eq!(
        fs::metadata(dir.path().join("nested"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&prepared).unwrap().permissions().mode() & 0o777,
        0o700
    );

    // Non-zero exit with non-JSON stdout + secret-bearing stderr surfaces redacted seal_cli_error.
    let fail_script = b"#!/bin/sh\necho 'plain text banner'\necho 'boom SEAL_SENDER_PRIVATE_KEY=0xdeadbeef' >&2\nexit 2\n";
    let fail_bin = dir.path().join("fail-seal");
    fs::write(&fail_bin, fail_script).unwrap();
    fs::set_permissions(&fail_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let fail_sha = hex::encode(Sha256::digest(fail_script));
    let fail_err = execute_confined(SealExecuteRequest {
        action: SealAction::AccountExport {
            output_path: String::new(),
        },
        binary_path: fail_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: fail_sha,
        work_dir: nested_work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::LocalOnly,
        offline_session_enforced: true,
        tor_socks_proxy: None,
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: Some(backup_dest.to_string_lossy().into_owned()),
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(fail_err.code, "seal_cli_error");
    assert!(fail_err.message.contains("boom"));
    assert!(!fail_err.message.contains("SEAL_SENDER_PRIVATE_KEY"));

    // Worker spawning a background grandchild holding both stdout & stderr open must finish promptly.
    let orphan_script = r#"#!/bin/sh
(sleep 30) &
echo '{"schemaVersion":1,"ok":true,"data":{"reaped":true}}'
"#;
    let orphan_bin = dir.path().join("orphan-seal");
    fs::write(&orphan_bin, orphan_script).unwrap();
    fs::set_permissions(&orphan_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let orphan_sha = hex::encode(Sha256::digest(orphan_script.as_bytes()));
    let started = Instant::now();
    let res = execute_confined(SealExecuteRequest {
        action: SealAction::Positions,
        binary_path: orphan_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: orphan_sha,
        work_dir: nested_work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: None,
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("process-group kill reaps grandchild holding stderr without hanging");
    assert_eq!(res.data["reaped"], true);
    assert!(
        started.elapsed().as_secs() < 5,
        "grandchild delayed exit: {:?}",
        started.elapsed()
    );
}

#[test]
fn sweep_stale_ephemeral_files_cleans_orphans_and_preserves_durable_state() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let state = work.join("state");
    fs::create_dir_all(&state).unwrap();

    let stale_key = work.join(".cloak-seal-key-orphan");
    let stale_bin = work.join(".cloak-seal-bin-orphan");
    let stale_words = state.join("words-orphan.txt");
    let stale_export = state.join("export-orphan.json");
    let durable_wallet = state.join("seal-wallet.json");
    let scoped_wallet =
        state.join("seal-wallet-sepolia-0x94dcf8e3daf36cc4521f87cc1e2667c343990b93.json");
    let durable_cfg = work.join("testnet-config.json");
    let durable_payment = state.join("payment-123.json");
    let symlink_target = dir.path().join("outside-target.txt");

    fs::write(&stale_key, "0xdeadbeef").unwrap();
    fs::write(&stale_bin, b"elf").unwrap();
    fs::write(&stale_words, "alpha beta").unwrap();
    fs::write(&stale_export, "{}").unwrap();
    fs::write(&durable_wallet, "{\"wallet\":true}").unwrap();
    fs::write(&scoped_wallet, b"current wallet").unwrap();
    fs::write(&durable_cfg, "{}").unwrap();
    fs::write(&durable_payment, "{}").unwrap();
    fs::write(&symlink_target, "keep me").unwrap();
    #[cfg(unix)]
    {
        let symlink_orphan = work.join(".cloak-seal-link");
        symlink(&symlink_target, &symlink_orphan).unwrap();
    }

    // Fresh files must survive a 600s threshold.
    assert_eq!(
        sweep_stale_ephemeral_files(&work, std::time::Duration::from_secs(600)),
        0
    );
    assert!(stale_key.exists());

    // Zero-age sweep removes all 4 ephemeral orphans while preserving durable files and symlinks.
    assert_eq!(
        sweep_stale_ephemeral_files(&work, std::time::Duration::ZERO),
        4
    );
    assert!(!stale_key.exists());
    assert!(!stale_bin.exists());
    assert!(!stale_words.exists());
    assert!(!stale_export.exists());
    assert!(durable_wallet.exists());
    assert_eq!(fs::read(&scoped_wallet).unwrap(), b"current wallet");
    assert!(durable_cfg.exists());
    assert!(durable_payment.exists());
    assert!(symlink_target.exists());
    assert_eq!(fs::read_to_string(&symlink_target).unwrap(), "keep me");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn execute_confined_cancellation_governor_headroom_and_dryrun_payment_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let work = dir.path().join("work");
    let dummy_key = format!("0x{}", "78".repeat(32));

    // 1. Live active_governor_bytes blocks proving on 16 GiB host (12 GiB usable) when 12.2 GB is reserved.
    let tight = check_prover_memory_with_reserved(16 * (1 << 30), 12_200_000_000, None);
    assert!(!tight.sufficient);
    assert!(tight.recommend_unload_local_models);

    let sleep_script =
        b"#!/bin/sh\nsleep 20\necho '{\"schemaVersion\":1,\"ok\":true,\"data\":{}}'\n";
    let sleep_bin = dir.path().join("sleep-seal");
    fs::write(&sleep_bin, sleep_script).unwrap();
    fs::set_permissions(&sleep_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let sleep_sha = hex::encode(Sha256::digest(sleep_script));

    let mem_err = execute_confined(SealExecuteRequest {
        action: SealAction::Deposit {
            position: "eth".into(),
            amount_atomic: "1000".into(),
            min_shares: Some("990".into()),
            execute: true,
        },
        binary_path: sleep_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sleep_sha.clone(),
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key.clone()),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: true,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: Some(12 * (1 << 30)),
        timeout_secs: Some(10),
    })
    .await
    .unwrap_err();
    assert_eq!(mem_err.code, "seal_insufficient_memory");

    // 2. Mid-call cancel_active_executions(network_only: true) kills running network worker promptly.
    let started = Instant::now();
    let req = SealExecuteRequest {
        action: SealAction::Positions,
        binary_path: sleep_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: sleep_sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: None,
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(30),
    };
    let handle = tokio::spawn(execute_confined(req));
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let signalled = cancel_work_dir_executions(&work, true);
    assert_eq!(signalled, 1, "expected active network run to be cancelled");
    let cancel_err = handle.await.unwrap().unwrap_err();
    assert_eq!(cancel_err.code, "seal_cancelled");
    assert!(
        started.elapsed().as_secs() < 5,
        "cancellation took too long: {:?}",
        started.elapsed()
    );

    // 3. Dry-run PaymentSend cleans up state/payment-*.json automatically (no leaked file).
    let dry_pay_script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
out = args[args.index("--output") + 1]
with open(out, "w") as f:
    f.write('{"dryRun":true}')
print(json.dumps({"schemaVersion": 1, "ok": True, "data": {"action": "payment_send", "execute": False}}))
"#;
    let dry_pay_bin = dir.path().join("dry-pay-seal");
    fs::write(&dry_pay_bin, dry_pay_script).unwrap();
    fs::set_permissions(&dry_pay_bin, fs::Permissions::from_mode(0o700)).unwrap();
    let dry_pay_sha = hex::encode(Sha256::digest(dry_pay_script.as_bytes()));
    let dry_res = execute_confined(SealExecuteRequest {
        action: SealAction::PaymentSend {
            position: "eth".into(),
            shares: "1000".into(),
            recipient_seal: VALID_SEAL_ADDRESS.into(),
            output_path: String::new(),
            direct_final: false,
            execute: false,
        },
        binary_path: dry_pay_bin.to_string_lossy().into_owned(),
        expected_binary_sha256: dry_pay_sha,
        work_dir: work.to_string_lossy().into_owned(),
        security_profile: SecurityProfile::AnonCloud,
        offline_session_enforced: false,
        tor_socks_proxy: Some("socks5h://127.0.0.1:9050".into()),
        rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
        signer_key_hex: Some(dummy_key),
        recovery_words: None,
        backup_dest_path: None,
        touch_id_confirmed: false,
        host_ram_bytes: Some(16 * (1 << 30)),
        active_governor_bytes: None,
        timeout_secs: Some(15),
    })
    .await
    .expect("dry-run payment send succeeds");
    assert!(dry_res.payment_file_path.is_none());
    let leaked_payments: Vec<_> = fs::read_dir(work.join("state"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("payment-"))
        .collect();
    assert!(
        leaked_payments.is_empty(),
        "dry-run leaked payment files: {leaked_payments:?}"
    );

    // 4. review_draft validates inputs and never emits internal jargon ("fail-closed").
    let (title, body) = review_draft(
        "send_reclaimable",
        Some("0x94a9D9AC8a22534E3FaCa9F4e7F2E2cf85d5E4C8:aave"),
        Some("1.5 USDC"),
        Some(VALID_SEAL_ADDRESS),
    )
    .expect("valid send review draft");
    assert!(title.contains("Reclaimable"));
    assert!(body.contains("Sepolia"));
    assert!(!body.to_ascii_lowercase().contains("fail-closed"));
    assert!(!body.to_ascii_lowercase().contains("fail closed"));
    assert!(review_draft("send_final", Some("eth"), Some("1 ETH"), None).is_err());
    assert!(review_draft("unknown_kind", None, None, None).is_err());

    // 5. PrivacyShield masks 1,758-char SEAL_... stealth addresses losslessly and blocks sender keys.
    let mut rmap = RedactionMap::new();
    let prompt = format!("Pay {VALID_SEAL_ADDRESS} 1.5 USDC");
    let (masked, count) = rmap.mask(&prompt, &[]);
    assert_eq!(count, 1);
    assert_eq!(masked, "Pay [SHIELDED_ADDR_1] 1.5 USDC");
    assert_eq!(rmap.restore(&masked), prompt);
    let key_hits =
        PrivacyShield::detect_secrets(&format!("SEAL_SENDER_PRIVATE_KEY=0x{}", "ab".repeat(32)));
    assert!(!key_hits.is_empty());

    // 6. PaymentImport (O_NOFOLLOW + JSON check) and Consolidate CLI plans.
    let work_str = work.to_string_lossy().into_owned();
    let cfg_str = work
        .join("testnet-config.json")
        .to_string_lossy()
        .into_owned();
    let db_str = work
        .join("state/seal-wallet.json")
        .to_string_lossy()
        .into_owned();
    let kf_str = work.join("k.key").to_string_lossy().into_owned();
    let pay_json = dir.path().join("incoming-payment.json");
    fs::write(&pay_json, r#"{"kind":"direct","commitment":"0x11"}"#).unwrap();

    let import_plan = build_cli_invocation(
        &SealAction::PaymentImport {
            input_path: pay_json.to_string_lossy().into_owned(),
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        &cfg_str,
        &db_str,
        &kf_str,
        &work_str,
        true,
        16 * (1 << 30),
    )
    .expect("valid payment import plan");
    assert!(
        import_plan
            .argv
            .windows(2)
            .any(|w| w == ["payment", "import"])
    );
    assert!(import_plan.requires_touch_id);
    assert!(!import_plan.executes_on_chain);

    let consol_plan = build_cli_invocation(
        &SealAction::Consolidate {
            position: "eth".into(),
            execute: true,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        &cfg_str,
        &db_str,
        &kf_str,
        &work_str,
        true,
        16 * (1 << 30),
    )
    .expect("valid consolidate plan");
    assert!(
        consol_plan
            .argv
            .windows(2)
            .any(|w| w == ["consolidate", "eth"])
    );
    assert!(consol_plan.argv.contains(&"--execute".to_string()));
    assert!(consol_plan.executes_on_chain);

    let consol_no_tid = build_cli_invocation(
        &SealAction::Consolidate {
            position: "eth".into(),
            execute: true,
        },
        SecurityProfile::AnonCloud,
        false,
        Some("socks5h://127.0.0.1:9050"),
        SEPOLIA_DEFAULT_RPC_URL,
        &cfg_str,
        &db_str,
        &kf_str,
        &work_str,
        false,
        16 * (1 << 30),
    )
    .unwrap_err();
    assert_eq!(consol_no_tid.code, "seal_touch_id_required");
}
