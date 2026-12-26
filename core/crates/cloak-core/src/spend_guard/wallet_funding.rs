//! Local payment funding. Holds share the spend receipt's lock and lifetime.
//! The private position index never goes into the exported spend summary.
use super::*;
use crate::integration_kit::decode_hex_fixed;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Held {
    position: [u8; 32],
    units: u64,
}

pub struct FundingRequirement {
    held: Held,
    available: u64,
}

impl FundingRequirement {
    /// This release handles only the two six-decimal token rails. Compare exact
    /// contracts and addresses even when two different roots share an address.
    pub fn token(
        chain: u64,
        owner: &str,
        contract: &str,
        units: u64,
        available: u64,
    ) -> Result<Self, String> {
        let payer = decode_hex_fixed::<20>(owner, "payer")?;
        let token = decode_hex_fixed::<20>(contract, "asset")?;
        if units == 0 || payer == [0; 20] || token == [0; 20] {
            return Err("Review the payment account, token and amount.".into());
        }
        let position = Sha256::new()
            .chain_update(chain.to_be_bytes())
            .chain_update(payer)
            .chain_update(token)
            .chain_update([6])
            .finalize()
            .into();
        Ok(Self {
            held: Held { position, units },
            available,
        })
    }
}

impl SpendLedger {
    /// Call after checking the selected account and observing its on-chain
    /// positions. The same lock claims every fee and debit or none of them.
    pub fn reserve_funding(
        &mut self,
        id: Uuid,
        quote: &SpendQuote,
        policy: &SpendPolicy,
        observed: &[FundingRequirement],
    ) -> Result<(), String> {
        if observed.is_empty()
            || quote.funding_kind != SpendFundingKind::WalletPayment
            || quote.app_id.is_some()
            || quote.network.is_none()
            || quote.max_micro_usd == 0
        {
            return Err("Refresh the payment details before reserving funds.".into());
        }
        self.try_with_locked_disk(|s| {
            if s.corrupt_state.is_some()
                || s.last_persistence_error.is_some()
                || s.receipts.iter().any(|r| r.id == id)
            {
                return Err("Check the original payment in Wallets.".into());
            }
            let mut required = BTreeMap::<[u8; 32], (u64, u64)>::new();
            let too_low = "Available balance is too low after pending payments and fees.";
            for requirement in observed {
                let item = required
                    .entry(requirement.held.position)
                    .or_insert((0, requirement.available));
                item.0 = item.0.checked_add(requirement.held.units).ok_or(too_low)?;
                item.1 = item.1.min(requirement.available);
            }
            for r in &s.receipts {
                if !matches!(
                    r.status,
                    SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous
                ) || r.is_account_credit()
                {
                    continue;
                }
                if r.service == quote.service {
                    return Err("Check this app’s previous payment before starting another.".into());
                }
                if let Some(holds) = s.funding.get(&r.id) {
                    for hold in holds {
                        if let Some((total, _)) = required.get_mut(&hold.position) {
                            *total = total.checked_add(hold.units).ok_or(too_low)?;
                        }
                    }
                } else if r.network == quote.network && r.asset.eq_ignore_ascii_case(&quote.asset) {
                    return Err(
                        "An earlier payment has an unknown payer. Check its status first.".into(),
                    );
                }
            }
            if required
                .values()
                .any(|(total, available)| total > available)
            {
                return Err(too_low.into());
            }
            let holds = observed.iter().map(|item| item.held.clone()).collect();
            s.funding.insert(id, holds);
            match s.authorize_inner(
                quote,
                policy,
                AppLimits::default(),
                Utc::now(),
                None,
                Some(id),
            ) {
                SpendDecision::Approved { .. } => Ok(()),
                other => {
                    s.funding.remove(&id);
                    Err(match other {
                        SpendDecision::Rejected(r) => r.to_string(),
                        _ => "This payment has already been recorded.".into(),
                    })
                }
            }
        })
    }
}

impl SpendLedger {
    // Ambiguous reservations already count in the original day's and month's
    // totals. A retry must still fit today's policy, counting that debit once.
    pub(super) fn check_quote_policy(
        &self,
        quote: &SpendQuote,
        policy: &SpendPolicy,
        eval_now: DateTime<Utc>,
        held_at: Option<DateTime<Utc>>,
    ) -> Result<(), SpendRejection> {
        if policy.enabled {
            if quote.funding_kind == SpendFundingKind::WalletPayment {
                let net = quote.network.unwrap_or(PaymentNetworkId::Base);
                if quote.network.is_none() || !policy.allowed_networks.contains(&net) {
                    return Err(SpendRejection::NetworkNotAllowed(net));
                }
            }
            if !policy.allowed_providers.is_empty()
                && !policy
                    .allowed_providers
                    .contains(&quote.provider.to_lowercase())
            {
                return Err(SpendRejection::ProviderNotAllowed(quote.provider.clone()));
            }
            if !policy.allowed_recipients.is_empty() {
                let target = quote
                    .recipient
                    .as_deref()
                    .map(str::to_lowercase)
                    .unwrap_or_default();
                if target.is_empty() || !policy.allowed_recipients.contains(&target) {
                    return Err(SpendRejection::RecipientNotAllowed(
                        quote
                            .recipient
                            .clone()
                            .unwrap_or_else(|| "(missing)".into()),
                    ));
                }
            }
            let (ds, dr) = self.totals_today(eval_now);
            let ds = if held_at.is_some_and(|t| day_key(t) >= day_key(eval_now)) {
                ds.saturating_sub(quote.max_micro_usd)
            } else {
                ds
            };
            let daily = (
                policy.daily_limit_micro_usd,
                policy
                    .daily_limit_micro_usd
                    .saturating_sub(ds.saturating_add(dr)),
            );
            let monthly = policy.monthly_limit_micro_usd.map(|l| {
                let (ms, mr) = self.totals_this_month(eval_now);
                let ms = if held_at.is_some_and(|t| month_key(t) >= month_key(eval_now)) {
                    ms.saturating_sub(quote.max_micro_usd)
                } else {
                    ms
                };
                (l, l.saturating_sub(ms.saturating_add(mr)))
            });
            if let Some(rej) = check_budget_caps(
                quote.max_micro_usd,
                Some(policy.per_call_limit_micro_usd),
                Some(daily),
                monthly,
            ) {
                return Err(rej);
            }
        }

        Ok(())
    }

    pub fn recheck_funding(
        &self,
        id: Uuid,
        quote: &SpendQuote,
        policy: &SpendPolicy,
    ) -> Result<(), String> {
        let receipt = self
            .receipts
            .iter()
            .find(|r| {
                r.id == id
                    && r.status == SpendReceiptStatus::Ambiguous
                    && r.idempotency_key == quote.idempotency_key
                    && r.service == quote.service
                    && r.provider == quote.provider
                    && r.authorized_max_micro_usd == quote.max_micro_usd
                    && r.network == quote.network
                    && r.chain_id == quote.expected_chain_id
                    && r.recipient == quote.recipient
                    && r.asset == quote.asset
            })
            .filter(|_| !self.is_corrupted() && self.funding.contains_key(&id))
            .ok_or("Check the original payment in Wallets.")?;
        self.check_quote_policy(quote, policy, Utc::now(), Some(receipt.timestamp))
            .map_err(|err| err.to_string())
    }
}
