//! Headless Pearl streaming, catalog fetch, spend reservation, schema validation,
//! and pricing helpers for `cloak-pack-work-markets`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use cloak_core::app_platform::read_bounded_json;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::integration_kit::IntegrationHttp;
use cloak_core::pearl::*;
use cloak_core::{
    NormalizedTokenUsage, PinnedHttpClientOptions, PrivacyShield, RedactionMap,
    StreamingUnscrubber, TorSocksResolver,
};
use serde_json::{Value, json};

pub const PEARL_SAMPLE_JSON: &str = r#"{"summary":"A local example","confidence":0.98}"#;
pub const PEARL_DEFAULT_SCHEMA: &str = concat!(
    r#"{"type":"object","required":["summary","confidence"],"additionalProperties":false,"properties":{"#,
    r#""summary":{"type":"string","minLength":1},"confidence":{"type":"number","minimum":0,"maximum":1}}}"#
);

pub fn is_pre_charge_error(code: &str) -> bool {
    const P: &str = "pearl_not_configured|pearl_unauthorized|pearl_credit_exhausted|\
        pearl_residency_mismatch|pearl_profile_blocked|pearl_model_not_found|pearl_bad_request|\
        pearl_rate_limited|pearl_spend_cap_exceeded|pearl_concurrency_limit|pearl_tor_required|\
        pearl_redirect_refused|pearl_schema_invalid|pearl_unsupported_control|network_gate_blocked";
    P.split('|').any(|c| c == code)
}

#[derive(Debug)]
pub struct PearlToolQueueItem {
    pub id: String,
    pub name: String,
    pub gate: ToolCallGateResult,
    pub decision: Option<bool>,
}

#[derive(Debug)]
pub enum PearlUpdate {
    Begin(bool),
    Started,
    Delta(String, String),
    Validated(SchemaValidationResult),
    Tool(PearlToolQueueItem),
}

pub type PearlTx = smol::channel::Sender<PearlUpdate>;

pub fn usd_draft(micros: u64) -> String {
    let f = format!("{:06}", micros % 1_000_000);
    format!("{}.{:0<2}", micros / 1_000_000, f.trim_end_matches('0'))
}

pub fn parse_usd_micros(raw: &str) -> Result<u64, String> {
    let s = raw.trim().strip_prefix('$').unwrap_or(raw.trim());
    let (w, f) = s.split_once('.').unwrap_or((s, ""));
    let ok = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if w.is_empty() || s.ends_with('.') || f.len() > 6 || !ok(w) || !ok(f) {
        return Err("Enter a nonnegative USD amount with up to six decimal places.".into());
    }
    let mul = w.parse::<u64>().ok().and_then(|n| n.checked_mul(1_000_000));
    mul.and_then(|n| n.checked_add(format!("{f:0<6}").parse().ok()?))
        .ok_or_else(|| "Enter a smaller amount.".into())
}

pub fn validate_schema_draft(raw: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(raw)?;
    let req = |r: &Value| r.as_array().is_some_and(|a| a.iter().all(Value::is_string));
    let ok = v.is_object()
        && v.get("type").is_none_or(|t| t == "object")
        && v.get("properties").is_none_or(Value::is_object)
        && v.get("required").is_none_or(req);
    ensure!(ok, "Enter a JSON schema for an object.");
    Ok(v)
}

pub fn validate_json_text(text: &str, schema: &Value) -> SchemaValidationResult {
    match serde_json::from_str(text) {
        Ok(v) => validate_json_against_schema(&v, schema),
        Err(e) => SchemaValidationResult {
            valid: false,
            validated_by: "Cloak".into(),
            errors: vec![SchemaValidationError {
                path: "$".into(),
                message: e.to_string(),
            }],
        },
    }
}

pub fn model_detail(m: &PearlModelRecord) -> String {
    let ok = |n: Option<f64>| n.filter(|v| v.is_finite() && *v >= 0.0);
    let fmt = |n: Option<f64>| n.map_or_else(|| "—".into(), |v| format!("${v:.2}"));
    let (inp, out) = (ok(m.input_usd_per_mtok), ok(m.output_usd_per_mtok));
    let mut parts = vec![format!("{} in / {} out per 1M", fmt(inp), fmt(out))];
    if let Some(c) = ok(m.cached_input_usd_per_mtok) {
        parts.push(format!("${c:.2} cached"));
        if let Some(f) = inp.filter(|&f| f > c && f > 0.0) {
            parts.push(format!("{:.0}% savings", (1.0 - c / f) * 100.0));
        }
    }
    parts.join(" · ")
}

struct Sent {
    guard: PearlReservationGuard,
    receipt: Option<PearlUsageReceipt>,
}

impl Sent {
    fn release(&mut self) -> Result<()> {
        self.receipt = None;
        self.guard.release_pre_charge()?;
        Ok(())
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        if let Some(r) = self.receipt.take() {
            let _ = self.guard.settle_with_receipt(r);
        }
    }
}

#[derive(Default)]
struct StreamAcc {
    output: String,
    emitted: bool,
    usage: Option<NormalizedTokenUsage>,
    calls: BTreeMap<u64, (String, String, String)>,
}

impl StreamAcc {
    fn ingest(
        &mut self,
        v: Value,
        text: &mut StreamingUnscrubber,
        reason: &mut StreamingUnscrubber,
    ) -> Result<(String, String)> {
        if let Some(u) = NormalizedTokenUsage::from_usage_value(&v["usage"]) {
            self.usage = Some(u);
        }
        let d = &v["choices"][0]["delta"];
        let c = d["content"].as_str().unwrap_or_default();
        let raw = d["reasoning_content"]
            .as_str()
            .or_else(|| d["reasoning"].as_str())
            .unwrap_or_default();
        let (ans, thought) = (text.push(c), reason.push(raw));
        self.output += &ans;
        self.emitted |= !c.is_empty() || !raw.is_empty() || self.usage.is_some();
        for call in d["tool_calls"].as_array().into_iter().flatten() {
            let ix = call["index"]
                .as_u64()
                .ok_or_else(|| anyhow!("Missing tool index."))?;
            ensure!(ix < 128, "Too many tool calls.");
            let (id, name, args) = self.calls.entry(ix).or_default();
            *id += call["id"].as_str().unwrap_or_default();
            *name += call["function"]["name"].as_str().unwrap_or_default();
            *args += call["function"]["arguments"].as_str().unwrap_or_default();
        }
        Ok((ans, thought))
    }
}

pub type PearlPostureCheck = Arc<dyn Fn() -> Result<()> + Send + Sync>;
pub type PearlApiKeyLoader = Arc<dyn Fn(&Path) -> Result<String> + Send + Sync>;

pub struct PearlNetClient {
    pub data_dir: PathBuf,
    pub profile: PearlConnectionProfile,
    pub resolver: TorSocksResolver,
    pub check_posture: PearlPostureCheck,
    pub load_api_key: PearlApiKeyLoader,
}

impl PearlNetClient {
    fn check(&self) -> Result<()> {
        (self.check_posture)()
    }

    fn live_creds(&self) -> Result<(PearlPersistedState, String, String)> {
        let p = pearl_state_path(&self.data_dir);
        let s = read_bounded_json::<PearlPersistedState>(&p, 4_194_304)
            .map_err(|e| anyhow!("Could not read Pearl settings: {e}"))?
            .unwrap_or_default();
        ensure!(
            s.profile == self.profile,
            "Pearl settings changed. Refresh local settings."
        );
        let k = (self.load_api_key)(&self.data_dir)?;
        let fp = key_fingerprint_prefix(&k);
        Ok((s, k, fp))
    }

    fn endpoint(&self, suffix: &str) -> Result<String> {
        let raw = format!("{}{suffix}", self.profile.resolved_base_url()?);
        Ok(validate_pearl_endpoint_for_residency(&self.profile, &raw)?)
    }

    fn opts(&self, secs: u64) -> PinnedHttpClientOptions<'static> {
        PinnedHttpClientOptions {
            via_tor: self.profile.via_tor,
            allow_explicit_loopback: false,
            timeout: Duration::from_secs(secs),
            user_agent: Some("Regents-Cloak-Desktop/1.0"),
            missing_tor_msg: "Start Tor before using Pearl.",
        }
    }

    pub async fn fetch_catalog(&self) -> Result<usize> {
        let f = anyhow::Error::msg;
        self.check()?;
        let url = self.endpoint("/models")?.parse()?;
        let opts = self.opts(15);
        let cli = self
            .resolver
            .build_pinned_http_client_for_url(&url, opts, f, f)
            .await?;
        self.check()?;
        let (_, k, fp) = self.live_creds()?;
        let mut resp = cli
            .get(url.clone())
            .timeout(opts.timeout)
            .bearer_auth(k)
            .send()
            .await?;
        let code = resp.status().as_u16();
        let b = IntegrationHttp::read_bounded(&mut resp, 4_194_304)
            .await
            .map_err(|e| anyhow!("Pearl catalog: {e}"))?;
        if !(200..300).contains(&code) {
            return Err(map_http_status_error(code, &b[..b.len().min(8192)], None, None).into());
        }
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("Missing host."))?
            .to_owned();
        let snap = parse_models_response(&b, self.profile.residency, host, fp.clone(), Utc::now())?;
        let (n, live) = (
            snap.models.len(),
            key_fingerprint_prefix(&(self.load_api_key)(&self.data_dir)?),
        );
        self.check()?;
        let c = self.profile.custom_base_url.as_deref();
        let r = commit_pearl_catalog_if_matching(
            &self.data_dir,
            self.profile.residency,
            c,
            &fp,
            Some(&live),
            snap,
        )?;
        ensure!(r.committed, "Pearl settings changed. Refresh models again.");
        Ok(n)
    }

    pub async fn run_playground(
        &self,
        mut prompt: String,
        schema: Option<Value>,
        auto_repair: bool,
        tx: PearlTx,
    ) -> Result<()> {
        for attempt in 0..=1 {
            let out = self
                .turn(&prompt, schema.is_some(), attempt == 1, &tx)
                .await?;
            let Some(s) = &schema else { break };
            let val = validate_json_text(&out, s);
            let retry = !val.valid && auto_repair && attempt == 0;
            tx.send(PearlUpdate::Validated(val)).await?;
            if !retry {
                break;
            }
            ensure!(out.len() <= 32_768, "The response is too long to repair.");
            prompt = format!("Repair the JSON below to match {s}. Return only JSON.\n{out}");
        }
        Ok(())
    }

    async fn turn(&self, pr: &str, jm: bool, rep: bool, tx: &PearlTx) -> Result<String> {
        let (p, dir, f) = (&self.profile, &self.data_dir, anyhow::Error::msg);
        let m = p
            .selected_model_id
            .as_deref()
            .ok_or_else(|| anyhow!("Select a model."))?;
        let url = self.endpoint("/chat/completions")?.parse()?;
        let msg = json!({"role": "user", "content": pr});
        let mut body = build_cache_stable_chat_request(m, None, &[msg], &[], true);
        body["max_tokens"] = json!(512);
        if jm {
            body["response_format"] = json!({"type": "json_object"});
        }
        let (mut map, raw) = (RedactionMap::default(), serde_json::to_vec(&body)?);
        let prot = PrivacyShield::protect_request_json(&raw, &mut map, &Default::default())?;
        self.check()?;
        let opts = self.opts(180);
        let cli = self
            .resolver
            .build_pinned_http_client_for_url(&url, opts, f, f)
            .await?;
        let host = url.host_str().ok_or_else(|| anyhow!("Missing host."))?;
        let (state, k, fp) = self.live_creds()?;
        let ok = state.cached_catalog.as_ref().is_some_and(|c| {
            c.residency == p.residency
                && c.endpoint_origin == host
                && c.key_fingerprint_prefix == fp
        });
        ensure!(ok, "Refresh models for the current Pearl settings.");
        let pt = u64::try_from(prot.data.len().div_ceil(4))?;
        let est = estimate_pearl_turn_micro_usd(&state, m, pt, 512).unwrap_or(50_000);
        let req = cli
            .post(url.clone())
            .bearer_auth(k)
            .header("Content-Type", "application/json")
            .body(prot.data);
        self.check()?;
        let mut guard = PearlReservationGuard::reserve(dir, est)?;
        guard.set_privacy_masked_count(u32::try_from(prot.masked_count).unwrap_or(u32::MAX));
        let inp = PearlReceiptInput {
            endpoint_host: host,
            model_id: m,
            status: "stopped",
            partial_stream: true,
            client_stopped: true,
            raw_summary: "Pearl playground",
            ..Default::default()
        };
        let receipt = Some(PearlUsageReceipt::new_redacted(p, inp));
        guard.mark_sent();
        let mut sent = Sent { guard, receipt };
        let mut st = StreamAcc::default();
        let out: Result<()> = async {
            let mut resp = req.send().await?;
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let eb = IntegrationHttp::read_bounded_truncated(&mut resp, 8192)
                    .await
                    .unwrap_or_default();
                let err = map_http_status_error(code, &eb, None, Some(m));
                if err.is_definite_pre_charge() {
                    sent.release()?;
                }
                return Err(err.into());
            }
            if rep {
                tx.send(PearlUpdate::Begin(true)).await?;
            }
            tx.send(PearlUpdate::Started).await?;
            let mut text = StreamingUnscrubber::new(map.clone());
            let mut reason = StreamingUnscrubber::new(map);
            let (mut line, mut sz) = (Vec::new(), 0usize);
            while let Some(bytes) = resp.chunk().await? {
                sz = sz.saturating_add(bytes.len());
                ensure!(sz <= 4_194_304, "Pearl response too large.");
                for &b in &bytes[..] {
                    if b != b'\n' {
                        line.push(b);
                        continue;
                    }
                    if let Some(d) = std::str::from_utf8(&line)?.trim().strip_prefix("data:") {
                        if d.trim() == "[DONE]" {
                            let tail = text.finish();
                            st.output += &tail;
                            tx.send(PearlUpdate::Delta(tail, reason.finish())).await?;
                            return Ok(());
                        }
                        let v: Value = serde_json::from_str(d)?;
                        if let Some(r) = sent.receipt.as_mut()
                            && r.upstream_request_id.is_none()
                            && let Some(id) = v["id"].as_str().filter(|s| s.len() <= 256)
                        {
                            r.upstream_request_id = Some(redact_diagnostic_text(id));
                        }
                        if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                            let code = e["code"].as_str().unwrap_or_default();
                            if !st.emitted && st.calls.is_empty() && is_pre_charge_error(code) {
                                sent.release()?;
                            }
                            let em = e["message"]
                                .as_str()
                                .unwrap_or("Check your settings and retry.");
                            return Err(anyhow!(
                                "Pearl stream error. {}",
                                redact_diagnostic_text(em)
                            ));
                        }
                        let (a, t) = st.ingest(v, &mut text, &mut reason)?;
                        tx.send(PearlUpdate::Delta(a, t)).await?;
                    }
                    line.clear();
                }
            }
            Err(anyhow!("Pearl stopped before completing the response."))
        }
        .await;
        if let Some(mut r) = sent.receipt.take() {
            r.client_stopped = false;
            r.partial_stream = out.is_err();
            r.status = if out.is_ok() { "completed" } else { "failed" }.into();
            if let Some(u) = &st.usage {
                r.prompt_tokens = u.prompt_tokens;
                r.completion_tokens = u.completion_tokens;
                r.cached_prompt_tokens = u.cached_prompt_tokens;
                r.reasoning_tokens = u.reasoning_tokens;
                let pair = u.prompt_tokens.zip(u.completion_tokens);
                r.estimated_micro_usd =
                    pair.and_then(|(i, o)| estimate_pearl_turn_micro_usd(&state, m, i, o));
            }
            sent.guard.settle_with_receipt(r)?;
        }
        out?;
        for (_, (id, name, args)) in st.calls {
            let gate = canonicalize_and_gate_tool_call(&name, &args, None);
            tx.send(PearlUpdate::Tool(PearlToolQueueItem {
                id: redact_diagnostic_text(&id),
                name: redact_diagnostic_text(&name),
                gate,
                decision: None,
            }))
            .await?;
        }
        Ok(st.output)
    }
}
