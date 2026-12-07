//! The networks the wallet runs on, and the one place where they differ: Ethereum and Sepolia
//! use Kohaku's wallet with local range-synced Private Proofs of Innocence (zero blinded-
//! commitment queries to the POI proxy), while the local test chain uses the core wallet.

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

const ETHEREUM_USDC: Address = chains::ETHEREUM_USDC;
const SEPOLIA_USDC: Address = chains::SEPOLIA_USDC;
/// The shield and unshield fee the test chain's RAILGUN is deployed with.
const TEST_FEE_BPS: u16 = 25;

#[derive(Deserialize)]
pub struct NetworkRequest {
    #[serde(rename = "chainID")]
    chain_id: u64,
    rpc: String,
    /// Optional additional RPC URLs for multi-RPC quorum on critical reads.
    #[serde(default)]
    rpcs: Vec<String>,
    #[serde(rename = "testChain")]
    test_chain: Option<TestChain>,
}

/// The file `cloak-wallet-testchain` writes. The wallet connects to the request's own `rpc`.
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
    Sepolia,
    Test(TestChain),
}

impl Network {
    /// The network and its validated RPC endpoints (primary first, followed by any
    /// deduplicated secondary quorum endpoints). Uses no network.
    pub fn from_request(request: NetworkRequest) -> Result<(Self, Vec<Url>), Failure> {
        let unsupported = || Failure::invalid_request("That network is not supported.", "network");
        let network = match (request.chain_id, request.test_chain) {
            (1, None) => Network::Ethereum,
            (42_161, None) => Network::Arbitrum,
            (137, None) => Network::Polygon,
            (11_155_111, None) => Network::Sepolia,
            (31_337, Some(test))
                if test.chain_id == 31_337
                    && test.instance.len() == 16
                    && test.instance.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
            {
                Network::Test(test)
            }
            _ => return Err(unsupported()),
        };
        let allow_http_loopback = network.is_test();
        let primary = parse_rpc_url(&request.rpc, allow_http_loopback)?;
        let mut urls = vec![primary];
        for extra in &request.rpcs {
            let trimmed = extra.trim();
            if trimmed.is_empty() {
                continue;
            }
            let url = parse_rpc_url(trimmed, allow_http_loopback)?;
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
            Network::Sepolia => 11_155_111,
            Network::Test(_) => 31_337,
        }
    }

    pub fn is_test(&self) -> bool {
        matches!(self, Network::Test(_))
    }

    pub fn test_chain(&self) -> Option<&TestChain> {
        match self {
            Network::Test(test) => Some(test),
            _ => None,
        }
    }

    pub fn instance(&self) -> Option<&str> {
        match self {
            Network::Test(test) => Some(&test.instance),
            _ => None,
        }
    }

    pub fn poi_posture(&self) -> &'static str {
        match self {
            Network::Ethereum | Network::Arbitrum | Network::Polygon | Network::Sepolia => {
                "local-merkle-poi"
            }
            Network::Test(_) => "disabled-testchain",
        }
    }

    pub fn oracle_feeds(&self) -> OracleFeeds {
        match self {
            Network::Test(test) => {
                OracleFeeds::for_chain(31_337, test.eth_usd_feed, test.usdc_usd_feed)
            }
            _ => OracleFeeds::for_chain(self.chain_id(), None, None),
        }
    }

    pub fn config(&self) -> ChainConfig {
        match self {
            Network::Ethereum => ChainConfig::mainnet(),
            Network::Arbitrum => chains::arbitrum_railgun_config(),
            Network::Polygon => chains::polygon_railgun_config(),
            Network::Sepolia => ChainConfig::sepolia(),
            Network::Test(test) => ChainConfig::new(
                31_337,
                test.pool,
                TEST_FEE_BPS,
                test.relay_adapt,
                test.weth,
                test.deployment_block,
                test.deployment_block,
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
            Network::Ethereum => ETHEREUM_USDC,
            Network::Arbitrum => chains::ARBITRUM_USDC,
            Network::Polygon => chains::POLYGON_USDC,
            Network::Sepolia => SEPOLIA_USDC,
            Network::Test(test) => test.usdc,
        }
    }

    /// The legacy v1 state file name and test-chain prefix (for migration & cleanup).
    pub fn state_file(&self, wallet_id: &str) -> (String, Option<String>) {
        match self {
            Network::Test(test) => {
                let prefix = format!("{wallet_id}-31337-");
                (format!("{prefix}{}.state", test.instance), Some(prefix))
            }
            _ => (format!("{wallet_id}-{}.state", self.chain_id()), None),
        }
    }
}

fn parse_rpc_url(raw: &str, allow_http_loopback: bool) -> Result<Url, Failure> {
    let url: Url = raw.parse().map_err(|_| {
        Failure::invalid_request("The network address is not valid.", "network rpc")
    })?;
    match url.scheme() {
        "https" => Ok(url),
        "http"
            if allow_http_loopback
                && matches!(
                    url.host_str(),
                    Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
                ) =>
        {
            Ok(url)
        }
        "http" => Err(Failure::invalid_request(
            "RPC endpoints must use HTTPS.",
            "network rpc",
        )),
        _ => Err(Failure::invalid_request(
            "The network address is not valid.",
            "network rpc",
        )),
    }
}

/// Optional shielded broadcaster fee output attached inside the same RAILGUN proof.
pub struct FeeOutput {
    pub to: RailgunAddress,
    pub token: Address,
    pub amount: u128,
}

/// Kohaku's resumable state for the network's kind of wallet.
#[derive(Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "one at a time, never in a collection"
)]
pub enum Checkpoint {
    Poi(PoiWalletCheckpoint),
    Core(RailgunCheckpoint),
}

#[expect(
    clippy::large_enum_variant,
    reason = "one per process, never in a collection"
)]
pub enum Railgun {
    Poi(PoiWallet),
    Core(RailgunWallet),
}

impl Railgun {
    /// Builds the wallet from saved state and registers its keys, pointing Kohaku's
    /// prover strictly at our local SHA-256-verified loopback `artifact_base_url`,
    /// and routing Subsquid + POI traffic through the authenticated loopback relay
    /// (`subsquid_relay_url` / `poi_relay_url`) when supplied so every outbound
    /// Kohaku HTTPS request inherits `http::build_client` (zero TLS resumption,
    /// zero idle pooling, zero redirects, fresh per-request `IsolateSOCKSAuth`).
    /// Uses no network.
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
            Network::Test(_) => {
                let state = match checkpoint {
                    None => RailgunCheckpoint::default(),
                    Some(Checkpoint::Core(state)) => state,
                    Some(Checkpoint::Poi(_)) => return Err(wrong_kind()),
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
                wallet
                    .register(signer)
                    .await
                    .map_err(|_| Failure::internal("register"))?;
                Ok(Railgun::Core(wallet))
            }
            Network::Ethereum | Network::Arbitrum | Network::Polygon | Network::Sepolia => {
                let state = match checkpoint {
                    None => PoiWalletCheckpoint::default(),
                    Some(Checkpoint::Poi(state)) => state,
                    Some(Checkpoint::Core(_)) => return Err(wrong_kind()),
                };
                let subsquid_url = subsquid_relay_url
                    .map(str::to_owned)
                    .unwrap_or_else(|| config.subsquid_endpoint.clone());
                let poi_url = poi_relay_url
                    .map(str::to_owned)
                    .unwrap_or_else(|| config.poi_endpoint.clone());
                let txids = SubsquidSyncer::new(subsquid_url.clone());
                let syncer = ChainedSyncer::new()
                    .then(SubsquidSyncer::new(subsquid_url))
                    .then(RpcSyncer::new(config.clone(), provider.clone()));
                let chain_id = config.id;
                let list_keys = config.list_keys.clone();
                let core = RailgunBuilder::new(config, provider)
                    .with_state(state.railgun)
                    .with_utxo_syncer(Arc::new(syncer))
                    .with_artifact_base_url(artifact_base_url)
                    .build()
                    .await
                    .map_err(unreadable)?;
                let poi =
                    PoiProvider::new(chain_id, state.poi, Arc::new(txids), poi_url, list_keys)
                        .map_err(|_| Failure::state_unreadable("proof state"))?;
                let mut wallet = PoiWallet::from_provider(core, poi);
                wallet
                    .register(signer)
                    .await
                    .map_err(|_| Failure::internal("register"))?;
                Ok(Railgun::Poi(wallet))
            }
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        match self {
            Railgun::Poi(wallet) => Checkpoint::Poi(wallet.state()),
            Railgun::Core(wallet) => Checkpoint::Core(wallet.state()),
        }
    }

    pub fn synced_block(&self) -> u64 {
        match self {
            Railgun::Poi(wallet) => wallet.synced_block(),
            Railgun::Core(wallet) => wallet.synced_block(),
        }
    }

    pub async fn sync_history_to(&mut self, block: u64) -> Result<(), Failure> {
        match self {
            Railgun::Poi(wallet) => wallet.sync_history_to(block).await.map_err(poi_failure),
            Railgun::Core(wallet) => wallet.sync_to(block).await.map_err(railgun_failure),
        }
    }

    /// Catches up the innocence-proof lists via anonymous leaf-range sync (`ppoi_poi_merkletree_leaves`,
    /// never querying blinded commitments) and submits due POI proofs.
    pub async fn refresh_proofs(&mut self) -> Result<(), Failure> {
        match self {
            Railgun::Poi(wallet) => {
                wallet.refresh_poi().await.map_err(poi_failure)?;
                wallet.process_pending_poi().await.map_err(poi_failure)
            }
            Railgun::Core(_) => Ok(()),
        }
    }

    /// Unspent private balances. The status is `None` where there are no innocence proofs.
    pub async fn balances(&mut self, address: RailgunAddress) -> Vec<BalanceEntry> {
        match self {
            Railgun::Poi(wallet) => wallet.balance(address).await,
            Railgun::Core(wallet) => wallet.balance(address).await,
        }
    }

    /// Individual unspent UTXO notes with Merkle tree/leaf positions and real blinded commitments.
    pub async fn notes(&mut self, address: RailgunAddress) -> Vec<NoteEntry> {
        match self {
            Railgun::Poi(wallet) => wallet.notes(address).await,
            Railgun::Core(wallet) => wallet.notes(address).await,
        }
    }

    /// Spent UTXO notes tracked in the wallet's indexed account state.
    pub fn spent_notes(&self, address: RailgunAddress) -> Vec<UtxoNote> {
        let state = match self {
            Railgun::Poi(wallet) => wallet.account_state(address),
            Railgun::Core(wallet) => wallet.account_state(address),
        };
        state.map(|s| s.spent).unwrap_or_default()
    }

    pub fn shield(&self) -> ShieldBuilder {
        match self {
            Railgun::Poi(wallet) => wallet.shield(),
            Railgun::Core(wallet) => wallet.shield(),
        }
    }

    /// Selects notes for a send or withdraw, optionally attaching a shielded broadcaster
    /// fee output and/or RelayAdapt7702 `(adapt_contract, adapt_params)` commitment inside
    /// the same ZK proof.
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
            Destination::Private(to) => {
                AmountIntents::new().transfer(signer.clone(), *to, asset, value, "")
            }
            Destination::Public(to) => AmountIntents::new()
                .unshield(signer.clone(), *to, asset, value)
                .map_err(amount_failure)?,
        };
        if let Some(fee) = fee {
            intents = intents.transfer(signer, fee.to, AssetId::Erc20(fee.token), fee.amount, "");
        }
        if let Some((contract, params)) = adapt {
            intents = intents.adapt(contract, params);
        }
        match self {
            Railgun::Poi(wallet) => wallet
                .transactions()
                .resolve_amounts(intents, rng)
                .await
                .map_err(poi_failure),
            Railgun::Core(wallet) => wallet
                .transactions()
                .resolve_amounts(intents, rng)
                .await
                .map_err(railgun_failure),
        }
    }

    /// The transaction with an all-zero proof, for gas estimation only.
    pub async fn prove_dummy(
        &mut self,
        spends: &[Spend],
        rng: &mut impl CryptoRng,
    ) -> Result<ProvedTx, Failure> {
        match self {
            Railgun::Poi(wallet) => wallet
                .transactions()
                .prove_dummy(spends, rng)
                .await
                .map_err(poi_failure),
            Railgun::Core(wallet) => wallet
                .transactions()
                .prove_dummy(spends, rng)
                .await
                .map_err(railgun_failure),
        }
    }

    /// Proves the spends; Kohaku checks each proof locally before returning it.
    pub async fn prove(
        &mut self,
        spends: &[Spend],
        rng: &mut impl CryptoRng,
    ) -> Result<ProvedTx, Failure> {
        match self {
            Railgun::Poi(wallet) => wallet
                .transactions()
                .prove(spends, rng)
                .await
                .map_err(poi_failure),
            Railgun::Core(wallet) => wallet
                .transactions()
                .prove(spends, rng)
                .await
                .map_err(railgun_failure),
        }
    }

    /// Drops the innocence-proof work registered for a transaction that was not completed.
    pub async fn discard(&mut self, operations: &[ProvedOperation]) {
        if let Railgun::Poi(wallet) = self
            && wallet.discard_pending_poi(operations).await.is_err()
        {
            eprintln!("cloak-wallet: pending proof work could not be discarded");
        }
    }
}

fn railgun_failure(error: RailgunError) -> Failure {
    use kohaku_railgun::indexer::UtxoIndexerError;
    match error {
        RailgunError::UtxoIndexer(UtxoIndexerError::SyncerError(_)) => {
            Failure::network("utxo sync")
        }
        RailgunError::UtxoIndexer(UtxoIndexerError::VerificationError(_)) => Failure::new(
            Code::Network,
            "The network could not confirm the wallet's records.",
            "tree root check",
        ),
        RailgunError::UtxoIndexer(UtxoIndexerError::MerkleTree(_)) => Failure::new(
            Code::Network,
            "A wallet service answered with records that do not fit together.",
            "tree insert",
        ),
        RailgunError::UtxoIndexer(_) => Failure::internal("utxo indexer"),
        RailgunError::Spend(error) => spend_failure(error),
        RailgunError::Amount(error) => amount_failure(error),
        RailgunError::MissingUtxoSyncer | RailgunError::Signer(_) => Failure::internal("railgun"),
    }
}

fn poi_failure(error: PoiWalletError) -> Failure {
    match error {
        PoiWalletError::Railgun(error) => railgun_failure(error),
        PoiWalletError::Poi(_) => Failure::new(
            Code::Network,
            "The innocence-proof service could not be reached.",
            "poi",
        ),
        PoiWalletError::Spend(error) => spend_failure(error),
        PoiWalletError::Amount(error) => amount_failure(error),
        PoiWalletError::PoiStatusUnavailable => Failure::new(
            Code::InsufficientFunds,
            "Part of the private balance is not spendable yet.",
            "poi status",
        ),
    }
}

fn spend_failure(error: SpendError) -> Failure {
    match error {
        SpendError::Prover(error) => match error.downcast_ref::<Groth16ProverError>() {
            Some(Groth16ProverError::ArtifactLoaderError(_)) => Failure::new(
                Code::Network,
                "The proving files could not be loaded or verified.",
                "proving files",
            ),
            Some(Groth16ProverError::InvalidProof) => Failure::new(
                Code::Rejected,
                "The proof did not check out, so nothing was sent.",
                "proof check",
            ),
            _ => Failure::internal("prover"),
        },
        SpendError::NoteNotValid { .. } => Failure::new(
            Code::InsufficientFunds,
            "Part of the private balance is not spendable yet.",
            "poi status",
        ),
        _ => Failure::internal("spend"),
    }
}

fn amount_failure(error: AmountError) -> Failure {
    match error {
        AmountError::InsufficientBalance { .. } => Failure::new(
            Code::InsufficientFunds,
            "Not enough in the private wallet.",
            "note selection",
        ),
        AmountError::Spend(error) => spend_failure(error),
        AmountError::MultipleUnshields { .. } => Failure::internal("note selection"),
    }
}
