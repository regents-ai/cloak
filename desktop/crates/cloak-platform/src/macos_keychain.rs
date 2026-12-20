//! Read-only, non-interactive macOS Data Protection Keychain (`SecItemCopyMatching`) FFI reader.
//!
//! Strictly read-only: NEVER calls `SecItemAdd`, `SecItemUpdate`, or `SecItemDelete`,
//! and NEVER prompts interactively.

use crate::is_valid_keychain_field;
use thiserror::Error;

/// Exact Apple `OSStatus` error codes from `<Security/SecBase.h>`.
pub const ERR_SEC_SUCCESS: i32 = 0;
pub const ERR_SEC_USER_CANCELED: i32 = -128;
pub const ERR_SEC_NOT_AVAILABLE: i32 = -25291;
pub const ERR_SEC_AUTH_FAILED: i32 = -25293;
pub const ERR_SEC_NO_SUCH_KEYCHAIN: i32 = -25294;
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
pub const ERR_SEC_DECODE: i32 = -26275;
pub const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DataProtectionKeychainError {
    #[error("keychain item was not found in the Data Protection Keychain")]
    NotFound,
    #[error(
        "macOS Data Protection Keychain is locked or non-interactive access was refused (OSStatus {status})"
    )]
    Locked { status: i32 },
    #[error(
        "macOS Data Protection Keychain entitlement is unavailable for this build (OSStatus {status})"
    )]
    EntitlementUnavailable { status: i32 },
    #[error("macOS Data Protection Keychain is unavailable in this session (OSStatus {status})")]
    KeychainUnavailable { status: i32 },
    #[error("macOS Keychain authorization was cancelled (OSStatus {status})")]
    AuthCanceled { status: i32 },
    #[error("invalid keychain query input: {0}")]
    InvalidInput(String),
    #[error("macOS Keychain returned unexpected status {status}")]
    OsStatus { status: i32 },
    #[error("macOS Data Protection Keychain is only supported on macOS")]
    Unsupported,
}

pub fn classify_os_status(status: i32) -> DataProtectionKeychainError {
    use DataProtectionKeychainError::*;
    match status {
        ERR_SEC_ITEM_NOT_FOUND => NotFound,
        ERR_SEC_MISSING_ENTITLEMENT => EntitlementUnavailable { status },
        ERR_SEC_NOT_AVAILABLE | ERR_SEC_NO_SUCH_KEYCHAIN => KeychainUnavailable { status },
        ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_AUTH_FAILED => Locked { status },
        ERR_SEC_USER_CANCELED => AuthCanceled { status },
        _ => OsStatus { status },
    }
}

fn validate_field(
    value: &str,
    allow_empty: bool,
    label: &str,
) -> Result<(), DataProtectionKeychainError> {
    if !is_valid_keychain_field(value, allow_empty) {
        return Err(DataProtectionKeychainError::InvalidInput(format!(
            "{label} is empty or contains control characters"
        )));
    }
    Ok(())
}

/// Reads a generic-password item's raw bytes from the macOS Data Protection Keychain using
/// `SecItemCopyMatching` (`kSecUseDataProtectionKeychain = kCFBooleanTrue`, non-interactive).
pub fn read_generic_password_data_protection(
    service: &str,
    account: &str,
    access_group: Option<&str>,
) -> Result<Vec<u8>, DataProtectionKeychainError> {
    validate_field(service, false, "service")?;
    validate_field(account, true, "account")?;
    if let Some(group) = access_group {
        validate_field(group, false, "access_group")?;
    }
    #[cfg(target_os = "macos")]
    {
        macos_ffi::read_generic_password_dp(service, account, access_group)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (service, account, access_group);
        Err(DataProtectionKeychainError::Unsupported)
    }
}

#[cfg(target_os = "macos")]
mod macos_ffi {
    use super::{DataProtectionKeychainError, ERR_SEC_DECODE, ERR_SEC_SUCCESS, classify_os_status};
    use crate::macos::cf::{CfRef, CfStr, kCFAllocatorDefault};
    use std::ffi::c_void;
    use std::ptr;

    type CFRef = *const c_void;

    #[repr(C)]
    struct OpaqueCallBacks([u8; 0]);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: CFRef;
        static kCFTypeDictionaryKeyCallBacks: OpaqueCallBacks;
        static kCFTypeDictionaryValueCallBacks: OpaqueCallBacks;
        fn CFGetTypeID(cf: CFRef) -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFDataGetLength(the_data: CFRef) -> isize;
        fn CFDataGetBytePtr(the_data: CFRef) -> *const u8;
        fn CFDictionaryCreate(
            allocator: CFRef,
            keys: *const CFRef,
            values: *const CFRef,
            num_values: isize,
            key_callbacks: *const OpaqueCallBacks,
            value_callbacks: *const OpaqueCallBacks,
        ) -> CFRef;
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFRef;
        static kSecClassGenericPassword: CFRef;
        static kSecAttrService: CFRef;
        static kSecAttrAccount: CFRef;
        static kSecAttrAccessGroup: CFRef;
        static kSecUseDataProtectionKeychain: CFRef;
        static kSecUseAuthenticationUI: CFRef;
        static kSecUseAuthenticationUIFail: CFRef;
        static kSecReturnData: CFRef;
        static kSecMatchLimit: CFRef;
        static kSecMatchLimitOne: CFRef;
        fn SecItemCopyMatching(query: CFRef, result: *mut CFRef) -> i32;
    }

    fn cf_str(s: &str) -> Result<CfStr, DataProtectionKeychainError> {
        CfStr::try_new(s)
            .map_err(|_| DataProtectionKeychainError::InvalidInput("string too long".into()))?
            .ok_or_else(|| {
                DataProtectionKeychainError::InvalidInput("failed to allocate CFString".into())
            })
    }

    pub(super) fn read_generic_password_dp(
        service: &str,
        account: &str,
        access_group: Option<&str>,
    ) -> Result<Vec<u8>, DataProtectionKeychainError> {
        let cf_service = cf_str(service)?;
        let cf_account = (!account.is_empty()).then(|| cf_str(account)).transpose()?;
        let cf_group = access_group.map(cf_str).transpose()?;
        let (mut keys, mut values) = (Vec::with_capacity(8), Vec::with_capacity(8));
        let mut push = |k: CFRef, v: CFRef| {
            keys.push(k);
            values.push(v);
        };
        unsafe {
            push(kSecClass, kSecClassGenericPassword);
            push(kSecAttrService, cf_service.as_ptr());
            if let Some(ref acct) = cf_account {
                push(kSecAttrAccount, acct.as_ptr());
            }
            if let Some(ref grp) = cf_group {
                push(kSecAttrAccessGroup, grp.as_ptr());
            }
            push(kSecUseDataProtectionKeychain, kCFBooleanTrue);
            push(kSecUseAuthenticationUI, kSecUseAuthenticationUIFail);
            push(kSecReturnData, kCFBooleanTrue);
            push(kSecMatchLimit, kSecMatchLimitOne);
        }
        let query_raw = unsafe {
            CFDictionaryCreate(
                kCFAllocatorDefault,
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        };
        let query = CfRef::new(query_raw).ok_or_else(|| {
            DataProtectionKeychainError::InvalidInput("failed to build Keychain query".into())
        })?;
        let mut result_raw: CFRef = ptr::null();
        let status = unsafe { SecItemCopyMatching(query.as_ptr(), &mut result_raw) };
        let result = CfRef::new(result_raw);
        if status != ERR_SEC_SUCCESS {
            return Err(classify_os_status(status));
        }
        let data_ref = result.ok_or(DataProtectionKeychainError::NotFound)?;
        let decode_err = || DataProtectionKeychainError::OsStatus {
            status: ERR_SEC_DECODE,
        };
        if unsafe { CFGetTypeID(data_ref.as_ptr()) != CFDataGetTypeID() } {
            return Err(decode_err());
        }
        let len = unsafe { CFDataGetLength(data_ref.as_ptr()) };
        if len < 0 {
            return Err(decode_err());
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let byte_ptr = unsafe { CFDataGetBytePtr(data_ref.as_ptr()) };
        if byte_ptr.is_null() {
            return Err(decode_err());
        }
        Ok(unsafe { std::slice::from_raw_parts(byte_ptr, len as usize) }.to_vec())
    }
}
