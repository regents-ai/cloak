//! The networks the wallet runs on, and the one place where they differ: Ethereum and Sepolia
//! use Kohaku's wallet with local range-synced Private Proofs of Innocence, while the local test
//! chain uses the core wallet.

use std::{sync::Arc, time::Duration};

use alloy::{primitives::Address, providers::DynProvider, transports::http::reqwest::Url};
use kohaku_railgun::{
    RailgunCheckpoint,
    account::{address::RailgunAddress, signer::RailgunSigner},
    builder::RailgunBuilder,
    caip::AssetId,
    chain_config::ChainConfig,
    circuit::groth16_prover::Groth16ProverError,
    transact::{
        AmountError, AmountIntents, ShieldBuilder, Spend, SpendError,
        proved_transaction::{ProvedOperation, ProvedTx},
    },
    wallet::{BalanceEntry, NoteEntry, RailgunError, RailgunWallet, UtxoNote},
};
use kohaku_railgun_poi::{
    PoiProvider,
    wallet::{PoiWallet, PoiWalletCheckpoint, PoiWalletError},
};
use kohaku_railgun_sync::{ChainedSyncer, RpcSyncer, SubsquidSyncer};
use rand::CryptoRng;
use serde::{Deserialize, Serialize};

use crate::{
    action::Destination,
    broadcast::OracleFeeds,
    chains,
    protocol::{Code, Failure},
};

const TEST_FEE_BPS: u16 = 25;

#[derive(Deserialize)]
pub struct NetworkRequest {
    #[serde(rename = "chainID")]
    chain_id: u64,
    rpc: String,
    #[serde(default)]
    rpcs: Vec<String>,
    #[serde(rename = "testChain")]
    test_chain: Option<TestChain>,
}

/// The file `cloak-wallet-testchain` writes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestChain {
    #[serde(rename = "chainID")]
    chain_id: u64,
    instance: String,
    pool: Address,
    relay_adapt: Address,
    weth: Address,
    usdc: Address,
    deployment_block: u64,
    #[serde(default)]
    pub eth_usd_feed: Option<Address>,
    #[serde(default)]
    pub usdc_usd_feed: Option<Address>,
    #[serde(default)]
    pub broadcaster_url: Option<String>,
    #[serde(default)]
    pub broadcaster_address: Option<String>,
    #[serde(default)]
    pub swap_url: Option<String>,
    #[serde(default)]
    pub swap_router: Option<Address>,
    #[serde(default)]
    pub ai_fund_url: Option<String>,
}

#[allow(clippy::large_enum_variant)]
pub enum Network {
    Ethereum,
    Arbitrum,
    Polygon,
    Base,
    Sepolia,
    Test(TestChain),
}

impl Network {
    pub fn from_request(request: NetworkRequest) -> Result<(Self, Vec<Url>), Failure> {
        let network = match (request.chain_id, request.test_chain) {
            (1, None) => Network::Ethereum,
            (42_161, None) => Network::Arbitrum,
            (137, None) => Network::Polygon,
            (8_453, None) => Network::Base,
            (11_155_111, None) => Network::Sepolia,
            (31_337, Some(t))
                if t.chain_id == 31_337
                    && t.instance.len() == 16
                    && t.instance.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Network::Test(t)
            }
            _ => return Err(Failure::invalid_request("That network is not supported.", "network")),
        };
        let allow_http = network.is_test();
        let mut urls = vec![parse_rpc_url(&request.rpc, allow_http)?];
        for extra in request.rpcs.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let url = parse_rpc_url(extra, allow_http)?;
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
        Ok((network, urls))
    }

    pub fn chain_id(&self) -> u64 {
        match self {
            Network::Ethereum => 1,
            Network::Arbitrum => 42_161,
            Network::Polygon => 137,
            Network::Base => 8_453,
            Network::Sepolia => 11_155_111,
            Network::Test(_) => 31_337,
        }
    }

    pub fn has_railgun_pool(&self) -> bool {
        !matches!(self, Network::Base)
    }

    pub fn is_test(&self) -> bool {
        matches!(self, Network::Test(_))
    }

    pub fn test_chain(&self) -> Option<&TestChain> {
        match self {
            Network::Test(t) => Some(t),
            _ => None,
        }
    }

    pub fn instance(&self) -> Option<&str> {
        self.test_chain().map(|t| t.instance.as_str())
    }

    pub fn poi_posture(&self) -> &'static str {
        match self {
            Network::Test(_) => "disabled-testchain",
            Network::Base => "privacy-pools-asp-only",
            _ => "local-merkle-poi",
        }
    }

    pub fn oracle_feeds(&self) -> OracleFeeds {
        match self {
            Network::Test(t) => OracleFeeds::for_chain(31_337, t.eth_usd_feed, t.usdc_usd_feed),
            _ => OracleFeeds::for_chain(self.chain_id(), None, None),
        }
    }

    pub fn config(&self) -> ChainConfig {
        match self {
            Network::Ethereum => ChainConfig::mainnet(),
            Network::Arbitrum => chains::arbitrum_railgun_config(),
            Network::Polygon => chains::polygon_railgun_config(),
            Network::Base => ChainConfig::new(
                8_453,
                Address::ZERO,
                0,
                Address::ZERO,
                chains::BASE_WETH,
                0,
                0,
                "",
                "",
                std::iter::empty::<&str>(),
                None,
                None,
            ),
            Network::Sepolia => ChainConfig::sepolia(),
            Network::Test(t) => ChainConfig::new(
                31_337,
                t.pool,
                TEST_FEE_BPS,
                t.relay_adapt,
                t.weth,
                t.deployment_block,
                t.deployment_block,
                "",
                "",
                std::iter::empty::<&str>(),
                None,
                None,
            ),
        }
    }

    pub fn usdc(&self) -> Address {
        match self {
            Network::Ethereum => chains::ETHEREUM_USDC,
            Network::Arbitrum => chains::ARBITRUM_USDC,
            Network::Polygon => chains::POLYGON_USDC,
            Network::Base => chains::BASE_USDC,
            Network::Sepolia => chains::SEPOLIA_USDC,
            Network::Test(t) => t.usdc,
        }
    }

    pub fn state_file(&self, wallet_id: &str) -> (String, Option<String>) {
        match self {
            Network::Test(t) => {
                let prefix = format!("{wallet_id}-31337-");
                (format!("{prefix}{}.state", t.instance), Some(prefix))
            }
            _ => (format!("{wallet_id}-{}.state", self.chain_id()), None),
        }
    }
}

fn parse_rpc_url(raw: &str, allow_http_loopback: bool) -> Result<Url, Failure> {
    let url: Url = raw
        .parse()
        .map_err(|_| Failure::invalid_request("The network address is not valid.", "network rpc"))?;
    match url.scheme() {
        "https" => Ok(url),
        "http"
            if allow_http_loopback
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]")) =>
        {
            Ok(url)
        }
        "http" => Err(Failure::invalid_request("RPC endpoints must use HTTPS.", "network rpc")),
        _ => Err(Failure::invalid_request("The network address is not valid.", "network rpc")),
    }
}

pub struct FeeOutput {
    pub to: RailgunAddress,
    pub token: Address,
    pub amount: u128,
}

#[derive(Serialize, Deserialize)]
#[expect(clippy::large_enum_variant, reason = "one at a time, never in a collection")]
pub enum Checkpoint {
    Poi(PoiWalletCheckpoint),
    Core(RailgunCheckpoint),
    NoRailgun { block: u64 },
}

#[expect(clippy::large_enum_variant, reason = "one per process, never in a collection")]
pub enum Railgun {
    Poi(PoiWallet),
    Core(RailgunWallet),
    None { synced_block: u64 },
}

fn no_railgun_pool() -> Failure {
    Failure::rejected(
        "RAILGUN does not have a native pool on Base. Use the Privacy Pools tab on Base.",
        "railgun no_base_pool",
    )
}

macro_rules! tx_op {
    ($self:expr, |$tx:ident| $call:expr) => {
        match $self {
            Railgun::Poi(w) => { let mut $tx = w.transactions(); $call.await.map_err(poi_failure) }
            Railgun::Core(w) => { let mut $tx = w.transactions(); $call.await.map_err(railgun_failure) }
            Railgun::None { .. } => Err(no_railgun_pool()),
        }
    };
}

impl Railgun {
    pub async fn open(
        network: &Network,
        provider: DynProvider,
        checkpoint: Option<Checkpoint>,
        signer: Arc<dyn RailgunSigner>,
        artifact_base_url: &str,
        subsquid_relay_url: Option<&str>,
        poi_relay_url: Option<&str>,
    ) -> Result<Self, Failure> {
        let config = network.config();
        let unreadable = |_| Failure::state_unreadable("wallet state");
        let wrong_kind = || Failure::state_unreadable("checkpoint kind");
        match network {
            Network::Base => {
                let synced_block = match checkpoint {
                    None => 0,
                    Some(Checkpoint::NoRailgun { block }) => block,
                    Some(_) => return Err(wrong_kind()),
                };
                Ok(Railgun::None { synced_block })
            }
            Network::Test(_) => {
                let state = match checkpoint {
                    None => RailgunCheckpoint::default(),
                    Some(Checkpoint::Core(s)) => s,
                    Some(_) => return Err(wrong_kind()),
                };
                let syncer = RpcSyncer::new(config.clone(), provider.clone())
                    .with_batch_size(1_000)
                    .with_batch_delay(Duration::ZERO);
                let mut wallet = RailgunBuilder::new(config, provider)
                    .with_state(state)
                    .with_utxo_syncer(Arc::new(syncer))
                    .with_artifact_base_url(artifact_base_url)
                    .build()
                    .await
                    .map_err(unreadable)?;
                wallet.register(signer).await.map_err(|_| Failure::internal("register"))?;
                Ok(Railgun::Core(wallet))
            }
            _ => {
                let state = match checkpoint {
                    None => PoiWalletCheckpoint::default(),
                    Some(Checkpoint::Poi(s)) => s,
                    Some(_) => return Err(wrong_kind()),
                };
                let subsquid_url = subsquid_relay_url.map_or_else(|| config.subsquid_endpoint.clone(), str::to_owned);
                let poi_url = poi_relay_url.map_or_else(|| config.poi_endpoint.clone(), str::to_owned);
                let txids = SubsquidSyncer::new(subsquid_url.clone());
                let syncer = ChainedSyncer::new()
                    .then(SubsquidSyncer::new(subsquid_url))
                    .then(RpcSyncer::new(config.clone(), provider.clone()));
                let (chain_id, list_keys) = (config.id, config.list_keys.clone());
                let core = RailgunBuilder::new(config, provider)
                    .with_state(state.railgun)
                    .with_utxo_syncer(Arc::new(syncer))
                    .with_artifact_base_url(artifact_base_url)
                    .build()
                    .await
                    .map_err(unreadable)?;
                let poi = PoiProvider::new(chain_id, state.poi, Arc::new(txids), poi_url, list_keys)
                    .map_err(|_| Failure::state_unreadable("proof state"))?;
                let mut wallet = PoiWallet::from_provider(core, poi);
                wallet.register(signer).await.map_err(|_| Failure::internal("register"))?;
                Ok(Railgun::Poi(wallet))
            }
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        match self {
            Railgun::Poi(w) => Checkpoint::Poi(w.state()),
            Railgun::Core(w) => Checkpoint::Core(w.state()),
            Railgun::None { synced_block } => Checkpoint::NoRailgun { block: *synced_block },
        }
    }

    pub fn synced_block(&self) -> u64 {
        match self {
            Railgun::Poi(w) => w.synced_block(),
            Railgun::Core(w) => w.synced_block(),
            Railgun::None { synced_block } => *synced_block,
        }
    }

    pub async fn sync_history_to(&mut self, block: u64) -> Result<(), Failure> {
        match self {
            Railgun::Poi(w) => w.sync_history_to(block).await.map_err(poi_failure),
            Railgun::Core(w) => w.sync_to(block).await.map_err(railgun_failure),
            Railgun::None { synced_block } => {
                *synced_block = (*synced_block).max(block);
                Ok(())
            }
        }
    }

    pub async fn refresh_proofs(&mut self) -> Result<(), Failure> {
        match self {
            Railgun::Poi(w) => {
                w.refresh_poi().await.map_err(poi_failure)?;
                w.process_pending_poi().await.map_err(poi_failure)
            }
            Railgun::Core(_) | Railgun::None { .. } => Ok(()),
        }
    }

    pub async fn balances(&mut self, address: RailgunAddress) -> Vec<BalanceEntry> {
        match self {
            Railgun::Poi(w) => w.balance(address).await,
            Railgun::Core(w) => w.balance(address).await,
            Railgun::None { .. } => Vec::new(),
        }
    }

    pub async fn notes(&mut self, address: RailgunAddress) -> Vec<NoteEntry> {
        match self {
            Railgun::Poi(w) => w.notes(address).await,
            Railgun::Core(w) => w.notes(address).await,
            Railgun::None { .. } => Vec::new(),
        }
    }

    pub fn spent_notes(&self, address: RailgunAddress) -> Vec<UtxoNote> {
        match self {
            Railgun::Poi(w) => w.account_state(address).map(|s| s.spent).unwrap_or_default(),
            Railgun::Core(w) => w.account_state(address).map(|s| s.spent).unwrap_or_default(),
            Railgun::None { .. } => Vec::new(),
        }
    }

    pub fn unspent_note_nullifiers(
        &self,
        address: RailgunAddress,
    ) -> std::collections::BTreeMap<(u32, u32), String> {
        let notes = match self {
            Railgun::Poi(w) => w.account_state(address).map(|s| s.notes).unwrap_or_default(),
            Railgun::Core(w) => w.account_state(address).map(|s| s.notes).unwrap_or_default(),
            Railgun::None { .. } => Vec::new(),
        };
        notes
            .into_iter()
            .map(|n| {
                (
                    (n.tree_number, n.leaf_index),
                    format!("{:#x}", alloy::primitives::B256::from(n.nullifier)),
                )
            })
            .collect()
    }

    pub fn shield(&self) -> Result<ShieldBuilder, Failure> {
        match self {
            Railgun::Poi(w) => Ok(w.shield()),
            Railgun::Core(w) => Ok(w.shield()),
            Railgun::None { .. } => Err(no_railgun_pool()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn spends(
        &mut self,
        signer: Arc<dyn RailgunSigner>,
        token: Address,
        value: u128,
        destination: &Destination,
        fee: Option<&FeeOutput>,
        adapt: Option<(Address, [u8; 32])>,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Spend>, Failure> {
        let asset = AssetId::Erc20(token);
        let mut intents = match destination {
            Destination::Private(to) => AmountIntents::new().transfer(signer.clone(), *to, asset, value, ""),
            Destination::Public(to) => {
                AmountIntents::new().unshield(signer.clone(), *to, asset, value).map_err(amount_failure)?
            }
        };
        if let Some(fee) = fee {
            intents = intents.transfer(signer, fee.to, AssetId::Erc20(fee.token), fee.amount, "");
        }
        if let Some((contract, params)) = adapt {
            intents = intents.adapt(contract, params);
        }
        tx_op!(self, |tx| tx.resolve_amounts(intents, rng))
    }

    pub async fn prove_dummy(&mut self, spends: &[Spend], rng: &mut impl CryptoRng) -> Result<ProvedTx, Failure> {
        tx_op!(self, |tx| tx.prove_dummy(spends, rng))
    }

    pub async fn prove(&mut self, spends: &[Spend], rng: &mut impl CryptoRng) -> Result<ProvedTx, Failure> {
        tx_op!(self, |tx| tx.prove(spends, rng))
    }

    pub async fn discard(&mut self, operations: &[ProvedOperation]) {
        if let Railgun::Poi(w) = self && w.discard_pending_poi(operations).await.is_err() {
            eprintln!("cloak-wallet: pending proof work could not be discarded");
        }
    }
}

fn railgun_failure(error: RailgunError) -> Failure {
    use kohaku_railgun::indexer::UtxoIndexerError;
    match error {
        RailgunError::UtxoIndexer(UtxoIndexerError::SyncerError(_)) => Failure::network("utxo sync"),
        RailgunError::UtxoIndexer(UtxoIndexerError::VerificationError(_)) => {
            Failure::new(Code::Network, "The network could not confirm the wallet's records.", "tree root check")
        }
        RailgunError::UtxoIndexer(UtxoIndexerError::MerkleTree(_)) => Failure::new(
            Code::Network,
            "A wallet service answered with records that do not fit together.",
            "tree insert",
        ),
        RailgunError::UtxoIndexer(_) => Failure::internal("utxo indexer"),
        RailgunError::Spend(e) => spend_failure(e),
        RailgunError::Amount(e) => amount_failure(e),
        RailgunError::MissingUtxoSyncer | RailgunError::Signer(_) => Failure::internal("railgun"),
    }
}

fn poi_failure(error: PoiWalletError) -> Failure {
    match error {
        PoiWalletError::Railgun(e) => railgun_failure(e),
        PoiWalletError::Poi(_) => {
            Failure::new(Code::Network, "The innocence-proof service could not be reached.", "poi")
        }
        PoiWalletError::Spend(e) => spend_failure(e),
        PoiWalletError::Amount(e) => amount_failure(e),
        PoiWalletError::PoiStatusUnavailable => {
            Failure::new(Code::InsufficientFunds, "Part of the private balance is not spendable yet.", "poi status")
        }
    }
}

fn spend_failure(error: SpendError) -> Failure {
    match error {
        SpendError::Prover(e) => match e.downcast_ref::<Groth16ProverError>() {
            Some(Groth16ProverError::ArtifactLoaderError(_)) => {
                Failure::new(Code::Network, "The proving files could not be loaded or verified.", "proving files")
            }
            Some(Groth16ProverError::InvalidProof) => {
                Failure::rejected("The proof did not check out, so nothing was sent.", "proof check")
            }
            _ => Failure::internal("prover"),
        },
        SpendError::NoteNotValid { .. } => {
            Failure::new(Code::InsufficientFunds, "Part of the private balance is not spendable yet.", "poi status")
        }
        _ => Failure::internal("spend"),
    }
}

fn amount_failure(error: AmountError) -> Failure {
    match error {
        AmountError::InsufficientBalance { .. } => {
            Failure::new(Code::InsufficientFunds, "Not enough in the private wallet.", "note selection")
        }
        AmountError::Spend(e) => spend_failure(e),
        AmountError::MultipleUnshields { .. } => Failure::internal("note selection"),
    }
}
