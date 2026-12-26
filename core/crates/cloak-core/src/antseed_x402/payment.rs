//! The UI asks for a review, never a signature. All network work is outside
//! the journal lock. A status read has no path to a signing key or replay.
use super::evidence::Evidence;
use super::*;
use crate::shared_wallet::public_snapshot;
use crate::spend_guard::{
    FundingRequirement, PaymentNetworkId, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote,
};
use crate::surplus::SurplusX402Terms;
use crate::x402_exact::{
    BASE_MAINNET_CHAIN_ID as BASE, BASE_MAINNET_USDC_CONTRACT as TOKEN,
    format_usdc_micro_decimal as amount, is_non_zero_evm_address,
};
use reqwest::Client;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

const CHANGED: &str = "Payment details changed. Review the top-up again.";

const WAIT: &str = "The original authorization cannot be resumed. Check status instead.";

fn client() -> Result<Client, String> {
    build_strict_loopback_client(Some(Duration::from_secs(3)), Duration::from_secs(45))
        .map_err(|_| "Could not connect to the local Antseed gateway.".into())
}

fn policy(buyer: &str, micro: u64) -> X402ExactPolicy<'_> {
    X402ExactPolicy {
        expected_amount_micro_usd: Some(micro),
        min_micro_usd: ANTSEED_X402_MIN_MICRO_USD,
        max_micro_usd: ANTSEED_X402_MAX_MICRO_USD,
        expected_pay_to: Some(buyer),
        require_eip3009: true,
        min_timeout_secs: 120,
        max_timeout_secs: 300,
        clock_skew_secs: 30,
    }
}

async fn challenge(key: &str, buyer: &str, micro: u64) -> Result<SurplusX402Terms, String> {
    let mut resp = client()?
        .post(ANTSEED_GATEWAY_TOPUP_URL)
        .bearer_auth(key.trim())
        .json(&json!({"amount_usd":amount(micro)}))
        .send()
        .await
        .map_err(|_| "Start Antseed Gateway and try again.")?;
    let status = resp.status().as_u16();
    let headers = collect_headers(&resp);
    let body = IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES)
        .await
        .map_err(|_| "Could not read the top-up quote.")?;
    if status != 402 {
        let (code, _) = extract_gateway_error(&body);
        return Err(humanize_topup_error(&code, "Review the gateway and request a new quote.").1);
    }
    let terms = validate_exact_base_usdc_challenge(&headers, &body, &policy(buyer, micro))?;
    if !is_non_zero_evm_address(&terms.pay_to)
        || !(120..=300).contains(&terms.max_timeout_seconds)
        || terms.resource_json.as_ref().and_then(|j| j["url"].as_str())
            != Some(ANTSEED_GATEWAY_TOPUP_URL)
    {
        return Err(CHANGED.into());
    }
    Ok(terms)
}

#[derive(PartialEq, Eq)]
struct Gateway {
    id: [u8; 32],
    buyer: String,
}
async fn identify(key: &str) -> Result<Gateway, String> {
    let mut resp = client()?
        .get(format!("{ANTSEED_GATEWAY_LOOPBACK_ROOT}/v1/key"))
        .bearer_auth(key.trim())
        .send()
        .await
        .map_err(|_| "Start Antseed Gateway to confirm the buyer.")?;
    if !resp.status().is_success() {
        return Err("Check the current gateway key.".into());
    }
    let body = IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES)
        .await
        .map_err(|_| CHANGED)?;
    let obj: Value = serde_json::from_slice(&body).map_err(|_| CHANGED)?;
    let data = obj.get("data").unwrap_or(&obj);
    if data["topup_enabled"] != true {
        return Err("Allow top-ups for this Antseed key first.".into());
    }
    let id = data["id"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 256)
        .ok_or(CHANGED)?;
    let buyer = data["buyer_address"]
        .as_str()
        .filter(|v| is_non_zero_evm_address(v))
        .ok_or(CHANGED)?;
    Ok(Gateway {
        id: Sha256::new()
            .chain_update(id.as_bytes())
            .chain_update([0])
            .chain_update(key.trim().as_bytes())
            .finalize()
            .into(),
        buyer: buyer.to_owned(),
    })
}

pub struct TopupReview {
    receipt: TopupReceipt,
    gateway: Gateway,
    terms: Option<SurplusX402Terms>,
    registry_revision: u64,
    expires: u64,
}

impl TopupReview {
    pub fn receipt(&self) -> &TopupReceipt {
        &self.receipt
    }
    pub fn expires(&self) -> u64 {
        self.expires
    }
    pub fn slot(&self) -> &str {
        self.receipt.slot.as_deref().unwrap_or_default()
    }
    pub fn is_resume(&self) -> bool {
        self.terms.is_none()
    }
    pub fn prompt(&self) -> String {
        let r = &self.receipt;
        let action = if self.is_resume() {
            "Resume the original Antseed authorization. This can complete payment of"
        } else {
            "Pay Antseed up to"
        };
        let expected = amount(
            r.amount_micro_usd
                .saturating_sub(ANTSEED_X402_SWEEP_FEE_MICRO_USD),
        );
        let expires = chrono::DateTime::<Utc>::from_timestamp(self.expires as i64, 0)
            .map(|t| t.format("%H:%M:%S UTC").to_string())
            .unwrap_or_default();
        format!(
            "{action} {} USDC on Base\nFrom {}\nTo buyer {}\nExpected credit ${expected} after the estimated $0.05 fee\nExpires {expires}",
            amount(r.amount_micro_usd),
            r.payer,
            r.pay_to
        )
    }
    pub fn approval_facts(&self) -> Value {
        let r = &self.receipt;
        json!({"operation":r.id,"payerId":r.payer_id,"payer":r.payer,"slot":r.slot,"chain":r.chain_id,
            "contract":r.contract,"buyer":r.buyer,"recipient":r.pay_to,"maxMicroUsd":r.amount_micro_usd,
            "relayFeeMicroUsd":ANTSEED_X402_SWEEP_FEE_MICRO_USD,
            "nonce":r.nonce_hex,"expires":self.expires,"resume":self.is_resume(),"revision":self.registry_revision})
    }

    fn check_account(&self, dir: &Path) -> Result<(), String> {
        let view = public_snapshot(dir)?;
        let r = &self.receipt;
        if self.registry_revision != view.revision
            || unix_now_secs()? >= self.expires
            || !self.is_resume() && view.preferred_antseed.as_deref() != Some(self.slot())
            || !view.connections.iter().any(|c| {
                c.app == self.slot() && c.account_id == r.payer_id && c.account_id.is_some()
            })
            || !view
                .accounts
                .iter()
                .any(|a| !a.archived && Some(a.id) == r.payer_id && a.address == r.payer)
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

pub struct TopupRequest<'a> {
    pub slot: &'a str,
    pub account_id: Uuid,
    pub payer: &'a str,
    pub buyer: &'a str,
    pub amount: &'a str,
    pub revision: u64,
}

pub async fn review_topup(
    dir: &Path,
    key: &str,
    req: TopupRequest<'_>,
) -> Result<TopupReview, String> {
    reconcile_antseed_local(dir)?;
    if read_pending_x402_topup_readonly(dir)?.is_some() {
        return Err(journal::PENDING.into());
    }
    let (micro, _) = parse_antseed_topup_usd(req.amount)?;
    let gateway = identify(key).await?;
    if !gateway.buyer.eq_ignore_ascii_case(req.buyer) {
        return Err(CHANGED.into());
    }
    let terms = challenge(key, &gateway.buyer, micro).await?;
    evidence::verify_fee().await?;
    let now = Utc::now();
    let receipt = TopupReceipt {
        id: Uuid::new_v4(),
        payer_id: Some(req.account_id),
        payer: req.payer.into(),
        slot: Some(req.slot.into()),
        buyer: Some(gateway.buyer.clone()),
        pay_to: terms.pay_to.clone(),
        amount_micro_usd: micro,
        chain_id: BASE,
        contract: TOKEN.into(),
        created_at: now,
        updated_at: now,
        retry_at: 0,
        transfer: TransferState::Prepared,
        transaction: None,
        credit_transaction: None,
        nonce_hex: String::new(),
        valid_after: 0,
        valid_before: 0,
        from_block: None,
    };
    let review = TopupReview {
        receipt,
        gateway,
        registry_revision: req.revision,
        expires: unix_now_secs()? + terms.max_timeout_seconds,
        terms: Some(terms),
    };
    review.check_account(dir)?;
    Ok(review)
}

fn resume_data(
    dir: &Path,
    r: &TopupReceipt,
    gateway: &Gateway,
) -> Result<Zeroizing<String>, String> {
    if r.transfer != TransferState::Unknown
        || r.transaction.is_some()
        || r.buyer.as_ref() != Some(&gateway.buyer)
        || r.payer_id.is_none()
        || unix_now_secs()? < r.retry_at
        || unix_now_secs()? >= r.valid_before
    {
        return Err(WAIT.into());
    }
    let ledger = SpendLedger::open_readonly(Some(dir.join("spend-ledger.json")), 200);
    if ledger.is_corrupted()
        || !ledger.all_receipts().iter().any(|h| {
            h.id == r.id
                && h.service == journal::SERVICE
                && h.authorized_max_micro_usd == r.amount_micro_usd
                && h.status == crate::SpendReceiptStatus::Ambiguous
        })
    {
        return Err(WAIT.into());
    }
    journal::edit(dir, |j| {
        if j.active() != Some(r) {
            return Err(CHANGED.into());
        }
        let aad = bound_data(r, gateway)?;
        let raw = crate::storage::SecretStore::new(dir)
            .unprotect(j.replay.as_deref().ok_or(WAIT)?, &aad)
            .map_err(|_| WAIT)?;
        String::from_utf8(raw)
            .map(Zeroizing::new)
            .map_err(|_| WAIT.into())
    })
}

fn bound_data(r: &TopupReceipt, gateway: &Gateway) -> Result<Vec<u8>, String> {
    let mut data = r.associated_data()?;
    data.extend(gateway.id);
    Ok(data)
}

pub async fn review_resume(dir: &Path, key: &str) -> Result<TopupReview, String> {
    let r = read_pending_x402_topup_readonly(dir)?.ok_or(WAIT)?;
    let gateway = identify(key).await?;
    let review = TopupReview {
        expires: r.valid_before,
        receipt: r,
        gateway,
        terms: None,
        registry_revision: public_snapshot(dir)?.revision,
    };
    review.check_account(dir)?;
    drop(resume_data(dir, &review.receipt, &review.gateway)?);
    evidence::verify_fee().await?;
    if evidence::status(&review.receipt, true).await? != Evidence::Open {
        return Err(WAIT.into());
    }
    Ok(review)
}

/// This entry point has no credential, payment client, or replay capability.
pub async fn check_topup_status(dir: &Path) -> Result<String, String> {
    reconcile_antseed_local(dir)?;
    let Some(before) = read_pending_x402_topup_readonly(dir)? else {
        return Ok("No pending Antseed transfer.".into());
    };
    let proof = evidence::status(&before, false).await?;
    journal::edit(dir, |j| {
        let r = j.current_mut(before.id)?;
        if *r != before {
            return Err(CHANGED.into());
        }
        match proof {
            Evidence::Paid(tx, deposit)
                if r.transaction
                    .as_ref()
                    .is_none_or(|t| t.eq_ignore_ascii_case(&tx)) =>
            {
                r.transaction = Some(tx);
                r.transfer = TransferState::Confirmed;
                r.credit_transaction = deposit;
            }
            _ if r.transfer == TransferState::Confirmed => return Ok(r.message().into()),
            Evidence::Cancelled | Evidence::ExpiredUnused if r.transaction.is_none() => {
                r.transfer = TransferState::Unpaid;
            }
            Evidence::Open => return Ok(r.message().into()),
            _ => r.transfer = TransferState::NeedsSupport,
        }
        r.updated_at = Utc::now();
        let done = r.clone();
        j.replay = None;
        j.save(dir)?;
        journal::sync(dir, &done)?;
        Ok(done.message().into())
    })
}

fn quote(r: &TopupReceipt) -> SpendQuote {
    SpendQuote {
        idempotency_key: format!("antseed-x402:{}", r.id),
        app_id: None,
        service: journal::SERVICE.into(),
        provider: "antseed".into(),
        recipient: Some(r.pay_to.clone()),
        network: Some(PaymentNetworkId::Base),
        expected_chain_id: Some(BASE),
        asset: "USDC".into(),
        max_micro_usd: r.amount_micro_usd,
        leaves_this_device: "Antseed top-up on Base".into(),
        funding_kind: SpendFundingKind::WalletPayment,
    }
}

async fn sign_topup(
    dir: &Path,
    review: &TopupReview,
    terms: SurplusX402Terms,
    current_signer: impl FnOnce() -> Result<WalletSigningKey, String>,
    spend: &SpendPolicy,
    check: &impl Fn() -> Result<(), String>,
) -> Result<(TopupReceipt, Zeroizing<String>), String> {
    let mut r = review.receipt.clone();
    let (head, balance) = evidence::payer_balance(&r.payer).await?;
    r.from_block = Some(head);
    let position = FundingRequirement::token(BASE, &r.payer, TOKEN, r.amount_micro_usd, balance)?;
    check()?;
    review.check_account(dir)?;
    let result = journal::edit(dir, |j| {
        if j.active().is_some() {
            return Err(journal::PENDING.into());
        }
        j.rows.push(r.clone());
        j.save(dir)?;
        SpendLedger::open_live(Some(dir.join("spend-ledger.json")), 200).reserve_funding(
            r.id,
            &quote(&r),
            spend,
            &[position],
        )?;
        // Resolve the reviewed account only after the unpaid request and balance check.
        let wallet = current_signer()?;
        check()?;
        review.check_account(dir)?;
        let signed = sign_exact_base_usdc_payment(
            &wallet,
            &r.payer,
            terms,
            &policy(&r.pay_to, r.amount_micro_usd),
        )?;
        r.nonce_hex = signed.transfer.nonce_hex;
        r.valid_after = signed.transfer.valid_after;
        r.valid_before = signed.transfer.valid_before;
        r.updated_at = Utc::now();
        r.retry_at = unix_now_secs()? + 60;
        r.transfer = TransferState::Unknown;
        let header = signed.payment_signature_header;
        j.replay = Some(crate::shared_wallet::protect(
            dir,
            header.as_bytes(),
            &bound_data(&r, &review.gateway)?,
        )?);
        *j.current_mut(r.id)? = r.clone();
        j.save(dir)?;
        journal::sync(dir, &r)?;
        Ok((r, header))
    });
    if result.is_err() {
        reconcile_antseed_local(dir)?;
    }
    result
}

fn paid_hint(headers: &BTreeMap<String, String>, bytes: &[u8], r: &TopupReceipt) -> Option<String> {
    let h = crate::surplus::SurplusPaymentResponse::parse_headers(headers)?;
    let body: Value = serde_json::from_slice(bytes).ok()?;
    let data = &body["data"];
    let tx = data["transaction"].as_str()?;
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let chain = "eip155:8453";
    if !h.success
        || !same(h.transaction.as_deref()?, tx)
        || !same(h.payer.as_deref()?, &r.payer)
        || h.network.as_deref() != Some(chain)
        || data["status"] != "paid"
        || data["network"] != chain
        || !same(data["payer"].as_str()?, &r.payer)
        || !same(data["buyer_address"].as_str()?, &r.pay_to)
        || parse_antseed_topup_usd(data["topped_up_usd"].as_str()?)
            .ok()?
            .0
            != r.amount_micro_usd
        || validate_basescan_tx_url(tx).is_none()
    {
        return None;
    }
    Some(tx.to_owned())
}

async fn submit(
    key: &str,
    r: &TopupReceipt,
    header: Zeroizing<String>,
) -> Result<(u64, Option<String>, bool), String> {
    let mut resp = client()?
        .post(ANTSEED_GATEWAY_TOPUP_URL)
        .bearer_auth(key.trim())
        .header("payment-signature", header.as_str())
        .json(&json!({"amount_usd":amount(r.amount_micro_usd)}))
        .send()
        .await
        .map_err(|_| WAIT)?;
    let status = resp.status().as_u16();
    let headers = collect_headers(&resp);
    let bytes = IntegrationHttp::read_bounded(&mut resp, MAX_GATEWAY_RESPONSE_BYTES)
        .await
        .map_err(|_| WAIT)?;
    let tx = (status == 200)
        .then(|| paid_hint(&headers, &bytes, r))
        .flatten();
    let pending = status == 202
        && serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v["data"]["status"] == "pending");
    Ok((parse_retry_after(&headers, &bytes), tx, pending))
}

/// An owner-approved resume reuses only the original authorization. There is no
/// signer on that path, and a response alone cannot retire a reservation.
pub async fn execute_topup(
    dir: &Path,
    key: &str,
    review: &TopupReview,
    current_signer: impl FnOnce() -> Result<WalletSigningKey, String>,
    spend: &SpendPolicy,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, String> {
    check()?;
    review.check_account(dir)?;
    if identify(key).await? != review.gateway {
        return Err(CHANGED.into());
    }
    evidence::verify_fee().await?;
    check()?;
    let r = &review.receipt;
    let (active, header) = if let Some(terms) = &review.terms {
        let current = challenge(key, &r.pay_to, r.amount_micro_usd).await?;
        if current != *terms {
            return Err(CHANGED.into());
        }
        sign_topup(dir, review, current, current_signer, spend, &check).await?
    } else {
        if evidence::status(r, true).await? != Evidence::Open {
            return Err(WAIT.into());
        }
        let header = resume_data(dir, r, &review.gateway)?;
        check()?;
        review.check_account(dir)?;
        journal::edit(dir, |j| {
            let current = j.current_mut(r.id)?;
            if current != r {
                return Err(WAIT.into());
            }
            // Only one concurrent approval may consume this retry window.
            current.retry_at = unix_now_secs()? + 60;
            current.updated_at = Utc::now();
            let active = current.clone();
            j.save(dir)?;
            Ok((active, header))
        })?
    };
    check()?;
    review.check_account(dir)?;
    SpendLedger::open_readonly(Some(dir.join("spend-ledger.json")), 200).recheck_funding(
        r.id,
        &quote(r),
        spend,
    )?;
    if read_pending_x402_topup_readonly(dir)?.as_ref() != Some(&active)
        || unix_now_secs()? >= active.valid_before
    {
        return Err(WAIT.into());
    }
    let response = submit(key, &active, header).await;
    journal::edit(dir, |j| {
        let current = j.current_mut(active.id)?;
        if current != &active {
            return Ok(current.message().into());
        }
        if let Ok((delay, tx, pending)) = response {
            current.retry_at = unix_now_secs()?.saturating_add(delay);
            if tx.is_none() && !pending {
                current.transfer = TransferState::NeedsSupport;
            }
            current.transaction = tx;
        }
        current.updated_at = Utc::now();
        let result = current.message();
        if current.transfer != TransferState::Unknown || current.transaction.is_some() {
            j.replay = None;
        }
        j.save(dir)?;
        Ok(result.into())
    })
}
