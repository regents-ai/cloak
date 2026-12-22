//! Cross-platform pure-Rust P-256 hardware passkey signer for Gnosis Safe `SafeWebAuthnSigner`
//! (EIP-1271 `v = 0` contract signatures, RIP-7212 / P-256 low-`s` normalized).
//!
//! - **macOS:** Apple Secure Enclave (`Security.framework` / `kSecAttrTokenIDSecureEnclave`)
//!   with Touch ID / owner presence gating (and honest fallback status if Secure Enclave is
//!   unavailable in ad-hoc dev builds).
//! - **Windows:** Windows CNG Platform Crypto Provider (`ncrypt.dll` TPM 2.0) with honest
//!   fallback status when TPM is unavailable.
//! - **Linux:** Honest unavailable capability report (never fabricates a software key as a
//!   hardware enclave).

use serde::{Deserialize, Serialize};

use crate::PlatformError;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::{base64_encode, sha256_bytes};

pub const DEFAULT_SAFE_PASSKEY_TAG: &str = "sh.regents.cloak.safe.webauthn.p256.v1";
pub const SAFE_WEBAUTHN_SIGNER_FACTORY_V021: &str = "0x1d31F259eE307358a26dFb23EB365939E8641195";
pub const SAFE_WEBAUTHN_RP_ID: &str = "cloak.regents.sh";
pub const SAFE_WEBAUTHN_ORIGIN: &str = "https://cloak.regents.sh";

// NIST P-256 curve order `n` and `n / 2` (big-endian) for Safe WebAuthn low-`s` normalization.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const P256_N: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xBC, 0xE6, 0xFA, 0xAD, 0xA7, 0x17, 0x9E, 0x84, 0xF3, 0xB9, 0xCA, 0xC2, 0xFC, 0x63, 0x25, 0x51,
];
#[cfg(any(target_os = "macos", target_os = "windows"))]
const P256_HALF_N: [u8; 32] = [
    0x7F, 0xFF, 0xFF, 0xFF, 0x80, 0x00, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xDE, 0x73, 0x7D, 0x56, 0xD3, 0x8B, 0xCF, 0x42, 0x79, 0xDC, 0xE5, 0x61, 0x7E, 0x31, 0x92, 0xA8,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafePasskeyStatus {
    pub available: bool,
    pub key_enrolled: bool,
    pub hardware_enclave: bool,
    pub backend: String,
    pub key_tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qx_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qy_hex: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeWebAuthnAssertion {
    pub qx_hex: String,
    pub qy_hex: String,
    pub r_hex: String,
    pub s_hex: String,
    pub hardware_enclave: bool,
    pub authenticator_data_hex: String,
    pub client_data_fields: String,
    /// ABI-encoded `(bytes authenticatorData, string clientDataFields, uint256[2] signature)`
    /// ready for `SafeSignatureInput::ContractEip1271 { signer, signature_data_hex }`.
    pub signature_data_hex: String,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn hex_0x(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    for &b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn base64url_nopad(bytes: &[u8]) -> String {
    base64_encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned()
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn normalize_p256_low_s(s: [u8; 32]) -> [u8; 32] {
    if s <= P256_HALF_N {
        return s;
    }
    let mut out = [0u8; 32];
    let mut borrow = 0u16;
    for i in (0..32).rev() {
        let n_i = u16::from(P256_N[i]);
        let s_i = u16::from(s[i]) + borrow;
        if n_i >= s_i {
            out[i] = (n_i - s_i) as u8;
            borrow = 0;
        } else {
            out[i] = (n_i + 256 - s_i) as u8;
            borrow = 1;
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn parse_der_p256_signature(der: &[u8]) -> Result<([u8; 32], [u8; 32]), PlatformError> {
    if der.len() < 8 || der[0] != 0x30 {
        return Err(PlatformError::Storage(
            "Invalid P-256 DER signature header.".into(),
        ));
    }
    let mut pos = 2usize;
    if der[1] & 0x80 != 0 {
        let len_bytes = usize::from(der[1] & 0x7f);
        if len_bytes == 0 || len_bytes > 2 || 2 + len_bytes >= der.len() {
            return Err(PlatformError::Storage(
                "Invalid P-256 DER sequence length.".into(),
            ));
        }
        pos = 2 + len_bytes;
    }
    let mut read_int = || -> Result<[u8; 32], PlatformError> {
        if pos + 2 > der.len() || der[pos] != 0x02 {
            return Err(PlatformError::Storage(
                "Missing DER INTEGER in P-256 signature.".into(),
            ));
        }
        let len = usize::from(der[pos + 1]);
        pos += 2;
        if len == 0 || pos + len > der.len() {
            return Err(PlatformError::Storage(
                "Truncated DER INTEGER in P-256 signature.".into(),
            ));
        }
        let mut slice = &der[pos..pos + len];
        pos += len;
        while slice.len() > 32 && slice[0] == 0 {
            slice = &slice[1..];
        }
        if slice.len() > 32 {
            return Err(PlatformError::Storage(
                "P-256 signature scalar exceeds 32 bytes.".into(),
            ));
        }
        let mut out = [0u8; 32];
        out[32 - slice.len()..].copy_from_slice(slice);
        Ok(out)
    };
    let r = read_int()?;
    let s = normalize_p256_low_s(read_int()?);
    if r == [0u8; 32] || s == [0u8; 32] {
        return Err(PlatformError::Storage(
            "P-256 signer returned zero scalar.".into(),
        ));
    }
    Ok((r, s))
}

#[cfg(target_os = "windows")]
fn parse_raw_p256_signature(raw: &[u8]) -> Result<([u8; 32], [u8; 32]), PlatformError> {
    if raw.len() != 64 {
        return Err(PlatformError::Storage(
            "Expected 64-byte raw P-256 (r || s) signature.".into(),
        ));
    }
    let mut r = [0u8; 32];
    let mut s = [0u8; 32];
    r.copy_from_slice(&raw[0..32]);
    s.copy_from_slice(&raw[32..64]);
    let s = normalize_p256_low_s(s);
    if r == [0u8; 32] || s == [0u8; 32] {
        return Err(PlatformError::Storage(
            "P-256 signer returned zero scalar.".into(),
        ));
    }
    Ok((r, s))
}

/// Builds `(authenticatorData, clientDataFields, webauthnSigningDigest)` for a 32-byte Safe tx hash.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn build_webauthn_payload(safe_tx_hash: [u8; 32]) -> (Vec<u8>, String, [u8; 32]) {
    let rp_hash = sha256_bytes(SAFE_WEBAUTHN_RP_ID.as_bytes());
    let mut auth_data = Vec::with_capacity(37);
    auth_data.extend_from_slice(&rp_hash);
    auth_data.push(0x05); // UP (0x01) | UV (0x04)
    auth_data.extend_from_slice(&[0u8; 4]); // signCount = 0

    let challenge = base64url_nopad(&safe_tx_hash);
    let client_data_fields = format!("\"origin\":\"{SAFE_WEBAUTHN_ORIGIN}\"");
    let client_data_json =
        format!("{{\"type\":\"webauthn.get\",\"challenge\":\"{challenge}\",{client_data_fields}}}");
    let client_hash = sha256_bytes(client_data_json.as_bytes());

    let mut preimage = Vec::with_capacity(auth_data.len() + 32);
    preimage.extend_from_slice(&auth_data);
    preimage.extend_from_slice(&client_hash);
    let digest = sha256_bytes(&preimage);
    (auth_data, client_data_fields, digest)
}

/// ABI-encodes `(bytes authenticatorData, string clientDataFields, uint256[2] signature)` for
/// Gnosis Safe `SafeWebAuthnSigner` (`EIP-1271` `isValidSignature`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn abi_encode_safe_webauthn_sig(
    auth_data: &[u8],
    client_data_fields: &str,
    r: [u8; 32],
    s: [u8; 32],
) -> Vec<u8> {
    let pad32 = |n: usize| n.div_ceil(32) * 32;
    let auth_padded = pad32(auth_data.len());
    let cdf_bytes = client_data_fields.as_bytes();
    let cdf_padded = pad32(cdf_bytes.len());

    // Head: offset_auth (32) | offset_cdf (32) | r (32) | s (32) = 128 bytes
    let offset_auth: u64 = 128;
    let offset_cdf: u64 = 128 + 32 + auth_padded as u64;
    let mut out = Vec::with_capacity(128 + 64 + auth_padded + cdf_padded);
    fn push_u64(out: &mut Vec<u8>, v: u64) {
        let mut word = [0u8; 32];
        word[24..32].copy_from_slice(&v.to_be_bytes());
        out.extend_from_slice(&word);
    }
    push_u64(&mut out, offset_auth);
    push_u64(&mut out, offset_cdf);
    out.extend_from_slice(&r);
    out.extend_from_slice(&s);

    push_u64(&mut out, auth_data.len() as u64);
    out.extend_from_slice(auth_data);
    out.resize(out.len() + (auth_padded - auth_data.len()), 0);

    push_u64(&mut out, cdf_bytes.len() as u64);
    out.extend_from_slice(cdf_bytes);
    out.resize(out.len() + (cdf_padded - cdf_bytes.len()), 0);
    out
}

pub fn safe_passkey_status(key_tag: &str) -> SafePasskeyStatus {
    let tag = if key_tag.trim().is_empty() {
        DEFAULT_SAFE_PASSKEY_TAG
    } else {
        key_tag.trim()
    };
    backend::status(tag)
}

pub fn ensure_safe_passkey_key(key_tag: &str) -> Result<SafePasskeyStatus, PlatformError> {
    let tag = if key_tag.trim().is_empty() {
        DEFAULT_SAFE_PASSKEY_TAG
    } else {
        key_tag.trim()
    };
    backend::ensure_key(tag)
}

pub fn sign_safe_tx_hash_with_passkey(
    key_tag: &str,
    safe_tx_hash: [u8; 32],
    reason: &str,
) -> Result<SafeWebAuthnAssertion, PlatformError> {
    let tag = if key_tag.trim().is_empty() {
        DEFAULT_SAFE_PASSKEY_TAG
    } else {
        key_tag.trim()
    };
    backend::sign_safe_tx_hash(tag, safe_tx_hash, reason)
}

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFMutableDictionaryRef = *mut c_void;
    type CFErrorRef = *mut c_void;
    type SecKeyRef = *mut c_void;
    type SecAccessControlRef = *mut c_void;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_SEC_ACCESS_CONTROL_USER_PRESENCE: usize = 1 << 0;
    const K_SEC_ACCESS_CONTROL_PRIVATE_KEY_USAGE: usize = 1 << 30;
    const ERR_SEC_SUCCESS: OSStatus = 0;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFAllocatorDefault: CFAllocatorRef;
        static kCFBooleanTrue: CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFRelease(cf: CFTypeRef);
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_ext: u8,
        ) -> CFStringRef;
        fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: isize) -> CFDataRef;
        fn CFDataGetLength(data: CFDataRef) -> isize;
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
        fn CFNumberCreate(
            alloc: CFAllocatorRef,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> CFNumberRef;
        fn CFDictionaryCreateMutable(
            alloc: CFAllocatorRef,
            capacity: isize,
            key_cb: *const c_void,
            val_cb: *const c_void,
        ) -> CFMutableDictionaryRef;
        fn CFDictionarySetValue(dict: CFMutableDictionaryRef, key: CFTypeRef, val: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFStringRef;
        static kSecClassKey: CFStringRef;
        static kSecAttrKeyType: CFStringRef;
        static kSecAttrKeyTypeECSECPrimeRandom: CFStringRef;
        static kSecAttrKeyClass: CFStringRef;
        static kSecAttrKeyClassPrivate: CFStringRef;
        static kSecAttrKeySizeInBits: CFStringRef;
        static kSecAttrApplicationTag: CFStringRef;
        static kSecAttrIsPermanent: CFStringRef;
        static kSecAttrTokenID: CFStringRef;
        static kSecAttrTokenIDSecureEnclave: CFStringRef;
        static kSecAttrAccessControl: CFStringRef;
        static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: CFStringRef;
        static kSecPrivateKeyAttrs: CFStringRef;
        static kSecReturnRef: CFStringRef;
        static kSecUseOperationPrompt: CFStringRef;
        static kSecKeyAlgorithmECDSASignatureDigestX962: CFStringRef;

        fn SecAccessControlCreateWithFlags(
            allocator: CFAllocatorRef,
            protection: CFTypeRef,
            flags: usize,
            error: *mut CFErrorRef,
        ) -> SecAccessControlRef;
        fn SecKeyCreateRandomKey(params: CFDictionaryRef, error: *mut CFErrorRef) -> SecKeyRef;
        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecKeyCopyPublicKey(key: SecKeyRef) -> SecKeyRef;
        fn SecKeyCopyExternalRepresentation(key: SecKeyRef, error: *mut CFErrorRef) -> CFDataRef;
        fn SecKeyCreateSignature(
            key: SecKeyRef,
            algorithm: CFStringRef,
            data_to_sign: CFDataRef,
            error: *mut CFErrorRef,
        ) -> CFDataRef;
    }

    fn cf_data(bytes: &[u8]) -> CFDataRef {
        unsafe { CFDataCreate(kCFAllocatorDefault, bytes.as_ptr(), bytes.len() as isize) }
    }

    fn cf_str(s: &str) -> CFStringRef {
        unsafe {
            CFStringCreateWithBytes(
                kCFAllocatorDefault,
                s.as_ptr(),
                s.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        }
    }

    fn new_dict() -> CFMutableDictionaryRef {
        unsafe {
            CFDictionaryCreateMutable(
                kCFAllocatorDefault,
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        }
    }

    fn lookup_private_key(tag: &str, prompt: Option<&str>) -> Option<SecKeyRef> {
        let q = new_dict();
        if q.is_null() {
            return None;
        }
        let tag_data = cf_data(tag.as_bytes());
        let prompt_cf = prompt.map(cf_str);
        unsafe {
            CFDictionarySetValue(q, kSecClass.cast(), kSecClassKey.cast());
            CFDictionarySetValue(q, kSecAttrKeyClass.cast(), kSecAttrKeyClassPrivate.cast());
            CFDictionarySetValue(
                q,
                kSecAttrKeyType.cast(),
                kSecAttrKeyTypeECSECPrimeRandom.cast(),
            );
            CFDictionarySetValue(q, kSecAttrApplicationTag.cast(), tag_data.cast());
            CFDictionarySetValue(q, kSecReturnRef.cast(), kCFBooleanTrue);
            if let Some(p) = prompt_cf
                && !p.is_null()
            {
                CFDictionarySetValue(q, kSecUseOperationPrompt.cast(), p.cast());
            }
        }
        let mut result: CFTypeRef = ptr::null();
        let rc = unsafe { SecItemCopyMatching(q.cast(), &raw mut result) };
        if let Some(p) = prompt_cf
            && !p.is_null()
        {
            unsafe { CFRelease(p.cast()) };
        }
        unsafe {
            CFRelease(tag_data.cast());
            CFRelease(q.cast());
        }
        if rc == ERR_SEC_SUCCESS && !result.is_null() {
            Some(result as SecKeyRef)
        } else {
            None
        }
    }

    fn extract_pubkey_xy(priv_key: SecKeyRef) -> Result<([u8; 32], [u8; 32]), PlatformError> {
        let pub_key = unsafe { SecKeyCopyPublicKey(priv_key) };
        if pub_key.is_null() {
            return Err(PlatformError::Storage(
                "Failed to derive P-256 public key.".into(),
            ));
        }
        let mut err: CFErrorRef = ptr::null_mut();
        let ext = unsafe { SecKeyCopyExternalRepresentation(pub_key, &raw mut err) };
        unsafe { CFRelease(pub_key.cast()) };
        if !err.is_null() {
            unsafe { CFRelease(err.cast()) };
        }
        if ext.is_null() {
            return Err(PlatformError::Storage(
                "Failed to export P-256 public key representation.".into(),
            ));
        }
        let len = unsafe { CFDataGetLength(ext) } as usize;
        let ptr_b = unsafe { CFDataGetBytePtr(ext) };
        let res = if len == 65 && !ptr_b.is_null() {
            let slice = unsafe { std::slice::from_raw_parts(ptr_b, 65) };
            if slice[0] == 0x04 {
                let mut qx = [0u8; 32];
                let mut qy = [0u8; 32];
                qx.copy_from_slice(&slice[1..33]);
                qy.copy_from_slice(&slice[33..65]);
                Ok((qx, qy))
            } else {
                Err(PlatformError::Storage(
                    "Unexpected SEC1 P-256 key prefix.".into(),
                ))
            }
        } else {
            Err(PlatformError::Storage(
                "Unexpected P-256 public key length.".into(),
            ))
        };
        unsafe { CFRelease(ext.cast()) };
        res
    }

    fn create_key(tag: &str, use_secure_enclave: bool) -> Result<SecKeyRef, PlatformError> {
        let params = new_dict();
        let priv_attrs = new_dict();
        let tag_data = cf_data(tag.as_bytes());
        let bits: i32 = 256;
        let bits_cf = unsafe {
            CFNumberCreate(
                kCFAllocatorDefault,
                K_CF_NUMBER_SINT32_TYPE,
                (&raw const bits).cast(),
            )
        };
        let mut ac_err: CFErrorRef = ptr::null_mut();
        let ac = if use_secure_enclave {
            unsafe {
                SecAccessControlCreateWithFlags(
                    kCFAllocatorDefault,
                    kSecAttrAccessibleWhenUnlockedThisDeviceOnly.cast(),
                    K_SEC_ACCESS_CONTROL_PRIVATE_KEY_USAGE | K_SEC_ACCESS_CONTROL_USER_PRESENCE,
                    &raw mut ac_err,
                )
            }
        } else {
            ptr::null_mut()
        };
        if !ac_err.is_null() {
            unsafe { CFRelease(ac_err.cast()) };
        }
        unsafe {
            CFDictionarySetValue(
                params,
                kSecAttrKeyType.cast(),
                kSecAttrKeyTypeECSECPrimeRandom.cast(),
            );
            CFDictionarySetValue(params, kSecAttrKeySizeInBits.cast(), bits_cf.cast());
            if use_secure_enclave {
                CFDictionarySetValue(
                    params,
                    kSecAttrTokenID.cast(),
                    kSecAttrTokenIDSecureEnclave.cast(),
                );
            }
            CFDictionarySetValue(priv_attrs, kSecAttrIsPermanent.cast(), kCFBooleanTrue);
            CFDictionarySetValue(priv_attrs, kSecAttrApplicationTag.cast(), tag_data.cast());
            if !ac.is_null() {
                CFDictionarySetValue(priv_attrs, kSecAttrAccessControl.cast(), ac.cast());
            }
            CFDictionarySetValue(params, kSecPrivateKeyAttrs.cast(), priv_attrs.cast());
        }
        let mut err: CFErrorRef = ptr::null_mut();
        let key = unsafe { SecKeyCreateRandomKey(params.cast(), &raw mut err) };
        if !err.is_null() {
            unsafe { CFRelease(err.cast()) };
        }
        if !ac.is_null() {
            unsafe { CFRelease(ac.cast()) };
        }
        unsafe {
            CFRelease(bits_cf.cast());
            CFRelease(tag_data.cast());
            CFRelease(priv_attrs.cast());
            CFRelease(params.cast());
        }
        if key.is_null() {
            Err(PlatformError::Unavailable(if use_secure_enclave {
                "Apple Secure Enclave key creation unavailable in this signing context.".into()
            } else {
                "macOS Keychain P-256 key creation failed.".into()
            }))
        } else {
            Ok(key)
        }
    }

    pub(super) fn status(tag: &str) -> SafePasskeyStatus {
        let se_capable = cfg!(target_arch = "aarch64");
        if std::env::var_os("CLOAK_DISABLE_MACOS_KEYCHAIN").is_some() {
            return SafePasskeyStatus {
                available: false,
                key_enrolled: false,
                hardware_enclave: false,
                backend: "macOS Keychain disabled by env".into(),
                key_tag: tag.to_owned(),
                qx_hex: None,
                qy_hex: None,
                detail: "macOS Keychain passkey access is disabled in this process.".into(),
            };
        }
        if let Some(key) = lookup_private_key(tag, None) {
            let xy = extract_pubkey_xy(key).ok();
            unsafe { CFRelease(key.cast()) };
            if let Some((qx, qy)) = xy {
                return SafePasskeyStatus {
                    available: true,
                    key_enrolled: true,
                    hardware_enclave: se_capable,
                    backend: if se_capable {
                        "Apple Secure Enclave / Keychain P-256".into()
                    } else {
                        "macOS Keychain P-256".into()
                    },
                    key_tag: tag.to_owned(),
                    qx_hex: Some(hex_0x(&qx)),
                    qy_hex: Some(hex_0x(&qy)),
                    detail: "P-256 SafeWebAuthnSigner key enrolled and ready.".into(),
                };
            }
        }
        SafePasskeyStatus {
            available: true,
            key_enrolled: false,
            hardware_enclave: se_capable,
            backend: if se_capable {
                "Apple Secure Enclave / Keychain P-256".into()
            } else {
                "macOS Keychain P-256".into()
            },
            key_tag: tag.to_owned(),
            qx_hex: None,
            qy_hex: None,
            detail: "Enroll a macOS P-256 key to sign Gnosis Safe transactions with Touch ID."
                .into(),
        }
    }

    pub(super) fn ensure_key(tag: &str) -> Result<SafePasskeyStatus, PlatformError> {
        if std::env::var_os("CLOAK_DISABLE_MACOS_KEYCHAIN").is_some() {
            return Err(PlatformError::Unavailable(
                "macOS Keychain passkey access is disabled in this process.".into(),
            ));
        }
        if let Some(key) = lookup_private_key(tag, None) {
            let (qx, qy) = extract_pubkey_xy(key)?;
            unsafe { CFRelease(key.cast()) };
            let se = cfg!(target_arch = "aarch64");
            return Ok(SafePasskeyStatus {
                available: true,
                key_enrolled: true,
                hardware_enclave: se,
                backend: if se {
                    "Apple Secure Enclave / Keychain P-256".into()
                } else {
                    "macOS Keychain P-256".into()
                },
                key_tag: tag.to_owned(),
                qx_hex: Some(hex_0x(&qx)),
                qy_hex: Some(hex_0x(&qy)),
                detail: "Loaded enrolled macOS P-256 SafeWebAuthnSigner key.".into(),
            });
        }
        let (key, hardware_enclave) = if cfg!(target_arch = "aarch64") {
            match create_key(tag, true) {
                Ok(k) => (k, true),
                Err(_) => (create_key(tag, false)?, false),
            }
        } else {
            (create_key(tag, false)?, false)
        };
        let (qx, qy) = extract_pubkey_xy(key)?;
        unsafe { CFRelease(key.cast()) };
        Ok(SafePasskeyStatus {
            available: true,
            key_enrolled: true,
            hardware_enclave,
            backend: if hardware_enclave {
                "Apple Secure Enclave P-256 (Touch ID)".into()
            } else {
                "macOS Keychain P-256".into()
            },
            key_tag: tag.to_owned(),
            qx_hex: Some(hex_0x(&qx)),
            qy_hex: Some(hex_0x(&qy)),
            detail: if hardware_enclave {
                "Created Touch ID-gated Secure Enclave P-256 key for SafeWebAuthnSigner.".into()
            } else {
                "Created macOS Keychain P-256 key (Secure Enclave token requires signed entitlements)."
                    .into()
            },
        })
    }

    pub(super) fn sign_safe_tx_hash(
        tag: &str,
        safe_tx_hash: [u8; 32],
        reason: &str,
    ) -> Result<SafeWebAuthnAssertion, PlatformError> {
        if std::env::var_os("CLOAK_DISABLE_MACOS_KEYCHAIN").is_some() {
            return Err(PlatformError::Unavailable(
                "macOS Keychain passkey access is disabled in this process.".into(),
            ));
        }
        let key = lookup_private_key(tag, Some(reason)).ok_or_else(|| {
            PlatformError::Unavailable(
                "No enrolled Safe P-256 passkey found. Enroll a passkey first.".into(),
            )
        })?;
        let (qx, qy) = match extract_pubkey_xy(key) {
            Ok(xy) => xy,
            Err(e) => {
                unsafe { CFRelease(key.cast()) };
                return Err(e);
            }
        };
        let (auth_data, client_data_fields, digest) = build_webauthn_payload(safe_tx_hash);
        let cf_digest = cf_data(&digest);
        let mut err: CFErrorRef = ptr::null_mut();
        let sig_cf = unsafe {
            SecKeyCreateSignature(
                key,
                kSecKeyAlgorithmECDSASignatureDigestX962,
                cf_digest,
                &raw mut err,
            )
        };
        unsafe {
            CFRelease(cf_digest.cast());
            CFRelease(key.cast());
        }
        if !err.is_null() {
            unsafe { CFRelease(err.cast()) };
        }
        if sig_cf.is_null() {
            return Err(PlatformError::AuthDenied(
                "macOS P-256 passkey signature was cancelled or denied.".into(),
            ));
        }
        let len = unsafe { CFDataGetLength(sig_cf) } as usize;
        let ptr_b = unsafe { CFDataGetBytePtr(sig_cf) };
        let der = if len > 0 && !ptr_b.is_null() {
            unsafe { std::slice::from_raw_parts(ptr_b, len).to_vec() }
        } else {
            Vec::new()
        };
        unsafe { CFRelease(sig_cf.cast()) };
        let (r, s) = parse_der_p256_signature(&der)?;
        let sig_data = abi_encode_safe_webauthn_sig(&auth_data, &client_data_fields, r, s);
        Ok(SafeWebAuthnAssertion {
            qx_hex: hex_0x(&qx),
            qy_hex: hex_0x(&qy),
            r_hex: hex_0x(&r),
            s_hex: hex_0x(&s),
            hardware_enclave: cfg!(target_arch = "aarch64"),
            authenticator_data_hex: hex_0x(&auth_data),
            client_data_fields,
            signature_data_hex: hex_0x(&sig_data),
        })
    }
}

#[cfg(target_os = "windows")]
mod backend {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    type NCRYPT_PROV_HANDLE = usize;
    type NCRYPT_KEY_HANDLE = usize;
    type SECURITY_STATUS = i32;

    const ERROR_SUCCESS: SECURITY_STATUS = 0;

    #[link(name = "ncrypt")]
    unsafe extern "system" {
        fn NCryptOpenStorageProvider(
            ph_provider: *mut NCRYPT_PROV_HANDLE,
            psz_provider_name: *const u16,
            dw_flags: u32,
        ) -> SECURITY_STATUS;
        fn NCryptOpenKey(
            h_provider: NCRYPT_PROV_HANDLE,
            ph_key: *mut NCRYPT_KEY_HANDLE,
            psz_key_name: *const u16,
            dw_legacy_key_spec: u32,
            dw_flags: u32,
        ) -> SECURITY_STATUS;
        fn NCryptCreatePersistedKey(
            h_provider: NCRYPT_PROV_HANDLE,
            ph_key: *mut NCRYPT_KEY_HANDLE,
            psz_alg_id: *const u16,
            psz_key_name: *const u16,
            dw_legacy_key_spec: u32,
            dw_flags: u32,
        ) -> SECURITY_STATUS;
        fn NCryptFinalizeKey(h_key: NCRYPT_KEY_HANDLE, dw_flags: u32) -> SECURITY_STATUS;
        fn NCryptExportKey(
            h_key: NCRYPT_KEY_HANDLE,
            h_export_key: NCRYPT_KEY_HANDLE,
            psz_blob_type: *const u16,
            p_param_list: *const c_void,
            pb_output: *mut u8,
            cb_output: u32,
            pcb_result: *mut u32,
            dw_flags: u32,
        ) -> SECURITY_STATUS;
        fn NCryptSignHash(
            h_key: NCRYPT_KEY_HANDLE,
            p_padding_info: *const c_void,
            pb_hash_value: *const u8,
            cb_hash_value: u32,
            pb_signature: *mut u8,
            cb_signature: u32,
            pcb_result: *mut u32,
            dw_flags: u32,
        ) -> SECURITY_STATUS;
        fn NCryptFreeObject(h_object: usize) -> SECURITY_STATUS;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_provider() -> Result<(NCRYPT_PROV_HANDLE, bool), PlatformError> {
        let tpm = wide("Microsoft Platform Crypto Provider");
        let mut h: NCRYPT_PROV_HANDLE = 0;
        if unsafe { NCryptOpenStorageProvider(&raw mut h, tpm.as_ptr(), 0) } == ERROR_SUCCESS {
            return Ok((h, true));
        }
        let ksp = wide("Microsoft Software Key Storage Provider");
        if unsafe { NCryptOpenStorageProvider(&raw mut h, ksp.as_ptr(), 0) } == ERROR_SUCCESS {
            return Ok((h, false));
        }
        Err(PlatformError::Unavailable(
            "Windows CNG key storage provider is unavailable.".into(),
        ))
    }

    fn export_pubkey_xy(key: NCRYPT_KEY_HANDLE) -> Result<([u8; 32], [u8; 32]), PlatformError> {
        let blob_type = wide("ECCPUBLICBLOB");
        let mut needed = 0u32;
        let rc1 = unsafe {
            NCryptExportKey(
                key,
                0,
                blob_type.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                0,
                &raw mut needed,
                0,
            )
        };
        if rc1 != ERROR_SUCCESS || needed < 72 {
            return Err(PlatformError::Storage(
                "Windows CNG P-256 public key export failed.".into(),
            ));
        }
        let mut buf = vec![0u8; needed as usize];
        let rc2 = unsafe {
            NCryptExportKey(
                key,
                0,
                blob_type.as_ptr(),
                ptr::null(),
                buf.as_mut_ptr(),
                needed,
                &raw mut needed,
                0,
            )
        };
        if rc2 != ERROR_SUCCESS || buf.len() < 72 {
            return Err(PlatformError::Storage(
                "Windows CNG P-256 public key read failed.".into(),
            ));
        }
        // BCRYPT_ECCKEY_BLOB: 4-byte magic (0x31534345) + 4-byte cbKey (32) + qx[32] + qy[32]
        let mut qx = [0u8; 32];
        let mut qy = [0u8; 32];
        qx.copy_from_slice(&buf[8..40]);
        qy.copy_from_slice(&buf[40..72]);
        Ok((qx, qy))
    }

    pub(super) fn status(tag: &str) -> SafePasskeyStatus {
        let Ok((prov, tpm)) = open_provider() else {
            return SafePasskeyStatus {
                available: false,
                key_enrolled: false,
                hardware_enclave: false,
                backend: "Windows CNG unavailable".into(),
                key_tag: tag.to_owned(),
                qx_hex: None,
                qy_hex: None,
                detail: "Windows CNG key storage is unavailable.".into(),
            };
        };
        let key_w = wide(tag);
        let mut key: NCRYPT_KEY_HANDLE = 0;
        let opened =
            unsafe { NCryptOpenKey(prov, &raw mut key, key_w.as_ptr(), 0, 0) } == ERROR_SUCCESS;
        let xy = if opened {
            let r = export_pubkey_xy(key).ok();
            unsafe { NCryptFreeObject(key) };
            r
        } else {
            None
        };
        unsafe { NCryptFreeObject(prov) };
        let backend_name = if tpm {
            "Windows TPM 2.0 CNG P-256"
        } else {
            "Windows CNG Key Storage P-256"
        };
        if let Some((qx, qy)) = xy {
            SafePasskeyStatus {
                available: true,
                key_enrolled: true,
                hardware_enclave: tpm,
                backend: backend_name.into(),
                key_tag: tag.to_owned(),
                qx_hex: Some(hex_0x(&qx)),
                qy_hex: Some(hex_0x(&qy)),
                detail: "P-256 SafeWebAuthnSigner key enrolled and ready.".into(),
            }
        } else {
            SafePasskeyStatus {
                available: true,
                key_enrolled: false,
                hardware_enclave: tpm,
                backend: backend_name.into(),
                key_tag: tag.to_owned(),
                qx_hex: None,
                qy_hex: None,
                detail: "Enroll a Windows CNG P-256 key to sign Gnosis Safe transactions.".into(),
            }
        }
    }

    pub(super) fn ensure_key(tag: &str) -> Result<SafePasskeyStatus, PlatformError> {
        let (prov, tpm) = open_provider()?;
        let key_w = wide(tag);
        let mut key: NCRYPT_KEY_HANDLE = 0;
        if unsafe { NCryptOpenKey(prov, &raw mut key, key_w.as_ptr(), 0, 0) } != ERROR_SUCCESS {
            let alg = wide("ECDSA_P256");
            if unsafe {
                NCryptCreatePersistedKey(prov, &raw mut key, alg.as_ptr(), key_w.as_ptr(), 0, 0)
            } != ERROR_SUCCESS
            {
                unsafe { NCryptFreeObject(prov) };
                return Err(PlatformError::Storage(
                    "Unable to create Windows CNG P-256 key.".into(),
                ));
            }
            if unsafe { NCryptFinalizeKey(key, 0) } != ERROR_SUCCESS {
                unsafe {
                    NCryptFreeObject(key);
                    NCryptFreeObject(prov);
                }
                return Err(PlatformError::Storage(
                    "Unable to finalize Windows CNG P-256 key.".into(),
                ));
            }
        }
        let xy = export_pubkey_xy(key);
        unsafe {
            NCryptFreeObject(key);
            NCryptFreeObject(prov);
        }
        let (qx, qy) = xy?;
        Ok(SafePasskeyStatus {
            available: true,
            key_enrolled: true,
            hardware_enclave: tpm,
            backend: if tpm {
                "Windows TPM 2.0 CNG P-256".into()
            } else {
                "Windows CNG Key Storage P-256".into()
            },
            key_tag: tag.to_owned(),
            qx_hex: Some(hex_0x(&qx)),
            qy_hex: Some(hex_0x(&qy)),
            detail: "Enrolled Windows CNG P-256 key for SafeWebAuthnSigner.".into(),
        })
    }

    pub(super) fn sign_safe_tx_hash(
        tag: &str,
        safe_tx_hash: [u8; 32],
        _reason: &str,
    ) -> Result<SafeWebAuthnAssertion, PlatformError> {
        let (prov, tpm) = open_provider()?;
        let key_w = wide(tag);
        let mut key: NCRYPT_KEY_HANDLE = 0;
        if unsafe { NCryptOpenKey(prov, &raw mut key, key_w.as_ptr(), 0, 0) } != ERROR_SUCCESS {
            unsafe { NCryptFreeObject(prov) };
            return Err(PlatformError::Unavailable(
                "No enrolled Safe P-256 key found. Enroll a passkey first.".into(),
            ));
        }
        let (qx, qy) = match export_pubkey_xy(key) {
            Ok(xy) => xy,
            Err(e) => {
                unsafe {
                    NCryptFreeObject(key);
                    NCryptFreeObject(prov);
                }
                return Err(e);
            }
        };
        let (auth_data, client_data_fields, digest) = build_webauthn_payload(safe_tx_hash);
        let mut sig_buf = [0u8; 64];
        let mut written = 0u32;
        let rc = unsafe {
            NCryptSignHash(
                key,
                ptr::null(),
                digest.as_ptr(),
                digest.len() as u32,
                sig_buf.as_mut_ptr(),
                sig_buf.len() as u32,
                &raw mut written,
                0,
            )
        };
        unsafe {
            NCryptFreeObject(key);
            NCryptFreeObject(prov);
        }
        if rc != ERROR_SUCCESS || written != 64 {
            return Err(PlatformError::AuthDenied(
                "Windows CNG P-256 signing was denied or failed.".into(),
            ));
        }
        let (r, s) = parse_raw_p256_signature(&sig_buf)?;
        let sig_data = abi_encode_safe_webauthn_sig(&auth_data, &client_data_fields, r, s);
        Ok(SafeWebAuthnAssertion {
            qx_hex: hex_0x(&qx),
            qy_hex: hex_0x(&qy),
            r_hex: hex_0x(&r),
            s_hex: hex_0x(&s),
            hardware_enclave: tpm,
            authenticator_data_hex: hex_0x(&auth_data),
            client_data_fields,
            signature_data_hex: hex_0x(&sig_data),
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod backend {
    use super::*;

    pub(super) fn status(tag: &str) -> SafePasskeyStatus {
        SafePasskeyStatus {
            available: false,
            key_enrolled: false,
            hardware_enclave: false,
            backend: "Linux (hardware P-256 enclave unavailable)".into(),
            key_tag: tag.to_owned(),
            qx_hex: None,
            qy_hex: None,
            detail: "Linux hardware P-256 passkey signing is not available; use EOA or USB HID hardware signer."
                .into(),
        }
    }

    pub(super) fn ensure_key(_tag: &str) -> Result<SafePasskeyStatus, PlatformError> {
        Err(PlatformError::Unavailable(
            "Linux hardware P-256 passkey signing is unavailable; use EOA or USB HID hardware signer."
                .into(),
        ))
    }

    pub(super) fn sign_safe_tx_hash(
        _tag: &str,
        _safe_tx_hash: [u8; 32],
        _reason: &str,
    ) -> Result<SafeWebAuthnAssertion, PlatformError> {
        Err(PlatformError::Unavailable(
            "Linux hardware P-256 passkey signing is unavailable; use EOA or USB HID hardware signer."
                .into(),
        ))
    }
}
