//! Pure Arkhai SCM v0.5.0 transport, vault, escrow broadcast, storefront negotiation,
//! listing publication, and validation helpers extracted from `cloak-desktop`.

use chrono::{DateTime, Utc};
use cloak_core::app_platform::reject_symlink_path;
use cloak_core::arkhai::identity::load_signer;
use cloak_core::arkhai::{
    ScmAgreementStage as Stage, ScmDomainKind as Dom, ScmOfferingMode as Off,
    ScmSellerListingStatus as LSt, ScmSettlementMechanism as Mech, *,
};
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey as ZeroizingString};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{SecretStore, with_file_lock};
use cloak_core::vault::WalletKind;
use cloak_pack_sdk::json_util::vs;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub type Shape = Option<(u32, u32, u32)>;

pub const MECHS: &[(Mech, &str)] = &[
    (Mech::AlkahestV1, "Alkahest"),
    (Mech::ArkhaiPaymentsV1, "Fiat"),
    (Mech::ContactExchangeV1, "Contact Intro"),
];
pub const HOURS: &[(u32, &str)] = &[(2, "2 h"), (4, "4 h"), (8, "8 h")];
pub const MODES: &[(bool, &str)] = &[(false, "Sim"), (true, "Live")];
pub const NETS: &[(ArkhaiNetwork, &str)] = &[
    (ArkhaiNetwork::EthereumMainnet, "Ethereum (1)"),
    (ArkhaiNetwork::BaseSepolia, "Base Sepolia"),
    (ArkhaiNetwork::BaseMainnet, "Base RO"),
];
pub const DOMS: &[(Option<Dom>, &str)] = &[
    (None, "All"),
    (Some(Dom::Compute), "Compute"),
    (Some(Dom::ApiCredits), "API Credits"),
];
pub const VRAMS: &[(u32, &str)] = &[(24, "24 GB"), (80, "80 GB"), (141, "141 GB")];
pub const SHAPES: &[(Shape, &str)] = &[
    (None, "Default"),
    (Some((4, 16, 80)), "4c·16G·80G"),
    (Some((16, 64, 250)), "16c·64G·250G"),
];
pub const STOPS: &[(ScmStopRule, &str)] = &[
    (ScmStopRule::StartedPeriod, "Started Period"),
    (ScmStopRule::LastBoundary, "Last Boundary"),
    (ScmStopRule::Stop, "Stop"),
];
pub const CREDITS: &[(u64, &str)] = &[(100, "100"), (1000, "1k"), (10000, "10k")];
pub const GPUS: &[(ArkhaiGpu, &str)] = &[
    (ArkhaiGpu::A100, "A100"),
    (ArkhaiGpu::H100, "H100"),
    (ArkhaiGpu::H200, "H200"),
    (ArkhaiGpu::B200, "B200"),
];
pub const BOUNTIES: &[(u64, &str)] = &[(2_500, "$25"), (4_000, "$40"), (10_000, "$100")];
pub const SELL_DOMS: &[(bool, &str)] = &[(false, "Compute"), (true, "API Credits")];
pub const OFFERINGS: &[(Off, &str)] = &[
    (Off::Vm, "VM"),
    (Off::BareMetal, "Bare Metal"),
    (Off::Container, "Container"),
    (Off::ApiCredits, "API Credits"),
];
pub const SELLER_ACTS: [(&str, &str); 3] = [
    ("draft", "Save Draft"),
    ("publish", "Publish to Registry"),
    ("create", "Create on Storefront"),
];
pub const IN_USE_MSG: &str = "Keep records while transactions, agreements or listings are present.";

pub struct ArkhaiNet {
    pub dir: PathBuf,
    pub profile: SecurityProfile,
    pub proxy: Option<String>,
}

pub struct NegotiateRequest {
    pub ag: ScmAgreementRecord,
    pub pins: Vec<ScmPrincipal>,
    pub opt: String,
    pub net: ArkhaiNetwork,
    pub opts: Value,
    pub payer: Option<String>,
    pub api_credit_quantity: Option<u64>,
}

pub struct AgreementActionRequest {
    pub ag: ScmAgreementRecord,
    pub id: String,
    pub act: &'static str,
    pub pins: Vec<ScmPrincipal>,
    pub contact: Option<BTreeMap<String, String>>,
    pub esc: Option<String>,
    pub wallet: Option<String>,
}

impl ArkhaiNet {
    pub fn tr(&self) -> ArkhaiTransport<'_> {
        ArkhaiTransport {
            security_profile: self.profile,
            offline: false,
            tor_socks_proxy: self.proxy.as_deref(),
            allow_loopback_http: false,
        }
    }

    pub fn signer(&self) -> Result<ScmEd25519Signer, ArkhaiError> {
        let msg = "Create an Ed25519 ID in Market first.";
        load_signer(&self.dir)?.ok_or_else(|| ArkhaiError::coded("identity_required", msg))
    }

    pub fn peer<'a>(&self, url: &'a str, pins: &'a [ScmPrincipal]) -> StorefrontPeer<'a> {
        StorefrontPeer {
            base_url: url,
            expected_principals: pins,
            ..Default::default()
        }
    }

    pub async fn broadcast_deal(
        self,
        deal: AlkahestDeal,
        operation_id: String,
        addr: String,
        rpc: Option<String>,
        ful: Option<String>,
        verified: bool,
    ) -> Result<String, ArkhaiError> {
        let id = &deal.deal_id;
        let _g = ArkhaiLiveDealGuard::acquire(&self.dir, id)?;
        let j = ArkhaiJournal::open(&self.dir)?;
        let c = j.config()?;
        if j.get_deal(id)? != deal
            || !c.live_mode
            || c.network != deal.network
            || c.custom_rpc_url != rpc
        {
            return Err(ArkhaiError::coded("deal_changed", "Open a new review."));
        }
        let private_key_hex = open_vault(&self.dir, true, |st| {
            if st.wallet_address_for_kind(WalletKind::Arkhai) != Some(addr.as_str()) {
                return Err("Wallet changed.".into());
            }
            st.wallet_signing_key_for_kind(WalletKind::Arkhai)
                .ok_or_else(|| "Missing key.".into())
        })
        .map_err(|_| ArkhaiError::coded("wallet_unavailable", "Unlock the reviewed wallet."))?;
        let transport = self.tr();
        let network = deal.network;
        let custom_rpc = rpc.as_deref();
        let expected_address = addr.as_str();
        let t = &deal.terms;
        let arbiter_kind = deal.arbiter_kind;
        let now = Utc::now();
        let escrow_uid = deal.escrow_uid.as_deref().unwrap_or_default();
        match operation_id.as_str() {
            "arkhai.erc7730_lock.v3" => {
                if deal.step_a_approved_at_utc.is_none() {
                    j.approve_step_a(id, &t.approval_digest_a, now)?;
                }
                let (rev, amount_micro_usd, expiration_unix) =
                    j.validate_live_lock_ready(id, &t.approval_digest_b, verified, now)?;
                let demand = evm::build_demand_commitment_bytes(
                    id,
                    &t.approval_digest_a,
                    &t.approval_digest_b,
                    arbiter_kind,
                    &addr,
                )?;
                let req = LiveEscrowBroadcastRequest {
                    network,
                    custom_rpc,
                    private_key_hex,
                    expected_address,
                    arbiter_kind,
                    demand_bytes: &demand,
                    amount_micro_usd,
                    expiration_unix,
                    transport,
                };
                j.submit_escrow(&rev, req).await?;
            }
            "arkhai.erc7730_reclaim.v3" => {
                if dl_past(&t.reclaim_deadline_utc, now) != Some(true) || uid(escrow_uid).is_none()
                {
                    let m = "Check deadline and escrow UID.";
                    return Err(ArkhaiError::coded("invalid_transition", m));
                }
                let req = LiveReclaimBroadcastRequest {
                    network,
                    custom_rpc,
                    private_key_hex,
                    expected_address,
                    escrow_uid,
                    transport,
                };
                j.submit_reclaim(&deal, req).await?;
            }
            "arkhai.erc7730_arbitrate.v3" => {
                let fulfillment_uid = ful
                    .as_deref()
                    .and_then(uid)
                    .ok_or_else(|| ArkhaiError::coded("invalid_input", "Missing UID."))?;
                let demand = build_raw_demand_commitment_bytes(
                    id,
                    &t.approval_digest_a,
                    &t.approval_digest_b,
                );
                let req = LiveArbiterReleaseRequest {
                    network,
                    custom_rpc,
                    private_key_hex,
                    expected_address,
                    arbiter_kind,
                    escrow_uid,
                    fulfillment_uid,
                    demand_bytes: &demand,
                    decision: true,
                    transport,
                };
                j.submit_arbiter_release(&deal, req).await?;
            }
            _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
        }
        let u = j.get_deal(id)?;
        let st = u.broadcast_status.as_deref().unwrap_or_default();
        let tx = u.latest_tx().unwrap_or_default();
        let eu = u.escrow_uid.as_deref().unwrap_or("unavailable");
        Ok(format!("{st} · {tx} · escrow UID {eu}"))
    }

    pub async fn negotiate_new(
        self,
        req: NegotiateRequest,
    ) -> Result<ScmAgreementRecord, ArkhaiError> {
        let NegotiateRequest {
            ag,
            pins,
            opt,
            net,
            opts,
            payer,
            api_credit_quantity,
        } = req;
        let sg = self.signer()?;
        let orig = DateTime::parse_from_rfc3339(&ag.updated_at_utc)
            .map_err(|_| ArkhaiError::coded("invalid_input", "Invalid timestamp."))?
            .timestamp() as u64;
        let mut peer = self.peer(&ag.storefront_url, &pins);
        peer.request_origin = Some(orig);
        let params = StorefrontNegotiateParams {
            agreement: &ag,
            option_id: &opt,
            escrow_network: Some(net),
            expiration_unix: Some(orig + 3600 * (1 + u64::from(ag.duration_hours))),
            initial_amount: None,
            ssh_public_key: opts["ssh_public_key"].as_str(),
            payer_account: payer.as_deref(),
            api_credit_quantity,
        };
        ArkhaiJournal::open(&self.dir)?.upsert_agreement(ag.clone())?;
        let res = negotiate_storefront_new(&sg, &peer, &params, self.tr()).await?;
        Ok(save_neg(ag, res))
    }

    pub async fn execute_agreement_action(
        self,
        req: AgreementActionRequest,
    ) -> Result<
        (
            ScmAgreementRecord,
            Option<ZeroizingString>,
            Option<ZeroizingString>,
        ),
        ArkhaiError,
    > {
        let AgreementActionRequest {
            mut ag,
            id,
            act,
            pins,
            contact,
            esc,
            wallet,
        } = req;
        let sg = self.signer()?;
        let tr = self.tr();
        let key = format!("{}-{act}", ag.request_id);
        let (mut tok, mut rev) = (None, None);
        let url = ag.storefront_url.clone();
        let peer = self.peer(&url, &pins);
        match act {
            "accept" | "exit" => {
                let res = negotiate_storefront_continue(&sg, &peer, &id, act, &key, tr).await?;
                ag = save_neg(ag, res);
                if act == "exit" {
                    ag.stage = Stage::Stopped;
                }
            }
            "settle" | "recover" => {
                let res = if act == "recover" {
                    let tgt = if ag.mechanism == Mech::AlkahestV1 {
                        esc.as_deref().unwrap_or(&id)
                    } else {
                        &id
                    };
                    get_storefront_settle_status(&sg, &peer, tgt, tr).await?
                } else {
                    let p = StorefrontSettleParams {
                        negotiation_id: &id,
                        mechanism: ag.mechanism,
                        request_id: &key,
                        escrow_uid: esc.as_deref(),
                        buyer_evm_address: wallet.as_deref(),
                    };
                    ag.stage = Stage::Settling;
                    ArkhaiJournal::open(&self.dir)?.upsert_agreement(ag.clone())?;
                    settle_storefront_deal(&sg, &peer, &p, tr).await?
                };
                let ok = |s: &String| {
                    !res.api_token
                        .as_ref()
                        .is_some_and(|t| s.contains(t.as_str()))
                };
                ag.reservation_id = res.reservation_id.filter(ok).or(ag.reservation_id);
                ag.obligation_ref = res.obligation_ref.filter(ok).or(ag.obligation_ref);
                ag.api_base_url = res.api_base_url.filter(ok).or(ag.api_base_url);
                ag.stage = match res.status.to_ascii_lowercase().as_str() {
                    "failed" | "reverted" if !res.retryable => Stage::Failed,
                    "stopped" => Stage::Stopped,
                    "introduction_ready" => Stage::IntroductionReady,
                    "settled" | "active" | "fulfilled" | "completed" | "success"
                    | "provisioned" | "reserved" => Stage::Active,
                    _ if res.api_token.is_some() => Stage::Active,
                    _ => Stage::Settling,
                };
                if ag.mechanism != Mech::ContactExchangeV1 && ag.domain_kind != Dom::ApiCredits {
                    ag.last_status_note = res.note.filter(ok);
                }
                if ag.domain_kind == Dom::ApiCredits {
                    tok = res.api_token;
                }
            }
            "start" | "read" | "end" => {
                let ob = ag.obligation_ref.as_deref().unwrap_or_default();
                if act == "end" {
                    let rep = end_contact_introduction(&sg, &peer, &id, ob, tr).await?;
                    if rep["ok"] == false || rep["deleted"] == false {
                        let m = "Check the introduction.";
                        return Err(ArkhaiError::coded("delete_unconfirmed", m));
                    }
                    ag.contact_redacted = true;
                } else {
                    let res = match contact {
                        Some(f) => start_contact_introduction(&sg, &peer, &id, ob, f, tr).await?,
                        None => read_contact_introduction(&sg, &peer, ob, tr).await?,
                    };
                    ag.contact_redacted = res.deleted;
                    if !res.deleted {
                        ag.stage = Stage::IntroductionReady;
                        let txt = res
                            .counterparty_contact
                            .into_iter()
                            .take(8)
                            .map(|(k, v)| format!("{k} = {v}"))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        rev = Some(ZeroizingString::new(txt));
                    }
                }
                if ag.contact_redacted {
                    ArkhaiJournal::open(&self.dir)?
                        .mark_agreement_contact_redacted(&ag.agreement_id, Utc::now())?;
                    ag.stage = Stage::Completed;
                }
            }
            "stop" | "lifecycle" => {
                let res = if act == "stop" {
                    submit_vm_lifecycle(&sg, &peer, &id, "stop", ag.stop_rule, &key, tr).await?
                } else {
                    read_vm_lifecycle(&sg, &peer, &id, tr).await?
                };
                let st = vs(&res, &["status", "state"]);
                if matches!(st.as_deref(), Some("stopped" | "terminated" | "completed")) {
                    ag.stage = Stage::Stopped;
                }
                ag.last_status_note = vs(&res, &["note", "message"]).or(st);
            }
            _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
        }
        Ok((ag, tok, rev))
    }

    pub async fn publish(
        self,
        mut l: ScmSellerListingRecord,
        reg: bool,
        extra: Value,
        pins: Vec<ScmPrincipal>,
    ) -> Result<ScmSellerListingRecord, ArkhaiError> {
        let sg = self.signer()?;
        let tr = self.tr();
        let api = l.domain_kind == Dom::ApiCredits;
        let src = extra.get("capacity_source").cloned().unwrap_or_else(
            || json!({"kind": "local", "site_id": "local", "resource_id": l.local_id}),
        );
        let opts = extra["settlement_options"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| {
                l.mechanisms
                    .iter()
                    .map(|m| {
                        let mut o = json!({
                            "option_id": m.wire_id(),
                            "settlement": {"schema": m.wire_id()}
                        });
                        if !api && *m != Mech::ContactExchangeV1 {
                            let r = json!({"per": "hour", "value": l.hourly_cents.to_string()});
                            o["price"] = json!({"asset": "USD/2", "rates": [r]});
                        }
                        o
                    })
                    .collect()
            });
        ArkhaiJournal::open(&self.dir)?.upsert_seller_listing(l.clone())?;
        let res = if reg {
            let res_o = if api {
                json!({
                    "kind": "api_credits.v1",
                    "service_name": l.title,
                    "capacity_site_id": src["site_id"],
                    "resource_id": src["resource_id"]
                })
            } else {
                json!({
                    "title": l.title,
                    "offering_mode": off_name(l.offering_mode),
                    "gpu_model": l.gpu_model,
                    "gpu_count": l.gpu_count
                })
            };
            let mut body = json!({"listing_resource": res_o, "settlement_options": opts});
            if let Some(u) = extra["storefront_url"].as_str().and_then(pub_url) {
                body["storefront_url"] = u.into();
            }
            let mk = || RegistryPublishRequest {
                registry_url: &l.target_url,
                pinned_principals: &pins,
                write_token: None,
                listing_body: &body,
                request_id: &l.request_id,
                now: Utc::now(),
                transport: tr,
            };
            let v = validate_registry_publish(&sg, mk()).await?;
            if v["valid"] == false || v["ok"] == false {
                return Err(ArkhaiError::coded(
                    "invalid_listing",
                    "Review listing terms.",
                ));
            }
            publish_registry_listing(&sg, mk()).await?
        } else {
            let mut peer = self.peer(&l.target_url, &pins);
            peer.capacity_source = Some(&src);
            peer.settlement_options = &opts;
            create_storefront_listing(&sg, &peer, &l, tr).await?
        };
        let keys = &["listing_id", "id"];
        let rem = vs(&res, keys)
            .or_else(|| vs(&res["listing"], keys))
            .ok_or_else(|| ArkhaiError::coded("invalid_response", "Missing listing ID."))?;
        l.remote_listing_id = Some(rem);
        l.status = LSt::Published;
        Ok(l)
    }
}

pub fn open_vault<T>(
    dir: &Path,
    existing: bool,
    f: impl FnOnce(&mut EncryptedCredentialStore) -> Result<T, String>,
) -> Result<T, String> {
    let path = dir.join("credentials.enc");
    reject_symlink_path(&path).map_err(|_| "Refusing symlinked credential store.".to_owned())?;
    with_file_lock(&path, || {
        let sec = SecretStore::new(dir);
        let res = if existing {
            EncryptedCredentialStore::open_existing(&path, sec)
        } else {
            EncryptedCredentialStore::open(&path, sec)
        }
        .map_err(|e| e.to_string())
        .and_then(|mut st| f(&mut st));
        Ok::<_, std::io::Error>(res)
    })
    .map_err(|_| "Could not lock credential store.".to_owned())?
}

pub fn net_err(e: ArkhaiError) -> String {
    match e.code() {
        "registry_redirect" => {
            let st = if e.to_string().contains("HTTP 308") {
                "HTTP 308"
            } else {
                "Redirect"
            };
            let u = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
            format!("{st} during rollout. Try {u} or add a v0.5.0 HTTPS registry.")
        }
        "identity_required" => "Create an Ed25519 ID in Market first.".into(),
        "insufficient_balance" | "insufficient_gas" => {
            "Check the wallet’s ETH and USDC balances.".into()
        }
        "wallet_unavailable" => "Unlock the reviewed wallet and refresh.".into(),
        "deal_changed" => "Deal changed. Open a new review.".into(),
        code => format!("Arkhai request failed ({code}). Check status before retrying."),
    }
}

pub fn read_wallet_addr(dir: &Path) -> Result<Option<String>, String> {
    let path = dir.join("credentials.enc");
    let Some(bytes) = EncryptedCredentialStore::read_sealed_if_present(&path)
        .map_err(|_| "Cannot read saved credentials.")?
    else {
        return Ok(None);
    };
    let store = SecretStore::new(dir);
    if cfg!(unix) && store.legacy_local_key_path().try_exists().unwrap_or(true) {
        return Err("Finish migrating the legacy Cloak key before checking the wallet.".into());
    }
    let v = EncryptedCredentialStore::open_from_bytes(path, store, &bytes)
        .map_err(|_| "Unlock your credential store to check the Arkhai wallet.")?;
    Ok(v.wallet_address_for_kind(WalletKind::Arkhai)
        .map(str::to_owned))
}

pub fn pub_url(raw: &str) -> Option<String> {
    let u = evm::validate_https_endpoint(raw, false).ok()?;
    (u.query().is_none() && u.fragment().is_none())
        .then(|| u.as_str().trim_end_matches('/').to_owned())
}

pub fn uid(raw: &str) -> Option<&str> {
    let s = raw.trim();
    let h = s.strip_prefix("0x")?;
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

pub fn gpu_ttl(r: &str, c: u32, g: ArkhaiGpu) -> String {
    format!("{r} · {c} × {}", g.as_str())
}

pub fn deal_ttl(t: &DealTerms) -> String {
    format!(
        "{} ({} h)",
        gpu_ttl(&t.reference, t.gpu_count, t.gpu),
        t.hours
    )
}

pub fn in_use(s: &ArkhaiSnapshot) -> bool {
    s.action_graph.in_flight_tx_count > 0
        || !s.agreements.is_empty()
        || !s.seller_listings.is_empty()
}

pub fn verify_pin(d: &AlkahestDeal, lbl: &str) -> Result<(), String> {
    let a = d
        .escrow_contract
        .as_deref()
        .or_else(|| d.network.escrow_contract())
        .unwrap_or("");
    let bad_e = !d
        .network
        .escrow_contract()
        .is_some_and(|p| p.eq_ignore_ascii_case(a));
    let bad_a = d.arbiter_address.as_ref().is_some_and(|x| {
        !d.network
            .arbiter_address(d.arbiter_kind)
            .is_some_and(|p| p.eq_ignore_ascii_case(x))
    });
    if bad_e || bad_a {
        return Err("The escrow or arbiter address changed. Review the deal again.".into());
    }
    verify_arkhai_contract(d.network.chain_id(), a, true)
        .map(|_| ())
        .map_err(|e| format!("{lbl} contract pin check refused: {e}"))
}

pub fn dl_past(raw: &str, now: DateTime<Utc>) -> Option<bool> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| now >= d.with_timezone(&Utc))
}

pub fn off_name(m: Off) -> &'static str {
    match m {
        Off::Vm => "vm",
        Off::BareMetal => "bare_metal",
        Off::Container => "container",
        Off::ApiCredits => "api_credits",
    }
}

pub fn nid() -> String {
    Uuid::new_v4().simple().to_string()
}

pub fn contact_map(raw: &str) -> Option<BTreeMap<String, String>> {
    let m: BTreeMap<String, String> = if raw.starts_with('{') {
        serde_json::from_str(raw).ok()?
    } else {
        let (k, v) = raw.split_once('=').unwrap_or(("contact", raw));
        BTreeMap::from([(k.trim().into(), v.trim().into())])
    };
    let ok = (1..=8).contains(&m.len())
        && m.iter().all(|(k, v)| {
            !k.trim().is_empty()
                && k.len() <= 64
                && !v.trim().is_empty()
                && v.chars().count() <= 512
        });
    ok.then_some(m)
}

pub fn save_neg(mut ag: ScmAgreementRecord, r: StorefrontNegotiateResult) -> ScmAgreementRecord {
    ag.negotiation_id = Some(r.negotiation_id);
    ag.agreed_amount_display = r.agreed_amount_display.or(ag.agreed_amount_display);
    ag.obligation_ref = r.obligation_ref.or(ag.obligation_ref);
    ag.stage = match r.status.to_ascii_lowercase().as_str() {
        "accept" | "accepted" | "agreed" => Stage::Accepted,
        "exit" | "exited" | "rejected" | "declined" => Stage::Stopped,
        "failed" | "expired" => Stage::Failed,
        _ => Stage::Negotiating,
    };
    ag
}
