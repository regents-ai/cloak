//! Visa CLI 5.1.2 experimental online merchant card checkout (`pay` + `payment_cancel`).
//! Card details (`EphemeralCard`) stay strictly in memory (zeroized on Drop) and are never
//! written to `work.seal`, logs, diagnostics, or MCP output.
use super::campaigns::format_usd_decimal;
use super::runtime::{Account, Client, Response, protocol_error, response_meta};
use super::tasks::{VisaBindingSpec, revalidate_visa_binding};
use super::{Request, change_in, invalid, key, text_scan_clean};
use crate::approval_contract::ApprovalStage;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, net::IpAddr, path::Path};
use uuid::Uuid;
use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutField {
    BillingAddress,
    Phone,
}

impl CheckoutField {
    const fn as_wire(self) -> &'static str {
        match self {
            Self::BillingAddress => "billing_address",
            Self::Phone => "phone",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CardPayOutcome {
    Paid,
    Declined,
    NotSent,
}

impl CardPayOutcome {
    const fn as_wire(self) -> &'static str {
        match self {
            Self::Paid => "paid",
            Self::Declined => "declined",
            Self::NotSent => "not_sent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CardPayState {
    Unknown,
    AwaitingApproval,
    HandedOver,
    Paid,
    Declined,
    NotSent,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardPaySpec {
    pub target: String,
    pub merchant_name: String,
    pub max_micro_usd: u64,
    #[serde(default)]
    pub checkout_fields: Vec<CheckoutField>,
    #[serde(default)]
    pub confirmed_page_checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardOutcomeSpec {
    pub operation: Uuid,
    pub outcome: CardPayOutcome,
    #[serde(default)]
    pub confirmed_not_pressed: bool,
}

/// Durable metadata ONLY — never stores PAN, expiry, CVV, email, address, or phone.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardPaymentRecord {
    pub id: Uuid,
    pub project: String,
    pub merchant_name: String,
    pub target_url: String,
    pub max_micro_usd: u64,
    #[serde(default)]
    pub checkout_fields: Vec<CheckoutField>,
    pub state: CardPayState,
    #[serde(default)]
    pub awaiting_not_sent_confirm: bool,
    pub updated: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    wallet: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardPaymentSummary {
    #[serde(flatten)]
    pub record: CardPaymentRecord,
    #[serde(default)]
    pub matches_account: bool,
}

impl CardPaymentRecord {
    pub(crate) fn redact(mut self, account: Option<&Account>) -> CardPaymentSummary {
        let matches_account =
            account.is_some_and(|a| self.agent == a.agent && self.wallet == a.wallet);
        self.agent.clear();
        self.wallet.clear();
        self.digest.clear();
        CardPaymentSummary {
            record: self,
            matches_account,
        }
    }
}

/// Transient in-memory one-time card returned by Visa CLI 5.1.2 (zeroized on drop).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralCard {
    pub operation: Uuid,
    pub merchant_name: String,
    pub target_url: String,
    pub max_micro_usd: u64,
    pub number: String,
    pub exp_month: String,
    pub exp_year: String,
    pub security_code: String,
    pub name: Option<String>,
    pub zip_code: Option<String>,
    pub email: Option<String>,
    pub street_address: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub phone: Option<String>,
}

impl Drop for EphemeralCard {
    fn drop(&mut self) {
        for s in [
            &mut self.number,
            &mut self.exp_month,
            &mut self.exp_year,
            &mut self.security_code,
        ] {
            s.zeroize();
        }
        for s in [
            &mut self.name,
            &mut self.zip_code,
            &mut self.email,
            &mut self.street_address,
            &mut self.city,
            &mut self.state,
            &mut self.phone,
        ]
        .into_iter()
        .flatten()
        {
            s.zeroize();
        }
    }
}

pub(crate) fn valid_checkout_url(raw: &str) -> io::Result<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_whitespace) {
        return Err(invalid("Enter a valid HTTPS merchant checkout URL."));
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| invalid("Enter a valid HTTPS merchant checkout URL."))?;
    let host = url
        .host_str()
        .ok_or_else(|| invalid("Checkout URL must include a public domain."))?
        .to_ascii_lowercase();
    let private_host = host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
        || host.parse::<IpAddr>().is_ok()
        || !host.contains('.');
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || host.len() > 253
        || private_host
    {
        return Err(invalid(
            "Enter a public HTTPS checkout URL without credentials or custom ports.",
        ));
    }
    Ok((url.to_string(), host))
}

fn find_owned_card_op(
    data_dir: &Path,
    project: &str,
    account: &Account,
    op_id: Uuid,
) -> io::Result<CardPaymentRecord> {
    change_in(data_dir, false, |j| {
        j.card_payments
            .iter()
            .find(|p| {
                p.id == op_id
                    && p.project == project
                    && p.agent == account.agent
                    && p.wallet == account.wallet
            })
            .cloned()
            .ok_or_else(|| invalid("Reconnect the original Visa agent for this card purchase."))
    })
}

fn parse_ephemeral_card(ans: &Value, rec: &CardPaymentRecord) -> Option<EphemeralCard> {
    let c = ans.get("card").filter(|v| v.is_object())?;
    let opt = |k: &str| {
        c[k].as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Some(EphemeralCard {
        operation: rec.id,
        merchant_name: rec.merchant_name.clone(),
        target_url: rec.target_url.clone(),
        max_micro_usd: rec.max_micro_usd,
        number: c["number"].as_str()?.to_owned(),
        exp_month: c["exp_month"].as_str()?.to_owned(),
        exp_year: c["exp_year"].as_str()?.to_owned(),
        security_code: c["security_code"].as_str()?.to_owned(),
        name: opt("name"),
        zip_code: opt("zip_code"),
        email: opt("email"),
        street_address: opt("street_address"),
        city: opt("city"),
        state: opt("state"),
        phone: opt("phone"),
    })
}

fn classify_card_state(envelope: &Value, has_card: bool) -> CardPayState {
    let ans = envelope
        .get("operation")
        .filter(|o| o.is_object())
        .unwrap_or(envelope);
    let p = ans
        .get("card_purchase")
        .or_else(|| ans.get("payment"))
        .unwrap_or(ans);
    let st = p["state"].as_str().or(ans["state"].as_str()).unwrap_or("");
    let out = p["outcome"]
        .as_str()
        .or(ans["outcome"].as_str())
        .unwrap_or("");
    if has_card || st == "finishing" {
        CardPayState::HandedOver
    } else if st == "paid" || out == "paid" {
        CardPayState::Paid
    } else if ans["code"] == "owner_declined"
        || out == "declined"
        || p["not_paid_reason"] == "refused"
    {
        CardPayState::Declined
    } else if out == "not_sent" || p["not_paid_reason"] == "not_sent" {
        CardPayState::NotSent
    } else if st == "cancelled" || p["not_paid_reason"] == "cancelled" {
        CardPayState::Cancelled
    } else if ans["next"] == "call_again" && ans["turn"] == "owner" {
        CardPayState::AwaitingApproval
    } else {
        CardPayState::Unknown
    }
}

fn reserve_card_payment(
    data_dir: &Path,
    request: &Request,
    account: &Account,
    spec: &CardPaySpec,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<(CardPaymentRecord, Value)> {
    let (target_url, host) = valid_checkout_url(&spec.target)?;
    let merchant = spec.merchant_name.trim();
    if merchant.is_empty()
        || merchant.chars().count() > 128
        || merchant.chars().any(char::is_control)
        || !text_scan_clean(merchant, 512, &[], &[])
    {
        return Err(invalid(
            "Enter the shop name as shown on the checkout page.",
        ));
    }
    if !(1..=100_000_000_000).contains(&spec.max_micro_usd) {
        return Err(invalid("Enter a positive maximum amount in USD."));
    }
    let fields: Vec<CheckoutField> = [CheckoutField::BillingAddress, CheckoutField::Phone]
        .into_iter()
        .filter(|f| spec.checkout_fields.contains(f))
        .collect();
    let wire_fields: Vec<&str> = fields.iter().map(|f| f.as_wire()).collect();
    let payload = json!({
        "target": target_url, "max": format_usd_decimal(spec.max_micro_usd),
        "merchant_name": merchant, "checkout_fields": wire_fields,
    });
    let digest = crate::jcs::sha256_prefixed_jcs(&payload).map_err(|_| protocol_error())?;
    let destination = format!("visa:card:{host}");
    revalidate_visa_binding(
        data_dir,
        request,
        &VisaBindingSpec {
            op_kind: "visa.card_pay",
            stage: ApprovalStage::ClaimOrFund,
            destination: &destination,
            payload_digest: &digest,
            max_cost_micro_usd: spec.max_micro_usd,
            currency: "USD",
        },
    )?;
    let project = key(request.project);
    let rec = change_in(data_dir, true, |j| {
        let bound = j
            .binding
            .as_ref()
            .is_some_and(|a| a.agent == account.agent && a.wallet == account.wallet);
        if !allowed() || !j.enabled || j.disclosure != Some(super::DISCLOSURE) || !bound {
            return Err(invalid(
                "Visa connection changed. Refresh Overview before starting card pay.",
            ));
        }
        let now = Utc::now().timestamp();
        if let Some(op_id) = request.operation {
            let old = j
                .card_payments
                .iter_mut()
                .find(|p| {
                    p.id == op_id
                        && p.project == project
                        && p.agent == account.agent
                        && p.wallet == account.wallet
                })
                .ok_or_else(|| invalid("The original card purchase is unavailable."))?;
            if old.digest != digest {
                return Err(invalid(
                    "Checkout terms changed. Start a new card payment instead.",
                ));
            }
            old.updated = now;
            Ok(old.clone())
        } else {
            let rec = CardPaymentRecord {
                id: Uuid::new_v4(),
                project: project.clone(),
                merchant_name: merchant.to_owned(),
                target_url: target_url.clone(),
                max_micro_usd: spec.max_micro_usd,
                checkout_fields: fields,
                state: CardPayState::Unknown,
                awaiting_not_sent_confirm: false,
                updated: now,
                agent: account.agent.clone(),
                wallet: account.wallet.clone(),
                digest,
            };
            j.card_payments.insert(0, rec.clone());
            j.card_payments.truncate(64);
            j.record(
                &project,
                &format!("Experimental card pay started for {merchant}"),
            );
            Ok(rec)
        }
    })?;
    Ok((rec, payload))
}

pub(crate) async fn start_or_resume(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
    spec: &CardPaySpec,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Response> {
    client.require_tool("pay")?;
    let (rec, mut args) = reserve_card_payment(data_dir, request, account, spec, allowed)?;
    args["agent"] = account.agent.clone().into();
    args["idempotency_key"] = rec.id.to_string().into();
    let mut envelope = client.tool("pay", args.clone()).await?;
    if envelope["code"] == "invalid_request"
        && envelope["detail"] == "card_checkout_look"
        && spec.confirmed_page_checked
    {
        envelope = client.tool("pay", args).await?;
    }
    if envelope["code"].is_string() && envelope["code"] != "owner_declined" {
        let msg = envelope["message"]
            .as_str()
            .unwrap_or("Visa could not start experimental card pay.");
        return Err(io::Error::other(msg.to_owned()));
    }
    apply_card_reply(data_dir, &key(request.project), &rec, &envelope)
}

pub(crate) async fn check_or_collect(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
) -> io::Result<Response> {
    let project = key(request.project);
    let op_id = request
        .operation
        .ok_or_else(|| invalid("Choose a card purchase to check."))?;
    let rec = find_owned_card_op(data_dir, &project, account, op_id)?;
    let status = client
        .tool(
            "status",
            json!({"agent": account.agent, "operation": op_id, "full": true}),
        )
        .await?;
    let op = status
        .get("operation")
        .filter(|o| o.is_object())
        .unwrap_or(&status);
    let st = op["state"]
        .as_str()
        .or(op.pointer("/payment/state").and_then(Value::as_str))
        .unwrap_or("");
    let envelope = if st == "finishing"
        || matches!(
            rec.state,
            CardPayState::AwaitingApproval | CardPayState::HandedOver
        ) {
        client.require_tool("pay")?;
        client
            .tool(
                "pay",
                json!({"agent": account.agent, "idempotency_key": op_id}),
            )
            .await?
    } else {
        status
    };
    apply_card_reply(data_dir, &project, &rec, &envelope)
}

pub(crate) async fn report_outcome(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
    spec: &CardOutcomeSpec,
) -> io::Result<Response> {
    let project = key(request.project);
    let rec = find_owned_card_op(data_dir, &project, account, spec.operation)?;
    client.require_tool("pay")?;
    let args = json!({"agent": account.agent, "idempotency_key": rec.id, "checkout_result": spec.outcome.as_wire()});
    let mut envelope = client.tool("pay", args.clone()).await?;
    if envelope["card_question"] == "pressed_pay" && spec.outcome == CardPayOutcome::NotSent {
        if spec.confirmed_not_pressed {
            envelope = client.tool("pay", args).await?;
        } else {
            let _ = change_in(data_dir, true, |j| {
                if let Some(s) = j.card_payments.iter_mut().find(|p| p.id == rec.id) {
                    (s.awaiting_not_sent_confirm, s.updated) = (true, Utc::now().timestamp());
                }
                Ok(())
            });
            let msg = envelope["message"].as_str().unwrap_or(
                "Confirm you never pressed the merchant Pay button before marking Not sent.",
            );
            return Ok(Response {
                message: Some(msg.to_owned()),
                ..Response::default()
            });
        }
    }
    apply_card_reply(data_dir, &project, &rec, &envelope)
}

pub(crate) async fn cancel_payment(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
) -> io::Result<Response> {
    let project = key(request.project);
    let op_id = request
        .operation
        .ok_or_else(|| invalid("Choose a waiting card payment to cancel."))?;
    let rec = find_owned_card_op(data_dir, &project, account, op_id)?;
    client.require_tool("payment_cancel")?;
    let envelope = client
        .tool(
            "payment_cancel",
            json!({"agent": account.agent, "id": op_id}),
        )
        .await?;
    let _ = change_in(data_dir, true, |j| {
        if let Some(s) = j.card_payments.iter_mut().find(|p| p.id == rec.id) {
            (s.state, s.awaiting_not_sent_confirm, s.updated) =
                (CardPayState::Cancelled, false, Utc::now().timestamp());
        }
        j.record(
            &project,
            &format!("Cancelled card payment for {}", rec.merchant_name),
        );
        Ok(())
    });
    let mut res = response_meta(&envelope, false);
    if res.message.is_none() {
        res.message = Some("Card payment cancelled.".into());
    }
    Ok(res)
}

fn apply_card_reply(
    data_dir: &Path,
    project: &str,
    rec: &CardPaymentRecord,
    envelope: &Value,
) -> io::Result<Response> {
    let ans = envelope
        .get("operation")
        .filter(|o| o.is_object())
        .unwrap_or(envelope);
    let card = parse_ephemeral_card(ans, rec);
    let state = classify_card_state(envelope, card.is_some());
    change_in(data_dir, true, |j| {
        let saved = j
            .card_payments
            .iter_mut()
            .find(|p| p.id == rec.id)
            .ok_or_else(protocol_error)?;
        (saved.state, saved.awaiting_not_sent_confirm, saved.updated) =
            (state, false, Utc::now().timestamp());
        let label = match state {
            CardPayState::HandedOver => Some("One-time card ready"),
            CardPayState::Paid => Some("Card checkout marked paid"),
            CardPayState::Declined => Some("Card checkout declined"),
            CardPayState::NotSent => Some("Card checkout marked not sent"),
            CardPayState::Cancelled => Some("Card payment cancelled"),
            CardPayState::AwaitingApproval | CardPayState::Unknown => None,
        };
        if let Some(l) = label {
            j.record(project, &format!("{l} for {}", rec.merchant_name));
        }
        Ok(())
    })?;
    let mut res = response_meta(envelope, state == CardPayState::AwaitingApproval);
    res.ephemeral_card = card;
    Ok(res)
}
