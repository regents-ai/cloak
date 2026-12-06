//! Multi-chain catalog, RAILGUN v2 pool configs, and Chainlink `AggregatorV3Interface`
//! price feed registries for Ethereum, Arbitrum, Polygon, Base, Tempo, Arc, Sepolia,
//! and Local Testchain.

use alloy::primitives::{Address, address};
use kohaku_railgun::chain_config::ChainConfig;

use crate::protocol::{SupportedChainInfo, SupportedChainsResponse};

// MARK: - Canonical Token & Pool Addresses

pub const ETHEREUM_USDC: Address = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
pub const ETHEREUM_WETH: Address = address!("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");

pub const ARBITRUM_USDC: Address = address!("0xaf88d065e77c8cC2239327C5EDb3A432268e5831");
pub const ARBITRUM_WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
pub const ARBITRUM_RAILGUN_POOL: Address = address!("0xFA7093CDD9EE6932B4eb2c9e1cde7CE00B1FA4b9");
pub const ARBITRUM_RELAY_ADAPT: Address = address!("0x5aD95C537b002770a39dea342c4bb2b68B1497aA");

pub const POLYGON_USDC: Address = address!("0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359");
pub const POLYGON_WPOL: Address = address!("0x0d500B1d8E8eF31E21C99d1Db9A6444d3ADf1270");
pub const POLYGON_RAILGUN_POOL: Address = address!("0x19b620929f97b7b990801496c3b361ca5def8c71");
pub const POLYGON_RELAY_ADAPT: Address = address!("0xc7FfA542736321A3dd69246d73987566a5486968");

pub const BASE_USDC: Address = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
pub const BASE_WETH: Address = address!("0x4200000000000000000000000000000000000006");
pub const SEPOLIA_USDC: Address = address!("0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238");
pub const SEPOLIA_WETH: Address = address!("0xfFf9976782d46CC05630D1f6eBAb18b2324d6B14");

// MARK: - Verified Chainlink AggregatorV3 Price Feeds (EIP-55 Checksummed)

pub const MAINNET_ETH_USD_FEED: Address = address!("0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419");
pub const MAINNET_USDC_USD_FEED: Address = address!("0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6");

pub const ARBITRUM_ETH_USD_FEED: Address = address!("0x639Fe6ab55C921f74e7fac1ee960C0B6293ba612");
pub const ARBITRUM_USDC_USD_FEED: Address = address!("0x50834F3163758fcC1Df9973b6e91f0F0F0434aD3");

pub const POLYGON_ETH_USD_FEED: Address = address!("0xF9680D99D6C9589e2a93a78A04A279e509205945");
pub const POLYGON_USDC_USD_FEED: Address = address!("0xfE4A8cc5b5B2366C1B58Bea3858e81843581b2F7");

pub const BASE_ETH_USD_FEED: Address = address!("0x71041dddad3595F9CEd3DcCFBe3D1F4b0a16Bb70");
pub const BASE_USDC_USD_FEED: Address = address!("0x7e860098F58bBFC8648a4311b374B1D669a2bc6B");

pub const SEPOLIA_ETH_USD_FEED: Address = address!("0x694AA1769357215DE4FAC081bf1f309aDC325306");

/// Official CoW Protocol VaultRelayer on Ethereum / Arbitrum.
pub const COW_VAULT_RELAYER: Address = address!("0xC92E8bdf79f0507f65a392b0ab4667716BFE0110");

/// RAILGUN v2 ChainConfig for Arbitrum One (chain ID 42161).
pub fn arbitrum_railgun_config() -> ChainConfig {
    ChainConfig::new(
        42_161,
        ARBITRUM_RAILGUN_POOL,
        25,
        ARBITRUM_RELAY_ADAPT,
        ARBITRUM_WETH,
        56_109_834,
        152_832_527,
        "https://rail-squid.squids.live/squid-railgun-arbitrum-v2/v/v1/graphql",
        "https://ppoi.fdi.network/",
        &["efc6ddb59c098a13fb2b618fdae94c1c3a807abc8fb1837c93620c9143ee9e88"],
        None,
        None,
    )
}

/// RAILGUN v2 ChainConfig for Polygon PoS (chain ID 137).
pub fn polygon_railgun_config() -> ChainConfig {
    ChainConfig::new(
        137,
        POLYGON_RAILGUN_POOL,
        25,
        POLYGON_RELAY_ADAPT,
        POLYGON_WPOL,
        28_083_766,
        50_000_000,
        "https://rail-squid.squids.live/squid-railgun-polygon-v2/v/v1/graphql",
        "https://ppoi.fdi.network/",
        &["efc6ddb59c098a13fb2b618fdae94c1c3a807abc8fb1837c93620c9143ee9e88"],
        None,
        None,
    )
}

/// Canonical multi-chain capability table returned by `supported_chains` / `supportedChains`.
pub fn supported_chains_response() -> SupportedChainsResponse {
    SupportedChainsResponse {
        chains: vec![
            SupportedChainInfo {
                chain_id: 1,
                name: "Ethereum".to_owned(),
                native_symbol: "ETH".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: true,
                available_rails: vec![
                    "direct".to_owned(),
                    "cow".to_owned(),
                    "across".to_owned(),
                    "cctp".to_owned(),
                ],
                supported_tokens: vec!["USDC".to_owned(), "ETH".to_owned(), "WETH".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 42_161,
                name: "Arbitrum".to_owned(),
                native_symbol: "ETH".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: true,
                available_rails: vec![
                    "direct".to_owned(),
                    "cow".to_owned(),
                    "across".to_owned(),
                    "cctp".to_owned(),
                ],
                supported_tokens: vec!["USDC".to_owned(), "ETH".to_owned(), "WETH".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 137,
                name: "Polygon".to_owned(),
                native_symbol: "POL".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: true,
                available_rails: vec!["direct".to_owned(), "across".to_owned(), "cctp".to_owned()],
                supported_tokens: vec!["USDC".to_owned(), "POL".to_owned(), "WETH".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 8_453,
                name: "Base".to_owned(),
                native_symbol: "ETH".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: false,
                available_rails: vec!["across".to_owned(), "cctp".to_owned(), "cow".to_owned()],
                supported_tokens: vec!["USDC".to_owned(), "ETH".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 4_217,
                name: "Tempo".to_owned(),
                native_symbol: "USDC.e".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: false,
                available_rails: vec!["across".to_owned()],
                supported_tokens: vec!["USDC.e".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 5_042,
                name: "Arc".to_owned(),
                native_symbol: "USDC".to_owned(),
                is_testnet: false,
                has_native_railgun_pool: false,
                available_rails: vec!["cctp".to_owned(), "across".to_owned()],
                supported_tokens: vec!["USDC".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 11_155_111,
                name: "Sepolia".to_owned(),
                native_symbol: "ETH".to_owned(),
                is_testnet: true,
                has_native_railgun_pool: true,
                available_rails: vec!["direct".to_owned(), "cow".to_owned()],
                supported_tokens: vec!["USDC".to_owned(), "ETH".to_owned(), "WETH".to_owned()],
                enabled: true,
            },
            SupportedChainInfo {
                chain_id: 31_337,
                name: "Local test chain".to_owned(),
                native_symbol: "ETH".to_owned(),
                is_testnet: true,
                has_native_railgun_pool: true,
                available_rails: vec!["direct".to_owned(), "cow".to_owned(), "across".to_owned()],
                supported_tokens: vec!["USDC".to_owned(), "ETH".to_owned(), "WETH".to_owned()],
                enabled: true,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_chains_covers_all_eight_phase3_networks() {
        let resp = supported_chains_response();
        let ids: Vec<u64> = resp.chains.iter().map(|c| c.chain_id).collect();
        assert_eq!(
            ids,
            vec![1, 42_161, 137, 8_453, 4_217, 5_042, 11_155_111, 31_337]
        );
        assert!(resp.chains.iter().all(|c| c.enabled));
    }
}
