//! Build and re-check a spend with Tacit's native wallet. A reviewed draft carries
//! no proof. The signed-in owner must approve it before the driver calls `prove`.
//! The driver holds the wallet lock across loading, committing and exporting.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tacit_block_v2::{MAX_FORCED_LEN, deposit_nullifier, forced_parts};
use tacit_wallet_v2::keys::{ADDRESS_LEN, ADDRESS_PREFIX};
use tacit_wallet_v2::{Address, DepositCall, Draft, Terms, asset_word};
use zeroize::Zeroizing;

use crate::replay::WalletState;
use crate::{LANDER, address};

const ASSETS: [&str; 4] = ["ETH", "TAC", "DAI", "wstETH"];
const ROOM_BPS: u16 = 25;
const UNIT: u64 = 100_000_000;

// An omitted field is optional. An explicit null is not an address.
fn supplied<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpendRequest {
    pub action: String,
    pub asset: String,
    pub amount: String,
    #[serde(
        default,
        deserialize_with = "supplied",
        skip_serializing_if = "Option::is_none"
    )]
    pub recipient: Option<String>,
    #[serde(
        default,
        deserialize_with = "supplied",
        skip_serializing_if = "Option::is_none"
    )]
    pub refund: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpendReview {
    pub chain_id: u64,
    pub lander: String,
    pub state: String,
    pub height: u64,
    pub timestamp: u64,
    pub ethereum_block: u64,
    pub block_hash: String,
    pub wallet: String,
    pub action: String,
    pub asset: String,
    pub amount: String,
    pub amount_units: String,
    pub shares: String,
    pub fee_shares: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refund: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payout_units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deposit_units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_bps: Option<u16>,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deposit_nonce: Option<u64>,
    pub statement_sha256: String,
}

fn decimal(units: &str) -> String {
    let Ok(n) = units.parse::<u64>() else {
        return "Invalid".into();
    };
    format!("{}.{:08}", n / UNIT, n % UNIT)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

impl SpendReview {
    pub fn confirmation(&self) -> String {
        let asset = &self.asset;
        let shares = decimal(&self.shares);
        let summary = match self.action.as_str() {
            "deposit" => format!(
                "Deposit {} {asset} for {shares} shares with 0.25% rate headroom.\nRefund to {}",
                self.amount,
                self.refund.as_deref().unwrap_or("Missing address"),
            ),
            "send" => format!(
                "Send {shares} {asset} shares.\nRecipient {}",
                self.recipient_fingerprint
                    .as_deref()
                    .unwrap_or("Missing fingerprint"),
            ),
            "withdraw" => format!(
                "Withdraw {shares} {asset} shares for {} {asset} after the exit fee.\nPay to {}",
                decimal(self.payout_units.as_deref().unwrap_or_default()),
                self.recipient.as_deref().unwrap_or("Missing address"),
            ),
            _ => return "Unsupported transaction.".into(),
        };
        format!(
            "{summary}\nSpend fee {} {asset} shares\nWallet {}\n\
             Ethereum chain {} · Starfish block {}\nContract {}\n\
             Keep the proof private. It authorizes a spend. Nothing is submitted.",
            decimal(&self.fee_shares),
            self.wallet,
            self.chain_id,
            self.height,
            self.lander,
        )
    }
}

// This journal is private. Never send it with a review or serialize it into
// the proof. The native driver seals it separately from the exported result.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservations {
    wallets: BTreeMap<String, History>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    next_nonce: u64,
    bodies: BTreeSet<[u8; 32]>,
    nullifiers: BTreeSet<[u8; 32]>,
    checkpoint: Option<Checkpoint>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    height: u64,
    state: String,
    block: u64,
    hash: String,
    timestamp: u64,
}

fn fresh(timestamp: u64) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    ensure!(
        now.checked_sub(timestamp).is_some_and(|age| age <= 3600),
        "Refresh Starfish history. Use a finalized Ethereum block from the last hour."
    );
    Ok(())
}

fn units(text: &str) -> Result<u64> {
    let (whole, fraction) = match text.split_once('.') {
        Some((w, f)) if !f.is_empty() && f.len() <= 8 => (w, f),
        Some(_) => bail!("Use one to eight digits after the decimal point."),
        None => (text, ""),
    };
    ensure!(
        (1..=12).contains(&whole.len())
            && (whole == "0" || !whole.starts_with('0'))
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit()),
        "Use a plain decimal amount."
    );
    let scaled = format!("{whole}{fraction:0<8}");
    let value = scaled
        .parse::<u64>()
        .context("Amount exceeds the Starfish limit.")?;
    ensure!(value != 0, "Enter a positive amount.");
    Ok(value)
}

fn check_wallet(state: &WalletState, history: &History) -> Result<()> {
    state.checkpoint()?;
    let snap = &state.snapshot;
    fresh(snap.timestamp)?;
    ensure!(
        !snap.frozen,
        "The pool is frozen. Review emergency recovery."
    );
    if let Some(last) = &history.checkpoint {
        let same_block = snap.ethereum_block == last.block
            && snap.block_hash == last.hash
            && snap.timestamp == last.timestamp
            && snap.height == last.height
            && snap.state == last.state;
        let later_block = snap.ethereum_block > last.block
            && snap.timestamp > last.timestamp
            && (snap.height > last.height
                || (snap.height == last.height && snap.state == last.state));
        ensure!(
            same_block || later_block,
            "History predates or conflicts with a previously prepared spend."
        );
    }
    Ok(())
}

fn deposit_draft(
    state: &WalletState,
    history: &History,
    terms: &Terms,
    amount: u64,
    shares: u64,
    refund: &str,
) -> Result<(Draft, u64)> {
    let cap = state
        .snapshot
        .caps
        .as_ref()
        .and_then(|caps| caps.get(terms.asset as usize - 1))
        .and_then(|cap| cap.parse::<u64>().ok())
        .context("Missing or invalid deposit cap.")?;
    ensure!(
        !state.snapshot.retired
            && terms
                .pool
                .pool
                .checked_add(amount)
                .is_some_and(|p| p <= cap)
            && terms.pool.shares.checked_add(shares).is_some(),
        "Deposit cap exceeded or the deployment has retired."
    );
    let refund = address(refund)?;
    let mut nonce = history.next_nonce.max(state.wallet.counters().0);
    loop {
        let next = nonce.checked_add(1).context("Deposit nonce exhausted.")?;
        let draft = state
            .wallet
            .deposit(terms, shares, amount, 0, nonce, refund)
            .map_err(anyhow::Error::msg)?;
        // A restored wallet may have landed deposits beyond its saved counter.
        // Like Wallet::take_nonce, skip their bodies without mutating a preview.
        let body = draft.spend.body;
        if !state.nfs.by_value.contains_key(&deposit_nullifier(&body))
            && !history.bodies.contains(&body)
        {
            let call = draft.deposit.context("Missing deposit terms.")?;
            ensure!(
                call.asset == asset_word(terms.asset)
                    && call.shares == shares
                    && call.amount == amount
                    && call.body == body
                    && call.refund == refund,
                "Deposit terms changed."
            );
            return Ok((draft, nonce));
        }
        nonce = next;
    }
}

struct Plan {
    review: SpendReview,
    draft: Draft,
}

fn plan(state: &WalletState, request: &SpendRequest, history: &History) -> Result<Plan> {
    check_wallet(state, history)?;
    let index = ASSETS
        .iter()
        .position(|&asset| asset == request.asset)
        .context("Choose ETH, TAC, DAI or wstETH.")?;
    let id = u32::try_from(index + 1)?;
    let terms = Terms::of(&state.state, id).context("Missing pool terms.")?;
    let amount = units(&request.amount)?;
    let wallet = &state.wallet;
    let deposit = request.action == "deposit";
    let (shares, fee) = if deposit {
        (terms.bought(amount, u64::from(ROOM_BPS)), 0)
    } else {
        let fee = terms.least_fee();
        let total = amount
            .checked_add(fee)
            .context("Amount and fee overflow.")?;
        ensure!(
            u128::from(total) <= wallet.balance(id),
            "Insufficient shares including the spend fee."
        );
        ensure!(
            u128::from(fee) * 20 <= u128::from(amount),
            "Minimum fee exceeds 5% of requested shares."
        );
        (amount, fee)
    };
    ensure!(shares > 0, "The deposit would buy no shares.");
    let mut fingerprint = None;
    let mut nonce = None;
    let mut payout = None;
    let draft = match (
        request.action.as_str(),
        request.recipient.as_deref(),
        request.refund.as_deref(),
    ) {
        ("deposit", None, Some(refund)) => {
            let (draft, n) = deposit_draft(state, history, &terms, amount, shares, refund)?;
            nonce = Some(n);
            draft
        }
        ("send", Some(text), None) => {
            ensure!(
                text.len() == ADDRESS_PREFIX.len() + 2 * ADDRESS_LEN
                    && text.starts_with("tacit2:02"),
                "Use the full Starfish Beta address."
            );
            let to = Address::decode_for(text, &wallet.chain).map_err(anyhow::Error::msg)?;
            ensure!(text == to.encode(), "Use the canonical Starfish address.");
            fingerprint = Some(to.encode_short());
            wallet
                .send(&terms, &to, shares, fee)
                .map_err(anyhow::Error::msg)?
        }
        ("withdraw", Some(text), None) => {
            let paid = terms.paid_out(shares);
            ensure!(paid > 0, "Withdrawal would pay zero.");
            payout = Some(paid.to_string());
            let draft = wallet
                .exit(&terms, address(text)?, shares, fee)
                .map_err(anyhow::Error::msg)?;
            ensure!(draft.data.amounts[1] == paid, "Withdrawal terms changed.");
            draft
        }
        _ => bail!("Check the action, recipient and refund fields."),
    };
    let keys = draft.spend.spent_keys();
    ensure!(
        !keys.is_empty()
            && !history.bodies.contains(&draft.spend.body)
            && keys.iter().all(|key| {
                !history.nullifiers.contains(key) && !state.nfs.by_value.contains_key(key)
            }),
        "Already spent or reserved. Reconcile outstanding activity before trying again."
    );
    let snap = &state.snapshot;
    let review = SpendReview {
        chain_id: snap.chain_id,
        lander: snap.lander.clone(),
        state: snap.state.clone(),
        height: snap.height,
        timestamp: snap.timestamp,
        ethereum_block: snap.ethereum_block,
        block_hash: snap.block_hash.clone(),
        wallet: wallet.address().encode_short(),
        action: request.action.clone(),
        asset: request.asset.clone(),
        amount: request.amount.clone(),
        amount_units: amount.to_string(),
        shares: shares.to_string(),
        fee_shares: fee.to_string(),
        recipient: request.recipient.clone(),
        recipient_fingerprint: fingerprint,
        refund: request.refund.clone(),
        payout_units: payout,
        deposit_units: deposit.then(|| amount.to_string()),
        room_bps: deposit.then_some(ROOM_BPS),
        body: format!("0x{}", hex::encode(draft.spend.body)),
        deposit_nonce: nonce,
        statement_sha256: hex::encode(Sha256::digest(draft.spend.publics().concat())),
    };
    Ok(Plan { review, draft })
}

fn prepare(state: &WalletState, request: &SpendRequest, reserved: &Reservations) -> Result<Plan> {
    let fingerprint = state.wallet.address().encode_short();
    let empty = History::default();
    plan(
        state,
        request,
        reserved.wallets.get(&fingerprint).unwrap_or(&empty),
    )
}

pub fn review(
    state: &WalletState,
    request: &SpendRequest,
    reserved: &Reservations,
) -> Result<SpendReview> {
    Ok(prepare(state, request, reserved)?.review)
}

fn reserve(
    plan: &Plan,
    reserved: &mut Reservations,
    persist: impl FnOnce(&Reservations) -> Result<()>,
) -> Result<()> {
    let mut updated = reserved.clone();
    let r = &plan.review;
    let history = updated.wallets.entry(r.wallet.clone()).or_default();
    if let Some(n) = r.deposit_nonce {
        ensure!(n >= history.next_nonce, "Deposit nonce was already used.");
        history.next_nonce = n.checked_add(1).context("Deposit nonce exhausted.")?;
    }
    ensure!(
        history.bodies.insert(plan.draft.spend.body),
        "Duplicate spend body."
    );
    for key in plan.draft.spend.spent_keys() {
        ensure!(history.nullifiers.insert(key), "Duplicate spend input.");
    }
    history.checkpoint = Some(Checkpoint {
        height: r.height,
        state: r.state.clone(),
        block: r.ethereum_block,
        hash: r.block_hash.clone(),
        timestamp: r.timestamp,
    });
    persist(&updated)?;
    *reserved = updated;
    Ok(())
}

fn deposit_transaction(call: DepositCall) -> Value {
    let value = if call.asset == asset_word(1) {
        u128::from(call.amount) * 10_000_000_000
    } else {
        0
    };
    let data = format!(
        "0xc86a63b1{}{:064x}{:064x}{}{:0>64}",
        hex::encode(call.asset),
        call.shares,
        call.amount,
        hex::encode(call.body),
        hex::encode(call.refund),
    );
    json!({"chainId": 1, "to": LANDER, "value": value.to_string(), "data": data})
}

/// Rebuild from the current checkpoint and durable reservations. After commit,
/// even a crash or failed proof leaves the nonce and input notes reserved.
/// Never auto-retry a different spend or release an uncommitted proof.
pub fn prove(
    state: &WalletState,
    request: &SpendRequest,
    approved: &SpendReview,
    reserved: &mut Reservations,
    persist: impl FnOnce(&Reservations) -> Result<()>,
) -> Result<Value> {
    prove_while_active(state, request, approved, reserved, persist, || Ok(()))
}

pub fn prove_while_active(
    state: &WalletState,
    request: &SpendRequest,
    approved: &SpendReview,
    reserved: &mut Reservations,
    persist: impl FnOnce(&Reservations) -> Result<()>,
    active: impl Fn() -> Result<()>,
) -> Result<Value> {
    let plan = prepare(state, request, reserved)?;
    ensure!(plan.review == *approved, "Spend changed. Review it again.");
    fresh(plan.review.timestamp)?;
    reserve(&plan, reserved, persist)?;
    let draft = &plan.draft;
    // Only proof blinding changes between attempts. A fresh deposit nonce
    // would change the approved body and must go back through review.
    for _ in 0..3 {
        active()?;
        let built = draft.prove().map_err(anyhow::Error::msg)?;
        let payload = Zeroizing::new(built.payload);
        let proof = Zeroizing::new(built.spend.proof);
        if payload.len() > MAX_FORCED_LEN {
            continue;
        }
        let forced = forced_parts(&payload).context("Malformed Starfish proof payload.")?;
        ensure!(
            forced.matches(&draft.spend)
                && forced.publics == draft.spend.publics()
                && forced.data == draft.data
                && !proof.is_empty()
                && payload[forced.proof.0..forced.proof.1] == proof[..]
                && built.deposit == draft.deposit,
            "Proof does not match the approved spend."
        );
        fresh(plan.review.timestamp)?;
        let mut output = json!({
            "review": plan.review,
            "body": plan.review.body,
            "payload": format!("0x{}", hex::encode(payload.as_slice())),
        });
        if let Some(call) = built.deposit {
            output["deposit"] = deposit_transaction(call);
        }
        return Ok(output);
    }
    bail!("Proof exceeded the Starfish queue size limit. The spend remains reserved.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::fixture;

    fn current(notes: &[(u32, u64)]) -> WalletState {
        let mut state = fixture(notes);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        state.snapshot.timestamp = now.as_secs();
        state
    }

    fn payout() -> String {
        format!("0x{}", "07".repeat(20))
    }

    fn deposit() -> SpendRequest {
        SpendRequest {
            action: "deposit".into(),
            asset: "ETH".into(),
            amount: "1".into(),
            recipient: None,
            refund: Some(payout()),
        }
    }

    #[test]
    fn strict_amounts_and_request_schema() {
        assert_eq!(units("0.00000001").unwrap(), 1);
        assert_eq!(units("1.2").unwrap(), 120_000_000);
        assert_eq!(units("184467440737.09551615").unwrap(), u64::MAX);
        for bad in [
            "0",
            "00.5",
            "1.",
            ".1",
            "+2",
            "-1",
            " 1",
            "1e9",
            "1.000000001",
            "184467440737.09551616",
        ] {
            assert!(units(bad).is_err());
        }
        for (field, value) in [
            ("amount", json!(1)),
            ("recipient", Value::Null),
            ("fee", json!("0")),
        ] {
            let mut input = json!(deposit());
            input[field] = value;
            assert!(serde_json::from_value::<SpendRequest>(input).is_err());
        }
    }

    #[test]
    fn refuses_stale_or_unsafe_deposits() {
        let mut state = current(&[]);
        let mut request = deposit();
        let reserved = Reservations::default();
        let refused = |s: &WalletState, r: &SpendRequest| review(s, r, &reserved).is_err();
        for invalid in [
            LANDER,
            crate::DAI,
            crate::BOXES,
            crate::WSTETH,
            state.snapshot.tac.as_str(),
            state.snapshot.switched_tac.as_str(),
        ] {
            request.refund = Some(invalid.into());
            assert!(refused(&state, &request));
        }
        let request = deposit();
        let now = state.snapshot.timestamp;
        state.snapshot.timestamp = now - 3601;
        assert!(refused(&state, &request));
        state.snapshot.timestamp = now + 600;
        assert!(refused(&state, &request));
        state.snapshot.timestamp = now;
        state.snapshot.frozen = true;
        assert!(refused(&state, &request));
        state.snapshot.frozen = false;
        state.snapshot.retired = true;
        assert!(refused(&state, &request));
        state.snapshot.retired = false;
        state.snapshot.caps = None;
        assert!(refused(&state, &request));
        state.snapshot.caps = Some(vec!["99999999".into(); 4]);
        assert!(refused(&state, &request));
    }

    #[test]
    fn approval_binds_the_refund_even_when_the_body_is_unchanged() {
        let mut state = current(&[]);
        let mut reserved = Reservations::default();
        let original = deposit();
        let approved = review(&state, &original, &reserved).unwrap();
        let mut changed = original.clone();
        changed.refund = Some(format!("0x{}", "08".repeat(20)));
        let revised = review(&state, &changed, &reserved).unwrap();
        assert_eq!(approved.body, revised.body);
        let never = |_: &Reservations| -> Result<()> { panic!("Unapproved spend was persisted") };
        assert!(prove(&state, &changed, &approved, &mut reserved, never).is_err());
        state.snapshot.ethereum_block += 1;
        assert!(prove(&state, &original, &approved, &mut reserved, never).is_err());
        state.snapshot.ethereum_block -= 1;
        let result = prove(&state, &original, &approved, &mut reserved, |_| {
            bail!("No durable storage")
        });
        assert_eq!(result.unwrap_err().to_string(), "No durable storage");
        assert!(reserved.wallets.is_empty());
    }

    #[test]
    fn both_send_inputs_stay_reserved_against_conflicting_withdrawals() {
        let state = current(&[(1, 12_000_000), (1, 11_000_000)]);
        let mut reserved = Reservations::default();
        let (to, fingerprint) = crate::receive(&[8; 32]).unwrap();
        let request = SpendRequest {
            action: "send".into(),
            asset: "ETH".into(),
            amount: "0.2".into(),
            recipient: Some(to),
            refund: None,
        };
        let send = review(&state, &request, &reserved).unwrap();
        assert_eq!(send.fee_shares, "1000");
        assert_eq!(send.shares, "20000000");
        assert!(send.confirmation().contains(&fingerprint));
        let mut exit = SpendRequest {
            action: "withdraw".into(),
            asset: "ETH".into(),
            amount: "0.1".into(),
            recipient: Some(payout()),
            refund: None,
        };
        let withdrawal = review(&state, &exit, &reserved).unwrap();
        assert_eq!(withdrawal.payout_units.as_deref(), Some("9990000"));
        assert!(withdrawal.confirmation().contains(&payout()));
        let mut bad = request.clone();
        bad.recipient = Some(fingerprint);
        assert!(review(&state, &bad, &reserved).is_err());
        bad = request.clone();
        bad.amount = "0.00001".into();
        assert!(review(&state, &bad, &reserved).is_err());
        let sent = prove(&state, &request, &send, &mut reserved, |_| Ok(())).unwrap();
        assert_eq!(sent["body"], send.body);
        assert!(sent.get("deposit").is_none());
        assert_eq!(reserved.wallets[&send.wallet].nullifiers.len(), 2);
        assert!(review(&state, &request, &reserved).is_err());
        assert!(review(&state, &exit, &reserved).is_err());
        exit.amount = "0.115".into();
        assert!(review(&state, &exit, &reserved).is_err());
    }

    #[test]
    fn withdrawal_proof_pays_the_approved_net_amount() {
        let state = current(&[(1, 18_000_000)]);
        let mut reserved = Reservations::default();
        let request = SpendRequest {
            action: "withdraw".into(),
            asset: "ETH".into(),
            amount: "0.15".into(),
            recipient: Some(payout()),
            refund: None,
        };
        let quote = review(&state, &request, &reserved).unwrap();
        let result = prove(&state, &request, &quote, &mut reserved, |_| Ok(())).unwrap();
        let payload = hex::decode(&result["payload"].as_str().unwrap()[2..]).unwrap();
        let forced = forced_parts(&payload).unwrap();
        assert_eq!(forced.data.dest, tacit_block_v2::Dest::Address([7; 20]));
        assert_eq!(forced.data.amounts, [0, 14_985_000]);
        assert!(result.get("deposit").is_none());
    }

    #[test]
    fn native_proof_matches_the_quote_and_reload_advances_the_wallet_nonce() {
        let mut state = current(&[]);
        let mut reserved = Reservations::default();
        let request = deposit();
        let quote = review(&state, &request, &reserved).unwrap();
        assert_eq!(quote.deposit_nonce, Some(0));
        assert_eq!(quote.shares, "99750000");
        assert_eq!(quote.deposit_units.as_deref(), Some("100000000"));
        assert!(quote.confirmation().contains(&quote.wallet));
        let mut saved = Vec::new();
        let result = prove(&state, &request, &quote, &mut reserved, |journal| {
            saved = serde_json::to_vec(journal)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(result["review"], json!(quote));
        assert_eq!(result["body"], quote.body);
        assert_eq!(result["deposit"]["value"], "1000000000000000000");
        assert_eq!(
            result["deposit"]["data"],
            format!(
                "0xc86a63b1{:064x}{:064x}{:064x}{}{:0>64}",
                1,
                99_750_000,
                UNIT,
                &quote.body[2..],
                &payout()[2..],
            )
        );
        let payload = hex::decode(&result["payload"].as_str().unwrap()[2..]).unwrap();
        let forced = forced_parts(&payload).unwrap();
        assert!(payload.len() <= MAX_FORCED_LEN);
        assert!(forced.proof.0 < forced.proof.1);
        let (shares, units, body) = forced.deposit.unwrap();
        assert_eq!((shares, units), (99_750_000, UNIT));
        let reloaded: Reservations = serde_json::from_slice(&saved).unwrap();
        let history = &reloaded.wallets[&quote.wallet];
        assert!(history.bodies.contains(&body));
        assert!(history.nullifiers.contains(&deposit_nullifier(&body)));
        let next = review(&state, &request, &reloaded).unwrap();
        assert_eq!(next.deposit_nonce, Some(1));
        assert_ne!(next.body, quote.body);
        let other = crate::wallet(&[8; 32], [1; 20], [2; 20]).unwrap();
        let other = WalletState::scan(other, state.snapshot.clone()).unwrap();
        let first = review(&other, &request, &reloaded).unwrap();
        assert_eq!(first.deposit_nonce, Some(0));
        assert_ne!(first.wallet, quote.wallet);
        state.snapshot.ethereum_block -= 1;
        assert!(review(&state, &request, &reloaded).is_err());
    }
}
