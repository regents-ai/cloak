//! The proof of Phala's gateway, offline, all public data: a real ACI report
//! from inference.phala.com, fetched with no account key by the probe's
//! `--phala --save` on 11 December 2026, with its nonce, the TLS key hash
//! seen on that connection, Intel's collateral and the fetch time, kept in
//! tests/fixtures/phala and checked against reference/phala-pins.json.
//!
//! The real set passes at its fetch time and is refused, for its own reason,
//! after each change below. (Kept proofs, the chat request and its receipt
//! are checked against a stand-in in src/phala.rs.)
//!
//!     cargo test --locked --manifest-path guest/near/Cargo.toml

use cloak_near::{verify_phala, Collateral, PhalaPins, PhalaProof, PhalaRefusal, Refusal, Who};
use serde_json::{json, Value};

const DAY: u64 = 24 * 60 * 60;

fn hex32(text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text.trim(), &mut out).unwrap();
    out
}

struct Case {
    report: Value,
    nonce: [u8; 32],
    spki: [u8; 32],
    collateral: Vec<Collateral>,
    pins: PhalaPins,
    now: u64,
}

impl Case {
    fn real() -> Case {
        Case {
            report: serde_json::from_slice(include_bytes!("../fixtures/phala/report.json")).unwrap(),
            nonce: hex32(include_str!("../fixtures/phala/nonce.hex")),
            spki: hex32(include_str!("../fixtures/phala/spki.hex")),
            collateral: serde_json::from_str(include_str!("../fixtures/phala/collateral.json")).unwrap(),
            pins: serde_json::from_str(include_str!("../../../../reference/phala-pins.json")).unwrap(),
            now: include_str!("../fixtures/phala/fetched-at.txt").trim().parse().unwrap(),
        }
    }

    fn check(&self) -> Result<PhalaProof, Refusal> {
        verify_phala(&serde_json::to_vec(&self.report).unwrap(), &self.nonce, &self.spki, &self.collateral, &self.pins, self.now)
    }

    fn not_after(&self) -> u64 { self.report["attestation"]["workload_keyset"]["not_after"].as_u64().unwrap() }
}

fn refused(case: Case, why: PhalaRefusal) {
    assert_eq!(case.check().unwrap_err(), Refusal::Phala(why));
}

#[test]
fn the_real_report_passes_at_its_fetch_time() {
    let case = Case::real();
    let proof = case.check().unwrap();
    assert_eq!(format!("sha256:{}", hex::encode(proof.keyset_digest)), case.report["workload_keyset_digest"].as_str().unwrap());
    assert_eq!((proof.tls_key, proof.not_after), (case.spki, case.not_after()));
    assert_eq!((proof.repo_url.as_str(), proof.repo_commit.as_str()),
        (case.pins.repo_url.as_str(), case.report["attestation"]["source_provenance"]["repo_commit"].as_str().unwrap()));
    assert_eq!(proof.receipt_keys.len(), case.report["attestation"]["workload_keyset"]["receipt_signing_keys"].as_array().unwrap().len());
}

#[test]
fn another_nonce_is_refused() {
    let mut case = Case::real();
    case.nonce[0] ^= 1;
    refused(case, PhalaRefusal::Statement);
}

#[test]
fn another_connection_key_is_refused() {
    let mut case = Case::real();
    case.spki[0] ^= 1;
    refused(case, PhalaRefusal::Channel);
}

#[test]
fn a_changed_keyset_member_is_refused() {
    let mut case = Case::real();
    case.report["attestation"]["workload_keyset"]["receipt_signing_keys"][0]["key_id"] = json!("another-key");
    refused(case, PhalaRefusal::Keyset);
}

#[test]
fn a_receipt_key_without_custody_is_refused() {
    let mut case = Case::real();
    let id = case.report["attestation"]["workload_keyset"]["receipt_signing_keys"][0]["key_id"].as_str().unwrap().to_owned();
    case.report["attestation"]["evidence"]["key_custody"]["keys"].as_array_mut().unwrap().retain(|k| k["role"] != "receipt");
    refused(case, PhalaRefusal::Custody(format!("no custody entry for receipt key {id}")));
}

#[test]
fn a_key_service_root_that_is_not_pinned_is_refused() {
    let mut case = Case::real();
    let root = case.pins.kms_roots.remove(0);
    refused(case, PhalaRefusal::KmsRoot(root));
}

#[test]
fn a_measurement_that_is_not_pinned_is_refused() {
    let mut case = Case::real();
    case.pins.gateway[0].rtmr2[0] ^= 1;
    assert!(matches!(case.check(), Err(Refusal::Pin { who: Who::Phala, .. })));
}

#[test]
fn a_commit_the_measured_compose_file_does_not_name_is_refused() {
    let mut case = Case::real();
    case.report["attestation"]["source_provenance"]["repo_commit"] = json!("0".repeat(40));
    refused(case, PhalaRefusal::Declares("PRIVATE_AI_GATEWAY_REPO_COMMIT"));
}

#[test]
fn an_expired_keyset_is_refused() {
    let mut case = Case::real();
    case.now = case.not_after();
    refused(case, PhalaRefusal::Expired);
}

#[test]
fn a_keyset_valid_for_more_than_366_days_is_refused() {
    let mut case = Case::real();
    case.now = case.not_after() - 366 * DAY - 1;
    refused(case, PhalaRefusal::FarFuture);
}
