use super::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cloak_core::{
    storage::write_private_file_at_user_path,
    trust_bundle::{MLDSA65_RELEASE_DOMAIN_PREFIX, sha256_hex},
};
use core_foundation::{
    base::TCFType,
    data::CFData,
    dictionary::CFDictionary,
    string::{CFString, CFStringRef},
};
use fips204::{
    ml_dsa_65,
    traits::{KeyGen, SerDes, Signer},
};
use ring::rand::{SecureRandom, SystemRandom};
use security_framework::passwords::get_generic_password;
use security_framework_sys::{
    access_control::kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    base::{errSecDuplicateItem as DUPLICATE, errSecSuccess as SUCCESS},
    item::{
        kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass, kSecClassGenericPassword,
        kSecValueData,
    },
    keychain_item::SecItemAdd,
};
use std::{fs, path::Path};
use zeroize::Zeroizing;

const SERVICE: &str = "sh.regents.cloak.pq-release-key";
const ACCOUNT: &str = "cloak-mldsa65";

unsafe extern "C" {
    static kSecAttrAccessible: CFStringRef;
}

fn load() -> Result<(ml_dsa_65::PublicKey, ml_dsa_65::PrivateKey)> {
    let seed = Zeroizing::new(get_generic_password(SERVICE, ACCOUNT)?);
    Ok(ml_dsa_65::KG::keygen_from_seed(seed.as_slice().try_into()?))
}

pub(super) fn create() -> Result<()> {
    let mut seed = Zeroizing::new([0u8; 32]);
    SystemRandom::new()
        .fill(&mut *seed)
        .map_err(|_| "Random generator unavailable.")?;
    let (public, _) = ml_dsa_65::KG::keygen_from_seed(&seed);
    let data = CFData::from_buffer(&*seed);
    // Security.framework owns these constants. Add only, never update an existing release key.
    let status = unsafe {
        let key = |v| CFString::wrap_under_get_rule(v);
        let query = CFDictionary::from_CFType_pairs(&[
            (key(kSecClass), key(kSecClassGenericPassword).as_CFType()),
            (key(kSecAttrService), CFString::new(SERVICE).as_CFType()),
            (key(kSecAttrAccount), CFString::new(ACCOUNT).as_CFType()),
            (
                key(kSecAttrLabel),
                CFString::new("Regents Cloak ML-DSA-65 Release Signing Key").as_CFType(),
            ),
            (
                key(kSecAttrAccessible),
                key(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).as_CFType(),
            ),
            (key(kSecValueData), data.as_CFType()),
        ]);
        SecItemAdd(query.as_concrete_TypeRef(), std::ptr::null_mut())
    };
    match status {
        SUCCESS => {}
        DUPLICATE => {
            return Err("A release key already exists in the login Keychain.".into());
        }
        _ => return Err(format!("Keychain save failed with OSStatus {status}.").into()),
    }
    let key = public.into_bytes();
    println!(
        "Stored release key in Keychain. Public key SHA-256 {}",
        sha256_hex(&key)
    );
    println!("{}", STANDARD.encode(key));
    Ok(())
}

pub(super) fn public_key() -> Result<()> {
    let (public, _) = load()?;
    println!("{}", STANDARD.encode(public.into_bytes()));
    Ok(())
}

pub(super) fn sign(input: &str, output: &str) -> Result<()> {
    let payload = fs::read(input)?;
    let message = [MLDSA65_RELEASE_DOMAIN_PREFIX, &payload].concat();
    let (_, private) = load()?;
    let signature = private.try_sign(&message, &[])?;
    let text = format!("{}\n", STANDARD.encode(signature));
    write_private_file_at_user_path(Path::new(output), text.as_bytes())?;
    println!("Signed {input} (ML-DSA-65).");
    Ok(())
}
