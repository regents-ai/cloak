//! One process, one wallet: the contract's requests, handled one at a time.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, U256},
    providers::DynProvider,
    rpc::types::TransactionRequest,
    signers::local::PrivateKeySigner,
};
use kohaku_railgun::{caip::AssetId, poi::PoiStatus, transact::Spend, wallet::VERIFICATION_BYPASS};
use serde::de::DeserializeOwned;
use tokio::time::MissedTickBehavior;

use crate::{
    action::{self, Destination, Move, digits},
    chain::{self, Erc20, RailgunPool},
    keys::{self, Keys},
    network::{Network, Railgun},
    protocol::{
        Action, Code, Failure, Gas, Header, NewPhrase, Op, OpenRequest, Opened, PrivateBalance,
        Progress, PublicBalance, Quote, QuoteRequest, Reply, Secret, SendRequest, Sent, Snapshot,
        Step,
    },
    state::{self, Saved, StateFile, Token},
};

/// While one sync step runs, its progress line is repeated this often.
const HEARTBEAT: Duration = Duration::from_secs(2);

/// Writes one progress line. It is called from the heartbeat's own task as well.
pub type Report = Arc<dyn Fn(Progress) + Send + Sync>;
/// Sync runs in steps of blocks so it can report progress. Each step costs Kohaku a check of
/// every tree root against the contract, so steps are sized to take about `STEP_TIME`: the
/// next step is scaled by how long the last one took, to between half and four times its size.
const FIRST_STEP: u64 = 10_000;
const SHORTEST_STEP: u64 = 100;
const STEP_TIME: Duration = Duration::from_secs(8);
/// What the test chain's faucet gives: 10 ETH and 1,000 USDC.
const FAUCET_ETH: u128 = 10_000_000_000_000_000_000;
const FAUCET_USDC: u128 = 1_000_000_000;

#[derive(Default)]
pub struct Session {
    wallet: Option<Wallet>,
}

impl Session {
    /// Answers one request line. `report` writes the progress lines.
    pub async fn handle(&mut self, line: &str, report: &Report) -> Result<Reply, Failure> {
        let Header { op } = read(line)?;
        match op {
            Op::Phrase => phrase(),
            Op::Open => self.open(read(line)?).await,
            Op::Sync => self.wallet()?.sync(report).await.map(Reply::Snapshot),
            Op::Quote => {
                let QuoteRequest { action } = read(line)?;
                self.wallet()?.quote(&action).await.map(Reply::Quote)
            }
            Op::Send => {
                let SendRequest { quote } = read(line)?;
                self.wallet()?.send(&quote, report).await.map(Reply::Sent)
            }
            Op::Faucet => self.wallet()?.faucet().await.map(Reply::Snapshot),
        }
    }

    async fn open(&mut self, request: OpenRequest) -> Result<Reply, Failure> {
        if self.wallet.is_some() {
            return Err(Failure::invalid_request(
                "The wallet is already open.",
                "open",
            ));
        }
        let (wallet, opened) = Wallet::open(request).await?;
        self.wallet = Some(wallet);
        Ok(Reply::Opened(opened))
    }

    fn wallet(&mut self) -> Result<&mut Wallet, Failure> {
        self.wallet
            .as_mut()
            .ok_or_else(|| Failure::invalid_request("Open a wallet first.", "not open"))
    }
}

fn read<T: DeserializeOwned>(line: &str) -> Result<T, Failure> {
    serde_json::from_str(line)
        .map_err(|_| Failure::invalid_request("The request could not be read.", "request"))
}

fn phrase() -> Result<Reply, Failure> {
    let mut phrase = keys::new_phrase().map_err(|_| Failure::internal("random"))?;
    Ok(Reply::Phrase(NewPhrase {
        phrase: std::mem::take(&mut *phrase),
    }))
}

struct Wallet {
    network: Network,
    provider: DynProvider,
    keys: Keys,
    state: StateFile,
    railgun: Railgun,
    tokens: BTreeMap<Address, Token>,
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
        } = request;
        let (network, rpc) = Network::from_request(network)?;
        let keys = match &secret {
            Secret::Phrase(phrase) => keys::from_phrase(phrase).map_err(|_| {
                Failure::new(
                    Code::InvalidSecret,
                    "That recovery phrase is not valid.",
                    "phrase",
                )
            })?,
            Secret::ViewingKey(key) => keys::from_viewing_key(key).map_err(|_| {
                Failure::new(
                    Code::InvalidSecret,
                    "That viewing key is not valid.",
                    "viewing key",
                )
            })?,
        };
        drop(secret);
        if !state_directory.is_absolute() {
            return Err(Failure::invalid_request(
                "The wallet folder must be a full path.",
                "state folder",
            ));
        }
        state::prepare_folder(&state_directory)?;
        let (name, instance_prefix) = network.state_file(&keys.wallet_id);
        if let Some(prefix) = instance_prefix {
            state::remove_other_instances(&state_directory, &prefix, &name)?;
        }
        let state = StateFile::new(state_directory.join(name), &keys.viewing);
        let (checkpoint, snapshot, tokens) = match state.load()? {
            Some(Saved {
                checkpoint,
                snapshot,
                tokens,
            }) => (Some(checkpoint), Some(snapshot), tokens),
            None => (None, None, BTreeMap::new()),
        };
        let provider = chain::provider(rpc);
        let railgun =
            Railgun::open(&network, provider.clone(), checkpoint, keys.railgun.clone()).await?;
        let opened = Opened {
            wallet_id: keys.wallet_id.clone(),
            private_address: keys.railgun.address().to_string(),
            public_address: keys
                .public
                .as_ref()
                .map(|signer| signer.address().to_checksum(None)),
            can_send: keys.public.is_some(),
            snapshot,
        };
        let wallet = Self {
            network,
            provider,
            keys,
            state,
            railgun,
            tokens,
            pending_quote: None,
        };
        Ok((wallet, opened))
    }

    async fn sync(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        chain::check_chain(&self.provider, self.network.chain_id()).await?;
        self.refresh(report).await
    }

    async fn quote(&mut self, action: &Action) -> Result<Quote, Failure> {
        let owner = self.sender()?.address();
        let chosen = Move::parse(action, self.network.chain_id())?;
        chain::check_chain(&self.provider, self.network.chain_id()).await?;
        self.check_funds(&chosen, owner).await?;
        let used = match &chosen {
            Move::Deposit { token, amount } => {
                let transactions = self.deposit_transactions(*token, *amount, owner).await?;
                chain::simulate(&self.provider, transactions).await?
            }
            Move::Spend { token, amount, to } => {
                let spends = self.spends(*token, *amount, to).await?;
                let dummy = self.railgun.prove_dummy(&spends, &mut rand::rng()).await?;
                let estimate = dummy.tx_data.from(VERIFICATION_BYPASS);
                vec![chain::estimate_gas(&self.provider, estimate).await?]
            }
        };
        let (max_fee, priority_fee) = chain::fees(&self.provider).await?;
        let gas: Vec<GasFigures> = used
            .into_iter()
            .map(|used| GasFigures {
                limit: used + used / 5,
                max_fee,
                priority_fee,
            })
            .collect();
        let network_fee = ceiling(&gas);
        self.check_network_fee(&chosen, owner, network_fee).await?;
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
        };
        self.pending_quote = Some(quote.clone());
        Ok(quote)
    }

    /// Recomputes everything from the quote's action and uses its gas figures as the exact
    /// limits of what it signs. Its protocol fee and amount arriving are read only to compare:
    /// when the pool's fee has changed since, the quote is out of date.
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
        chain::check_chain(&self.provider, self.network.chain_id()).await?;
        self.check_funds(&chosen, owner).await?;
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
        self.check_network_fee(&chosen, owner, ceiling(&gas))
            .await?;
        if self.pending_quote.as_ref() != Some(quote) {
            return Err(out_of_date());
        }
        // Consume the quote before proving/submitting so a duplicate or
        // replayed `send` for the same quote can never double-broadcast.
        self.pending_quote = None;
        let (transactions, operations) = match &chosen {
            Move::Deposit { token, amount } => {
                let transactions = self.deposit_transactions(*token, *amount, owner).await?;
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
                let spends = self.spends(*token, *amount, to).await?;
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
        })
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
        chain::check_chain(&self.provider, self.network.chain_id()).await?;
        chain::faucet(
            &self.provider,
            owner,
            U256::from(FAUCET_ETH),
            self.network.usdc(),
            U256::from(FAUCET_USDC),
        )
        .await?;
        self.refresh(&quiet()).await
    }

    fn sender(&self) -> Result<PrivateKeySigner, Failure> {
        self.keys.public.clone().ok_or_else(|| {
            Failure::new(
                Code::ViewOnly,
                "A view-only wallet cannot send.",
                "view-only",
            )
        })
    }

    /// Syncs to the chain's current block, catches up the innocence proofs and submits those
    /// that are due, then syncs the blocks that arrived meanwhile, so the balances are read at a
    /// block seconds old: an RPC node that keeps only recent state can answer for it. Then saves.
    async fn refresh(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        let target = self.catch_up(report).await?;
        let reached = Progress::Block {
            block: self.railgun.synced_block(),
            target,
        };
        beating(self.railgun.refresh_proofs(), report, reached).await?;
        self.catch_up(report).await?;
        let snapshot = self.snapshot().await?;
        self.state.save(&Saved {
            checkpoint: self.railgun.checkpoint(),
            snapshot: snapshot.clone(),
            tokens: self.tokens.clone(),
        })?;
        Ok(snapshot)
    }

    /// Syncs to the chain's current block, which it returns. Kohaku's sync has no progress
    /// callback, so it runs in bounded steps.
    async fn catch_up(&mut self, report: &Report) -> Result<u64, Failure> {
        let target = chain::block_number(&self.provider).await?;
        let start = self.network.config().deployment_block.saturating_sub(1);
        let mut step = FIRST_STEP;
        loop {
            let synced = self.railgun.synced_block().max(start);
            let line = Progress::Block {
                block: synced,
                target,
            };
            report(line);
            if synced >= target {
                return Ok(target);
            }
            let began = Instant::now();
            let to = synced.saturating_add(step).min(target);
            beating(self.railgun.sync_history_to(to), report, line).await?;
            if self.railgun.synced_block() <= synced {
                // The services have no newer block yet.
                return Ok(target);
            }
            let scale = (STEP_TIME.as_secs_f64() / began.elapsed().as_secs_f64()).clamp(0.5, 4.0);
            step = ((step as f64 * scale) as u64).max(SHORTEST_STEP);
        }
    }

    /// The balances as of the synced block.
    async fn snapshot(&mut self) -> Result<Snapshot, Failure> {
        let block = self.railgun.synced_block();
        let at = BlockId::number(block);
        let usdc = self.network.usdc();
        let usdc_token = self.usdc_token(at).await?;
        let mut held = self.private_balances().await;
        let (available, pending) = held.remove(&usdc).unwrap_or_default();
        let mut private = vec![private_row(usdc, usdc_token.clone(), available, pending)];
        let mut others = Vec::new();
        for (address, (available, pending)) in held {
            if available.is_zero() && pending.is_zero() {
                continue;
            }
            if let Some(token) = self.token(address, at).await? {
                others.push(private_row(address, token, available, pending));
            }
        }
        others.sort_by(|left, right| left.symbol.cmp(&right.symbol));
        private.append(&mut others);

        let public = match &self.keys.public {
            None => Vec::new(),
            Some(signer) => {
                let owner = signer.address();
                let eth = chain::eth_balance(&self.provider, owner, at).await?;
                let usdc_amount =
                    chain::read_required(&self.provider, usdc, Erc20::balanceOfCall { owner }, at)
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
                        symbol: usdc_token.symbol,
                        decimals: usdc_token.decimals,
                        amount: usdc_amount.to_string(),
                    },
                ]
            }
        };
        Ok(Snapshot {
            block,
            private,
            public,
        })
    }

    /// Unspent private ERC-20 balances: what can be spent now, and what waits for its
    /// innocence proof.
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

    /// Symbol and decimals, read from the token contract once and then kept. `None` when the
    /// contract does not answer as an ERC-20 token.
    async fn token(&mut self, address: Address, at: BlockId) -> Result<Option<Token>, Failure> {
        if let Some(token) = self.tokens.get(&address) {
            return Ok(Some(token.clone()));
        }
        let symbol = chain::read(&self.provider, address, Erc20::symbolCall {}, at).await?;
        let decimals = chain::read(&self.provider, address, Erc20::decimalsCall {}, at).await?;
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

    /// Refuses a move the balances cannot cover, saying what is short.
    async fn check_funds(&mut self, chosen: &Move, owner: Address) -> Result<(), Failure> {
        match chosen {
            Move::Deposit {
                token: None,
                amount,
            } => {
                let eth = chain::eth_balance(&self.provider, owner, BlockId::latest()).await?;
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
                    &self.provider,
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
                let amount = U256::from(*amount);
                if available < amount {
                    return Err(short(if available + pending >= amount {
                        format!("Part of your private {symbol} is not spendable yet.")
                    } else {
                        format!("Not enough {symbol} in the private wallet.")
                    }));
                }
            }
        }
        Ok(())
    }

    /// Refuses a move whose network fee the public ETH cannot cover at the gas ceiling.
    async fn check_network_fee(
        &self,
        chosen: &Move,
        owner: Address,
        network_fee: U256,
    ) -> Result<(), Failure> {
        let eth = chain::eth_balance(&self.provider, owner, BlockId::latest()).await?;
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

    /// The RAILGUN pool's current fee on this move: its shield fee on a deposit, its unshield
    /// fee on a withdraw. A private send pays none.
    async fn protocol_fee(&self, chosen: &Move) -> Result<u128, Failure> {
        let pool = self.network.config().railgun_smart_wallet;
        let at = BlockId::latest();
        let basis_points = match chosen {
            Move::Deposit { .. } => {
                chain::read_required(&self.provider, pool, RailgunPool::shieldFeeCall {}, at)
                    .await?
            }
            Move::Spend {
                to: Destination::Public(_),
                ..
            } => {
                chain::read_required(&self.provider, pool, RailgunPool::unshieldFeeCall {}, at)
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

    /// The approval, only when the allowance is too small, and the shield.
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
                    &self.provider,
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
    ) -> Result<Vec<Spend>, Failure> {
        self.railgun
            .spends(
                self.keys.railgun.clone(),
                token,
                amount,
                to,
                &mut rand::rng(),
            )
            .await
    }

    /// Simulates every transaction against the latest block, then broadcasts them and waits
    /// until each is mined. Returns the hashes.
    async fn submit(
        &self,
        signer: &PrivateKeySigner,
        transactions: Vec<TransactionRequest>,
        report: &Report,
    ) -> Result<Vec<B256>, Failure> {
        chain::simulate(&self.provider, transactions.clone()).await?;
        report(Progress::Step {
            step: Step::Sending,
        });
        let pending = chain::broadcast(
            &self.provider,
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

/// Runs `work`, repeating `line` every couple of seconds until it finishes. The repeats come
/// from a task of their own, so work that holds this thread for long does not stop them.
async fn beating<T>(work: impl Future<Output = T>, report: &Report, line: Progress) -> T {
    let report = Arc::clone(report);
    let heartbeat = tokio::spawn(async move {
        let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
        beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            beat.tick().await;
            report(line);
        }
    });
    let output = work.await;
    heartbeat.abort();
    // The abort lands at the task's next await, so a line it is writing is finished first and
    // nothing it writes can follow what comes after this.
    let _ = heartbeat.await;
    output
}

/// For a sync that reports no progress.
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

/// Σ gas limit × maximum fee per gas: the most the transactions can cost in wei.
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

/// The quote's protocol fee and amount arriving.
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
