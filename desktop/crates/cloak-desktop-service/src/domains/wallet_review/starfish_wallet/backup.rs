//! Portable recovery root only. The live wallet and its journal stay OS sealed.
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{Aead, Payload},
};
use pbkdf2::pbkdf2_hmac;
use rand::{RngCore, rngs::OsRng};
use sha2::Sha256;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"CLKSTAR1";
const BAD: &str = "Check your Starfish backup and passphrase.";
const HEADER: usize = MAGIC.len() + 32 + 12;

fn key(pass: &str, salt: &[u8]) -> Result<ChaCha20Poly1305, String> {
    if pass.trim().chars().count() < 12 || pass.len() > 1024 {
        return Err("Use a backup passphrase of at least 12 characters.".into());
    }
    let mut derived = Zeroizing::new([0; 32]);
    pbkdf2_hmac::<Sha256>(pass.as_bytes(), salt, 600_000, &mut *derived);
    Ok(ChaCha20Poly1305::new((&*derived).into()))
}

pub(super) fn seal(root: &[u8; 32], pass: &str) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; HEADER];
    bytes[..8].copy_from_slice(MAGIC);
    OsRng.try_fill_bytes(&mut bytes[8..]).map_err(|_| BAD)?;
    let cipher = key(pass, &bytes[8..40])?;
    let encrypted = cipher
        .encrypt(
            bytes[40..HEADER].into(),
            Payload {
                msg: root,
                aad: &bytes,
            },
        )
        .map_err(|_| BAD)?;
    bytes.extend(encrypted);
    Ok(bytes)
}

pub(super) fn open(data: &[u8], pass: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    if data.len() != HEADER + 32 + 16 || !data.starts_with(MAGIC) {
        return Err(BAD.into());
    }
    let cipher = key(pass, &data[8..40])?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                data[40..HEADER].into(),
                Payload {
                    msg: &data[HEADER..],
                    aad: &data[..HEADER],
                },
            )
            .map_err(|_| BAD)?,
    );
    let mut root = Zeroizing::new([0; 32]);
    root.copy_from_slice(&plain);
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_checks_the_entire_backup() {
        let pass = "temporary test passphrase";
        let mut data = seal(&[42; 32], pass).unwrap();
        assert_eq!(*open(&data, pass).unwrap(), [42; 32]);
        assert!(open(&data, "different test passphrase").is_err());
        data[HEADER] ^= 1;
        assert!(open(&data, pass).is_err());
        assert!(open(&data[..HEADER], pass).is_err());
        assert!(seal(&[42; 32], "short").is_err());
    }
}
