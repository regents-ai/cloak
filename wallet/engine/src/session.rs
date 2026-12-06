//! One engine session: holds the open wallet (or none yet) and serves one request at a time.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, U256},
    rpc::types::TransactionRequest,
    signers::local::PrivateKeySigner,
};
use kohaku_railgun::{
    caip::AssetId,
    poi::types::PoiStatus,
    transact::{Spend, proved_transaction::ProvedOperation},
};
use serde::de::DeserializeOwned;
use tokio::time::MissedTickBehavior;

use crate::{
    action::{self, Destination, Move, digits, hex_address, private_address},
    artifacts::{ArtifactServer, ArtifactStore},
    broadcast,
    chain::{self, Erc20, QuorumRpc, RailgunPool},
    keys::{self, Keys},
    network::{FeeOutput, Network, Railgun},
    protocol::{
        Action, BroadcastMode, BroadcastOptions, Code, Failure, Gas, Header, NewPhrase, Op,
        OpenRequest, Opened, PrewarmRequest, PrivateBalance, Progress, PublicBalance, Quote,
        QuoteRequest, Reply, SendRequest, Sent, Snapshot, Step,
    },
    state::{RecoveryRow, Saved, StateFile, Token},
};

/// How often long work repeats its last progress line so the app knows the engine is alive.
const HEARTBEAT: Duration = Duration::from_secs(2);

/// An address whose transactions skip the RAILGUN contract's proof check during `eth_estimateGas`.
const VERIFICATION_BYPASS: Address = Address::new([
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0xde, 0xad,
]);

/// Test-chain faucet amounts: 10 ETH and 1,000 USDC.
const FAUCET_ETH: u128 = 10_000_000_000_000_000_000;
const FAUCET_USDC: u128 = 1_000_000_000;

/// Callback that writes one progress line to standard output.
pub type Report = Arc<dyn Fn(Progress) + Send + Sync>;

type ValidatedBroadcast = (
    Option<FeeOutput>,
    Option<crate::protocol::BroadcasterSpec>,
    Option<crate::protocol::RelayAdapt7702Spec>,
);

#[derive(Default)]
pub struct Session {
    wallet: Option<Wallet>,
}

impl Session {
    /// Parses one JSON request line and runs it.
    pub async fn handle(&mut self, line: &str, report: &Report) -> Result<Reply, Failure> {
        let Header { op } = parse(line)?;
        match op {
            Op::Phrase => phrase(),
            Op::Open => {
                let request: OpenRequest = parse(line)?;
                let (wallet, opened) = Wallet::open(request).await?;
                self.wallet = Some(wallet);
                Ok(Reply::Opened(opened))
            }
            Op::Sync => self.wallet()?.sync(report).await.map(Reply::Snapshot),
            Op::Prewarm => {
                let request: PrewarmRequest = parse(line)?;
                self.wallet()?
                    .prewarm(request.circuits.as_deref(), report)
                    .await
                    .map(Reply::Artifacts)
            }
            Op::Quote => {
                let request: QuoteRequest = parse(line)?;
                self.wallet()?
                    .quote(&request.action, &request.broadcast)
                    .await
                    .map(|q| Reply::Quote(Box::new(q)))
            }
            Op::Send => {
                let request: SendRequest = parse(line)?;
                self.wallet()?
                    .send(&request.quote, report)
                    .await
                    .map(Reply::Sent)
            }
            Op::Faucet => self.wallet()?.faucet().await.map(Reply::Snapshot),
        }
    }

    fn wallet(&mut self) -> Result<&mut Wallet, Failure> {
        self.wallet
            .as_mut()
            .ok_or_else(|| Failure::invalid_request("Open a wallet first.", "no wallet"))
    }
}

fn parse<T: DeserializeOwned>(line: &str) -> Result<T, Failure> {
    serde_json::from_str(line)
        .map_err(|_| Failure::invalid_request("That request could not be read.", "json"))
}

fn phrase() -> Result<Reply, Failure> {
    let mut phrase = keys::new_phrase().map_err(|_| Failure::internal("random"))?;
    Ok(Reply::Phrase(NewPhrase {
        phrase: std::mem::take(&mut *phrase),
    }))
}

struct Wallet {
    network: Network,
    rpc: QuorumRpc,
    keys: Keys,
    state: StateFile,
    artifacts: ArtifactStore,
    _artifact_server: ArtifactServer,
    railgun: Railgun,
    tokens: BTreeMap<Address, Token>,
    recovery_rows: BTreeMap<String, RecoveryRow>,
    /// The single unconsumed quote issued by `quote()`. Enforces exact binding
    /// and single-use consumption so replaying or tampering a quote cannot
    /// double-send or redirect funds.
    pending_quote: Option<Quote>,
}

/// Gas figures of one transaction, read from a quote.
struct GasFigures {
    limit: u64,
    max_fee: u128,
    priority_fee: u128,
}

impl Wallet {
    /// Uses no network.
    async fn open(request: OpenRequest) -> Result<(Self, Opened), Failure> {
        let OpenRequest {
            secret,
            network,
            state_directory,
            require_prewarmed_artifacts,
        } = request;
        let (network, rpc_urls) = Network::from_request(network)?;
        let keys = match &secret {
            crate::protocol::Secret::Phrase(phrase) => keys::from_phrase(phrase).map_err(|_| {
                Failure::new(
                    Code::InvalidSecret,
                    "That recovery phrase is not valid.",
                    "phrase",
                )
            })?,
            crate::protocol::Secret::ViewingKey(key) => {
                keys::from_viewing_key(key).map_err(|_| {
                    Failure::new(
                        Code::InvalidSecret,
                        "That viewing key is not valid.",
                        "viewing key",
                    )
                })?
            }
        };
        drop(secret);
        if !state_directory.is_absolute() {
            return Err(Failure::invalid_request(
                "The wallet folder must be a full path.",
                "state folder",
            ));
        }
        crate::state::prepare_folder(&state_directory)?;
        let (legacy_name, instance_prefix) = network.state_file(&keys.wallet_id);
        let state = StateFile::new(
            &state_directory,
            &legacy_name,
            network.chain_id(),
            network.instance(),
            &keys.viewing,
        );
        if let Some(prefix) = instance_prefix {
            crate::state::remove_other_instances(
                &state_directory,
                &prefix,
                &legacy_name,
                state.path(),
            )?;
        }
        let (checkpoint, snapshot, tokens, recovery_rows) = match state.load()? {
            Some(Saved {
                checkpoint,
                snapshot,
                tokens,
                recovery_rows,
            }) => (Some(checkpoint), Some(snapshot), tokens, recovery_rows),
            None => (None, None, BTreeMap::new(), BTreeMap::new()),
        };

        let artifacts = ArtifactStore::new(&state_directory, require_prewarmed_artifacts)?;
        let artifact_status = artifacts.status();
        let artifact_server = ArtifactServer::start(artifacts.clone()).await?;
        let rpc = QuorumRpc::new(&rpc_urls)?;
        let railgun = Railgun::open(
            &network,
            rpc.primary().clone(),
            checkpoint,
            keys.railgun.clone(),
            artifact_server.base_url(),
        )
        .await?;
        let opened = Opened {
            wallet_id: keys.wallet_id.clone(),
            private_address: keys.railgun.address().to_string(),
            public_address: keys
                .public
                .as_ref()
                .map(|signer| signer.address().to_checksum(None)),
            can_send: keys.public.is_some(),
            snapshot,
            artifacts: artifact_status,
            poi_posture: network.poi_posture().to_owned(),
            rpc_quorum_count: rpc.endpoint_count(),
            pending_recovery_keys: recovery_rows.keys().cloned().collect(),
        };
        let wallet = Self {
            network,
            rpc,
            keys,
            state,
            artifacts,
            _artifact_server: artifact_server,
            railgun,
            tokens,
            recovery_rows,
            pending_quote: None,
        };
        Ok((wallet, opened))
    }

    async fn prewarm(
        &mut self,
        circuits: Option<&[String]>,
        report: &Report,
    ) -> Result<crate::protocol::ArtifactStatus, Failure> {
        self.artifacts.prewarm(circuits, report).await
    }

    async fn sync(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        self.rpc.check_chain(self.network.chain_id()).await?;
        self.refresh(report).await
    }

    async fn quote(
        &mut self,
        action: &Action,
        options: &BroadcastOptions,
    ) -> Result<Quote, Failure> {
        let owner = self.sender()?.address();
        let chosen = Move::parse(action, self.network.chain_id())?;
        self.rpc.check_chain(self.network.chain_id()).await?;

        // Deposits (shields) always originate from the user's public EOA.
        if matches!(chosen, Move::Deposit { .. }) && options.mode != BroadcastMode::SelfEoa {
            return Err(Failure::invalid_request(
                "Deposits must be submitted from the public wallet.",
                "broadcast mode",
            ));
        }

        // Parse & validate any gasless broadcast parameters upfront.
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, options)?;

        // If retrying an in-flight gasless broadcast, verify none of the earlier nullifiers
        // already confirmed on-chain (prevents double-payment before even quoting).
        if let Some(ref key) = options.retry_recovery_key {
            self.ensure_retry_not_already_spent(key).await?;
        }

        self.check_funds(&chosen, owner, fee_output.as_ref())
            .await?;

        let used = match &chosen {
            Move::Deposit { token, amount } => {
                let transactions = self.deposit_transactions(*token, *amount, owner).await?;
                chain::simulate(self.rpc.primary(), transactions).await?
            }
            Move::Spend { token, amount, to } => {
                let adapt = relay7702_spec.as_ref().map(|spec| {
                    let contract = hex_address(&spec.contract).expect("validated contract");
                    let tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                    let dummy_eoa = PrivateKeySigner::random().address();
                    (
                        contract,
                        broadcast::compute_7702_adapt_params(tip, 1, dummy_eoa),
                    )
                });
                let spends = self
                    .spends(*token, *amount, to, fee_output.as_ref(), adapt)
                    .await?;
                let dummy = self.railgun.prove_dummy(&spends, &mut rand::rng()).await?;
                let estimate = dummy.tx_data.from(VERIFICATION_BYPASS);
                vec![chain::estimate_gas(self.rpc.primary(), estimate).await?]
            }
        };

        let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
        let gas: Vec<GasFigures> = used
            .into_iter()
            .map(|used| GasFigures {
                limit: used + used / 5,
                max_fee,
                priority_fee,
            })
            .collect();
        let network_fee = ceiling(&gas);

        let oracle_sanity = match options.mode {
            BroadcastMode::SelfEoa => {
                self.check_network_fee(&chosen, owner, network_fee).await?;
                None
            }
            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");
                let max_cap = digits::<u128>(&spec.max_fee_cap).expect("validated cap");
                let sanity = broadcast::check_broadcaster_fee_sanity(
                    &self.rpc,
                    self.network.oracle_feeds(),
                    fee_token,
                    self.network.config().wrapped_base_token,
                    self.network.usdc(),
                    network_fee,
                    fee_amount,
                    max_cap,
                )
                .await?;
                Some(sanity)
            }
            BroadcastMode::RelayAdapt7702 => {
                let spec = relay7702_spec.as_ref().expect("validated 7702 spec");
                let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                if U256::from(max_tip) < network_fee {
                    return Err(Failure::new(
                        Code::Rejected,
                        "The EIP-7702 coinbase fee cap is lower than the estimated network fee.",
                        "eip7702 fee cap",
                    ));
                }
                None
            }
        };

        let protocol_fee = self.protocol_fee(&chosen).await?;
        let arrives = chosen.amount().checked_sub(protocol_fee).ok_or_else(|| {
            Failure::new(
                Code::Network,
                "The network gave a wrong answer.",
                "protocol fee",
            )
        })?;
        let quote = Quote {
            action: chosen.action(),
            protocol_fee: protocol_fee.to_string(),
            arrives: arrives.to_string(),
            network_fee: network_fee.to_string(),
            transactions: gas
                .iter()
                .map(|figures| Gas {
                    gas_limit: figures.limit.to_string(),
                    max_fee_per_gas: figures.max_fee.to_string(),
                    max_priority_fee_per_gas: figures.priority_fee.to_string(),
                })
                .collect(),
            broadcast_mode: options.mode,
            broadcaster: broadcaster_spec,
            relay_adapt_7702: relay7702_spec,
            oracle_sanity,
            retry_recovery_key: options.retry_recovery_key.clone(),
        };
        self.pending_quote = Some(quote.clone());
        Ok(quote)
    }

    /// Recomputes everything from the quote's action and enforces single-use exact quote
    /// binding, live pool fee re-check, Chainlink oracle sanity (for broadcasters), and
    /// shared-nullifier mutual exclusion on alternate-broadcaster retries.
    async fn send(&mut self, quote: &Quote, report: &Report) -> Result<Sent, Failure> {
        let signer = self.sender()?;
        let owner = signer.address();
        let chosen = Move::parse(&quote.action, self.network.chain_id())?;
        let gas = quote
            .transactions
            .iter()
            .map(gas_figures)
            .collect::<Result<Vec<_>, _>>()?;
        let terms = quoted_terms(quote)?;
        let options = BroadcastOptions {
            mode: quote.broadcast_mode,
            broadcaster: quote.broadcaster.clone(),
            relay_adapt_7702: quote.relay_adapt_7702.clone(),
            retry_recovery_key: quote.retry_recovery_key.clone(),
        };
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, &options)?;

        self.rpc.check_chain(self.network.chain_id()).await?;
        self.check_funds(&chosen, owner, fee_output.as_ref())
            .await?;

        let protocol_fee = self.protocol_fee(&chosen).await?;
        let arrives = chosen.amount().checked_sub(protocol_fee).ok_or_else(|| {
            Failure::new(
                Code::Network,
                "The network gave a wrong answer.",
                "protocol fee",
            )
        })?;
        if terms != (protocol_fee, arrives) {
            return Err(out_of_date());
        }

        match quote.broadcast_mode {
            BroadcastMode::SelfEoa => {
                self.check_network_fee(&chosen, owner, ceiling(&gas))
                    .await?;
            }
            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");
                let max_cap = digits::<u128>(&spec.max_fee_cap).expect("validated cap");
                broadcast::check_broadcaster_fee_sanity(
                    &self.rpc,
                    self.network.oracle_feeds(),
                    fee_token,
                    self.network.config().wrapped_base_token,
                    self.network.usdc(),
                    ceiling(&gas),
                    fee_amount,
                    max_cap,
                )
                .await?;
            }
            BroadcastMode::RelayAdapt7702 => {}
        }

        if self.pending_quote.as_ref() != Some(quote) {
            return Err(out_of_date());
        }
        // Consume the quote before proving/submitting so a duplicate or replayed `send`
        // can never double-broadcast.
        self.pending_quote = None;

        // If retrying a pending gasless broadcast, ensure earlier nullifiers did not land.
        let retry_prev_nullifiers = if let Some(ref key) = quote.retry_recovery_key {
            Some(self.ensure_retry_not_already_spent(key).await?)
        } else {
            None
        };

        match quote.broadcast_mode {
            BroadcastMode::SelfEoa => {
                let (transactions, operations) = match &chosen {
                    Move::Deposit { token, amount } => {
                        let transactions =
                            self.deposit_transactions(*token, *amount, owner).await?;
                        if transactions.len() != gas.len() {
                            return Err(out_of_date());
                        }
                        (transactions, Vec::new())
                    }
                    Move::Spend { token, amount, to } => {
                        if gas.len() != 1 {
                            return Err(out_of_date());
                        }
                        report(Progress::Step {
                            step: Step::Proving,
                        });
                        let spends = self.spends(*token, *amount, to, None, None).await?;
                        let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                        (vec![proved.tx_data], proved.proved_operations)
                    }
                };
                let transactions = transactions
                    .into_iter()
                    .zip(&gas)
                    .map(|(transaction, figures)| {
                        transaction
                            .from(owner)
                            .gas_limit(figures.limit)
                            .max_fee_per_gas(figures.max_fee)
                            .max_priority_fee_per_gas(figures.priority_fee)
                    })
                    .collect();
                let outcome = self.submit(&signer, transactions, report).await;
                if outcome.is_err() {
                    self.railgun.discard(&operations).await;
                }
                let hashes = outcome?;
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: hashes.iter().map(ToString::to_string).collect(),
                    snapshot,
                    broadcast_mode: BroadcastMode::SelfEoa,
                    recovery_key: None,
                })
            }

            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let Move::Spend { token, amount, to } = &chosen else {
                    return Err(Failure::invalid_request(
                        "Deposits cannot use a broadcaster.",
                        "broadcast mode",
                    ));
                };
                if gas.len() != 1 {
                    return Err(out_of_date());
                }
                report(Progress::Step {
                    step: Step::Proving,
                });
                let spends = self
                    .spends(*token, *amount, to, fee_output.as_ref(), None)
                    .await?;
                let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                let (tree, nullifiers) = extract_nullifiers(&proved.proved_operations);

                // Shared-nullifier double-payment guard on alternate-broadcaster retry.
                if let Some(prev_nfs) = &retry_prev_nullifiers
                    && let Err(err) = broadcast::require_shared_nullifier(prev_nfs, &nullifiers)
                {
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                // Persist encrypted opaque HMAC-keyed RecoveryRow BEFORE network submit
                // so a crash or hung broadcaster never loses track of committed nullifiers.
                let recovery_key = self.state.recovery_row_key(tree, &nullifiers);
                let row = RecoveryRow {
                    action: quote.action.clone(),
                    mode: BroadcastMode::PublicBroadcaster,
                    tree,
                    nullifiers: nullifiers.clone(),
                    broadcaster_url: Some(spec.url.clone()),
                    fee_cap: Some(spec.max_fee_cap.clone()),
                    created_at_unix: unix_now(),
                };
                self.recovery_rows.insert(recovery_key.clone(), row);
                if let Ok(Some(mut saved)) = self.state.load() {
                    saved.recovery_rows = self.recovery_rows.clone();
                    let _ = self.state.save(&saved);
                }

                // Pre-broadcast simulation from a neutral non-bypass address so eth_simulateV1
                // verifies the REAL Groth16 proof on-chain without ever linking the user's EOA.
                let neutral_relayer =
                    Address::new([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                let sim_tx = proved.tx_data.clone().from(neutral_relayer);
                if let Err(err) = chain::simulate(self.rpc.primary(), vec![sim_tx]).await {
                    self.recovery_rows.remove(&recovery_key);
                    if let Ok(Some(mut saved)) = self.state.load() {
                        saved.recovery_rows = self.recovery_rows.clone();
                        let _ = self.state.save(&saved);
                    }
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                report(Progress::Step {
                    step: Step::Sending,
                });
                let target_contract = proved
                    .tx_data
                    .to
                    .and_then(|kind| kind.to().copied())
                    .unwrap_or(self.network.config().railgun_smart_wallet);
                let tx_hash = match broadcast::submit_to_broadcaster(
                    spec,
                    self.network.chain_id(),
                    target_contract,
                    &proved.tx_data,
                    &nullifiers,
                )
                .await
                {
                    Ok(hash) => hash,
                    Err(err) => {
                        // Release Kohaku's in-memory pending-spend lock so a shared-nullifier
                        // retry can re-select the exact same input note. Keep the encrypted
                        // RecoveryRow on disk when the outcome is network-ambiguous so any
                        // alternate-broadcaster retry enforces on-chain nullifier & shared-input
                        // double-payment protection!
                        self.railgun.discard(&proved.proved_operations).await;
                        if matches!(err.code, Code::Rejected) {
                            self.recovery_rows.remove(&recovery_key);
                            if let Ok(Some(mut saved)) = self.state.load() {
                                saved.recovery_rows = self.recovery_rows.clone();
                                let _ = self.state.save(&saved);
                            }
                        }
                        return Err(err);
                    }
                };

                report(Progress::Step {
                    step: Step::Confirming,
                });
                let confirmed = match broadcast::confirm_by_hash(self.rpc.primary(), tx_hash).await
                {
                    Ok(hash) => hash,
                    Err(err) => {
                        if matches!(err.code, Code::Reverted) {
                            self.recovery_rows.remove(&recovery_key);
                            self.railgun.discard(&proved.proved_operations).await;
                        }
                        return Err(err);
                    }
                };

                self.recovery_rows.remove(&recovery_key);
                if let Some(ref prev_key) = quote.retry_recovery_key {
                    self.recovery_rows.remove(prev_key);
                }
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: vec![confirmed.to_string()],
                    snapshot,
                    broadcast_mode: BroadcastMode::PublicBroadcaster,
                    recovery_key: Some(recovery_key),
                })
            }

            BroadcastMode::RelayAdapt7702 => {
                let spec = relay7702_spec.as_ref().expect("validated 7702 spec");
                let Move::Spend { token, amount, to } = &chosen else {
                    return Err(Failure::invalid_request(
                        "Deposits cannot use RelayAdapt7702.",
                        "broadcast mode",
                    ));
                };
                if gas.len() != 1 {
                    return Err(out_of_date());
                }
                let contract = hex_address(&spec.contract).expect("validated contract");
                let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                // Fresh, zero-ETH ephemeral EOA with zero link to the user's wallet.
                let ephemeral = PrivateKeySigner::random();
                let adapt_params = broadcast::compute_7702_adapt_params(
                    max_tip,
                    gas[0].max_fee,
                    ephemeral.address(),
                );
                report(Progress::Step {
                    step: Step::Proving,
                });
                let spends = self
                    .spends(*token, *amount, to, None, Some((contract, adapt_params)))
                    .await?;
                let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                let calldata = proved
                    .tx_data
                    .input
                    .input()
                    .ok_or_else(|| Failure::internal("7702 calldata"))?;
                let (_tx_hash, raw_tx) = broadcast::build_signed_eip7702_tx(
                    self.network.chain_id(),
                    contract,
                    calldata,
                    max_tip,
                    adapt_params,
                    gas[0].limit,
                    gas[0].max_fee,
                    gas[0].priority_fee,
                    &ephemeral,
                )?;
                report(Progress::Step {
                    step: Step::Sending,
                });
                let submitted = match broadcast::submit_eip7702_to_builder(spec, &raw_tx).await {
                    Ok(hash) => hash,
                    Err(err) => {
                        self.railgun.discard(&proved.proved_operations).await;
                        return Err(err);
                    }
                };
                report(Progress::Step {
                    step: Step::Confirming,
                });
                let confirmed =
                    match broadcast::confirm_by_hash(self.rpc.primary(), submitted).await {
                        Ok(hash) => hash,
                        Err(err) => {
                            if matches!(err.code, Code::Reverted) {
                                self.railgun.discard(&proved.proved_operations).await;
                            }
                            return Err(err);
                        }
                    };
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: vec![confirmed.to_string()],
                    snapshot,
                    broadcast_mode: BroadcastMode::RelayAdapt7702,
                    recovery_key: None,
                })
            }
        }
    }

    async fn faucet(&mut self) -> Result<Snapshot, Failure> {
        if !self.network.is_test() {
            return Err(Failure::new(
                Code::NotTestChain,
                "The faucet only works on the test chain.",
                "faucet",
            ));
        }
        let owner = self
            .keys
            .public
            .as_ref()
            .map(PrivateKeySigner::address)
            .ok_or_else(|| {
                Failure::new(
                    Code::ViewOnly,
                    "A view-only wallet has no public address.",
                    "faucet",
                )
            })?;
        self.rpc.check_chain(self.network.chain_id()).await?;
        chain::faucet(
            self.rpc.primary(),
            owner,
            U256::from(FAUCET_ETH),
            self.network.usdc(),
            U256::from(FAUCET_USDC),
        )
        .await?;
        self.refresh(&quiet()).await
    }

    fn validate_broadcast_options(
        &self,
        chosen: &Move,
        options: &BroadcastOptions,
    ) -> Result<ValidatedBroadcast, Failure> {
        match options.mode {
            BroadcastMode::SelfEoa => Ok((None, None, None)),
            BroadcastMode::PublicBroadcaster => {
                let spec = options.broadcaster.clone().ok_or_else(|| {
                    Failure::invalid_request(
                        "Choose a broadcaster before requesting a gasless quote.",
                        "broadcaster",
                    )
                })?;
                if !spec.url.starts_with("https://")
                    && !(self.network.is_test() && spec.url.starts_with("http://127.0.0.1:"))
                {
                    return Err(Failure::invalid_request(
                        "The broadcaster URL must use HTTPS.",
                        "broadcaster url",
                    ));
                }
                let to = private_address(&spec.railgun_address, self.network.chain_id())?;
                let fee_token = hex_address(&spec.fee_token).ok_or_else(|| {
                    Failure::invalid_request("The broadcaster fee token is not valid.", "fee token")
                })?;
                let fee_amount = digits::<u128>(&spec.fee_amount).ok_or_else(|| {
                    Failure::invalid_request("The broadcaster fee is not valid.", "fee amount")
                })?;
                let max_cap = digits::<u128>(&spec.max_fee_cap).ok_or_else(|| {
                    Failure::invalid_request("The maximum fee cap is not valid.", "fee cap")
                })?;
                if fee_amount == 0 || fee_amount > max_cap {
                    return Err(Failure::new(
                        Code::Rejected,
                        "The broadcaster's fee exceeds your maximum fee cap.",
                        "broadcaster fee cap",
                    ));
                }
                if let Move::Spend { token, .. } = chosen
                    && fee_token != *token
                {
                    return Err(Failure::invalid_request(
                        "The broadcaster fee must be paid in the token being sent.",
                        "fee token match",
                    ));
                }
                Ok((
                    Some(FeeOutput {
                        to,
                        token: fee_token,
                        amount: fee_amount,
                    }),
                    Some(spec),
                    None,
                ))
            }
            BroadcastMode::RelayAdapt7702 => {
                let spec = options.relay_adapt_7702.clone().ok_or_else(|| {
                    Failure::invalid_request(
                        "Configure a RelayAdapt7702 contract and block builder RPC first.",
                        "eip7702 config",
                    )
                })?;
                if hex_address(&spec.contract).is_none() {
                    return Err(Failure::invalid_request(
                        "The RelayAdapt7702 contract address is not valid.",
                        "eip7702 contract",
                    ));
                }
                if !spec.builder_rpc.starts_with("https://")
                    && !(self.network.is_test()
                        && spec.builder_rpc.starts_with("http://127.0.0.1:"))
                {
                    return Err(Failure::invalid_request(
                        "The block builder RPC must use HTTPS.",
                        "eip7702 builder",
                    ));
                }
                let tip = digits::<u128>(&spec.max_coinbase_tip).ok_or_else(|| {
                    Failure::invalid_request("The EIP-7702 fee cap is not valid.", "eip7702 tip")
                })?;
                if tip == 0 {
                    return Err(Failure::invalid_request(
                        "The EIP-7702 fee cap must be greater than zero.",
                        "eip7702 tip",
                    ));
                }
                Ok((None, None, Some(spec)))
            }
        }
    }

    async fn ensure_retry_not_already_spent(&self, key: &str) -> Result<Vec<String>, Failure> {
        let row = self.recovery_rows.get(key).ok_or_else(|| {
            Failure::invalid_request(
                "No pending broadcast matches that recovery key.",
                "retry key",
            )
        })?;
        let parsed_nfs: Vec<B256> = row
            .nullifiers
            .iter()
            .filter_map(|hex_nf| hex_nf.parse::<B256>().ok())
            .collect();
        if broadcast::any_nullifier_spent_on_chain(
            self.rpc.primary(),
            self.network.config().railgun_smart_wallet,
            row.tree,
            &parsed_nfs,
        )
        .await?
        {
            return Err(Failure::new(
                Code::Rejected,
                "An earlier broadcast already confirmed on-chain. Sync to see your balance.",
                "nullifier spent",
            ));
        }
        Ok(row.nullifiers.clone())
    }

    /// The signer that pays public gas, or a view-only refusal.
    fn sender(&self) -> Result<PrivateKeySigner, Failure> {
        self.keys.public.clone().ok_or_else(|| {
            Failure::new(
                Code::ViewOnly,
                "This wallet is view-only and cannot send.",
                "view-only",
            )
        })
    }

    /// Syncs the private history, reads every balance at the synced block, and saves the state.
    async fn refresh(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        let target = self.rpc.block_number().await?;
        self.sync_to(target, report).await?;
        let block = self.railgun.synced_block();
        let snapshot = self.snapshot(block).await?;
        self.state.save(&Saved {
            checkpoint: self.railgun.checkpoint(),
            snapshot: snapshot.clone(),
            tokens: self.tokens.clone(),
            recovery_rows: self.recovery_rows.clone(),
        })?;
        Ok(snapshot)
    }

    async fn sync_to(&mut self, target: u64, report: &Report) -> Result<(), Failure> {
        let mut cursor = self.railgun.synced_block();
        let step = if self.network.is_test() {
            5_000
        } else {
            50_000
        };
        report(Progress::Sync {
            block: cursor,
            target,
        });
        while cursor < target {
            let next = target.min(cursor.saturating_add(step));
            beating(
                self.railgun.sync_history_to(next),
                report,
                Progress::Sync {
                    block: cursor,
                    target,
                },
            )
            .await?;
            cursor = self.railgun.synced_block().max(next);
            report(Progress::Sync {
                block: cursor,
                target,
            });
        }
        let synced_block = self.railgun.synced_block();
        beating(
            self.railgun.refresh_proofs(),
            report,
            Progress::Sync {
                block: synced_block,
                target,
            },
        )
        .await
    }

    async fn snapshot(&mut self, block: u64) -> Result<Snapshot, Failure> {
        let at = BlockId::number(block);
        let usdc = self.network.usdc();
        let usdc_details = self.usdc_token(at).await?;
        let mut held = self.private_balances().await;
        let (usdc_available, usdc_pending) = held.remove(&usdc).unwrap_or_default();
        let mut private = vec![private_row(
            usdc,
            usdc_details.clone(),
            usdc_available,
            usdc_pending,
        )];
        for (token, (available, pending)) in held {
            if available.is_zero() && pending.is_zero() {
                continue;
            }
            let Some(details) = self.token(token, at).await? else {
                continue;
            };
            private.push(private_row(token, details, available, pending));
        }

        let public = match &self.keys.public {
            Some(signer) => {
                let owner = signer.address();
                let eth = self.rpc.eth_balance(owner, at).await?;
                let usdc_public = self
                    .rpc
                    .read_required(usdc, Erc20::balanceOfCall { owner }, at)
                    .await?;
                vec![
                    PublicBalance {
                        token: None,
                        symbol: "ETH".to_owned(),
                        decimals: 18,
                        amount: eth.to_string(),
                    },
                    PublicBalance {
                        token: Some(usdc.to_checksum(None)),
                        symbol: usdc_details.symbol,
                        decimals: usdc_details.decimals,
                        amount: usdc_public.to_string(),
                    },
                ]
            }
            None => Vec::new(),
        };

        Ok(Snapshot {
            block,
            private,
            public,
        })
    }

    async fn private_balances(&mut self) -> BTreeMap<Address, (U256, U256)> {
        let mut held: BTreeMap<Address, (U256, U256)> = BTreeMap::new();
        for entry in self.railgun.balances(self.keys.railgun.address()).await {
            let AssetId::Erc20(token) = entry.asset else {
                continue;
            };
            let (available, pending) = held.entry(token).or_default();
            match entry.poi_status {
                None | Some(PoiStatus::Valid) => *available += U256::from(entry.amount),
                Some(_) => *pending += U256::from(entry.amount),
            }
        }
        held
    }

    async fn token(&mut self, address: Address, at: BlockId) -> Result<Option<Token>, Failure> {
        if let Some(token) = self.tokens.get(&address) {
            return Ok(Some(token.clone()));
        }
        let symbol = chain::read(self.rpc.primary(), address, Erc20::symbolCall {}, at).await?;
        let decimals = chain::read(self.rpc.primary(), address, Erc20::decimalsCall {}, at).await?;
        let (Some(symbol), Some(decimals)) = (symbol, decimals) else {
            return Ok(None);
        };
        let token = Token { symbol, decimals };
        self.tokens.insert(address, token.clone());
        Ok(Some(token))
    }

    async fn usdc_token(&mut self, at: BlockId) -> Result<Token, Failure> {
        self.token(self.network.usdc(), at)
            .await?
            .ok_or_else(|| Failure::new(Code::Network, "The network gave a wrong answer.", "usdc"))
    }

    async fn symbol(&mut self, token: Address) -> Result<String, Failure> {
        self.token(token, BlockId::latest())
            .await?
            .map(|token| token.symbol)
            .ok_or_else(|| Failure::invalid_request("That token is not valid.", "token"))
    }

    /// Refuses a move the balances cannot cover (including any shielded broadcaster fee).
    async fn check_funds(
        &mut self,
        chosen: &Move,
        owner: Address,
        fee_output: Option<&FeeOutput>,
    ) -> Result<(), Failure> {
        match chosen {
            Move::Deposit {
                token: None,
                amount,
            } => {
                let eth = chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await?;
                if eth < U256::from(*amount) {
                    return Err(short("Not enough ETH in the public wallet."));
                }
            }
            Move::Deposit {
                token: Some(token),
                amount,
            } => {
                let symbol = self.symbol(*token).await?;
                let held = chain::read_required(
                    self.rpc.primary(),
                    *token,
                    Erc20::balanceOfCall { owner },
                    BlockId::latest(),
                )
                .await?;
                if held < U256::from(*amount) {
                    return Err(short(format!("Not enough {symbol} in the public wallet.")));
                }
            }
            Move::Spend { token, amount, .. } => {
                let symbol = self.symbol(*token).await?;
                let (available, pending) = self
                    .private_balances()
                    .await
                    .remove(token)
                    .unwrap_or_default();
                let fee = fee_output.map_or(0u128, |f| f.amount);
                let needed = U256::from(*amount) + U256::from(fee);
                if available < needed {
                    return Err(short(if available + pending >= needed {
                        format!("Part of your private {symbol} is not spendable yet.")
                    } else {
                        format!("Not enough {symbol} in the private wallet.")
                    }));
                }
            }
        }
        Ok(())
    }

    /// Refuses a self-broadcast move whose network fee the public ETH cannot cover.
    async fn check_network_fee(
        &self,
        chosen: &Move,
        owner: Address,
        network_fee: U256,
    ) -> Result<(), Failure> {
        let eth = chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await?;
        match chosen {
            Move::Deposit {
                token: None,
                amount,
            } if eth < U256::from(*amount) + network_fee => {
                Err(short("Leave some ETH for the network fee."))
            }
            _ if eth < network_fee => Err(short(
                "Not enough ETH in the public wallet to pay the network fee.",
            )),
            _ => Ok(()),
        }
    }

    /// Reads the RAILGUN pool's current shield/unshield fee (across quorum RPCs when active).
    async fn protocol_fee(&self, chosen: &Move) -> Result<u128, Failure> {
        let pool = self.network.config().railgun_smart_wallet;
        let at = if self.rpc.quorum_active() {
            BlockId::number(self.rpc.block_number().await?)
        } else {
            BlockId::latest()
        };
        let basis_points = match chosen {
            Move::Deposit { .. } => {
                self.rpc
                    .read_required(pool, RailgunPool::shieldFeeCall {}, at)
                    .await?
            }
            Move::Spend {
                to: Destination::Public(_),
                ..
            } => {
                self.rpc
                    .read_required(pool, RailgunPool::unshieldFeeCall {}, at)
                    .await?
            }
            Move::Spend {
                to: Destination::Private(_),
                ..
            } => return Ok(0),
        };
        Ok(action::protocol_fee(
            chosen.amount(),
            U256::from(basis_points),
        ))
    }

    async fn deposit_transactions(
        &self,
        token: Option<Address>,
        amount: u128,
        owner: Address,
    ) -> Result<Vec<TransactionRequest>, Failure> {
        let recipient = self.keys.railgun.address();
        let (mut transactions, shield) = match token {
            None => (
                Vec::new(),
                self.railgun.shield().shield_native(recipient, amount),
            ),
            Some(token) => {
                let pool = self.network.config().railgun_smart_wallet;
                let allowance = chain::read_required(
                    self.rpc.primary(),
                    token,
                    Erc20::allowanceCall {
                        owner,
                        spender: pool,
                    },
                    BlockId::latest(),
                )
                .await?;
                let approval =
                    (allowance < U256::from(amount)).then(|| chain::approve(token, pool, amount));
                let shield = self
                    .railgun
                    .shield()
                    .shield(recipient, AssetId::Erc20(token), amount);
                (approval.into_iter().collect(), shield)
            }
        };
        transactions.extend(
            shield
                .build(&mut rand::rng())
                .map_err(|_| Failure::internal("shield"))?,
        );
        Ok(transactions
            .into_iter()
            .map(|transaction| transaction.from(owner))
            .collect())
    }

    async fn spends(
        &mut self,
        token: Address,
        amount: u128,
        to: &Destination,
        fee: Option<&FeeOutput>,
        adapt: Option<(Address, [u8; 32])>,
    ) -> Result<Vec<Spend>, Failure> {
        self.railgun
            .spends(
                self.keys.railgun.clone(),
                token,
                amount,
                to,
                fee,
                adapt,
                &mut rand::rng(),
            )
            .await
    }

    /// Simulates every transaction against the latest block, then broadcasts and confirms.
    async fn submit(
        &self,
        signer: &PrivateKeySigner,
        transactions: Vec<TransactionRequest>,
        report: &Report,
    ) -> Result<Vec<B256>, Failure> {
        chain::simulate(self.rpc.primary(), transactions.clone()).await?;
        report(Progress::Step {
            step: Step::Sending,
        });
        let pending = chain::broadcast(
            self.rpc.primary(),
            signer,
            self.network.chain_id(),
            transactions,
        )
        .await?;
        report(Progress::Step {
            step: Step::Confirming,
        });
        chain::confirm(pending).await
    }
}

fn extract_nullifiers(ops: &[ProvedOperation]) -> (u32, Vec<String>) {
    let mut tree = 0u32;
    let mut nfs = Vec::new();
    for op in ops {
        tree = op.transaction.boundParams.treeNumber as u32;
        for nf in &op.transaction.nullifiers {
            nfs.push(format!("{nf:#x}"));
        }
    }
    (tree, nfs)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn beating<T>(work: impl Future<Output = T>, report: &Report, line: Progress) -> T {
    let report = Arc::clone(report);
    let heartbeat = tokio::spawn(async move {
        let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
        beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            beat.tick().await;
            report(line.clone());
        }
    });
    let output = work.await;
    heartbeat.abort();
    let _ = heartbeat.await;
    output
}

fn quiet() -> Report {
    Arc::new(|_| {})
}

fn private_row(token: Address, details: Token, available: U256, pending: U256) -> PrivateBalance {
    PrivateBalance {
        token: token.to_checksum(None),
        symbol: details.symbol,
        decimals: details.decimals,
        available: available.to_string(),
        pending: pending.to_string(),
    }
}

fn ceiling(gas: &[GasFigures]) -> U256 {
    gas.iter().fold(U256::ZERO, |sum, figures| {
        sum + U256::from(figures.limit) * U256::from(figures.max_fee)
    })
}

fn gas_figures(gas: &Gas) -> Result<GasFigures, Failure> {
    let unreadable = || Failure::invalid_request("The quote could not be read.", "quote gas");
    let figures = GasFigures {
        limit: digits(&gas.gas_limit).ok_or_else(unreadable)?,
        max_fee: digits(&gas.max_fee_per_gas).ok_or_else(unreadable)?,
        priority_fee: digits(&gas.max_priority_fee_per_gas).ok_or_else(unreadable)?,
    };
    if figures.limit == 0 || figures.priority_fee > figures.max_fee {
        return Err(unreadable());
    }
    Ok(figures)
}

fn quoted_terms(quote: &Quote) -> Result<(u128, u128), Failure> {
    let unreadable = || Failure::invalid_request("The quote could not be read.", "quote terms");
    Ok((
        digits(&quote.protocol_fee).ok_or_else(unreadable)?,
        digits(&quote.arrives).ok_or_else(unreadable)?,
    ))
}

fn short(message: impl Into<String>) -> Failure {
    Failure::new(Code::InsufficientFunds, message, "funds")
}

fn out_of_date() -> Failure {
    Failure::new(
        Code::Rejected,
        "This quote is out of date. Get a new quote.",
        "quote",
    )
}
