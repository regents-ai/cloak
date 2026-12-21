//! SCM registry discovery and publication over HTTPS or Tor. Only public, unfiltered results enter the shared price cache.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::evm::{
    ArkhaiTransport, build_arkhai_http_client, require_arkhai_transport_posture, require_direct_https_posture, validate_https_endpoint,
};
use super::identity::*;
use super::{ArkhaiError, ArkhaiGpu, checked_escrow_total_cents, ensure, usd_cents};
use crate::{privacy_shield::PrivacyShield, security_profile::SecurityProfile, taskmarket::scan_brief_for_prompt_injection};

pub const DEFAULT_ARKHAI_REGISTRY_URL: &str = "https://registry.arkhai.io";
pub const DEFAULT_ARKHAI_WEBAPP_LOGIN_URL: &str = "https://compute.arkhai.io/#login";
pub const FILTER_SPEC_PATH: &str = "/filter-spec";
pub const FILTER_SPEC_ETAG_PARAM: &str = "filter_spec_etag";
pub const MAX_CONFIGURED_REGISTRIES: usize = 8;
const CACHE_TTL_SECS: i64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmDomainKind {
    #[serde(alias = "compute.market")] Compute,
    #[serde(alias = "api_credits", alias = "api_credits.v1")] ApiCredits,
}

impl ScmDomainKind {
    pub fn schema_id(self) -> &'static str {
        match self { Self::Compute => "compute.market", Self::ApiCredits => "api_credits" }
    }
    pub fn parse(s: &str) -> Option<Self> { Self::deserialize(Value::String(s.into())).ok() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmOfferingMode {
    Vm,
    #[serde(alias = "bare_metal", alias = "bare-metal")] BareMetal,
    Container,
    #[serde(alias = "api_credits")] ApiCredits,
}

impl ScmOfferingMode {
    pub fn parse(s: &str) -> Option<Self> { Self::deserialize(Value::String(s.into())).ok() }
    pub(super) fn wire(self) -> &'static str {
        match self { Self::Vm => "vm", Self::BareMetal => "bare_metal", Self::Container => "container", Self::ApiCredits => "api_credits" }
    }
}

fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmRegistryEntry {
    #[serde(alias = "registryUrl")] pub url: String,
    #[serde(default)] pub label: Option<String>,
    #[serde(default)] pub authority_name: Option<String>,
    #[serde(default)] pub pinned_principals: Vec<ScmPrincipal>,
    #[serde(default)] pub schema_id: Option<String>,
    #[serde(default = "default_true")] pub enabled: bool,
    #[serde(default)] pub filter_spec_etag: Option<String>,
}

impl ScmRegistryEntry {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.trim().trim_end_matches('/').into(), label: None, authority_name: None,
            pinned_principals: Vec::new(), schema_id: None, enabled: true, filter_spec_etag: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScmDiscoveryQuery {
    pub domain: Option<ScmDomainKind>,
    pub gpu_model: Option<String>,
    pub offering_mode: Option<ScmOfferingMode>,
    pub region: Option<String>,
    pub max_asking_rate: Option<String>,
    pub asking_rate_asset: Option<String>,
    pub mechanism: Option<String>,
    pub default_hours: u32,
    pub force_refresh: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ScmDiscoveryContext<'a> {
    pub security_profile: SecurityProfile,
    pub offline: bool,
    pub now: DateTime<Utc>,
    pub allow_loopback_http: bool,
    pub read_api_key: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCatalogEntry {
    pub listing_id: String,
    pub reference: String,
    pub registry_url: String,
    pub registry_authority: Option<String>,
    pub storefront_url: Option<String>,
    pub domain_kind: ScmDomainKind,
    pub offering_mode: ScmOfferingMode,
    pub gpu_model: Option<String>,
    pub gpu_tier: Option<ArkhaiGpu>,
    pub gpu_count: u32,
    pub vcpu_count: Option<u32>,
    pub ram_gb: Option<u32>,
    pub disk_gb: Option<u32>,
    pub region: Option<String>,
    pub gpu_interconnect: Option<String>,
    pub capacity_backing: Option<String>,
    pub asking_rate_display: Option<String>,
    pub asking_rate_asset: Option<String>,
    pub hourly_vm_cents: Option<u64>,
    pub fees_cents: u64,
    pub max_hours: u32,
    pub settlement_mechanisms: Vec<String>,
    pub settlement_chains: Vec<u64>,
    pub alkahest_supported: bool,
    pub has_rate_structure: bool,
    pub has_signed_publication: bool,
    pub api_service_name: Option<String>,
    pub api_base_url: Option<String>,
    pub api_openapi_url: Option<String>,
    pub api_description: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveRegistryDescriptor {
    pub registry_url: String,
    pub name: Option<String>,
    pub domains: Vec<String>,
    pub admission: Option<String>,
    pub verified_descriptor: bool,
    #[serde(default)] pub authority_name: Option<String>,
    #[serde(default)] pub authority_principals: Vec<ScmPrincipal>,
    #[serde(default)] pub operator_identity: Option<String>,
    #[serde(default)] pub schema_id: Option<String>,
    #[serde(default)] pub schema_version: Option<String>,
    #[serde(default)] pub access_posture: Option<String>,
    #[serde(default)] pub acquisition_pointer: Option<String>,
    #[serde(default)] pub write_gated: bool,
    #[serde(default)] pub rfqs_offered: bool,
    #[serde(default)] pub rfq_retention_seconds: Option<u64>,
    #[serde(default)] pub account_issuers: Vec<String>,
    #[serde(default)] pub signature_verified: bool,
    #[serde(default)] pub filter_spec_etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveOrderbookListing {
    pub listing_id: String,
    pub reference: String,
    pub storefront_url: Option<String>,
    pub gpu: ArkhaiGpu,
    pub gpu_count: u32,
    pub hourly_vm_cents: u64,
    pub fees_cents: u64,
    pub max_hours: u32,
    pub settlement_chains: Vec<u64>,
    pub alkahest_supported: bool,
    pub canonical_quote_line: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveOrderbookSnapshot {
    pub registry_url: String,
    pub fetched_at_utc: String,
    pub from_cache: bool,
    pub descriptor: Option<LiveRegistryDescriptor>,
    pub listings: Vec<LiveOrderbookListing>,
    pub dropped_injection_count: usize,
    pub scrubbed_secret_count: usize,
    pub live_per_gpu_hourly_cents: HashMap<String, u64>,
    #[serde(default)] pub protocol_version: u8,
    #[serde(default)] pub descriptors: Vec<LiveRegistryDescriptor>,
    #[serde(default)] pub catalog_entries: Vec<ScmCatalogEntry>,
    #[serde(default)] pub registry_errors: Vec<String>,
}

#[derive(Default)]
struct Cache {
    books: Vec<(DateTime<Utc>, u32, LiveOrderbookSnapshot)>,
    filters: Vec<(String, Vec<ScmPrincipal>, String)>,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

pub fn clear_live_orderbook_cache() {
    if let Ok(mut cache) = CACHE.lock() { *cache = Cache::default(); }
}

pub fn best_live_per_gpu_hourly_cents(gpu: ArkhaiGpu, now: DateTime<Utc>) -> Option<(u64, String)> {
    let cache = CACHE.lock().ok()?;
    cache.books.iter().filter(|(at, _, _)| now.signed_duration_since(*at).num_seconds() <= CACHE_TTL_SECS)
        .filter_map(|(_, _, book)| {
            let cents = *book.live_per_gpu_hourly_cents.get(gpu.as_str())?;
            Some((cents, url::Url::parse(&book.registry_url).ok()?.host_str()?.into()))
        }).min_by_key(|(cents, _)| *cents)
}

fn label(v: &Value) -> Option<String> {
    if let Some(n) = v.as_number() { return Some(n.to_string()); }
    let raw = v.as_str()?.trim();
    let s: String = raw.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '|'))
        .take(48).collect();
    (!s.trim().is_empty() && !s.contains('@') && !s.contains("http")).then_some(s)
}

fn array(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }

fn catalog_item(v: &Value, index: usize, base: &str, authority: Option<String>, loopback: bool) -> ScmCatalogEntry {
    let r = v.get("listing_resource").or_else(|| v.get("resource")).unwrap_or(v);
    let field = |k: &str| r.get(k).unwrap_or(&v[k]);
    let count = |k| field(k).as_u64().and_then(|n| u32::try_from(n).ok());
    let url = |v: &Value| validate_https_endpoint(v.as_str()?, loopback).ok().map(|u| u.to_string());
    let api = field("kind") == "api_credits.v1" || field("schema_id") == "api_credits" || r.get("service_name").is_some();
    let gpu_model = ["gpu_model", "gpu", "gpuModel", "accelerator", "model"].iter().find_map(|k| label(field(k))).filter(|_| !api);
    let gpu_tier = gpu_model.as_deref().and_then(|s| {
        s.split(|c: char| !c.is_ascii_alphanumeric()).find_map(ArkhaiGpu::parse_case_insensitive)
    });
    let gpu_count = if gpu_model.is_none() { 0 } else { count("gpu_count").or(count("gpuCount")).or(count("count")).unwrap_or(1) };
    let listing_id = ["listing_id", "listingId", "id"].iter().find_map(|k| label(&v[*k])).unwrap_or_else(|| format!("scm-{}", index + 1));
    let reference = ["reference", "seller", "publisher_id"].iter().find_map(|k| label(&v[*k])).unwrap_or_else(|| listing_id.clone());
    let pricing = &v["pricing"];
    let flat = |cents: &[&str], dollars: &[&str]| [pricing, v].into_iter().find_map(|p| {
        cents.iter().find_map(|k| p[*k].as_u64()).or_else(|| super::json_cents(p.as_object()?, cents[0], dollars))
    });
    let rate = &pricing["asking_rate"];
    let mut asset = label(&rate["asset"]);
    let amount = label(&rate["amount"]);
    let period = label(&rate["period"]);
    let mut display = amount.as_ref().zip(asset.as_ref()).zip(period.as_ref()).map(|((n, a), p)| format!("{n} {a}/{p}"));
    let mut hourly = flat(&["hourlyVmCents", "hourly_vm_cents", "hourly_cents"], &["hourly_usd", "hourlyUsd", "rate_usd", "vmPerHour"]);
    if period.as_deref() == Some("hour")
        && asset.as_ref().is_some_and(|a| ["USD", "USDC", "USDT"].iter().any(|unit| a.eq_ignore_ascii_case(unit))) {
        hourly = amount.as_deref().and_then(usd_cents);
    }
    let (mut chains, mut mechanisms) = (Vec::new(), Vec::new());
    let legacy = array(v.get("accepted_escrows").unwrap_or(&v["acceptedEscrows"]));
    let options = array(v.get("settlement_options").unwrap_or(&v["settlementOptions"]));
    let mut alkahest = !legacy.is_empty();
    for opt in options.iter().chain(legacy) {
        let settlement = &opt["settlement"];
        if let Some(m) = label(&settlement["schema"]).or_else(|| label(&opt["mechanism"])) {
            alkahest |= m == "alkahest.v1" || m == "alkahest";
            if !mechanisms.contains(&m) { mechanisms.push(m); }
        }
        let escrow = settlement.get("accepted_escrow").unwrap_or(opt);
        alkahest |= escrow.is_object() && settlement.get("accepted_escrow").is_some();
        let chain = escrow["chain_id"].as_u64().or(escrow["chainId"].as_u64()).or_else(|| {
            let name = ["chain_name", "network", "chain"].iter().find_map(|k| escrow[*k].as_str())?;
            match name.to_ascii_lowercase().as_str() {
                "base" | "base_mainnet" => Some(8453),
                other => super::ArkhaiNetwork::parse(&other.replace('-', "_")).map(super::ArkhaiNetwork::chain_id),
            }
        });
        if let Some(id) = chain && !chains.contains(&id) { chains.push(id); }
        let price = &opt["price"];
        if display.is_none() && let Some(a) = label(&price["asset"]) && let Some(rate) = array(&price["rates"]).first()
            && let (Some(n), Some(per)) = (label(&rate["value"]), label(&rate["per"])) {
            display = Some(format!("{n} {a}/{per}"));
            if per == "hour" && a.eq_ignore_ascii_case("USD/6") { hourly = hourly.or(n.parse::<u64>().ok().map(|v| v / 10_000)); }
            asset = Some(a);
        }
    }
    let max_secs = v.get("max_duration_seconds").unwrap_or(&v["maxDurationSeconds"]).as_u64();
    ScmCatalogEntry {
        listing_id, reference, registry_url: base.into(), registry_authority: authority,
        storefront_url: url(v.get("storefront_url").unwrap_or(&v["storefrontUrl"])),
        domain_kind: if api { ScmDomainKind::ApiCredits } else { ScmDomainKind::Compute },
        offering_mode: if api { ScmOfferingMode::ApiCredits } else {
            field("offering_mode").as_str().and_then(ScmOfferingMode::parse).unwrap_or(ScmOfferingMode::Vm)
        },
        gpu_model, gpu_tier, gpu_count, vcpu_count: count("vcpu_count"), ram_gb: count("ram_gb"), disk_gb: count("disk_gb"),
        region: label(field("region")), gpu_interconnect: label(field("gpu_interconnect")),
        capacity_backing: label(field("capacity_backing")),
        asking_rate_display: display, asking_rate_asset: asset, hourly_vm_cents: hourly.filter(|c| *c > 0),
        fees_cents: flat(&["feesCents", "fees_cents"], &["fees_usd", "feesUsd", "totalFees"]).unwrap_or(0),
        max_hours: max_secs.map_or(168, |s| (s / 3600).clamp(1, 9_999) as u32),
        settlement_mechanisms: mechanisms, settlement_chains: chains, alkahest_supported: alkahest,
        has_rate_structure: !pricing["rate_structure"].is_null(), has_signed_publication: !v["publication"].is_null(),
        api_service_name: label(&r["service_name"]), api_base_url: url(&r["base_url"]), api_openapi_url: url(&r["openapi_url"]),
        api_description: label(&r["description"]),
        warnings: if alkahest { vec![] } else { vec!["Alkahest escrow is not advertised.".into()] },
    }
}

impl LiveOrderbookSnapshot {
    fn add_listing(&mut self, row: &ScmCatalogEntry, hours: u32, expiry: &str) {
        let (Some(gpu), Some(rate)) = (row.gpu_tier, row.hourly_vm_cents) else { return };
        let (count, fees) = (row.gpu_count, row.fees_cents);
        if count == 0 || checked_escrow_total_cents(rate, hours.into(), fees).is_err() { return; }
        let cents = (rate / u64::from(count)).max(1);
        self.live_per_gpu_hourly_cents.entry(gpu.as_str().into()).and_modify(|v| *v = (*v).min(cents)).or_insert(cents);
        self.listings.push(LiveOrderbookListing {
            listing_id: row.listing_id.clone(), reference: row.reference.clone(), storefront_url: row.storefront_url.clone(),
            gpu, gpu_count: count, hourly_vm_cents: rate, fees_cents: fees, max_hours: row.max_hours,
            settlement_chains: row.settlement_chains.clone(), alkahest_supported: row.alkahest_supported, warnings: row.warnings.clone(),
            canonical_quote_line: format!("{} | {} | {count} | {} | USD | {}.{:02} | {}.{:02} | {expiry}",
                row.reference, gpu.as_str(), hours.min(row.max_hours), rate / 100, rate % 100, fees / 100, fees % 100),
        });
    }
}

pub(super) struct Registry<'a> {
    base: String,
    client: reqwest::Client,
    now: i64,
    pub(super) expected: Vec<ScmPrincipal>,
    signer: Option<&'a ScmEd25519Signer>,
    key: Option<&'a str>,
}

impl Registry<'_> {
    pub(super) async fn connect(url: &str, now: DateTime<Utc>, loopback: bool, tor_proxy: Option<&str>) -> Result<Self, ArkhaiError> {
        let url = validate_https_endpoint(url, loopback)?;
        ensure(url.query().is_none() && url.fragment().is_none(), "invalid_input", "Enter a base URL without a query or fragment.")?;
        let client = build_arkhai_http_client(&url, tor_proxy, loopback, 12).await?;
        Ok(Self {
            base: url.as_str().trim_end_matches('/').into(), client, now: now.timestamp(),
            expected: vec![], signer: None, key: None,
        })
    }

    async fn get(&mut self, path: &str, op: &str, query: &str, etag: Option<&str>) -> Result<Value, ArkhaiError> {
        let descriptor = path == DESCRIPTOR_PATH;
        let mut request = self.client.get(format!("{}{path}{query}", self.base));
        let (headers, binding) = if !descriptor && !self.expected.is_empty() && let Some(signer) = self.signer {
            let ts = u64::try_from(self.now).map_err(|_| ArkhaiError::coded("invalid_input", "Invalid SCM request timestamp."))?;
            sign_v3_request(signer, V3SignRequest {
                role: "buyer", method: "GET", operation: op, resource: None, query, audience: &self.expected, body: b"",
                request_id: &Uuid::new_v4().simple().to_string(), origin: ts, created: ts, account: None,
            })?
        } else {
            if !descriptor && self.expected.is_empty() && let Some(key) = self.key { request = request.bearer_auth(key); }
            build_public_request("GET", op)?
        };
        for (name, value) in headers { request = request.header(name, value); }
        if let Some(tag) = etag { request = request.header("If-Match", format!("\"{tag}\"")); }
        self.read_json(request, path, binding).await
    }

    pub(super) async fn signed_json(
        &mut self, signer: &ScmEd25519Signer, path: &str, role: &str, operation: &str, resource: Option<&str>,
        payload: SignedPayload<'_>,
    ) -> Result<Value, ArkhaiError> {
        let ts = u64::try_from(self.now).map_err(|_| ArkhaiError::coded("invalid_input", "Invalid SCM request timestamp."))?;
        let url = format!("{}{path}", self.base);
        let (method, body) = match payload.body {
            _ if matches!(operation, "close_listing" | "admin_pause_listing" | "admin_resume_listing") => ("POST", Vec::new()),
            Some(value) => ("POST", crate::jcs::canonical_jcs_bytes(value)
                .map_err(|_| ArkhaiError::coded("invalid_input", "Invalid SCM request body."))?),
            None => ("GET", Vec::new()),
        };
        let (headers, binding) = sign_v3_request(signer, V3SignRequest {
            role, method, operation, resource, query: "", audience: &self.expected, body: &body,
            request_id: payload.request_id, origin: payload.origin.unwrap_or(ts), created: ts, account: None,
        })?;
        let mut request = if method == "GET" { self.client.get(url) } else { self.client.post(url) };
        if !body.is_empty() {
            request = request.header("Content-Type", "application/json").body(body);
        }
        if let Some(key) = self.key { request = request.bearer_auth(key); }
        for (name, value) in headers { request = request.header(name, value); }
        self.read_json(request, path, binding).await
    }

    async fn post(
        signer: &ScmEd25519Signer, req: RegistryPublishRequest<'_>, path: &str, op: &str,
    ) -> Result<Value, ArkhaiError> {
        let proxy = require_arkhai_transport_posture(req.transport)?;
        let mut reg = Registry::connect(req.registry_url, req.now, req.transport.allow_loopback_http, proxy.as_deref()).await?;
        reg.expected = req.pinned_principals.to_vec();
        reg.key = req.write_token;
        reg.signed_json(signer, path, "seller", op, None, SignedPayload {
            request_id: req.request_id, body: Some(req.listing_body), origin: None,
        }).await
    }

    async fn read_json(
        &mut self, request: reqwest::RequestBuilder, path: &str, binding: V3RequestBinding,
    ) -> Result<Value, ArkhaiError> {
        let descriptor = path == DESCRIPTOR_PATH;
        let transport = |_: reqwest::Error| ArkhaiError::coded("transport_error", format!("Could not read {path}."));
        let mut response = request.send().await.map_err(transport)?;
        let status = response.status();
        let registry = matches!(path, DESCRIPTOR_PATH | FILTER_SPEC_PATH | "/listings" | "/api/v1/listings/validate-publish");
        if registry && status.is_redirection() {
            return Err(ArkhaiError::coded("registry_redirect", format!(
                "Registry {path} redirected (HTTP {}); Arkhai's hosted registry is still rolling out at \
                 {DEFAULT_ARKHAI_WEBAPP_LOGIN_URL} — add a live v0.5.0 HTTPS registry URL.", status.as_u16(),
            )));
        }
        let deleted = status == 410 && matches!(binding.operation.as_str(), "introduction_read" | "introduction_start");
        let accepted = match binding.operation.as_str() {
            "publish_listing" => status == 200 || status == 201,
            "validate_publish_listing" => status == 200,
            _ => status.is_success() || deleted,
        };
        if !accepted {
            let code = if status == 412 { "filter_changed" } else { "transport_error" };
            return Err(ArkhaiError::coded(code, format!("{path} returned HTTP {status}")));
        }
        let body = zeroize::Zeroizing::new(crate::work_http::read_bounded_bytes(&mut response, 256 * 1024).await
            .map_err(|_| ArkhaiError::coded("transport_error", "SCM response failed or exceeded 256 KiB."))?);
        let mut value: Value = serde_json::from_slice(&body).map_err(|_| ArkhaiError::coded("invalid_input", "Invalid SCM JSON."))?;
        if descriptor && (value.get("baseUrl").is_some() || value["authority"].get("principals").is_some() || !self.expected.is_empty()) {
            let pins: Vec<ScmPrincipal> = serde_json::from_value(value["authority"]["principals"].clone())
                .map_err(|_| ArkhaiError::coded("signature_invalid", "Missing registry principals."))?;
            for p in &pins { p.validate()?; }
            ensure(value["baseUrl"].as_str().map(|s| s.trim_end_matches('/')) == Some(self.base.as_str()),
                "signature_invalid", "Registry address does not match its descriptor.")?;
            ensure(!pins.is_empty() && (self.expected.is_empty() || pins.iter().any(|p| self.expected.contains(p))),
                "signature_invalid", "Registry signing keys do not match.")?;
            if self.expected.is_empty() { self.expected = pins; }
        }
        if !self.expected.is_empty() {
            let headers: Vec<_> = response.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").into())).collect();
            verify_v3_response(status.as_u16(), &headers, &body, &binding, &self.expected, self.now, RESPONSE_MAX_SKEW_SECS)?;
        }
        if deleted {
            ensure(value["detail"]["code"] == "introduction_payloads_deleted", "transport_error", "Introduction unavailable.")?;
            return Ok(value["detail"].take());
        }
        if path == FILTER_SPEC_PATH && value.is_object() && value["etag"].is_null()
            && let Some(tag) = response.headers().get("etag").and_then(|v| v.to_str().ok()) {
            value["etag"] = tag.into();
        }
        Ok(value)
    }

    async fn descriptor(&mut self) -> Result<LiveRegistryDescriptor, ArkhaiError> {
        let v = self.get(DESCRIPTOR_PATH, DESCRIPTOR_OPERATION, "", None).await?;
        let access = &v["access"];
        Ok(LiveRegistryDescriptor {
            registry_url: self.base.clone(), verified_descriptor: true, signature_verified: !self.expected.is_empty(),
            name: ["displayName", "name", "registry_name"].iter().find_map(|k| label(&v[*k])),
            domains: array(&v["domains"]).iter().filter_map(label).take(8).collect(),
            admission: label(&v["admission"]).or_else(|| label(&v["admission"]["mode"])),
            authority_name: label(&v["authority"]["name"]), authority_principals: self.expected.clone(),
            operator_identity: label(&v["operatorIdentity"]), schema_id: label(&v["schema"]["id"]),
            schema_version: label(&v["schema"]["version"]), access_posture: label(&access["posture"]),
            acquisition_pointer: access["acquisitionPointer"].as_str().map(str::to_owned),
            write_gated: v["writeAdmission"]["gated"] == true, rfqs_offered: v["rfqs"]["offered"] == true,
            rfq_retention_seconds: v["rfqs"]["retention"]["window_seconds"].as_u64(),
            account_issuers: array(&v["accountIssuers"]).iter().filter_map(Value::as_str).map(str::to_owned).collect(),
            filter_spec_etag: v["filterSpecEtag"].as_str().map(str::to_owned),
        })
    }

    async fn listings(&mut self, q: &ScmDiscoveryQuery, tag: &mut Option<String>) -> Result<Value, ArkhaiError> {
        if tag.is_none() && !q.force_refresh && let Ok(cache) = CACHE.lock() {
            *tag = cache.filters.iter().find(|(url, pins, _)| *url == self.base && *pins == self.expected).map(|t| t.2.clone());
        }
        for retry in [false, true] {
            if retry || tag.is_none() || q.force_refresh {
                match self.get(FILTER_SPEC_PATH, "filter.get", "", None).await {
                    Ok(spec) => {
                        *tag = spec["etag"].as_str().map(|t| t.trim().trim_start_matches("W/").trim_matches('"').to_owned());
                        if let Some(t) = tag.as_ref() && let Ok(mut cache) = CACHE.lock() {
                            cache.filters.retain(|(url, _, _)| *url != self.base);
                            if cache.filters.len() == MAX_CONFIGURED_REGISTRIES { cache.filters.remove(0); }
                            cache.filters.push((self.base.clone(), self.expected.clone(), t.clone()));
                        }
                    }
                    Err(e) if !retry && e.code() == "transport_error" => (),
                    Err(e) => return Err(e),
                }
            }
            let mut params = vec![("limit", "50"), ("offset", "0"), ("status", "open")];
            let max = q.max_asking_rate.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let asset = q.asking_rate_asset.as_deref().map(str::trim).filter(|s| !s.is_empty());
            for (k, value) in [
                (FILTER_SPEC_ETAG_PARAM, tag.as_deref()),
                ("gpu_model", q.gpu_model.as_deref().map(str::trim).filter(|s| !s.is_empty())),
                ("offering_mode", q.offering_mode.map(ScmOfferingMode::wire)),
                ("region", q.region.as_deref().map(str::trim).filter(|s| !s.is_empty())),
                ("asking_rate_max", max), ("asking_rate_asset", asset.or(max.map(|_| "USD"))),
                ("asking_rate_period", max.map(|_| "hour")),
                ("mechanism", q.mechanism.as_deref().map(str::trim).filter(|s| !s.is_empty())),
            ] {
                if let Some(v) = value { params.push((k, v)); }
            }
            let result = self.get("/listings", "listing.list", &encode_query(&params), tag.as_deref()).await;
            if retry || !matches!(&result, Err(e) if e.code() == "filter_changed") { return result; }
        }
        unreachable!()
    }
}

pub(super) struct SignedPayload<'a> {
    pub origin: Option<u64>,
    pub request_id: &'a str,
    pub body: Option<&'a Value>,
}

pub struct RegistryPublishRequest<'a> {
    pub registry_url: &'a str,
    pub pinned_principals: &'a [ScmPrincipal],
    pub write_token: Option<&'a str>,
    pub listing_body: &'a Value,
    pub request_id: &'a str,
    pub now: DateTime<Utc>,
    pub transport: ArkhaiTransport<'a>,
}

pub async fn validate_registry_publish(signer: &ScmEd25519Signer, req: RegistryPublishRequest<'_>) -> Result<Value, ArkhaiError> {
    Registry::post(signer, req, "/api/v1/listings/validate-publish", "validate_publish_listing").await
}

pub async fn publish_registry_listing(signer: &ScmEd25519Signer, req: RegistryPublishRequest<'_>) -> Result<Value, ArkhaiError> {
    Registry::post(signer, req, "/listings", "publish_listing").await
}

pub async fn bootstrap_registry_descriptor(
    registry_url: &str, security_profile: SecurityProfile, offline: bool, now: DateTime<Utc>, allow_loopback_http: bool,
) -> Result<LiveRegistryDescriptor, ArkhaiError> {
    require_direct_https_posture(security_profile, offline)?;
    Registry::connect(registry_url, now, allow_loopback_http, None).await?.descriptor().await
}

pub async fn discover_registries(
    entries: &[ScmRegistryEntry], signer: Option<&ScmEd25519Signer>, query: &ScmDiscoveryQuery, ctx: ScmDiscoveryContext<'_>,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    discover_registries_with_tor(entries, signer, query, ctx, None).await
}

pub async fn discover_registries_with_tor(
    entries: &[ScmRegistryEntry], signer: Option<&ScmEd25519Signer>, query: &ScmDiscoveryQuery, ctx: ScmDiscoveryContext<'_>,
    tor_socks_proxy: Option<&str>,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    let ScmDiscoveryContext { security_profile, offline, now, allow_loopback_http, read_api_key } = ctx;
    let proxy = require_arkhai_transport_posture(ArkhaiTransport { security_profile, offline, tor_socks_proxy, allow_loopback_http })?;
    let hours = if query.default_hours == 0 { 4 } else { query.default_hours.min(9_999) };
    let key = read_api_key.map(str::trim).filter(|k| !k.is_empty());
    let public = signer.is_none() && key.is_none() && *query == ScmDiscoveryQuery {
        default_hours: query.default_hours, force_refresh: query.force_refresh, ..Default::default()
    };
    let expiry = (now + Duration::hours(2)).format("%Y-%m-%dT%H:%MZ").to_string();
    let mut out = LiveOrderbookSnapshot { from_cache: true, ..Default::default() };
    let mut first_error = None;
    let mut seen = HashSet::new();
    let enabled = entries.iter().filter(|e| e.enabled && e.schema_id.as_deref().zip(query.domain)
        .is_none_or(|(id, kind)| ScmDomainKind::parse(id) == Some(kind)));
    for (index, entry) in enabled.take(MAX_CONFIGURED_REGISTRIES).enumerate() {
        let cacheable = public && entry.pinned_principals.is_empty();
        let result = async {
            let url = validate_https_endpoint(&entry.url, allow_loopback_http)?;
            let base = url.as_str().trim_end_matches('/');
            if cacheable && !query.force_refresh && let Ok(cache) = CACHE.lock()
                && let Some((_, _, book)) = cache.books.iter().find(|(at, h, book)| {
                    book.registry_url == base && *h == hours && now.signed_duration_since(*at).num_seconds() <= CACHE_TTL_SECS
                }) {
                return Ok(book.clone());
            }
            let mut reg = Registry::connect(base, now, allow_loopback_http, proxy.as_deref()).await?;
            reg.expected.clone_from(&entry.pinned_principals);
            reg.signer = signer;
            reg.key = key;
            let mut descriptor = match reg.descriptor().await {
                Ok(d) => Some(d),
                Err(e) if reg.expected.is_empty() && e.code() == "transport_error" => None,
                Err(e) => return Err(e),
            };
            let mut tag = entry.filter_spec_etag.as_deref().or_else(|| descriptor.as_ref()?.filter_spec_etag.as_deref())
                .map(|s| s.trim().trim_start_matches("W/").trim_matches('"').to_owned());
            let body = reg.listings(query, &mut tag).await?;
            if let Some(d) = &mut descriptor { d.filter_spec_etag = tag; }
            let authority = descriptor.as_ref().and_then(|d| d.authority_name.clone()).or_else(|| entry.authority_name.clone());
            let mut book = LiveOrderbookSnapshot {
                registry_url: base.into(), fetched_at_utc: now.to_rfc3339(), descriptor, ..Default::default()
            };
            let rows = ["items", "listings", "quotes"].iter().find_map(|k| body.get(*k)).unwrap_or(&body);
            for (i, v) in array(rows).iter().enumerate() {
                let text = v.to_string();
                let (_, secrets) = PrivacyShield::scrub_secrets(&text);
                book.scrubbed_secret_count += secrets;
                let flagged = scan_brief_for_prompt_injection(&text).flagged;
                book.dropped_injection_count += usize::from(flagged);
                if flagged || secrets > 0 || !v.is_object() || book.catalog_entries.len() >= 50 { continue; }
                let row = catalog_item(v, i, base, authority.clone(), allow_loopback_http);
                if query.domain.is_some_and(|d| d != row.domain_kind) { continue; }
                if book.catalog_entries.iter().any(|prior| prior.listing_id == row.listing_id) { continue; }
                book.add_listing(&row, hours, &expiry);
                book.catalog_entries.push(row);
            }
            out.from_cache = false;
            if cacheable && let Ok(mut cache) = CACHE.lock() {
                cache.books.retain(|(_, h, b)| b.registry_url != base || *h != hours);
                if cache.books.len() == MAX_CONFIGURED_REGISTRIES { cache.books.remove(0); }
                cache.books.push((now, hours, book.clone()));
            }
            Ok(book)
        }.await;
        match result {
            Err(e) => {
                let (message, _) = PrivacyShield::scrub_secrets(&e.to_string());
                out.registry_errors.push(format!("Registry {}: {:.320}", index + 1, message));
                first_error.get_or_insert(e);
            }
            Ok(book) => {
                if out.registry_url.is_empty() {
                    out.registry_url.clone_from(&book.registry_url);
                    out.fetched_at_utc = book.fetched_at_utc;
                    out.descriptor.clone_from(&book.descriptor);
                }
                out.descriptors.extend(book.descriptor);
                out.dropped_injection_count += book.dropped_injection_count;
                out.scrubbed_secret_count += book.scrubbed_secret_count;
                out.catalog_entries.extend(book.catalog_entries);
                out.listings.extend(book.listings.into_iter().filter(|l| seen.insert((book.registry_url.clone(), l.listing_id.clone()))));
                for (gpu, cents) in book.live_per_gpu_hourly_cents {
                    out.live_per_gpu_hourly_cents.entry(gpu).and_modify(|v| *v = (*v).min(cents)).or_insert(cents);
                }
            }
        }
    }
    if out.registry_url.is_empty() {
        return Err(first_error.unwrap_or_else(|| ArkhaiError::coded("registry_not_configured", "No matching SCM registry.")));
    }
    seen.clear();
    out.catalog_entries.retain(|r| seen.insert((r.registry_authority.as_ref().unwrap_or(&r.registry_url).clone(), r.listing_id.clone())));
    out.listings.sort_by_key(|l| l.hourly_vm_cents);
    out.protocol_version = if out.descriptors.iter().any(|d| d.signature_verified) { 3 } else { 0 };
    Ok(out)
}

pub fn discover_registries_blocking(
    entries: &[ScmRegistryEntry], signer: Option<&ScmEd25519Signer>, query: &ScmDiscoveryQuery, ctx: ScmDiscoveryContext<'_>,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    discover_registries_blocking_with_tor(entries, signer, query, ctx, None)
}

pub fn discover_registries_blocking_with_tor(
    entries: &[ScmRegistryEntry], signer: Option<&ScmEd25519Signer>, query: &ScmDiscoveryQuery, ctx: ScmDiscoveryContext<'_>,
    tor_socks_proxy: Option<&str>,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    std::thread::scope(|scope| scope.spawn(|| {
        tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(discover_registries_with_tor(
            entries, signer, query, ctx, tor_socks_proxy,
        ))
    }).join().map_err(|_| ArkhaiError::coded("transport_error", "Registry worker stopped."))?)
}

#[allow(clippy::too_many_arguments)]
pub async fn fetch_live_listings(
    registry_url: &str,
    read_api_key: Option<&str>,
    default_hours: u32,
    force_refresh: bool,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    now: DateTime<Utc>,
    allow_loopback_http: bool,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    let query = ScmDiscoveryQuery { default_hours: default_hours.max(1), force_refresh, ..Default::default() };
    discover_registries(&[ScmRegistryEntry::new(registry_url)], None, &query, ScmDiscoveryContext {
        security_profile, offline: offline_session_enforced, now, allow_loopback_http, read_api_key,
    }).await
}

#[allow(clippy::too_many_arguments)]
pub fn fetch_live_listings_blocking(
    registry_url: &str,
    read_api_key: Option<&str>,
    default_hours: u32,
    force_refresh: bool,
    security_profile: SecurityProfile,
    offline_session_enforced: bool,
    now: DateTime<Utc>,
    allow_loopback_http: bool,
) -> Result<LiveOrderbookSnapshot, ArkhaiError> {
    let query = ScmDiscoveryQuery { default_hours: default_hours.max(1), force_refresh, ..Default::default() };
    discover_registries_blocking(&[ScmRegistryEntry::new(registry_url)], None, &query, ScmDiscoveryContext {
        security_profile, offline: offline_session_enforced, now, allow_loopback_http, read_api_key,
    })
}
