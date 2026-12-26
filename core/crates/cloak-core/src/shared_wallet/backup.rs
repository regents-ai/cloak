//! A single portable HD root plus its discovery range. Connections, permissions and
//! profile IDs never travel with it. The v1 .cloakvault format remains untouched.
use super::*;
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use pbkdf2::pbkdf2_hmac;
use sha2::Sha512;

const MAGIC: &[u8] = b"cloak-evm-bip44-v1\0";
const BAD: &str = "Check your .cloakseed file and backup password.";
const LIMIT: u64 = 4096;

fn cipher(pass: &str, salt: &[u8]) -> Result<ChaCha20Poly1305, String> {
    if pass.trim().chars().count() < 12 || pass.len() > 4096 {
        return Err("Use a backup password with at least 12 characters.".into());
    }
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2_hmac::<Sha512>(pass.as_bytes(), salt, 600_000, &mut *key);
    Ok(ChaCha20Poly1305::new((&*key).into()))
}

pub(super) fn save(
    path: &Path,
    pass: &str,
    name: &str,
    entropy: &[u8],
    count: u32,
) -> Result<(), String> {
    let mut salt = [0; 32];
    let mut nonce = [0; 12];
    OsRng.try_fill_bytes(&mut salt).map_err(|_| RNG)?;
    OsRng.try_fill_bytes(&mut nonce).map_err(|_| RNG)?;
    let mut plain = Zeroizing::new(Vec::new());
    plain.extend(count.to_be_bytes());
    plain.push(entropy.len() as u8);
    plain.extend(entropy);
    plain.extend(name.as_bytes());
    let encrypted = cipher(pass, &salt)?
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                aad: MAGIC,
                msg: &plain,
            },
        )
        .map_err(|_| BAD)?;
    let file = [MAGIC, &salt, &nonce, encrypted.as_slice()].concat();
    let saved = storage::save_new_encrypted_backup(path, &file)
        .map_err(|_| "Choose a new backup file in a writable folder.")?;
    let (label, check, size) = open(&saved, pass)?;
    if label != name || check.as_slice() != entropy || count != size {
        return Err(BAD.into());
    }
    Ok(())
}

pub(super) fn read(path: &Path, pass: &str) -> Result<(String, Zeroizing<Vec<u8>>, u32), String> {
    let bytes = storage::read_bounded_regular_file_if_present(path, LIMIT, "wallet backup")
        .map_err(|_| BAD)?
        .ok_or(BAD)?;
    open(&bytes, pass)
}

fn open(bytes: &[u8], pass: &str) -> Result<(String, Zeroizing<Vec<u8>>, u32), String> {
    let body = bytes
        .strip_prefix(MAGIC)
        .filter(|x| x.len() >= 44 + 16)
        .ok_or(BAD)?;
    let plain = Zeroizing::new(
        cipher(pass, &body[..32])?
            .decrypt(
                Nonce::from_slice(&body[32..44]),
                Payload {
                    aad: MAGIC,
                    msg: &body[44..],
                },
            )
            .map_err(|_| BAD)?,
    );
    let n = u32::from_be_bytes(plain.get(..4).ok_or(BAD)?.try_into().map_err(|_| BAD)?);
    if !(1..=MAX_ADDRESSES).contains(&n) {
        return Err(BAD.into());
    }
    let len = usize::from(*plain.get(4).ok_or(BAD)?);
    let entropy = plain.get(5..5 + len).ok_or(BAD)?;
    Mnemonic::from_entropy(entropy).map_err(|_| BAD)?;
    let name = checked_name(std::str::from_utf8(&plain[5 + len..]).map_err(|_| BAD)?)?;
    Ok((name, Zeroizing::new(entropy.to_vec()), n))
}
