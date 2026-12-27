//! SCM v0.5 storefront operations. Only the two journal records persist across sessions.
use std::collections::BTreeMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::registry::{Registry, SignedPayload};
use super::{
    ArkhaiError, ArkhaiTransport, ScmDomainKind, ScmEd25519Signer, ScmOfferingMode, ScmPrincipal,
    ensure,
};
use crate::privacy_shield::{PrivacyShield, RedactionMap};
use crate::taskmarket::scan_brief_for_prompt_injection;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmSettlementMechanism {
    AlkahestV1,
    ArkhaiPaymentsV1,
    ContactExchangeV1,
}

impl ScmSettlementMechanism {
    pub const fn wire_id(self) -> &'static str {
        match self {
            Self::AlkahestV1 => "alkahest.v1",
            Self::ArkhaiPaymentsV1 => "arkhai.payments.v1",
            Self::ContactExchangeV1 => "contact-exchange.v1",
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::AlkahestV1 => "Alkahest escrow",
            Self::ArkhaiPaymentsV1 => "Arkhai Payments",
            Self::ContactExchangeV1 => "Contact exchange",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::AlkahestV1,
            Self::ArkhaiPaymentsV1,
            Self::ContactExchangeV1,
        ]
        .into_iter()
        .find(|m| m.wire_id() == s)
        .or_else(|| Self::deserialize(Value::String(s.into())).ok())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmStopRule {
    StartedPeriod,
    LastBoundary,
    Stop,
}

impl ScmStopRule {
    pub const fn wire_id(self) -> &'static str {
        match self {
            Self::StartedPeriod => "started_period",
            Self::LastBoundary => "last_boundary",
            Self::Stop => "stop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmAgreementStage {
    Negotiating,
    Accepted,
    Settling,
    Active,
    IntroductionReady,
    Stopped,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmAgreementRecord {
    pub agreement_id: String,
    pub negotiation_id: Option<String>,
    pub request_id: String,
    pub listing_id: String,
    pub reference: String,
    pub storefront_url: String,
    pub domain_kind: ScmDomainKind,
    pub mechanism: ScmSettlementMechanism,
    pub stage: ScmAgreementStage,
    pub vcpu_count: Option<u32>,
    pub ram_gb: Option<u32>,
    pub disk_gb: Option<u32>,
    pub duration_hours: u32,
    pub recurring_prepaid: bool,
    pub stop_rule: ScmStopRule,
    pub agreed_amount_display: Option<String>,
    pub obligation_ref: Option<String>,
    pub reservation_id: Option<String>,
    pub api_base_url: Option<String>,
    pub door_provider_id: Option<String>,
    pub contact_redacted: bool,
    pub last_status_note: Option<String>,
    pub updated_at_utc: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmSellerListingStatus {
    Draft,
    Published,
    Paused,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmSellerListingRecord {
    pub local_id: String,
    pub remote_listing_id: Option<String>,
    pub request_id: String,
    pub target_url: String,
    pub domain_kind: ScmDomainKind,
    pub offering_mode: ScmOfferingMode,
    pub title: String,
    pub gpu_model: Option<String>,
    pub gpu_count: u32,
    pub hourly_cents: u64,
    pub mechanisms: Vec<ScmSettlementMechanism>,
    pub status: ScmSellerListingStatus,
    pub updated_at_utc: String,
}

#[derive(Default)]
pub struct StorefrontPeer<'a> {
    pub base_url: &'a str,
    pub expected_principals: &'a [ScmPrincipal],
    /// Preserve the original request timestamp on an exact retry.
    pub request_origin: Option<u64>,
    /// Seller-supplied site identity and complete commercial terms stay outside the journal.
    pub capacity_source: Option<&'a Value>,
    pub settlement_options: &'a [Value],
}

pub(super) fn clean_note(text: &str) -> String {
    if scan_brief_for_prompt_injection(text).flagged
        || text.to_ascii_lowercase().contains("bearer ")
    {
        return "Suspicious storefront message hidden.".into();
    }
    let masked = RedactionMap::new()
        .mask(&PrivacyShield::scrub_secrets(text).0, &[])
        .0;
    masked
        .chars()
        .filter(|c| !c.is_control())
        .take(320)
        .collect()
}

pub(super) fn public_api_url(url: &str) -> bool {
    super::evm::validate_https_endpoint(url, false)
        .is_ok_and(|u| u.query().is_none() && u.fragment().is_none())
}

async fn send_storefront_json(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    transport: ArkhaiTransport<'_>,
    path: &str,
    operation: &str,
    resource: Option<&str>,
    post: Option<(&str, Value)>,
) -> Result<Value, ArkhaiError> {
    if let Some(id) = resource {
        ensure(
            !matches!(id, "" | "." | "..")
                && !id.contains(['/', '\\', '?', '#', '%'])
                && id.trim() == id,
            "invalid_input",
            "Expected one storefront resource ID.",
        )?;
    }
    let proxy = super::require_arkhai_transport_posture(transport)?;
    let mut client = Registry::connect(
        peer.base_url,
        Utc::now(),
        transport.allow_loopback_http,
        proxy.as_deref(),
    )
    .await?;
    client.expected = peer.expected_principals.to_vec();
    let (id, body) = post.unzip();
    let id = id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let role = if operation.starts_with("admin_") {
        "admin"
    } else if path.starts_with("/api/v1/listings/") {
        "seller"
    } else {
        "buyer"
    };
    let mut result = client
        .signed_json(
            signer,
            path,
            role,
            operation,
            resource,
            SignedPayload {
                request_id: &id,
                body: body.as_ref(),
                origin: peer.request_origin,
            },
        )
        .await?;
    for key in ["note", "reason", "message", "last_status_note"] {
        if let Some(Value::String(note)) = result.get_mut(key) {
            *note = clean_note(note);
        }
    }
    Ok(result)
}

pub struct StorefrontNegotiateParams<'a> {
    pub agreement: &'a ScmAgreementRecord,
    pub option_id: &'a str,
    pub escrow_network: Option<super::ArkhaiNetwork>,
    pub expiration_unix: Option<u64>,
    pub initial_amount: Option<u64>,
    pub ssh_public_key: Option<&'a str>,
    pub payer_account: Option<&'a str>,
    pub api_credit_quantity: Option<u64>,
}

pub struct StorefrontNegotiateResult {
    pub negotiation_id: String,
    pub status: String,
    pub obligation_ref: Option<String>,
    pub agreed_amount_display: Option<String>,
    pub raw_summary: Value,
}

fn field(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
fn invalid_response() -> ArkhaiError {
    ArkhaiError::coded("invalid_response", "Incomplete storefront response.")
}

fn negotiation(v: Value, id: Option<&str>) -> Result<StorefrontNegotiateResult, ArkhaiError> {
    let negotiation_id = field(&v, "negotiation_id")
        .or_else(|| id.map(str::to_owned))
        .ok_or_else(invalid_response)?;
    let status = field(&v, "status")
        .or_else(|| field(&v, "action"))
        .ok_or_else(invalid_response)?;
    let obligation_ref =
        field(&v, "obligation_ref").or_else(|| field(&v["settlement_data"], "obligation_ref"));
    let agreed_amount_display = field(&v, "agreed_amount_display").or_else(|| {
        let a = &v["agreement"];
        Some(format!(
            "{} {}",
            a["amount"].as_str()?,
            a["asset"].as_str()?
        ))
    });
    let raw_summary = json!({"negotiation_id":negotiation_id,"status":status,"reason":v["reason"],"amount":agreed_amount_display});
    Ok(StorefrontNegotiateResult {
        negotiation_id,
        status,
        obligation_ref,
        agreed_amount_display,
        raw_summary,
    })
}

pub async fn negotiate_storefront_new(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    p: &StorefrontNegotiateParams<'_>,
    transport: ArkhaiTransport<'_>,
) -> Result<StorefrontNegotiateResult, ArkhaiError> {
    let a = p.agreement;
    let provision_terms = match a.domain_kind {
        ScmDomainKind::Compute => {
            let mut shape = json!({"vcpu_count":a.vcpu_count,"ram_gb":a.ram_gb,"disk_gb":a.disk_gb,"duration_hours":a.duration_hours,
                "recurring_prepaid":a.recurring_prepaid,"stop_rule":a.stop_rule.wire_id()});
            if let Some(fields) = shape.as_object_mut() {
                fields.retain(|_, v| !v.is_null());
            }
            json!({"kind":"compute.v1","version":1,"payload":{"compute_resource":shape,
                "duration_seconds":u64::from(a.duration_hours)*3600,"ssh_public_key":p.ssh_public_key.unwrap_or_default()}})
        }
        ScmDomainKind::ApiCredits => {
            let quantity = p.api_credit_quantity.unwrap_or_default();
            ensure(
                quantity > 0,
                "invalid_input",
                "Choose a positive API credit quantity.",
            )?;
            json!({"kind":"api_credits.v1","version":1,"payload":{"quantity":quantity,"key":{"mode":"new"}}})
        }
    };
    let mut selection =
        json!({"option_id":p.option_id,"settlement":{"schema":a.mechanism.wire_id()}});
    // Payments and introductions use SCM's selection_only proposal with no escrow fields.
    let mut proposal = json!({"fields":{}});
    if a.mechanism == ScmSettlementMechanism::AlkahestV1 {
        let network = p
            .escrow_network
            .filter(|n| n.live_escrow_supported())
            .ok_or_else(|| {
                ArkhaiError::coded(
                    "unpinned_contract",
                    "Choose a network with a pinned escrow.",
                )
            })?;
        let expiry = p
            .expiration_unix
            .filter(|t| *t > 0)
            .ok_or_else(|| ArkhaiError::coded("invalid_input", "Missing escrow expiry."))?;
        selection["expiration_unix"] = expiry.into();
        let chain = if network.is_testnet() {
            "base_sepolia"
        } else {
            "ethereum"
        };
        proposal = json!({"chain_name":chain,"escrow_address":network.escrow_contract(),"expiration_unix":expiry,
            "literal_fields":{"token":network.usdc_address()},"fields":{}});
    } else if a.mechanism == ScmSettlementMechanism::ArkhaiPaymentsV1
        && let Some(account) = p.payer_account
    {
        selection["settlement"]["payer_account"] = account.into();
    }
    if let Some(amount) = p.initial_amount {
        proposal["fields"]["amount"] = amount.to_string().into();
    }
    let body = json!({"listing_id":a.listing_id,"buyer_principal":signer.principal(),"provision_terms":provision_terms,
        "proposal":proposal,"settlement_selection":selection,"buyer_agent_url":""});
    let v = send_storefront_json(
        signer,
        peer,
        transport,
        "/api/v1/negotiate/new",
        "negotiate_new",
        Some(&a.listing_id),
        Some((&a.request_id, body)),
    )
    .await?;
    negotiation(v, None)
}

pub async fn negotiate_storefront_continue(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    neg_id: &str,
    action: &str,
    request_id: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<StorefrontNegotiateResult, ArkhaiError> {
    ensure(
        matches!(action, "accept" | "exit"),
        "invalid_input",
        "Choose accept or exit.",
    )?;
    let body = json!({"action":action,"buyer_principal":signer.principal()});
    let v = send_storefront_json(
        signer,
        peer,
        transport,
        &format!("/api/v1/negotiate/{neg_id}"),
        "negotiate_continue",
        Some(neg_id),
        Some((request_id, body)),
    )
    .await?;
    negotiation(v, Some(neg_id))
}

pub struct StorefrontSettleParams<'a> {
    pub negotiation_id: &'a str,
    pub mechanism: ScmSettlementMechanism,
    pub request_id: &'a str,
    pub escrow_uid: Option<&'a str>,
    pub buyer_evm_address: Option<&'a str>,
}

pub struct StorefrontSettleResult {
    pub status: String,
    pub retryable: bool,
    pub obligation_ref: Option<String>,
    pub reservation_id: Option<String>,
    pub api_base_url: Option<String>,
    pub api_token: Option<Zeroizing<String>>,
    pub note: Option<String>,
}

fn settlement(mut v: Value) -> Result<StorefrontSettleResult, ArkhaiError> {
    let token = v.pointer_mut("/tenant_credentials/secret").map(Value::take);
    let token = token.or_else(|| v.get_mut("api_token").map(Value::take));
    let api_token = match token {
        Some(Value::String(s)) if !s.is_empty() => Some(Zeroizing::new(s)),
        _ => None,
    };
    let note = field(&v, "note")
        .or_else(|| field(&v, "reason"))
        .filter(|s| {
            !api_token
                .as_ref()
                .is_some_and(|token| s.contains(token.as_str()))
        });
    Ok(StorefrontSettleResult {
        status: field(&v, "status").ok_or_else(invalid_response)?,
        retryable: v["retryable"].as_bool().unwrap_or(false),
        obligation_ref: field(&v, "obligation_ref").or_else(|| field(&v, "settlement_ref")),
        reservation_id: field(&v, "reservation_id")
            .or_else(|| field(&v, "capacity_reservation_id")),
        api_base_url: field(&v["tenant_credentials"], "base_url")
            .or_else(|| field(&v, "api_base_url")),
        api_token,
        note,
    })
}

pub async fn settle_storefront_deal(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    p: &StorefrontSettleParams<'_>,
    transport: ArkhaiTransport<'_>,
) -> Result<StorefrontSettleResult, ArkhaiError> {
    let mut body = json!({"negotiation_id":p.negotiation_id,"buyer_principal":signer.principal()});
    let id = if p.mechanism == ScmSettlementMechanism::AlkahestV1 {
        let address = p.buyer_evm_address.unwrap_or_default();
        ensure(
            crate::vault::is_valid_evm_address(address),
            "invalid_input",
            "Invalid buyer address.",
        )?;
        body["buyer_evm_address"] = address.into();
        p.escrow_uid
            .ok_or_else(|| ArkhaiError::coded("invalid_input", "Missing escrow UID."))?
    } else {
        p.negotiation_id
    };
    settlement(
        send_storefront_json(
            signer,
            peer,
            transport,
            &format!("/api/v1/settle/{id}"),
            "settle_escrow",
            Some(id),
            Some((p.request_id, body)),
        )
        .await?,
    )
}

pub async fn get_storefront_settle_status(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    settlement_id: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<StorefrontSettleResult, ArkhaiError> {
    settlement(
        send_storefront_json(
            signer,
            peer,
            transport,
            &format!("/api/v1/settle/{settlement_id}/status"),
            "settle_status",
            Some(settlement_id),
            None,
        )
        .await?,
    )
}

pub async fn submit_vm_lifecycle(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    neg_id: &str,
    command_kind: &str,
    stop_rule: ScmStopRule,
    operation_key: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<Value, ArkhaiError> {
    let body = json!({"operation_key":operation_key,"kind":command_kind,"settles_through":stop_rule.wire_id()});
    send_storefront_json(
        signer,
        peer,
        transport,
        &format!("/api/v1/negotiations/{neg_id}/lifecycle"),
        "lifecycle_peer",
        Some(neg_id),
        Some((operation_key, body)),
    )
    .await
}

pub async fn read_vm_lifecycle(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    neg_id: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<Value, ArkhaiError> {
    send_storefront_json(
        signer,
        peer,
        transport,
        &format!("/api/v1/negotiations/{neg_id}/lifecycle"),
        "lifecycle_buyer_read",
        Some(neg_id),
        None,
    )
    .await
}

pub fn validate_obligation_ref(s: &str) -> Result<(), ArkhaiError> {
    ensure(
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "invalid_input",
        "Expected a 64-character lowercase hexadecimal obligation reference.",
    )
}

pub struct ContactReveal {
    pub obligation_ref: String,
    pub counterparty_contact: BTreeMap<String, String>,
    pub agreed_context: Value,
    pub deleted: bool,
}

fn reveal(mut v: Value, id: &str) -> Result<ContactReveal, ArkhaiError> {
    let deleted = v["code"] == "introduction_payloads_deleted" || v["deleted"] == true;
    if deleted {
        return Ok(ContactReveal {
            obligation_ref: id.into(),
            counterparty_contact: BTreeMap::new(),
            agreed_context: Value::Null,
            deleted,
        });
    }
    ensure(
        v["obligation_ref"] == id,
        "invalid_response",
        "Introduction does not match this agreement.",
    )?;
    let counterparty_contact =
        serde_json::from_value(v["counterparty_contact"].take()).map_err(|_| invalid_response())?;
    let agreed_context = v
        .get_mut("agreed_context")
        .map(Value::take)
        .or_else(|| {
            v.pointer_mut("/introduction/agreed_context")
                .map(Value::take)
        })
        .unwrap_or_default();
    Ok(ContactReveal {
        obligation_ref: id.into(),
        counterparty_contact,
        agreed_context,
        deleted,
    })
}

pub async fn start_contact_introduction(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    neg_id: &str,
    obligation_ref: &str,
    contact_payload: BTreeMap<String, String>,
    transport: ArkhaiTransport<'_>,
) -> Result<ContactReveal, ArkhaiError> {
    validate_obligation_ref(obligation_ref)?;
    ensure(
        (1..=8).contains(&contact_payload.len())
            && contact_payload.iter().all(|(k, v)| {
                !k.trim().is_empty() && !v.trim().is_empty() && v.chars().count() <= 512
            }),
        "invalid_input",
        "Invalid contact details.",
    )?;
    let body = json!({"negotiation_id":neg_id,"obligation_ref":obligation_ref,"contact_payload":contact_payload});
    reveal(
        send_storefront_json(
            signer,
            peer,
            transport,
            "/api/v1/introductions",
            "introduction_start",
            Some(obligation_ref),
            Some((&Uuid::new_v4().to_string(), body)),
        )
        .await?,
        obligation_ref,
    )
}

pub async fn read_contact_introduction(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    obligation_ref: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<ContactReveal, ArkhaiError> {
    validate_obligation_ref(obligation_ref)?;
    reveal(
        send_storefront_json(
            signer,
            peer,
            transport,
            &format!("/api/v1/introductions/{obligation_ref}"),
            "introduction_read",
            Some(obligation_ref),
            None,
        )
        .await?,
        obligation_ref,
    )
}

pub async fn end_contact_introduction(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    neg_id: &str,
    obligation_ref: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<Value, ArkhaiError> {
    validate_obligation_ref(obligation_ref)?;
    let body = json!({"negotiation_id":neg_id});
    send_storefront_json(
        signer,
        peer,
        transport,
        &format!("/api/v1/introductions/{obligation_ref}/end"),
        "introduction_end",
        Some(obligation_ref),
        Some((&Uuid::new_v4().to_string(), body)),
    )
    .await
}

pub async fn create_storefront_listing(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    listing: &ScmSellerListingRecord,
    transport: ArkhaiTransport<'_>,
) -> Result<Value, ArkhaiError> {
    let source = peer
        .capacity_source
        .ok_or_else(|| ArkhaiError::coded("invalid_input", "Choose capacity."))?;
    let compute = listing.domain_kind == ScmDomainKind::Compute;
    let resource = if compute {
        json!({"title":listing.title,"offering_mode":listing.offering_mode.wire(),
            "gpu_model":listing.gpu_model,"gpu_count":listing.gpu_count})
    } else {
        json!({"kind":"api_credits.v1","service_name":listing.title,
            "capacity_site_id":source["site_id"],"resource_id":source["resource_id"]})
    };
    let mut options = Vec::new();
    for mechanism in &listing.mechanisms {
        let option = peer
            .settlement_options
            .iter()
            .find(|o| o["settlement"]["schema"] == mechanism.wire_id())
            .ok_or_else(|| {
                ArkhaiError::coded("invalid_input", "Supply the selected settlement terms.")
            })?;
        if compute && *mechanism != ScmSettlementMechanism::ContactExchangeV1 {
            let price = &option["price"];
            let rate = &price["rates"][0];
            let scale = match price["asset"].as_str() {
                Some("USD/2") => 1,
                Some("USD/6") => 10_000,
                _ => 0,
            };
            let amount = (u128::from(listing.hourly_cents) * scale).to_string();
            ensure(
                scale > 0 && rate["per"] == "hour" && rate["value"] == amount,
                "invalid_input",
                "The settlement price must match the hourly rate.",
            )?;
        }
        options.push(option);
    }
    ensure(
        !options.is_empty(),
        "invalid_input",
        "Choose settlement terms for the listing.",
    )?;
    let body = json!({"listing_resource":resource,"settlement_options":options,"capacity_source":source,
        "paused":listing.status == ScmSellerListingStatus::Paused});
    send_storefront_json(
        signer,
        peer,
        transport,
        "/api/v1/listings/create",
        "create_listing",
        None,
        Some((&listing.request_id, body)),
    )
    .await
}

pub async fn mutate_storefront_listing(
    signer: &ScmEd25519Signer,
    peer: &StorefrontPeer<'_>,
    listing_id: &str,
    action: &str,
    transport: ArkhaiTransport<'_>,
) -> Result<Value, ArkhaiError> {
    let op = match action {
        "pause" => "admin_pause_listing",
        "resume" => "admin_resume_listing",
        "close" => "close_listing",
        _ => {
            return Err(ArkhaiError::coded(
                "invalid_input",
                "Choose pause, resume or close.",
            ));
        }
    };
    send_storefront_json(
        signer,
        peer,
        transport,
        &format!("/api/v1/listings/{listing_id}/{action}"),
        op,
        Some(listing_id),
        Some((&Uuid::new_v4().to_string(), json!({}))),
    )
    .await
}
