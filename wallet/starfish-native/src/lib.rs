//! In-process Starfish Beta wallet. No transport, shell or signing interface.
use anyhow::{Result, ensure};
use sha3::{Digest, Keccak256};
use tacit_wallet_v2::{Lander, Wallet, seed_from_root};
use zeroize::Zeroizing;

pub mod backup;
pub mod recovery;
pub mod replay;
pub mod spend;
pub mod vault;

pub const LANDER: &str = "0x000000000000001a8f86d612db457d7c0252a282";
pub const DAI: &str = "0x6b175474e89094c44da98b954eedeac495271d0f";
pub const WSTETH: &str = "0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0";
pub const BOXES: &str = "0x0000000000004a589ba6e2eda4b4f4909bba600c";
pub const RELATION: &str = "0x43f9d81777712d01fb2f81e718e7633476c3de291f1c563e112e8bd23907519d";

/// Consume only the local signer's canonical, owner-approved V2 wallet signature.
/// The signature itself grants full access. Never expose a signature import field.
pub fn evm_root(signature: Zeroizing<[u8; 65]>) -> Result<Zeroizing<[u8; 32]>> {
    ensure!(
        matches!(signature[64], 27 | 28),
        "Unexpected Ethereum signature format."
    );
    Ok(Zeroizing::new(tacit_wallet_v2::signature_root(&signature)))
}

pub fn address(s: &str) -> Result<[u8; 20]> {
    ensure!(s.len() == 42 && s.starts_with("0x"), "Invalid address.");
    let body = &s[2..];
    let mut out = [0; 20];
    hex::decode_to_slice(body, &mut out)?;
    ensure!(out != [0; 20], "The zero address is unavailable.");
    if body != body.to_ascii_lowercase() && body != body.to_ascii_uppercase() {
        let hash = Keccak256::digest(body.to_ascii_lowercase());
        for (i, c) in body.bytes().enumerate() {
            if c.is_ascii_alphabetic() {
                let mask = if i % 2 == 0 { 128 } else { 8 };
                ensure!(
                    c.is_ascii_uppercase() == (hash[i / 2] & mask != 0),
                    "Invalid address checksum."
                );
            }
        }
    }
    Ok(out)
}

fn wallet(root: &[u8; 32], tac: [u8; 20], switched_tac: [u8; 20]) -> Result<Wallet> {
    ensure!(root != &[0; 32], "Choose a valid Tacit V2 backup.");
    let seed = Zeroizing::new(seed_from_root(root));
    Ok(Wallet::at(
        &seed,
        &Lander {
            chain_id: 1,
            lander: address(LANDER)?,
            tac,
            switched_tac,
            dai: address(DAI)?,
            wsteth: address(WSTETH)?,
            boxes: address(BOXES)?,
            // No deposit box creation, reclaim or completion API here.
            box_code_hash: [0; 32],
        },
    ))
}

pub fn receive(root: &[u8; 32]) -> Result<(String, String)> {
    // Token addresses are only needed for spend and refund validation.
    let wallet = wallet(root, [0; 20], [0; 20])?;
    Ok((wallet.address().encode(), wallet.address().encode_short()))
}

/// The desktop supplies only the result of its two-provider finalized read.
pub fn scan(root: &[u8; 32], data: &[u8]) -> Result<replay::WalletState> {
    ensure!(data.len() <= 128 << 20, "Starfish history is too large.");
    let snapshot: replay::Snapshot = serde_json::from_slice(data)?;
    snapshot.validate()?;
    ensure!(snapshot.recovery.is_none(), "Unexpected recovery data.");
    let w = wallet(
        root,
        address(&snapshot.tac)?,
        address(&snapshot.switched_tac)?,
    )?;
    replay::WalletState::scan(w, snapshot)
}

pub fn balances(session: &replay::WalletState) -> Result<Vec<(u64, usize, Option<u64>)>> {
    use tacit_wallet_v2::{ASSETS, Terms};
    ASSETS
        .into_iter()
        .map(|asset| {
            let n = u64::try_from(session.wallet.balance(asset))?;
            let count = session
                .wallet
                .unspent(asset)
                .filter(|n| n.value > 0)
                .count();
            let terms = Terms::of(&session.state, asset)
                .ok_or_else(|| anyhow::anyhow!("Unknown Starfish asset."))?;
            Ok((
                n,
                count,
                (!session.snapshot.frozen).then(|| terms.paid_out(n)),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evm_root_matches_tacits_mainnet_wallet() {
        // Pinned dapp/evm-wallet.js signV2Root with dapp/vendor/tacit-deps.min.js
        // signing v2IdentityMessage for the disposable [1; 32] test key.
        let mut signature = Zeroizing::new([0; 65]);
        hex::decode_to_slice(
            concat!(
                "b8c544227d1c04b8f88a1c924b22e12f4d6655d043cc4795c55c2ffeef15540f",
                "48c9256213df2e21bb2a0c0b8a05f786a8aa93828c32a87f1ee218fa6bd4c5621b"
            ),
            signature.as_mut_slice(),
        )
        .unwrap();
        let mut expected = [0; 32];
        hex::decode_to_slice(
            "9095b9bec2f1580e2254d6865eea07c1726194d15f9f6737f82a018f1f14f7e0",
            &mut expected,
        )
        .unwrap();
        let root = evm_root(signature.clone()).unwrap();
        assert_eq!(*root, expected);
        assert_eq!(
            receive(&root).unwrap().1,
            "tacit2:a16d7355b32223fb1a123690143b12ddc094ae22a0a5280e1383cdd4e3a195cb"
        );
        signature[64] = 0;
        assert!(evm_root(signature).is_err());
    }

    #[test]
    fn agrees_with_tacit_beta_wasm() {
        let (full, short) = receive(&[7; 32]).unwrap();
        assert_eq!(
            full,
            include_str!(
                "../../../core/crates/cloak-core/tests/fixtures/starfish-beta-address.txt"
            )
            .trim()
        );
        assert_eq!(
            short,
            "tacit2:4041e71f6d3fbd2aa604e02d5dce882b3f094b5d7767fd5828f82282ab8006e9"
        );
        assert!(receive(&[0; 32]).is_err());
        assert!(address("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed").is_ok());
        assert!(address("0x5aAEb6053F3E94C9b9A09f33669435E7Ef1BeAed").is_err());
    }
}
