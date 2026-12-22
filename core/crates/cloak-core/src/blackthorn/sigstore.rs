//! Verify Blackthorn release statements against the Sigstore Public Good trust roots.

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::NaiveDate;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P384_SHA384_ASN1, ED25519, UnparsedPublicKey,
    VerificationAlgorithm,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

const WORKFLOW_PREFIX: &str =
    "https://github.com/arcium-hq/blackthorn-transparency/.github/workflows/";
const CLI_WORKFLOW_PREFIX: &str = concat!(
    "https://github.com/arcium-hq/blackthorn/",
    ".github/workflows/blackthorn-release.yml@refs/tags/blackthorn-v"
);
const GITHUB_ISSUER: &str = "https://token.actions.githubusercontent.com";

// Sigstore Public Good trusted_root.json, pinned independently of the supplied bundle.
// rekor.sigstore.dev (P-256)
const REKOR_ID: &str = "c0d23d6ad406973f9559f3ba2d1ca01f84147d8ffc5b8445c224f98b9591801d";
const REKOR_SPKI: &str = concat!(
    "3059301306072a8648ce3d020106082a8648ce3d03010703420004d86d98fb6b5a6dd4d5",
    "e41706881231d1af5f005c2b9016e62d21ad92ce0bdea5fac98634cee7c19e10bc52bfe2",
    "cb9e468563fff40fdb6362e10b7d0cf7e458b7"
);

// log2025-1.rekor.sigstore.dev (Ed25519)
const REKOR_2025_ID: &str = "cf1199155bddd051268d1f16ac5c0c75c009f6fb5a63f4177f8e18d7051e3fa0";
const REKOR_2025_SPKI: &str = concat!(
    "302a300506032b6570032100b7cae5a759271b08df6dc5c060f600927d1788bcf5c7c3b8",
    "b7462412189edb8e"
);

// Fulcio sigstore-intermediate followed by both sigstore roots.
const FULCIO_POINTS: [&str; 3] = [
    concat!(
        "04f11552ff2b07f8d3afb836723c866d8a581417d3656ab62901df473f5bc1047d54e425",
        "7becb492eecd19887e2713b1efee9b52e8bbef47f49393bf7c2d580cccb949e077887c5d",
        "ed1d269ec4b718a52012af5912d0dfd1801273ffd8d60a25e7"
    ),
    concat!(
        "04b4b203b222e64fa934ef19116634ca57a6583a303a435ade42fe1991396791967a12fd",
        "fc0f5b44d03745baec6798b425c6acb5a44bed2a797e9fe30f9771a9cfd475356796f4b5",
        "e9a9fed987ecc1efd0b8ba254540ab70e136fb6880e7eb7377"
    ),
    concat!(
        "04fb5de153e2b6f73d01b04b821a8ed2e4dff3a59e981a9e0681725629b1806be62fb8ca",
        "7074edc79bdcb3f43883997717b15faf5ce6256ec89450f87cf4e728be505dee0560251e",
        "9892e6c874f87d861c4ed25eb935102e66d53af5f4bf6083dd"
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSigstoreBundle {
    pub log_index: i64,
    /// Authenticated by the verified Rekor signed entry timestamp and checked against cert validity.
    pub integrated_time: i64,
    pub signer_uri: String,
    pub issuer_uri: String,
    pub rekor_origin: String,
}

#[derive(Clone, Copy)]
enum SignerPolicy<'a> {
    TransparencyMain,
    CliReleaseTag(&'a str),
}

pub fn is_full_sigstore_bundle(bundle_json: &str) -> bool {
    serde_json::from_str::<Value>(bundle_json).is_ok_and(|bundle| {
        bundle.get("messageSignature").is_some()
            || bundle
                .pointer("/verificationMaterial/certificate")
                .is_some()
    })
}

fn text<'a>(value: &'a Value, path: &str) -> Result<&'a str, String> {
    value
        .pointer(path)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing or invalid Sigstore field {path}."))
}

fn decode(encoded: &str) -> Result<Vec<u8>, String> {
    B64.decode(encoded)
        .map_err(|_| "Invalid Sigstore base64.".into())
}

pub(super) fn as_i64(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn as_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

/// A cursor over one DER container. Each read consumes a complete, definite-length TLV.
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    fn tag(&self) -> Result<u8, String> {
        self.0
            .first()
            .copied()
            .ok_or_else(|| "Missing DER element.".into())
    }

    fn take(&mut self, expected: u8) -> Result<&'a [u8], String> {
        let Some((&tag, rest)) = self.0.split_first() else {
            return Err("Missing DER element.".into());
        };
        if tag != expected || tag & 0x1f == 0x1f {
            return Err("Unexpected DER tag.".into());
        }
        let (&first, rest) = rest.split_first().ok_or("Missing DER length.")?;
        let (len, rest) = if first < 128 {
            (usize::from(first), rest)
        } else {
            let count = usize::from(first & 0x7f);
            if count == 0 || count > size_of::<usize>() || rest.first() == Some(&0) {
                return Err("Invalid DER length.".into());
            }
            let (bytes, rest) = rest
                .split_at_checked(count)
                .ok_or("Truncated DER length.")?;
            let len = bytes.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b));
            if len < 128 {
                return Err("Non-minimal DER length.".into());
            }
            (len, rest)
        };
        let (value, tail) = rest.split_at_checked(len).ok_or("Truncated DER element.")?;
        self.0 = tail;
        Ok(value)
    }

    fn finish(self) -> Result<(), String> {
        if !self.0.is_empty() {
            return Err("Unexpected trailing DER data.".into());
        }
        Ok(())
    }

    fn only(mut self, tag: u8) -> Result<&'a [u8], String> {
        let value = self.take(tag)?;
        self.finish()?;
        Ok(value)
    }

    fn bits(&mut self) -> Result<&'a [u8], String> {
        self.take(0x03)?
            .strip_prefix(&[0])
            .ok_or_else(|| "Expected a byte-aligned DER bit string.".into())
    }

    fn time(&mut self) -> Result<i64, String> {
        let tag = self.tag()?;
        let year_len = match tag {
            0x17 => 2,
            0x18 => 4,
            _ => return Err("Invalid Fulcio certificate time tag.".into()),
        };
        let digits = self
            .take(tag)?
            .strip_suffix(b"Z")
            .ok_or("Expected UTC certificate time.")?;
        if digits.len() != year_len + 10 || !digits.iter().all(u8::is_ascii_digit) {
            return Err("Invalid Fulcio certificate time.".into());
        }
        let number = |bytes: &[u8]| {
            bytes
                .iter()
                .fold(0u32, |n, &b| n * 10 + u32::from(b - b'0'))
        };
        let (year, rest) = digits.split_at(year_len);
        let mut year = number(year) as i32;
        if year_len == 2 {
            year += if year < 50 { 2000 } else { 1900 };
        }
        let pair = |i: usize| number(&rest[i..i + 2]);
        NaiveDate::from_ymd_opt(year, pair(0), pair(2))
            .and_then(|date| date.and_hms_opt(pair(4), pair(6), pair(8)))
            .map(|date| date.and_utc().timestamp())
            .ok_or_else(|| "Invalid Fulcio certificate date.".into())
    }
}

struct Leaf<'a> {
    key: UnparsedPublicKey<&'a [u8]>,
    signer_uri: &'a str,
    not_before: i64,
    not_after: i64,
}

fn leaf_key(spki: &[u8]) -> Result<UnparsedPublicKey<&[u8]>, String> {
    let mut spki = Der(spki);
    let mut algorithm = Der(spki.take(0x30)?);
    if algorithm.take(0x06)? != b"\x2a\x86\x48\xce\x3d\x02\x01" {
        return Err("Expected an EC public key in the Fulcio certificate.".into());
    }
    let curve = algorithm.take(0x06)?;
    algorithm.finish()?;
    let point = spki.bits()?;
    spki.finish()?;
    let verifier = match (curve, point.len(), point.first()) {
        (b"\x2a\x86\x48\xce\x3d\x03\x01\x07", 65, Some(4)) => &ECDSA_P256_SHA256_ASN1,
        (b"\x2b\x81\x04\x00\x22", 97, Some(4)) => &ECDSA_P384_SHA384_ASN1,
        _ => return Err("Invalid or unsupported Fulcio certificate curve or point.".into()),
    };
    Ok(UnparsedPublicKey::new(verifier, point))
}

fn workflow_uri<'a>(san: &'a [u8], expected: SignerPolicy<'_>) -> Result<&'a str, String> {
    let mut names = Der(Der(san).only(0x30)?);
    let mut signer = None;
    while !names.0.is_empty() {
        let tag = names.tag()?;
        let name = names.take(tag)?;
        if tag == 0x86 {
            let uri = std::str::from_utf8(name).map_err(|_| "Invalid Fulcio signer URI.")?;
            let matches = match expected {
                SignerPolicy::TransparencyMain => {
                    uri.starts_with(WORKFLOW_PREFIX) && uri.ends_with("@refs/heads/main")
                }
                SignerPolicy::CliReleaseTag(ver) => {
                    uri.strip_prefix(CLI_WORKFLOW_PREFIX) == Some(ver)
                }
            };
            if matches {
                signer = Some(uri);
            }
        }
    }
    let err = match expected {
        SignerPolicy::TransparencyMain => "Expected the Blackthorn release workflow on main.",
        SignerPolicy::CliReleaseTag(_) => "Expected Arcium's Blackthorn CLI release workflow tag.",
    };
    signer.ok_or_else(|| err.into())
}

fn certificate_identity<'a>(
    extensions: &'a [u8],
    expected: SignerPolicy<'_>,
) -> Result<&'a str, String> {
    const SAN: &[u8] = b"\x55\x1d\x11";
    const BASIC_CONSTRAINTS: &[u8] = b"\x55\x1d\x13";
    const ISSUER_V1: &[u8] = b"\x2b\x06\x01\x04\x01\x83\xbf\x30\x01\x01";
    const ISSUER_V2: &[u8] = b"\x2b\x06\x01\x04\x01\x83\xbf\x30\x01\x08";

    let mut extensions = Der(Der(extensions).only(0x30)?);
    let mut signer = None;
    let mut issuer_found = false;
    while !extensions.0.is_empty() {
        let mut ext = Der(extensions.take(0x30)?);
        let oid = ext.take(0x06)?;
        if ext.tag()? == 0x01 && ext.take(0x01)? != [0xff] {
            return Err("Invalid critical extension flag.".into());
        }
        let value = ext.take(0x04)?;
        ext.finish()?;
        match oid {
            SAN if signer.is_some() => return Err("Duplicate Fulcio subject names.".into()),
            SAN => signer = Some(workflow_uri(value, expected)?),
            BASIC_CONSTRAINTS => {
                let mut bc = Der(Der(value).only(0x30)?);
                if !bc.0.is_empty() && bc.tag()? == 0x01 && bc.take(0x01)? != [0x00] {
                    return Err("Fulcio leaf certificate cannot be a CA.".into());
                }
            }
            ISSUER_V1 | ISSUER_V2 => {
                let issuer = if oid == ISSUER_V2 {
                    Der(value).only(0x0c)?
                } else {
                    value
                };
                if issuer != GITHUB_ISSUER.as_bytes() {
                    return Err("The Fulcio issuer is not GitHub Actions.".into());
                }
                issuer_found = true;
            }
            _ => {}
        }
    }
    if !issuer_found {
        return Err("Missing Fulcio OIDC issuer.".into());
    }
    signer.ok_or_else(|| "Missing Fulcio subject names.".into())
}

fn verify_certificate<'a>(der: &'a [u8], expected: SignerPolicy<'_>) -> Result<Leaf<'a>, String> {
    const ECDSA_SHA384: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x03";
    let mut cert = Der(Der(der).only(0x30)?);
    let fields = cert.0;
    let mut tbs = Der(cert.take(0x30)?);
    // Signatures cover the original TBSCertificate tag and length as well as its contents.
    let tbs_raw = &fields[..fields.len() - cert.0.len()];
    if cert.take(0x30)? != ECDSA_SHA384 {
        return Err("Unexpected Fulcio certificate signature algorithm.".into());
    }
    let cert_sig = cert.bits()?;
    cert.finish()?;
    let trusted = FULCIO_POINTS.iter().any(|point| {
        hex::decode(point).is_ok_and(|key| {
            UnparsedPublicKey::new(&ECDSA_P384_SHA384_ASN1, key)
                .verify(tbs_raw, cert_sig)
                .is_ok()
        })
    });
    if !trusted {
        return Err("The certificate signature did not match a pinned Fulcio key.".into());
    }

    if tbs.tag()? == 0xa0 {
        Der(tbs.take(0xa0)?).only(0x02)?;
    }
    tbs.take(0x02)?; // Serial number
    if tbs.take(0x30)? != ECDSA_SHA384 {
        return Err("Inconsistent Fulcio signature algorithms.".into());
    }
    tbs.take(0x30)?; // Issuer name
    let mut validity = Der(tbs.take(0x30)?);
    let not_before = validity.time()?;
    let not_after = validity.time()?;
    validity.finish()?;
    if not_before > not_after {
        return Err("Invalid Fulcio certificate validity window.".into());
    }
    tbs.take(0x30)?; // Subject name
    let key = leaf_key(tbs.take(0x30)?)?;
    for optional_id in [0x81, 0x82] {
        if tbs.tag()? == optional_id {
            tbs.take(optional_id)?;
        }
    }
    let signer_uri = certificate_identity(tbs.take(0xa3)?, expected)?;
    tbs.finish()?;
    Ok(Leaf {
        key,
        signer_uri,
        not_before,
        not_after,
    })
}

fn verify_rekor_body(
    leaf_bytes: &[u8],
    digest: &[u8],
    signature: &[u8],
    certificate: &[u8],
) -> Result<(), String> {
    let body: Value =
        serde_json::from_slice(leaf_bytes).map_err(|_| "Invalid Rekor entry JSON.")?;
    if body["kind"] != "hashedrekord"
        || text(&body, "/spec/data/hash/algorithm")? != "sha256"
        || !text(&body, "/spec/data/hash/value")?.eq_ignore_ascii_case(&hex::encode(digest))
    {
        return Err("The Rekor entry does not match the statement digest.".into());
    }
    if decode(text(&body, "/spec/signature/content")?)? != signature {
        return Err("The Rekor entry contains a different statement signature.".into());
    }
    let pem = decode(text(&body, "/spec/signature/publicKey/content")?)?;
    let encoded = std::str::from_utf8(&pem)
        .map_err(|_| "Invalid Rekor certificate text.")?
        .trim()
        .strip_prefix("-----BEGIN CERTIFICATE-----")
        .and_then(|s| s.strip_suffix("-----END CERTIFICATE-----"))
        .ok_or("Expected a PEM certificate in the Rekor entry.")?;
    if decode(&encoded.split_whitespace().collect::<String>())? != certificate {
        return Err("The Rekor entry contains a different certificate.".into());
    }
    Ok(())
}

fn hash_bytes(encoded: &str) -> Result<[u8; 32], String> {
    decode(encoded)?
        .try_into()
        .map_err(|_| "Invalid Rekor hash length.".into())
}

fn verify_inclusion(leaf_bytes: &[u8], proof: &Value) -> Result<u64, String> {
    let proof_index = as_u64(&proof["logIndex"]).ok_or("Invalid Rekor proof index.")?;
    let size = as_u64(&proof["treeSize"]).ok_or("Invalid Rekor tree size.")?;
    if proof_index >= size {
        return Err("The Rekor proof index is outside the tree.".into());
    }
    let root = hash_bytes(text(proof, "/rootHash")?)?;
    let path = proof["hashes"]
        .as_array()
        .ok_or("Missing Rekor inclusion path.")?;

    // RFC 6962. A rightmost node without a sibling advances to its first paired ancestor.
    let mut index = proof_index;
    let mut last = size - 1;
    let mut hash: [u8; 32] = Sha256::new()
        .chain_update([0])
        .chain_update(leaf_bytes)
        .finalize()
        .into();
    for sibling in path {
        if last == 0 {
            return Err("The Rekor inclusion path is too long.".into());
        }
        let sibling = hash_bytes(sibling.as_str().ok_or("Invalid Rekor inclusion hash.")?)?;
        let (left, right) = if index & 1 == 1 || index == last {
            while index & 1 == 0 && index != 0 {
                index >>= 1;
                last >>= 1;
            }
            (sibling, hash)
        } else {
            (hash, sibling)
        };
        hash = Sha256::new()
            .chain_update([1])
            .chain_update(left)
            .chain_update(right)
            .finalize()
            .into();
        index >>= 1;
        last >>= 1;
    }
    if last != 0 || hash != root {
        return Err("The Rekor Merkle inclusion proof is invalid.".into());
    }
    Ok(size)
}

fn verify_checkpoint(
    proof: &Value,
    size: u64,
    key_hint: &[u8; 4],
    key: &UnparsedPublicKey<&[u8]>,
) -> Result<String, String> {
    let (body, signatures) = text(proof, "/checkpoint/envelope")?
        .split_once("\n\n")
        .ok_or("Invalid Rekor checkpoint envelope.")?;
    let mut lines = body.split('\n');
    let origin = lines.next().unwrap_or_default();
    if origin.trim().is_empty()
        || lines.next() != Some(size.to_string().as_str())
        || lines.next() != Some(text(proof, "/rootHash")?)
        || lines.next().is_some()
    {
        return Err("The Rekor checkpoint does not match the inclusion proof.".into());
    }
    let signed = format!("{body}\n");
    let verified = signatures.lines().any(|line| {
        let Some(token) = line
            .strip_prefix("\u{2014} ")
            .and_then(|s| s.split_whitespace().next_back())
        else {
            return false;
        };
        B64.decode(token).is_ok_and(|signature| {
            signature.len() > 4
                && &signature[..4] == key_hint
                && key.verify(signed.as_bytes(), &signature[4..]).is_ok()
        })
    });
    if !verified {
        return Err("The Rekor checkpoint signature is invalid.".into());
    }
    Ok(origin.to_string())
}

pub fn verify_sigstore_bundle(
    statement_bytes: &[u8],
    bundle_json: &str,
) -> Result<VerifiedSigstoreBundle, String> {
    verify_sigstore_bundle_with(statement_bytes, bundle_json, SignerPolicy::TransparencyMain)
}

pub fn verify_blackthorn_cli_sigstore_bundle(
    binary_bytes: &[u8],
    bundle_json: &str,
    version: &str,
) -> Result<VerifiedSigstoreBundle, String> {
    verify_sigstore_bundle_with(
        binary_bytes,
        bundle_json,
        SignerPolicy::CliReleaseTag(version),
    )
}

fn verify_sigstore_bundle_with(
    payload_bytes: &[u8],
    bundle_json: &str,
    expected: SignerPolicy<'_>,
) -> Result<VerifiedSigstoreBundle, String> {
    let bundle: Value =
        serde_json::from_str(bundle_json).map_err(|_| "Invalid Sigstore bundle JSON.")?;
    if !text(&bundle, "/mediaType")?.starts_with("application/vnd.dev.sigstore.bundle.v0.") {
        return Err("Unsupported Sigstore bundle media type.".into());
    }
    let digest = Sha256::digest(payload_bytes);
    let message = &bundle["messageSignature"];
    if text(message, "/messageDigest/algorithm")? != "SHA2_256"
        || decode(text(message, "/messageDigest/digest")?)? != digest[..]
    {
        return Err("The Sigstore digest does not match the payload.".into());
    }
    let signature = decode(text(message, "/signature")?)?;
    let material = &bundle["verificationMaterial"];
    let cert_der = decode(text(material, "/certificate/rawBytes")?)?;
    let leaf = verify_certificate(&cert_der, expected)?;
    leaf.key
        .verify(payload_bytes, &signature)
        .map_err(|_| "Invalid payload signature.")?;

    let entry = material
        .pointer("/tlogEntries/0")
        .ok_or("Missing Rekor entry.")?;
    let log_index = as_i64(&entry["logIndex"])
        .filter(|index| *index >= 0)
        .ok_or("Invalid Rekor log index.")?;
    let integrated_time =
        as_i64(&entry["integratedTime"]).ok_or("Invalid Rekor integration time.")?;
    let log_id_bytes: [u8; 32] = decode(text(entry, "/logId/keyId")?)?
        .try_into()
        .map_err(|_| "Invalid Rekor log ID length.")?;
    let log_id_hex = hex::encode(log_id_bytes);
    let key_hint: [u8; 4] = [
        log_id_bytes[0],
        log_id_bytes[1],
        log_id_bytes[2],
        log_id_bytes[3],
    ];
    let (spki_hex, key_len, algorithm): (&str, usize, &'static dyn VerificationAlgorithm) =
        match log_id_hex.as_str() {
            REKOR_ID => (REKOR_SPKI, 65, &ECDSA_P256_SHA256_ASN1),
            REKOR_2025_ID => (REKOR_2025_SPKI, 32, &ED25519),
            _ => return Err("Unknown Rekor log ID.".into()),
        };
    let spki = hex::decode(spki_hex).map_err(|_| "Invalid pinned Rekor key.")?;
    let offset = spki
        .len()
        .checked_sub(key_len)
        .ok_or("Invalid Rekor key length.")?;
    let key = UnparsedPublicKey::new(algorithm, &spki[offset..]);

    let cb_b64 = text(entry, "/canonicalizedBody")?;
    let leaf_bytes = decode(cb_b64)?;
    verify_rekor_body(&leaf_bytes, &digest, &signature, &cert_der)?;
    let proof = &entry["inclusionProof"];
    let size = verify_inclusion(&leaf_bytes, proof)?;
    let rekor_origin = verify_checkpoint(proof, size, &key_hint, &key)?;
    // Require a verified signed entry timestamp so integratedTime is cryptographically authenticated.
    let promise = entry
        .get("inclusionPromise")
        .filter(|v| !v.is_null())
        .ok_or("Missing Rekor signed entry timestamp (inclusionPromise).")?;
    let set = decode(text(promise, "/signedEntryTimestamp")?)?;
    // Only the already decoded base64 body, hex log ID and decimal integers enter this JSON.
    let payload = format!(
        r#"{{"body":"{cb_b64}","integratedTime":{integrated_time},"logID":"{log_id_hex}","logIndex":{log_index}}}"#
    );
    key.verify(payload.as_bytes(), &set)
        .map_err(|_| "Invalid Rekor signed entry timestamp.")?;
    if !(leaf.not_before..=leaf.not_after).contains(&integrated_time) {
        return Err("The Fulcio certificate was not valid at the Rekor integration time.".into());
    }

    Ok(VerifiedSigstoreBundle {
        log_index,
        integrated_time,
        signer_uri: leaf.signer_uri.to_string(),
        issuer_uri: GITHUB_ISSUER.into(),
        rekor_origin,
    })
}
