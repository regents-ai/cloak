//! Canonical stateless `LeanSPHINCS` over Keccak-256 re-exported from
//! `cloak-lean-interop` (`leanEthereum/leanVM` `lean_sphincs`, `PROTOCOL_VERSION = 5`,
//! `PUB_KEY_SIZE = 32`, `SIG_SIZE = 7,740`, `VERIFY_PERMUTATIONS = 515`).

pub use cloak_lean_interop::lean_sphincs::*;

/// Exact Keccak-f[1600] permutations required for one verification (`515`).
pub const VERIFY_PERMUTATIONS: usize = 515;

const _: () = assert!(PUB_KEY_SIZE == 32);
const _: () = assert!(SIG_SIZE == 7_740);
const _: () = assert!(VERIFY_PERMUTATIONS == 515);

#[cfg(test)]
mod tests {
    use super::internals::{Adrs, FORS_TREE, WOTS_PK};

    #[test]
    fn address_layout_matches_fips205_and_leanvm() {
        let adrs = Adrs::new(2, 0x0102_0304_0506)
            .with_type(FORS_TREE)
            .with_key_pair(0x0708_090a)
            .with_tree_height(0x0b0c_0d0e)
            .with_tree_index(0x0f10_1112);
        let expected: Vec<u8> = [
            [0u8, 0, 0, 2],
            [0, 0, 0, 0],
            [0, 0, 1, 2],
            [3, 4, 5, 6],
            [0, 0, 0, 3],
            [7, 8, 9, 10],
            [11, 12, 13, 14],
            [15, 16, 17, 18],
        ]
        .concat();
        assert_eq!(adrs.as_bytes()[..], expected[..]);
        assert_eq!(adrs.with_type(WOTS_PK).as_bytes()[20..], [0u8; 12]);
    }
}
