//! Schema-driven rail panels for Overview + all 11 Private Funds rails.
//! Flat `FormPageBuilder` composition + honest `unavailable_integration_card` for unshipped rails.

mod zcash;

mod overview_card;

use std::sync::Arc;

use cloak_core::bridge::BridgeAsset;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    AllocatedEphemeralRecipient, EnsResolutionResult, LeanPcsStatusSummary, LiveDefiPlanRequest,
    LiveDefiPlanResult, LiveDefiState, LiveSafeState, PrivacyPoolsReadiness, PrivateQuoteRequest,
    RailConnectionState, RailgunArtifactStatus, RailgunWalletSnapshot, ZeroizingText,
};
#[cfg(feature = "pack-private-crypto")]
use cloak_desktop_service::domains::wallet_review::locate_and_verify_sidecar_binary;
#[cfg(feature = "pack-private-crypto")]
use cloak_desktop_service::domains::wallet_review::private_funds_policy::SealBackupGate;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    HEGOTA_DEVNET_CHAIN_ID, PQAI_MAINNET_LOCKED, PrivateFundsPostureDecision,
    PrivateFundsRailId as Rail, evaluate_safe_zodiac_policy,
};
use cloak_desktop_service::{DesktopService, ServiceError, ServiceSnapshot};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute, QuillSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, CopySecretButton, FormPageBuilder, Format, MetricItem, NoticeTone,
    PageHeader, QrCard, QrMatrix, Row, SectionTabs, StatusPill, UiSurface, WindowStore,
};
use gpui_kit::component::{
    Disableable as _, VirtualListScrollHandle, button::Button, h_flex, input::InputState, v_flex,
};
use gpui_kit::*;
use uuid::Uuid;
use wallet_clear_sign_core::{
    SAFE_MULTISEND_CALL_ONLY_V141_HEX, SafeTxInputCore, U256, format_exact_decimal,
};

use crate::spheres::shared_integration::{
    open_external_url_confirm_dialog, qr_detail_row, readout_row, session_online_unlocked,
    unavailable_integration_card, wipe_opt_secret,
};
use crate::state::{AppSession, FundsStore};
use crate::workspace::WorkspaceWindow;

use super::RailClearSignSpec;
use super::models::{
    ActivityEntry, activity_csv, allowances_for_mode, mask_if_shielded,
    rail_rows_for_mode_with_live,
};
use super::state::{
    ActivePrivateModal as Modal, LocalDefiModule, NativeSignerSubTab, OverviewTab,
    PrivateFundsUiState as PfState, SAFE_ZODIAC_CAP_MICRO_USD, SharedInputs, WalletRead,
    copy_owned_secret_to_clipboard, ensure_window_inputs, is_known_mainnet, parse_nonzero_evm_addr,
    parse_positive_decimal_units, parse_positive_micro_usd, scrub_owned_clipboard_if_matching,
    with_window_state,
};

#[derive(Clone, Copy)]
pub(super) struct RailPanel<'a> {
    pub(super) state: &'a PfState,
    pub(super) session: &'a AppSession,
    pub(super) policy: &'a PrivateFundsPostureDecision,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct QrContext {
    rail: Rail,
    ui_generation: u64,
    service_generation: u64,
    policy_epoch: u64,
}

#[derive(Clone)]
struct PrivateFundsQrSlot {
    card_key: &'static str,
    payload: Arc<str>,
    context: QrContext,
    matrix: Option<Arc<QrMatrix>>,
}

cloak_ui_kit::impl_window_store_global!(tuple PrivateFundsQrGlobal, Option<PrivateFundsQrSlot>);

type InputFieldSpec = (&'static str, f32, fn(&SharedInputs) -> &Entity<InputState>);
type PreparedDefiPlan = (LiveDefiPlanRequest, String, Option<(String, u8)>, String);
type StageMeta<'a> = (&'static str, bool, &'a str, Option<String>);
type TorBgSlots = (
    fn(&mut PfState) -> &mut Option<u64>,
    fn(&mut PfState) -> &mut Option<String>,
);
type ReadLabels = (&'static str, &'static str, &'static str);
type ReadMeta = (WalletRead, Btn, bool);

const OVERVIEW_MAX_W: f32 = 908.;
const ACTIVITY_FILTERS: [(&str, &str); 4] = [
    ("", "All"),
    ("Reviews", "Reviews"),
    ("Transactions", "Transactions"),
    ("Previews", "Previews"),
];
const PPV2_OPS: [&str; 4] = [
    "ppv2-stage-shield|Review Shield|P|ppv2.deposit|Shield|\
     Public deposit enters 0xbow Privacy Pool over isolated Tor.",
    "ppv2-stage-withdraw|Review Unshield|G|ppv2.relayed_withdraw|Relayed Withdraw|\
     Relayed exit avoids paying gas from your public EOA.",
    "ppv2-stage-private-transfer|Private Transfer|G|ppv2.private_transfer|Private Transfer|\
     Shielded note transfer to a recipient with a registered PPv2 viewing key over Tor.",
    "ppv2-stage-ragequit|Ragequit (Public Exit)|D|ppv2.ragequit_public_exit|Emergency Ragequit|\
     Public exit links directly to your original deposit address on-chain (bypasses ASP).",
];
const RG_OPS: [&str; 3] = [
    "railgun-stage-deposit|Review Shield|P|railgun.deposit|Shield|\
     Shields public funds into your RAILGUN 0zk pool over isolated Tor.",
    "railgun-stage-send|Private Send (0zk)|G|railgun.send|Private Send|\
     Private 0zk-to-0zk transfer proved locally with Groth16 over isolated Tor.",
    "railgun-stage-withdraw|Review Unshield|G|railgun.withdraw|Unshield|\
     Unshields private RAILGUN notes to a public EVM address over isolated Tor.",
];

fn pick<'a>(cond: bool, a: &'a str, b: &'a str) -> &'a str {
    Format::pick(cond, a, b)
}

fn reading(st: &PfState, kind: WalletRead) -> bool {
    matches!(st.wallet_views.pending, Some((k, _)) if k == kind)
}

fn metric(l: &'static str, v: impl Into<SharedString>, s: &'static str) -> MetricItem {
    MetricItem::new(l, v).subtitle(s)
}

struct ShieldedPoolCtx {
    rail: Rail,
    prefix: &'static str,
    chain: &'static str,
    asset: &'static str,
    cid: u64,
    decimals: u8,
    net: bool,
    live: bool,
    session: Option<Uuid>,
    conn: bool,
    busy: bool,
    amt_res: Result<U256, String>,
    amt_disp: String,
    evm_addr: Result<String, String>,
}

impl ShieldedPoolCtx {
    fn new(p: RailPanel<'_>, rail: Rail, live: bool) -> Self {
        let (st, rg) = (p.state, rail == Rail::Railgun);
        let prefix = pick(rg, "RAILGUN", "Privacy Pools v2");
        let chain = pick(rg, st.preview.railgun_chain, st.ppv2.chain);
        let asset = pick(rg, st.preview.railgun_asset, st.ppv2.asset);
        let cid = if rg {
            railgun_chain_meta(chain)
        } else {
            ppv2_chain_meta(chain)
        }
        .0;
        let decimals = if asset == "ETH" { 18 } else { 6 };
        let session = st.runtime.all.wallet_session;
        let conn = st.runtime.chain_id == Some(cid)
            && st.wallet_sidecar_ready()
            && st.runtime.public_address.is_some()
            && session.is_some();
        let busy = st.wallet_views.pending.is_some()
            || st.cs.dispatch_gen.is_some()
            || st.runtime.status_gen.is_some();
        let amt_res = parse_positive_decimal_units(&st.amount_draft, decimals);
        let amt_disp = amt_res
            .as_ref()
            .map(|u| format!("{} {asset}", format_exact_decimal(*u, decimals, true)))
            .unwrap_or_default();
        let evm_addr = resolve_ens_or_evm(st, &st.recipient_draft);
        let net = p.policy.network_allowed;
        Self {
            rail,
            prefix,
            chain,
            asset,
            cid,
            decimals,
            net,
            live,
            session,
            conn,
            busy,
            amt_res,
            amt_disp,
            evm_addr,
        }
    }

    fn spec(
        &self,
        op: &'static str,
        kind: &str,
        tgt: &str,
        amt: Option<String>,
        note: &'static str,
    ) -> RailClearSignSpec {
        let head = format!("{} {kind} ({} · {})", self.prefix, self.chain, self.asset);
        let amt = amt.unwrap_or_else(|| self.amt_disp.clone());
        let meta = (self.cid, is_known_mainnet(self.cid));
        RailClearSignSpec::simple(self.rail, op, head, meta, tgt, amt, note)
            .live_token(self.asset, self.decimals)
    }

    fn status_sub(
        &self,
        p: RailPanel<'_>,
        shield_blk: bool,
        preview: String,
        open: String,
        live_sum: Option<String>,
        idle: &str,
    ) -> String {
        if !self.net {
            p.policy.headline.clone()
        } else if !self.live {
            preview
        } else if shield_blk && p.state.privacy_shield_hidden {
            "Select Show Balances to sync the pool.".into()
        } else if !self.conn {
            open
        } else {
            live_sum.unwrap_or_else(|| idle.into())
        }
    }
}

#[cfg(feature = "pack-private-crypto")]
pub(super) const fn map_pack_tone(tone: cloak_pack_sdk::view_model::ViewTone) -> NoticeTone {
    use cloak_pack_sdk::view_model::ViewTone as V;
    match tone {
        V::LiveGreen => NoticeTone::LiveGreen,
        V::InfoBlue => NoticeTone::InfoBlue,
        V::SecurityOrange => NoticeTone::SecurityOrange,
        V::ErrorRed => NoticeTone::ErrorRed,
        V::Neutral => NoticeTone::Neutral,
    }
}

pub(super) fn funds_session_open(snapshot: &ServiceSnapshot) -> bool {
    session_online_unlocked(snapshot)
}

fn qr_context(st: &PfState, s: &AppSession) -> Option<QrContext> {
    let blk = s.locked
        || st.privacy_shield_hidden
        || s.offline_session_enforced
        || s.security_profile == SecurityProfile::LocalOnly;
    (!blk).then_some(QrContext {
        rail: st.active_rail,
        ui_generation: st.ui_generation,
        service_generation: s.service_generation,
        policy_epoch: s.policy_epoch,
    })
}

pub(super) const PPV2_NETWORKS: [(u64, &str); 3] =
    [(8_453, "Base"), (1, "Ethereum"), (11_155_111, "Sepolia")];
pub(super) const RAILGUN_NETWORKS: [(u64, &str); 4] = [
    (1, "Ethereum"),
    (42_161, "Arbitrum"),
    (137, "Polygon"),
    (11_155_111, "Sepolia"),
];

pub(super) fn ppv2_chain_meta(chain: &str) -> (u64, bool) {
    match chain {
        "Ethereum" => (1, true),
        "Sepolia" => (11_155_111, false),
        _ => (8453, true),
    }
}

pub(super) fn railgun_chain_meta(chain: &str) -> (u64, bool) {
    match chain {
        "Arbitrum" => (42_161, true),
        "Polygon" => (137, true),
        "Sepolia" => (11_155_111, false),
        _ => (1, true),
    }
}

fn resolve_ens_or_evm(st: &PfState, raw: &str) -> Result<String, String> {
    let norm = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    match st.ppv2.ens_resolved.as_ref() {
        Some((n, a)) if n == &norm => parse_nonzero_evm_addr(a),
        _ => parse_nonzero_evm_addr(raw),
    }
}

fn ens_badges_suffix(r: &EnsResolutionResult) -> String {
    let mut tags = Vec::with_capacity(3);
    if r.wildcard_used {
        tags.push("Wildcard / Basenames (ENSIP-10)");
    }
    if r.ccip_used {
        tags.push("CCIP-Read");
    }
    tags.push("Tor");
    tags.join(" · ")
}

fn rail_website(rail: Rail) -> Option<&'static str> {
    Some(match rail {
        Rail::PrivacyPoolsV2 => "https://privacypools.com",
        Rail::Railgun => "https://railgun.org",
        Rail::Zcash => "https://z.cash",
        Rail::PqaiEthereum => "https://daisugi.fyi",
        Rail::Tacit => "https://tacit.finance/",
        Rail::Seal => "https://sealpool.app",
        Rail::Zama => "https://docs.zama.org",
        Rail::Aztec => "https://wallet.zk.money",
        Rail::Monerium => "https://monerium.com",
        Rail::GnosisVpn => "https://genesis.vpn.gnosis.eth.limo/",
        Rail::Coinbase => "https://docs.cdp.coinbase.com",
        Rail::Overview | Rail::NativeSignerDefi => return None,
    })
}

fn wallet_runtime_gap(st: &PfState) -> Option<&'static str> {
    if st.runtime.status_gen.is_some() && !st.runtime.status_loaded {
        Some("Checking wallet status…")
    } else if st.runtime.status_loaded && !st.wallet_sidecar_ready() {
        Some("Wallet unavailable. Check its status in Vault & Seed.")
    } else {
        None
    }
}

fn ppv2_readiness_hint(
    p: RailPanel<'_>,
    ctx: &ShieldedPoolCtx,
    above: bool,
    ready: Option<&PrivacyPoolsReadiness>,
) -> (bool, bool, String) {
    let a = ctx.asset;
    if !ctx.net {
        return (false, false, p.policy.headline.clone());
    }
    if !ctx.live {
        return (
            ctx.evm_addr.is_ok(),
            true,
            format!("Enter an amount in {a} and a 0x address to preview."),
        );
    }
    if !ctx.conn {
        let msg = wallet_runtime_gap(p.state).unwrap_or("Open a wallet on this network.");
        return (false, false, msg.into());
    }
    match p.state.wallet_views.pending {
        Some((WalletRead::Prepare, _)) => {
            return (false, false, "Preparing the wallet quote…".into());
        }
        Some((WalletRead::Prewarm, _)) => {
            return (false, false, "Prewarming proving circuits over Tor…".into());
        }
        _ if ctx.busy => return (false, false, "Checking wallet status…".into()),
        _ => {}
    }
    let act = ready.and_then(|r| r.next_action.as_deref()).unwrap_or("");
    let sh = matches!(act, "wait_asp_or_ragequit" | "deposit_funds" | "ready");
    let no_sp = ready.is_some_and(|r| !r.spendable_by_asset.contains_key(a));
    if act == "ready" && !above && !no_sp {
        return (true, true, format!("Enter the amount in {a}."));
    }
    let msg: String = match act {
        "install_runtime" => "Install the Privacy Pools runtime pack.".into(),
        "connect_tor" => "Connect to Tor.".into(),
        "prewarm_circuits" => "Click Prewarm Circuits to verify proving keys over Tor.".into(),
        "sync_asp" => "Sync pool to check deposit screening.".into(),
        "reconcile_in_flight" => "Check the pending operation.".into(),
        "wait_asp_or_ragequit" => {
            "Wait for deposit screening before unshielding, or use Ragequit for a public exit."
                .into()
        }
        "deposit_funds" => "Shield funds before unshielding.".into(),
        "switch_network" => "Switch to a supported network.".into(),
        "ready" if above => "Reduce the withdrawal to fit one note including fees.".into(),
        "ready" => format!("No spendable {a} yet."),
        _ => "Refresh or Sync pool to check wallet readiness.".into(),
    };
    (sh, false, msg)
}

fn empty_defi_req(s: &PfState, act: &str, cid: u64, safe: Option<String>) -> LiveDefiPlanRequest {
    LiveDefiPlanRequest {
        module: s.preview.defi_module.wire_name().to_owned(),
        action: act.to_owned(),
        chain_id: cid,
        from: s.runtime.public_address.clone(),
        receiver: None,
        safe_address: safe,
        safe_nonce: s.safe_live_state.as_ref().map_or(0, |st| st.nonce),
        reset_approval_after: false,
        vault_address: None,
        asset_token: None,
        amount_raw: None,
        sell_token: None,
        buy_token: None,
        part_sell_amount_raw: None,
        min_part_limit_raw: None,
        num_parts: None,
        frequency_seconds: None,
        span_seconds: None,
        order_hash_hex: None,
        ens_name: None,
        ens_resolver: None,
        ens_target_address: None,
        ens_text_key: None,
        ens_text_value: None,
    }
}

fn build_defi_plan_req(s: &PfState) -> Result<PreparedDefiPlan, String> {
    let evm = |r: &str, m: &str| parse_nonzero_evm_addr(r).map_err(|e| format!("{m}: {e}"));
    let dec =
        |r: &str, d, m: &str| parse_positive_decimal_units(r, d).map_err(|e| format!("{m}: {e}"));
    let (module, use_safe) = (s.preview.defi_module, !s.preview.use_eoa_mode);
    let acts = module.actions();
    let (wire, lbl) = acts[s.defi_action_index.min(acts.len().saturating_sub(1))];
    let safe_cid = s
        .safe_live_state
        .as_ref()
        .filter(|_| use_safe)
        .map(|st| st.chain_id);
    let cid = safe_cid.or(s.runtime.chain_id).unwrap_or(1);
    let safe = if use_safe {
        Some(evm(
            &s.safe_address_draft,
            "Safe Mode ON requires a valid Safe address",
        )?)
    } else {
        None
    };
    let (tgt, memo, amt) = (
        s.recipient_draft.trim(),
        s.memo_draft.trim(),
        s.amount_draft.trim(),
    );
    let mut req = empty_defi_req(s, wire, cid, safe);
    let (token, disp) = match module {
        LocalDefiModule::Morpho => {
            req.vault_address = Some(evm(tgt, "Enter a MetaMorpho vault address in Target")?);
            let u = dec(amt, 6, "Enter a positive USDC amount")?;
            if wire == "earn_deposit" && memo.starts_with("0x") {
                req.asset_token = parse_nonzero_evm_addr(memo).ok();
            }
            req.amount_raw = Some(u.to_dec_string());
            let d = format!("{} USDC ({lbl})", format_exact_decimal(u, 6, true));
            (Some(("USDC".into(), 6)), d)
        }
        LocalDefiModule::StakeEth => {
            let u = dec(amt, 18, "Enter a positive ETH amount")?;
            req.amount_raw = Some(u.to_dec_string());
            let d = format!("{} ETH ({lbl})", format_exact_decimal(u, 18, true));
            (Some(("ETH".into(), 18)), d)
        }
        LocalDefiModule::LadderCowTwap if wire == "cancel_order" => {
            if !tgt.starts_with("0x") || tgt.len() != 66 {
                return Err("Enter a 32-byte 0x order hash in Target to cancel.".into());
            }
            req.order_hash_hex = Some(tgt.to_owned());
            (None, "Cancel CoW TWAP order".into())
        }
        LocalDefiModule::LadderCowTwap => {
            req.sell_token = Some(evm(tgt, "Enter sell token 0x address in Target")?);
            req.buy_token = Some(evm(memo, "Enter buy token 0x address in Memo/Param")?);
            let u = dec(amt, 6, "Enter positive per-part sell amount")?;
            req.part_sell_amount_raw = Some(u.to_dec_string());
            req.min_part_limit_raw = Some("1".into());
            (req.num_parts, req.frequency_seconds, req.span_seconds) =
                (Some(4), Some(3_600), Some(0));
            let d = format!("4x {} ({lbl})", format_exact_decimal(u, 6, true));
            (Some(("TOKEN".into(), 6)), d)
        }
        LocalDefiModule::Ens => {
            if !tgt.to_ascii_lowercase().ends_with(".eth") {
                return Err("Enter a .eth name in Target first.".into());
            }
            req.ens_name = Some(tgt.to_owned());
            if wire == "set_addr" {
                req.ens_resolver = Some(evm(memo, "Enter ENS resolver 0x address in Memo/Param")?);
                req.ens_target_address = s.runtime.public_address.clone();
            }
            (None, format!("{lbl} · {tgt}"))
        }
    };
    Ok((req, format!("{} · {lbl}", module.label()), token, disp))
}

fn safe_tx_core(
    cid: u64,
    safe_address: String,
    to: String,
    value_wei: String,
    nonce: u64,
) -> SafeTxInputCore {
    let z = "0x0000000000000000000000000000000000000000";
    SafeTxInputCore {
        chain_id: cid,
        safe_address,
        to,
        value_wei,
        data_hex: "0x".into(),
        operation: 0,
        safe_tx_gas: "0".into(),
        base_gas: "0".into(),
        gas_price: "0".into(),
        gas_token: z.into(),
        refund_receiver: z.into(),
        nonce,
    }
}

fn apply_ens_result(s: &mut PfState, rail: Rail, res: Result<EnsResolutionResult, ServiceError>) {
    let r = match res {
        Ok(r) => r,
        Err(e) => {
            if rail == Rail::Railgun {
                s.preview.railgun_self_link_warning = Some(e.to_string());
            }
            return s.set_error(e.to_string());
        }
    };
    let badge = ens_badges_suffix(&r);
    if let Some(ref addr) = r.address {
        s.ppv2.ens_resolved = Some((r.name.clone(), addr.clone()));
        if rail == Rail::Railgun {
            let eoa = s.runtime.public_address.as_deref();
            let linked = eoa.is_some_and(|e| e.eq_ignore_ascii_case(addr));
            let msg = if linked {
                format!(
                    "SELF-LINK WARNING: {} resolves to your opened deposit \
                     EOA ({addr}) [{badge}]. Use a separate recipient.",
                    r.name
                )
            } else {
                format!(
                    "Verified [{badge}]: {} → {addr} (no match with opened deposit EOA).",
                    r.name
                )
            };
            s.preview.railgun_self_link_warning = Some(msg);
        }
        s.set_status(format!("Resolved {} → {addr} [{badge}].", r.name));
    } else {
        s.ppv2.ens_resolved = None;
        s.set_error(format!(
            "ENS {} returned no EVM address record [{badge}].",
            r.name
        ));
    }
    s.ens_last_result = Some(r);
}

fn apply_defi_plan(
    s: &mut PfState,
    rev: u64,
    res: Result<LiveDefiPlanResult, ServiceError>,
    (head, tok, disp): (String, Option<(String, u8)>, String),
) -> Option<RailClearSignSpec> {
    if s.cs.revision != rev {
        s.defi_status = None;
        return None;
    }
    let p = match res {
        Ok(p) => {
            let msg = if p.notes.is_empty() {
                format!("Simulated {} ({}) over Tor.", p.action, p.execution_mode)
            } else {
                p.notes.join(" ")
            };
            s.defi_status = Some(msg);
            p
        }
        Err(e) => {
            s.defi_status = Some(e.to_string());
            return None;
        }
    };
    let op = pick(
        p.safe_tx.is_some(),
        "safe.v141.execTransaction",
        "defi.local.plan",
    );
    let ch = (p.chain_id, is_known_mainnet(p.chain_id));
    let n = "ABI-encoded and simulated over Private Funds Tor with ERC-7730 clear-sign binding.";
    let mut sp = RailClearSignSpec::simple(
        Rail::NativeSignerDefi,
        op,
        head,
        ch,
        p.target_address,
        disp,
        n,
    );
    sp.production_opted_in = true;
    sp.value_wei_dec = (!p.value_wei_dec.trim().is_empty()).then_some(p.value_wei_dec);
    sp.calldata_hex = p.calldata_hex;
    sp.token = tok;
    sp.safe_tx = p.safe_tx;
    Some(sp)
}

impl PfState {
    pub(super) fn focus_modal(&mut self, modal: Modal) {
        if modal != Modal::ClearSign {
            self.discard_pool_review();
        }
        if modal == Modal::SeedRecovery {
            match self.active_rail {
                Rail::PrivacyPoolsV2 => {
                    self.select_import_chain(ppv2_chain_meta(self.ppv2.chain).0)
                }
                Rail::Railgun => {
                    self.select_import_chain(railgun_chain_meta(self.preview.railgun_chain).0)
                }
                _ => {}
            }
        }
        self.active_modal = modal;
        self.pending_modal_focus = modal != Modal::None;
    }
}

struct RailCx<'a, 'b, 'c> {
    w: &'a WorkspaceWindow,
    p: RailPanel<'a>,
    cx: &'b mut Context<'c, WorkspaceWindow>,
}

impl<'a, 'c> RailCx<'a, '_, 'c> {
    fn live(&self) -> bool {
        !self.w.service.is_fixture_mode() && !self.w.is_any_break_ui_active(self.cx)
    }

    fn mode(&self) -> BreakUiMode {
        self.w.break_ui_mode(self.cx)
    }

    fn wallet_open_cta(&self, chain: &str) -> (String, bool) {
        let st = self.p.state;
        match wallet_runtime_gap(st) {
            Some(msg) => (msg.into(), st.runtime.status_gen.is_none()),
            None => (format!("Open your {chain} wallet in Vault & Seed."), true),
        }
    }

    fn open_vault_btn(&self, id: &'static str) -> Button {
        self.modal(id, "Open Vault & Seed…", true, Modal::SeedRecovery)
    }

    fn ro(
        &self,
        id: impl Into<SharedString>,
        t: impl Into<SharedString>,
        v: impl Into<String>,
        tag: impl Into<SharedString>,
    ) -> AnyElement {
        readout_row(id, t, v, tag, self.cx)
    }

    fn ghost(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) + 'static,
    ) -> Button {
        Btn::view(id, lbl, Btn::Ghost, dis, f, self.cx)
    }

    fn prim(
        &mut self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: impl Fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) + 'static,
    ) -> Button {
        Btn::v_primary(id, lbl, dis, f, self.cx)
    }

    fn flip_btn(
        &mut self,
        id: &'static str,
        lbl: &'static str,
        dis: bool,
        field: fn(&mut PfState) -> &mut bool,
        msg: &'static str,
    ) -> Button {
        let cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.pf_update(cx, |s| {
                *field(s) ^= true;
                s.invalidate_clear_sign(msg);
            });
        };
        Btn::view(id, lbl, Btn::Ghost, dis, cb, self.cx)
    }

    fn modal(&self, id: &'static str, lbl: &'static str, prim: bool, m: Modal) -> Button {
        let cb = self.cx.listener(move |t, _, w, cx| {
            ensure_window_inputs(w, cx, &t.window_id);
            t.pf_update(cx, |s| s.focus_modal(m));
        });
        let kind = if prim { Btn::Primary } else { Btn::Ghost };
        Btn::of(id, lbl, kind, self.p.session.locked, cb)
    }

    fn stage(
        &self,
        id: &'static str,
        lbl: &'static str,
        k: Btn,
        dis: bool,
        sp: RailClearSignSpec,
    ) -> Button {
        let cb = self
            .cx
            .listener(move |t, _, _, cx| t.stage_rail_clear_sign(sp.clone(), None, cx));
        Btn::of(id, lbl, k, dis, cb)
    }

    fn tabs<T: Copy + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        opts: &[(T, &'static str)],
        cur: T,
        f: impl Fn(&mut PfState, T) + 'static,
    ) -> Div {
        let cb = move |t: &mut WorkspaceWindow, v, cx: &mut Context<WorkspaceWindow>| {
            t.pf_update(cx, |s| f(s, v));
        };
        SectionTabs::view_choices(id, opts, cur, cb, self.cx)
    }

    fn q_tabs<T: Copy + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        opts: &[(T, &'static str)],
        cur: T,
        set: fn(&mut PfState, T),
    ) -> Div {
        self.tabs(id, opts, cur, move |s, v| {
            set(s, v);
            s.discard_quote();
        })
    }

    fn inputs(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        fields: &[InputFieldSpec],
        tail: Option<AnyElement>,
    ) -> AnyElement {
        let mut els: Vec<AnyElement> = match &self.p.state.inputs {
            Some(inp) => fields
                .iter()
                .map(|&(i, w, f)| UiSurface::flex_input(i, w, f(inp), false).into_any_element())
                .collect(),
            None => vec![self.w.edit_inputs(id, lbl, self.cx)],
        };
        els.extend(tail);
        Row::field_strip(els)
    }

    fn amt_recip(
        &self,
        id: &'static str,
        lbl: &'static str,
        a: (&'static str, f32),
        r: (&'static str, f32),
    ) -> AnyElement {
        let fs: [InputFieldSpec; 2] = [(a.0, a.1, |i| &i.amount), (r.0, r.1, |i| &i.recipient)];
        self.inputs(id, lbl, &fs, None)
    }

    fn status_row(&mut self) -> AnyElement {
        self.w.rail_runtime_status_row(self.p.state, self.cx)
    }

    fn pack(&mut self, pack_id: &'static str, el_id: &'static str) -> AnyElement {
        self.w
            .render_inline_runtime_pack_row(pack_id, el_id, self.p.session, self.cx)
    }

    fn qr(&mut self, k: &'static str, ttl: impl Into<SharedString>, addr: &str) -> AnyElement {
        self.w.render_receive_qr_row(k, ttl, addr, self.p, self.cx)
    }

    fn panel_zcash(&mut self) -> Stateful<Div> {
        let (st, mode, live) = (self.p.state, self.mode(), self.live());
        let in_break = self.w.is_any_break_ui_active(self.cx);
        let pack_status = self.w.runtime_pack_status("anon_funds_zcash", self.cx);
        let off = self.p.policy.requires_hard_teardown || self.p.session.locked;
        let (label, prim, seed_dis) = zcash::seed_cta_spec(st, pack_status.as_ref(), !live, off);
        let seed_btn = self
            .modal("zcash-open-seed-recovery", label, prim, Modal::SeedRecovery)
            .disabled(seed_dis);
        let status = self.status_row();
        let pack = self.pack("anon_funds_zcash", "zcash-pack");
        let qr = zcash::valid_unified_address(st, in_break).map(|ua| {
            self.qr(
                "zcash-unified-addr",
                "Orchard Unified Receive Address QR",
                ua,
            )
        });
        let slots = zcash::ZcashSlots {
            status,
            pack,
            seed_btn,
            qr,
        };
        zcash::render_panel(
            (st, self.p.policy.detail.as_str(), pack_status.as_ref()),
            (mode, live, in_break),
            (!self.p.policy.network_allowed, off, self.p.session.locked),
            slots,
            |t: &mut WorkspaceWindow, cx| t.reconcile_private_rail_pending(Rail::Zcash, None, cx),
            self.cx,
        )
    }

    fn add_qr(
        &mut self,
        p: FormPageBuilder,
        k: &'static str,
        ttl: impl Into<SharedString>,
        addr: Option<&str>,
    ) -> FormPageBuilder {
        match addr {
            Some(a) => p.row(self.qr(k, ttl, a)),
            None => p,
        }
    }

    fn view_btn<T: Send + 'static>(
        &mut self,
        (id, busy_l, idle_l): ReadLabels,
        (kind, style, dis): ReadMeta,
        run: impl Fn(&DesktopService) -> Result<T, ServiceError> + Clone + Send + 'static,
        app: impl Fn(&mut PfState, T) + Clone + 'static,
    ) -> Button {
        let lbl = pick(reading(self.p.state, kind), busy_l, idle_l);
        let cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.load_wallet_view(kind, run.clone(), app.clone(), cx);
        };
        Btn::view(id, lbl, style, dis, cb, self.cx)
    }

    fn pool_btn<T: Send + 'static>(
        &mut self,
        (id, busy_l, idle_l): ReadLabels,
        (kind, style, dis): ReadMeta,
        sid: Option<Uuid>,
        run: impl Fn(&DesktopService, Uuid) -> Result<T, ServiceError> + Clone + Send + 'static,
        app: impl Fn(&mut PfState, T) + Clone + 'static,
    ) -> Button {
        let lbl = pick(reading(self.p.state, kind), busy_l, idle_l);
        let cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            if let Some(sid) = sid {
                let (run, app) = (run.clone(), app.clone());
                t.load_wallet_view(kind, move |svc| run(svc, sid), app, cx);
            }
        };
        Btn::view(id, lbl, style, dis, cb, self.cx)
    }

    fn ens_btn(&mut self) -> Button {
        let rail = self.p.state.active_rail;
        let (id, kind) = match rail {
            Rail::PrivacyPoolsV2 => ("ppv2-resolve-ens", Btn::Ghost),
            Rail::Railgun => ("railgun-check-ens", Btn::Ghost),
            Rail::NativeSignerDefi => ("signer-defi-resolve-ens", Btn::Primary),
            _ => unreachable!(),
        };
        let busy = self.p.state.ens_resolve_gen.is_some();
        let rg = pick(busy, "Checking Tor…", "Check .eth Linkability");
        let std = pick(busy, "Resolving Tor…", "Resolve .eth Over Tor");
        let lbl = pick(rail == Rail::Railgun, rg, std);
        let wallet_gap = self.p.state.runtime.status_loaded && !self.p.state.wallet_sidecar_ready();
        let dis = !self.p.policy.network_allowed
            || wallet_gap
            || busy
            || self.w.is_any_break_ui_active(self.cx);
        let cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.resolve_private_ens_over_tor(rail, cx);
        };
        Btn::view(id, lbl, kind, dis, cb, self.cx)
    }

    fn pool_selectors(&mut self, ctx: &ShieldedPoolCtx) -> Div {
        let rg = ctx.rail == Rail::Railgun;
        let on_c = move |s: &mut PfState, c: &'static str| {
            let slot = if rg {
                &mut s.preview.railgun_chain
            } else {
                &mut s.ppv2.chain
            };
            if *slot != c {
                *slot = c;
                s.select_import_chain(
                    if rg {
                        railgun_chain_meta(c)
                    } else {
                        ppv2_chain_meta(c)
                    }
                    .0,
                );
                if rg {
                    s.preview.railgun_snapshot = None;
                    s.invalidate_clear_sign("RAILGUN network changed — re-stage review.");
                } else {
                    s.clear_pool();
                    s.invalidate_clear_sign("Privacy Pools v2 network changed — re-stage review.");
                }
            }
        };
        let on_a = move |s: &mut PfState, a: &'static str| {
            let slot = if rg {
                &mut s.preview.railgun_asset
            } else {
                &mut s.ppv2.asset
            };
            if *slot != a {
                *slot = a;
                let rg_m = "RAILGUN asset changed — re-stage review.";
                let pp_m = "Privacy Pools v2 asset changed — re-stage review.";
                s.invalidate_clear_sign(pick(rg, rg_m, pp_m));
            }
        };
        let rg_cs = RAILGUN_NETWORKS.map(|(_, c)| (c, c));
        let pp_cs = PPV2_NETWORKS.map(|(_, c)| (c, c));
        let cs = if rg { &rg_cs[..] } else { &pp_cs[..] };
        let assets = ["USDC", "ETH"].map(|a| (a, a));
        let c_bar = self.tabs(pick(rg, "railgun-chain", "ppv2-chain"), cs, ctx.chain, on_c);
        let a_bar = self.tabs(
            pick(rg, "railgun-asset", "ppv2-asset"),
            &assets,
            ctx.asset,
            on_a,
        );
        UiSurface::bar().justify_between().child(c_bar).child(a_bar)
    }

    fn stage_bar(&self, ctx: &ShieldedPoolCtx, ops: &[StageMeta<'_>]) -> Div {
        let mut bar = UiSurface::bar();
        for (raw, dis, tgt, amt) in ops {
            let p: Vec<&'static str> = raw.split('|').collect();
            let k = match p[2] {
                "P" => Btn::Primary,
                "D" => Btn::Danger,
                _ => Btn::Ghost,
            };
            let spec = ctx.spec(p[3], p[4], tgt, amt.clone(), p[5]);
            bar = bar.child(self.stage(p[0], p[1], k, *dis, spec));
        }
        bar
    }

    fn panel_activity(&mut self) -> AnyElement {
        const PAGE: usize = 16;
        let (st, mode) = (self.p.state, self.mode());
        use super::state::ActivityLoad::*;
        let saved = match &st.activity.load {
            _ if mode != BreakUiMode::Normal => Arc::default(),
            Ready(rows) => rows.clone(),
            Failed => {
                let act = ("pf-activity-retry", "Retry", Btn::Ghost, false);
                let cb = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
                    t.pf_update(cx, |s| s.activity.load = Idle);
                };
                return Row::view_action(
                    "Couldn’t read wallet activity",
                    "Check the wallet connection.",
                    act,
                    cb,
                    self.cx,
                );
            }
            Idle | Reading(_) => {
                if matches!(st.activity.load, Idle) {
                    self.w.load_wallet_activity(st, self.cx);
                }
                return UiSurface::quiet("Reading activity…", self.cx).into_any_element();
            }
        };
        let previews: Vec<_> = rail_rows_for_mode_with_live(st, st.active_rail, mode, &[])
            .into_iter()
            .map(|row| ActivityEntry {
                source: "Previews",
                network: "Local",
                updated: String::new(),
                row,
            })
            .collect();
        let (q, flt) = (
            st.filter_query.trim().to_ascii_lowercase(),
            st.activity.filter,
        );
        let hit =
            move |e: &&ActivityEntry| (flt.is_empty() || flt == e.source) && e.row.matches(&q);
        let entries: Vec<_> = saved.iter().chain(&previews).filter(&hit).collect();
        let (count, pages) = (entries.len(), entries.len().div_ceil(PAGE).max(1));
        let page = st.activity.page.min(pages - 1);
        let rows = entries
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|e| {
                let mut r = e.row.clone();
                if !e.updated.is_empty() {
                    r.secondary = format!("{} · {}", e.updated, r.secondary);
                }
                r
            })
            .collect();
        let not_live = mode != BreakUiMode::Normal;
        let refresh = self.w.state_button(
            "pf-activity-refresh",
            "Refresh",
            not_live,
            |s| s.activity.load = Idle,
            self.cx,
        );
        let exp_cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.export_wallet_activity(activity_csv(saved.iter().chain(&previews).filter(&hit)), cx);
        };
        let exp = self.ghost(
            "pf-activity-export",
            "Export redacted CSV",
            not_live || count == 0,
            exp_cb,
        );
        let mut actions = UiSurface::bar().child(refresh).child(exp);
        let navs = [
            ("Previous", page.saturating_sub(1)),
            ("Next", (page + 1).min(pages - 1)),
        ];
        for (lbl, target) in navs {
            let nav = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
                t.pf_update(cx, |s| {
                    s.activity.page = target;
                    s.rail_list_scroll = VirtualListScrollHandle::new();
                });
            };
            actions =
                actions.child(self.ghost(format!("pf-activity-{lbl}"), lbl, target == page, nav));
        }
        let on_flt = |s: &mut PfState, f| {
            s.activity.filter = f;
            s.activity.page = 0;
            s.rail_list_scroll = VirtualListScrollHandle::new();
        };
        let tabs = self.tabs("pf-activity-filter", &ACTIVITY_FILTERS, flt, on_flt);
        let ttl = format!("{count} matches · Page {} of {pages}", page + 1);
        let sub = "Latest 64 reviews plus transactions and local previews. \
                   Export omits addresses, hashes and memos.";
        let head = PageHeader::new(ttl)
            .compact()
            .subtitle(sub)
            .right(actions)
            .render(self.cx);
        let list = self
            .w
            .render_virtualized_rail_rows(st, "Activity", "No matching activity", rows, self.cx)
            .into_any_element();
        UiSurface::col()
            .child(tabs)
            .child(head)
            .child(list)
            .into_any_element()
    }

    fn panel_wallet_quote(&mut self) -> AnyElement {
        use BridgeAsset::{BaseUsdc, EthereumEth, TempoUsdce};
        let st = self.p.state;
        let (fixture, ai) = (
            self.w.service.is_fixture_mode(),
            st.overview_tab == OverviewTab::FundAi,
        );
        let live_swap = !ai && !fixture;
        let mut assets = [BaseUsdc, EthereumEth, TempoUsdce].map(|a| (a, a.short_label()));
        if live_swap {
            assets[1].1 = "Ethereum WETH";
        }
        let providers = [
            (EthereumEth, "zkAPI"),
            (BaseUsdc, "Venice"),
            (TempoUsdce, "Boundless"),
        ];
        let (src, dst) = (st.quote_source, st.quote_target);
        let decimals = src.relay_decimals() as u8;
        let prec = if fixture { decimals } else { decimals.min(8) };
        let amount = parse_positive_decimal_units(&st.amount_draft, prec);
        let recip = if st.recipient_draft.trim().is_empty() && ai {
            Ok(None)
        } else {
            parse_nonzero_evm_addr(&st.recipient_draft).map(Some)
        };
        let own = st.runtime.public_address.as_ref();
        let self_addr = own.is_some_and(|o| o.eq_ignore_ascii_case(st.recipient_draft.trim()));
        let amt_err = pick(
            prec == 8,
            "Enter a positive amount with up to eight decimal places.",
            "Enter a positive amount in the source asset’s units.",
        );
        let gap = wallet_runtime_gap(st);
        let open_wallet = !fixture
            && self.p.policy.network_allowed
            && self.mode() == BreakUiMode::Normal
            && st.runtime.chain_id != Some(src.chain_id());
        let hint = if !self.p.policy.network_allowed {
            Some(self.p.policy.headline.as_str())
        } else if !fixture && self.mode() != BreakUiMode::Normal {
            Some("Leave the preview to request a wallet quote.")
        } else if open_wallet {
            Some(gap.unwrap_or("Open the source wallet in Vault & Seed."))
        } else if !ai && fixture && src == dst {
            Some("Choose different assets for the swap.")
        } else if amount.is_err() {
            Some(amt_err)
        } else if recip.is_err() {
            Some("Enter a valid, nonzero Ethereum address. Check mixed-case spelling.")
        } else if ai && !fixture && self_addr {
            Some("Use the provider’s deposit address or leave it blank.")
        } else {
            None
        };
        let (to, route, dst_chain, dst_sym) = if live_swap {
            let to_base = !st.swap_to_eth;
            let opts = [(true, "Base WETH"), (false, "Ethereum USDC")];
            let bar = self.q_tabs("pf-quote-target", &opts, to_base, |s, b| s.swap_to_eth = !b);
            if to_base {
                (bar, "Base WETH".into(), 8453, "WETH")
            } else {
                (bar, "Ethereum USDC".into(), 1, "USDC")
            }
        } else {
            let targets = if ai { &providers } else { &assets };
            let Some((_, dest)) = targets.iter().find(|(a, _)| *a == dst) else {
                return UiSurface::quiet("Destination unavailable.", self.cx).into_any_element();
            };
            let bar = self.q_tabs("pf-quote-target", targets, dst, |s, a| s.quote_target = a);
            let r = if ai {
                format!("{dest} ({})", dst.short_label())
            } else {
                dst.short_label().into()
            };
            (bar, r, dst.chain_id(), dst.symbol())
        };
        let source = pick(live_swap && src == EthereumEth, "WETH", src.symbol());
        let slip = st.slippage_bps;
        let dec_amt = amount
            .map(|u| format_exact_decimal(u, prec, true))
            .unwrap_or_default();
        let req = PrivateQuoteRequest {
            source_chain_id: src.chain_id(),
            source_token_symbol: source,
            source_amount_decimal: dec_amt,
            destination_chain_id: dst_chain,
            destination_token_symbol: dst_sym,
            max_slippage_bps: slip as u32,
            recipient_address: recip.unwrap_or_default(),
        };
        let title = pick(ai, "Fund AI", "Swap assets");
        let disp_t = req
            .recipient_address
            .clone()
            .unwrap_or_else(|| "No provider deposit address".into());
        let amt_s = format!(
            "{} {} {source} → {route} · Max slippage {}.{:02}%",
            req.source_amount_decimal,
            src.chain_name(),
            slip / 100,
            slip % 100
        );
        let op = pick(ai, "preview.fund_ai", "preview.swap");
        let p_note = "Preview only. No signature or transfer.";
        let mut spec = RailClearSignSpec::simple(
            Rail::Overview,
            op,
            title,
            (src.chain_id(), true),
            disp_t,
            amt_s,
            p_note,
        );
        spec.token = Some((source.into(), decimals));
        let src_opts = if fixture { &assets[..] } else { &assets[..2] };
        let from = self.q_tabs("pf-quote-source", src_opts, src, |s, a| s.quote_source = a);
        let slip_opts = [(30, "0.3%"), (50, "0.5%"), (100, "1%"), (200, "2%")];
        let slip_bar = self.q_tabs("pf-quote-slip", &slip_opts, slip, |s, b| s.slippage_bps = b);
        let lbl = pick(fixture, "Review request", "Preview quote");
        let dis = hint.is_some() || st.wallet_views.pending.is_some();
        let on_rev = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.stage_rail_clear_sign(spec.clone(), None, cx);
            if !fixture {
                let r = req.clone();
                let run = move |s: &DesktopService| {
                    if ai {
                        s.private_ai_fund_quote(r)
                    } else {
                        s.private_swap_quote(r)
                    }
                };
                t.load_wallet_view(
                    WalletRead::Quote,
                    run,
                    |s, q| s.wallet_views.quote = Some(q),
                    cx,
                );
            }
        };
        let review = if open_wallet && gap.is_none() {
            let rev = self.ghost("pf-quote-preview", lbl, dis, on_rev);
            Btn::pair(self.open_vault_btn("pf-quote-open-vault"), rev).into_any_element()
        } else {
            self.prim("pf-quote-preview", lbl, dis, on_rev)
                .into_any_element()
        };
        let note = if fixture {
            "Fixture preview. No funds move."
        } else if live_swap && src.chain_id() == dst_chain {
            "Mainnet preview only. CoW receives the recipient address to price this swap."
        } else {
            "Mainnet preview only. No signature or transfer."
        };
        let inputs = self.amt_recip(
            "pf-quote-edit",
            "Enter amount and address",
            ("pf-quote-amount", 120.),
            ("pf-quote-address", 180.),
        );
        let to_lbl = pick(ai, "Provider", "To");
        let rec_lbl = pick(ai, "Optional provider address", "Recipient address");
        let rec_sub = hint.unwrap_or("Editing any field cancels the preview.");
        FormPageBuilder::new("pf-quote-page")
            .section_sub("pf-quote", title, note, self.cx)
            .sub("From", "", from, self.cx)
            .sub(to_lbl, route, to, self.cx)
            .sub("Max slippage", "", slip_bar, self.cx)
            .row(inputs)
            .sub(rec_lbl, rec_sub, review, self.cx)
            .finish(self.cx)
            .into_any_element()
    }

    fn payment_reviews(&mut self) -> AnyElement {
        let mut page =
            FormPageBuilder::new("money-payment-reviews").bare_section("payment-tools", self.cx);
        for (id, title, detail, label, target) in [
            (
                "pay-coinbase",
                "Coinbase for Agents",
                "Check spending limits and review proposed x402 payments or spot trades.",
                "Open Coinbase",
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Coinbase,
                },
            ),
            (
                "pay-inbox",
                "Wallet requests",
                "Inspect what an agent wants to spend and review the exact amount.",
                "Review requests",
                CloakDestination::Quill {
                    sub: QuillSubRoute::Agents,
                },
            ),
        ] {
            let action = Btn::v_win_act(
                id,
                label,
                Btn::Secondary,
                move |this, w, cx| {
                    this.navigate_with_return(
                        "Payments",
                        CloakDestination::PrivateFunds {
                            sub: PrivateFundsSubRoute::Payments,
                        },
                        target.clone(),
                        w,
                        cx,
                    );
                },
                self.cx,
            );
            page = page.sub(title, detail, action, self.cx);
        }
        page.finish(self.cx).into_any_element()
    }

    fn panel_overview(&mut self, funds: &FundsStore) -> Stateful<Div> {
        let (st, sess, mode) = (self.p.state, self.p.session, self.mode());
        let h = st.privacy_shield_hidden || sess.locked;
        let mut pos = Vec::new();
        match mode {
            BreakUiMode::One => {
                let s = "Dev /break-ui single-item fixture · Holds: 0.00";
                pos.push(Row::kv_sub(
                    "Preview Shielded Vault (1)",
                    s,
                    mask_if_shielded("1.00 USDC", h),
                    self.cx,
                ));
            }
            BreakUiMode::WorstCase => {
                let n = Format::end_truncate(
                    "aleksandra-wisniewska-kowalczyk-safe-v141-treasury.eth",
                    44,
                );
                let s = "Dev /break-ui stress · Holds: 999,999.999999 USDC";
                let v = mask_if_shielded("999,999,999.999999 USDC", h);
                pos.push(Row::kv_sub(n, s, v, self.cx));
            }
            _ if mode == BreakUiMode::Empty || funds.positions.is_empty() => {
                let empty = mode == BreakUiMode::Empty;
                let s = pick(
                    empty,
                    "Zero custody positions synced.",
                    "No custody positions synced yet.",
                );
                pos.push(Row::kv_sub(
                    "Observed Local Positions",
                    s,
                    mask_if_shielded("—", h),
                    self.cx,
                ));
            }
            _ => {
                let loc = sess.display_locale;
                for (ix, p) in funds.positions.iter().enumerate() {
                    let obs = p
                        .observed
                        .format_with_unit(loc)
                        .unwrap_or_else(|_| p.observed.atomic_decimal.clone());
                    let holds = p.total_unresolved_holds().map_or_else(
                        |_| "—".into(),
                        |v| format_exact_decimal(v, p.observed.decimals, true),
                    );
                    let ttl = format!(
                        "{} · Holds: {}",
                        p.observed_source,
                        mask_if_shielded(&holds, h)
                    );
                    let (acc, val) = (
                        mask_if_shielded(&p.account_id, h),
                        mask_if_shielded(&obs, h),
                    );
                    pos.push(self.ro(format!("pf-overview-pos-{ix}"), ttl, acc, val));
                }
            }
        }
        if mode == BreakUiMode::Normal
            && let Some(a) = &st.runtime.public_address
            && let Ok(v) = parse_nonzero_evm_addr(a)
        {
            pos.push(self.qr("overview-wallet-eoa", "Opened EVM Custody Address QR", &v));
        }
        let probing = st.runtime.status_gen.is_some();
        let preview = mode != BreakUiMode::Normal;
        let paused = self.p.policy.requires_hard_teardown
            || sess.locked
            || st.sync.locked
            || sess.offline_session_enforced
            || st.sync.offline
            || sess.security_profile == SecurityProfile::LocalOnly
            || st.sync.profile == Some(SecurityProfile::LocalOnly);
        let scs = [
            ("EVM wallet", &st.runtime.all.wallet_sidecar),
            ("Zcash wallet", &st.runtime.all.zcash_sidecar),
        ];
        for (name, st_s) in scs {
            let (lbl, detail) = match st_s {
                _ if preview => ("Preview", "Live wallet checks pause during preview."),
                Some(s) if s.staged && s.verified => (
                    pick(s.running, "Running · Verified", "Staged · Verified"),
                    s.detail.as_str(),
                ),
                Some(s) => ("Not connected", s.detail.as_str()),
                None if paused => (
                    self.p.policy.short_human_status(),
                    self.p.policy.detail.as_str(),
                ),
                None if probing => ("Checking…", "Checking wallet status…"),
                None => ("Not connected", "Select Refresh to check the wallet."),
            };
            pos.push(Row::kv_sub(name, detail, lbl, self.cx));
        }
        let summary_val = match mode {
            BreakUiMode::Empty => "0 positions".into(),
            BreakUiMode::One => "1 preview position".into(),
            BreakUiMode::WorstCase => "999,999,999.999999 USDC".into(),
            BreakUiMode::Huge => "1,284 entries / rail".into(),
            _ => Format::plural(
                funds.positions.len(),
                "observed position",
                "observed positions",
            ),
        };
        pos.push(Row::kv_sub(
            "Observed Custody Summary",
            "From local wallet records",
            mask_if_shielded(&summary_val, h),
            self.cx,
        ));
        #[cfg(feature = "pack-private-crypto")]
        {
            let bkp = match &st.preview.seal_backup_gate {
                SealBackupGate::VerifiedByBinary { .. } => "Verified",
                SealBackupGate::ExportedUnverified { .. } => "Exported · Unverified",
                SealBackupGate::NotExported => "Not verified",
            };
            pos.push(Row::kv_sub(
                "SEAL backup",
                "Encrypted archive · owner only",
                bkp,
                self.cx,
            ));
        }
        let dis = probing || paused || preview;
        let r_lbl = pick(probing, "Refreshing…", "Refresh");
        let on_ref = WorkspaceWindow::refresh_private_rails_runtime_status;
        let refresh = self.ghost("private-refresh-rails-status", r_lbl, dis, on_ref);
        let gallery = self.money_gallery(false);
        let head = PageHeader::new("Wallet details")
            .compact()
            .right(refresh)
            .render(self.cx);
        FormPageBuilder::new("private-overview-page")
            .gap(12.)
            .standalone(gallery, self.cx)
            .standalone(head, self.cx)
            .bare_section("private-overview-positions", self.cx)
            .rows(pos)
            .finish(self.cx)
            .max_w(px(OVERVIEW_MAX_W))
    }

    fn panel_ppv2(&mut self) -> Stateful<Div> {
        let (st, p) = (self.p.state, self.p);
        let ctx = ShieldedPoolCtx::new(p, Rail::PrivacyPoolsV2, self.live());
        let (cid, chain, asset, live, net) = (ctx.cid, ctx.chain, ctx.asset, ctx.live, ctx.net);
        let target = ctx.evm_addr.as_deref().unwrap_or("");
        let dep_n = "Public deposit enters 0xbow Privacy Pool over isolated Tor.";
        let shield = ctx.spec("ppv2.deposit", "Shield", target, None, dep_n);
        let ready = st.ppv2.readiness.as_ref();
        let max_note = ready.and_then(|r| r.max_spendable_note_by_asset.get(asset));
        let spendable = ready.and_then(|r| r.spendable_by_asset.get(asset));
        let has_note =
            spendable.is_some() || ready.and_then(|r| r.pending_by_asset.get(asset)).is_some();
        let above = max_note
            .and_then(|m| parse_positive_decimal_units(m, ctx.decimals).ok())
            .zip(ctx.amt_res.as_ref().ok())
            .is_some_and(|(l, a)| *a > l);
        let (shield_ok, exit_ok, mut hint) = ppv2_readiness_hint(p, &ctx, above, ready);
        if live && let Some(r) = ready {
            if !r.trees_loaded_in_memory {
                hint += " Sync pool to reload Merkle trees before proving.";
            }
            if !st.privacy_shield_hidden {
                if let Some(sp) = spendable {
                    hint += &format!(" Spendable: {sp} {asset}.");
                }
                if let Some(m) = max_note {
                    hint += &format!(" Single-note limit: {m} {asset} before fees.");
                }
            }
        }
        if let Err(e) = &ctx.amt_res {
            hint += &format!(" {e}");
        } else if ctx.evm_addr.is_err() && exit_ok {
            hint += " Enter a valid 0x or .eth recipient to unshield or transfer.";
        }
        let art_ok = ready.is_some_and(|r| r.worker_available && r.artifacts_ready);
        let prove_ok = art_ok && ready.is_some_and(|r| r.trees_loaded_in_memory);
        let pend_unk = st.ppv2.unknown_outcome_pending;
        let can_stage = shield_ok && ctx.amt_res.is_ok() && (!live || (prove_ok && !pend_unk));
        let can_exit = can_stage && exit_ok && ctx.evm_addr.is_ok();
        let can_rq = net && !ctx.busy && (!live || (ctx.conn && art_ok && has_note && !pend_unk));
        let live_sum = st
            .wallet_views
            .pool
            .as_ref()
            .map(|s| super::models::pool_summary(s, asset));
        let pv_m = format!("Preview only. Presets fill the {asset} deposit amount.");
        let (op_m, can_open) = self.wallet_open_cta(chain);
        let id_m = "Sync to check pool activity. Event counts can include repeat deposits.";
        let pool_sub = ctx.status_sub(p, true, pv_m, op_m, live_sum, id_m);
        let mut presets = UiSurface::bar();
        if live {
            if net && !ctx.conn && can_open {
                presets = presets.child(self.open_vault_btn("ppv2-open-vault-seed"));
            }
            if ready.is_none_or(|r| !r.artifacts_ready) {
                let dis =
                    !net || !ctx.conn || ctx.busy || ready.is_some_and(|r| !r.worker_available);
                let style = if ctx.conn { Btn::Primary } else { Btn::Ghost };
                let run = move |s: &DesktopService, sid| s.prewarm_privacy_pool(cid, sid);
                let app = |s: &mut PfState, r: PrivacyPoolsReadiness| {
                    let done = r.artifacts_ready;
                    s.apply_pool_readiness(r);
                    if done {
                        s.set_status("Privacy Pools v2 circuits verified and cached over Tor.");
                    }
                };
                presets = presets.child(self.pool_btn(
                    ("ppv2-prewarm", "Prewarming…", "Prewarm Circuits"),
                    (WalletRead::Prewarm, style, dis),
                    ctx.session,
                    run,
                    app,
                ));
            }
            let dis = !net || !ctx.conn || st.privacy_shield_hidden || ctx.busy;
            let run = move |s: &DesktopService, sid| s.sync_privacy_pool(cid, sid);
            let app = |s: &mut PfState, (stats, r)| {
                s.wallet_views.pool = Some(stats);
                s.apply_pool_readiness(r);
            };
            presets = presets.child(self.pool_btn(
                ("ppv2-sync", "Syncing…", "Sync pool"),
                (WalletRead::Pool, Btn::Ghost, dis),
                ctx.session,
                run,
                app,
            ));
        }
        let vals = if asset == "ETH" {
            ["0.05", "0.1", "0.5", "1"]
        } else {
            ["100", "500", "1000", "5000"]
        };
        for amt in vals {
            let (mut dep, lbl) = (shield.clone(), format!("{amt} {asset}"));
            dep.amount_display = lbl.clone();
            let cb = self.cx.listener(move |t, _, w, cx| {
                ensure_window_inputs(w, cx, &t.window_id);
                let inp = with_window_state(cx, &t.window_id, |s| {
                    s.invalidate_clear_sign("Deposit amount changed.");
                    s.amount_draft = amt.into();
                    s.inputs.as_ref().map(|i| i.amount.clone())
                });
                if let Some(i) = inp {
                    i.update(cx, |i, cx| i.set_value(amt, w, cx));
                }
                if !live && !dep.target_address.is_empty() {
                    t.stage_rail_clear_sign(dep.clone(), None, cx);
                }
                cx.notify();
            });
            let (id, dis) = (
                format!("ppv2-amount-{asset}-{amt}"),
                !net || (!ctx.conn && live) || ctx.busy,
            );
            presets = presets.child(Btn::of(id, lbl, Btn::Ghost, dis, cb));
        }
        let ens_val = st.ppv2.ens_resolved.as_ref().map_or_else(
            || "Bulk-only ASP; .eth & Basenames (ENSIP-10) lookups route strictly over Tor.".into(),
            |(n, a)| {
                let res = st
                    .ens_last_result
                    .as_ref()
                    .filter(|r| r.name.eq_ignore_ascii_case(n));
                let badge = res.map(ens_badges_suffix).unwrap_or_else(|| "Tor".into());
                format!("Resolved {n} → {a} [{badge}]")
            },
        );
        let bridge_sub = match &st.ppv2.allocated_ephemeral {
            Some(ep) => {
                let a = mask_if_shielded(&ep.address, st.privacy_shield_hidden);
                format!(
                    "One-time address #{}: {a} (disjoint from main EOA for Work/Cloud payouts)",
                    ep.address_index
                )
            }
            None => "Allocate a fresh one-time address to route Work/Cloud payouts or jump to \
                     1-Click Private AI Funding."
                .into(),
        };
        let a_dis = !net || !ctx.conn || !live || ctx.busy;
        let a_run = move |s: &DesktopService| {
            let lbl = format!("PPv2 {chain} Work/Cloud Bridge");
            s.allocate_ephemeral_recipient(cid, "privacy_pools_bridge", &lbl)
        };
        let a_app = |s: &mut PfState, ep: AllocatedEphemeralRecipient| {
            s.set_status(format!(
                "Allocated one-time bridge address #{} ({}).",
                ep.address_index, ep.address
            ));
            s.ppv2.allocated_ephemeral = Some(ep);
        };
        let alloc_btn = self.view_btn(
            (
                "ppv2-alloc-ephemeral",
                "Allocating…",
                "New One-Time Address",
            ),
            (WalletRead::EphemeralAlloc, Btn::Ghost, a_dis),
            a_run,
            a_app,
        );
        let f_cb = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.pf_update(cx, |s| {
                s.active_rail = Rail::Overview;
                s.select_overview(OverviewTab::FundAi);
            });
        };
        let fund_btn = self.ghost("ppv2-open-fund-ai", "Fund AI Privately →", !net, f_cb);
        let rq_amt = ctx.amt_disp.is_empty().then(|| format!("0 {asset}"));
        let ops = [
            (PPV2_OPS[0], !can_stage, target, None),
            (PPV2_OPS[1], !can_exit, target, None),
            (PPV2_OPS[2], !can_exit, target, None),
            (PPV2_OPS[3], !can_rq, target, rq_amt),
        ];
        let bar = self.stage_bar(&ctx, &ops);
        let inputs = self.amt_recip(
            "ppv2-edit-inputs",
            "Amount and exit / transfer recipient",
            ("ppv2-amount-input", 116.),
            ("ppv2-target-input", 160.),
        );
        let sels = self.pool_selectors(&ctx);
        let status = self.status_row();
        let pack = self.pack("anon_funds_ppv2", "ppv2-pack");
        let ens_b = self.ens_btn();
        let mut pg = FormPageBuilder::new("ppv2-panel")
            .gap(12.)
            .standalone(sels, self.cx);
        if live && pend_unk {
            let m = Some("Refresh and check Activity before sending again.".into());
            let h = "Wallet operation needs checking";
            pg = pg.banner(NoticeTone::SecurityOrange, h, m, self.cx);
        }
        let ens_t = "Tor .eth ENS / ENSIP-10 & ASP Screening";
        let br_t = "Work / Cloud Bridge & Private AI Funding";
        let pool_t = format!("{chain} pool ({asset})");
        let act_t = format!("Shield / Transfer / Exit ({chain} · {asset} · Chain {cid})");
        let ens_m = st.ppv2.ens_resolved.is_some();
        let ok = ctx.evm_addr.is_ok();
        let pair = Btn::pair(alloc_btn, fund_btn);
        pg = pg
            .bare_section("ppv2-status-group", self.cx)
            .row(status)
            .sub(pool_t, pool_sub, presets, self.cx)
            .row(pack)
            .selectable(
                "ppv2-ens-resolved-text",
                ens_t,
                ens_val,
                ens_m,
                ens_b,
                self.cx,
            )
            .row(inputs)
            .selectable("ppv2-target-hint-text", act_t, hint, ok, bar, self.cx)
            .sub(br_t, bridge_sub, pair, self.cx);
        if let Some(ep) = &st.ppv2.allocated_ephemeral {
            let ttl = format!(
                "One-Time Bridge Deposit QR (#{} · {chain})",
                ep.address_index
            );
            pg = self.add_qr(pg, "ppv2-ephemeral-bridge", ttl, Some(&ep.address));
        }
        let tgt_ttl = format!("Target Address QR ({chain})");
        pg = self.add_qr(pg, "ppv2-target", tgt_ttl, ctx.evm_addr.as_deref().ok());
        for id in ready
            .filter(|_| live)
            .into_iter()
            .flat_map(|r| &r.in_flight_op_ids)
        {
            let (op, dis) = (id.clone(), !net || ctx.busy || !ctx.conn);
            let rid = format!("ppv2-reconcile-{id}");
            let act = (rid, "Reconcile Pending", Btn::Primary, dis);
            let cb = move |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
                t.read_pool_status(Some(op.clone()), cx);
            };
            pg = pg.view_action("Pending wallet operation", id.clone(), act, cb, self.cx);
        }
        pg.finish(self.cx)
    }

    fn panel_railgun(&mut self) -> Stateful<Div> {
        let (st, p) = (self.p.state, self.p);
        let ctx = ShieldedPoolCtx::new(p, Rail::Railgun, self.live());
        let (cid, chain, asset, live, net) = (ctx.cid, ctx.chain, ctx.asset, ctx.live, ctx.net);
        let raw_recip = st.recipient_draft.trim();
        let is_ozk = raw_recip.starts_with("0zk")
            && raw_recip.len() >= 60
            && raw_recip.bytes().all(|b| b.is_ascii_alphanumeric());
        let self_eoa = st.runtime.public_address.as_deref().unwrap_or("");
        let dep_tgt = pick(
            self_eoa.is_empty(),
            "0x0000000000000000000000000000000000000001",
            self_eoa,
        );
        let can_base = net && !ctx.busy && ctx.amt_res.is_ok() && (!live || ctx.conn);
        let evm_tgt = ctx.evm_addr.as_deref().unwrap_or("");
        let ops = [
            (RG_OPS[0], !can_base, dep_tgt, None),
            (RG_OPS[1], !(can_base && is_ozk), raw_recip, None),
            (
                RG_OPS[2],
                !(can_base && ctx.evm_addr.is_ok()),
                evm_tgt,
                None,
            ),
        ];
        let tx_bar = self.stage_bar(&ctx, &ops);
        let vk_busy = st.preview.railgun_vk_busy_gen.is_some();
        let vk_blk = vk_busy
            || self.w.is_any_break_ui_active(self.cx)
            || p.session.locked
            || p.session.offline_session_enforced
            || p.session.security_profile == SecurityProfile::LocalOnly;
        let rev = st.preview.railgun_viewing_key_revealed.is_some();
        let rev_lbl = pick(
            vk_busy,
            "Authorizing…",
            pick(rev, "Hide Key", "Reveal Viewing Key"),
        );
        let on_vk = WorkspaceWindow::reveal_railgun_viewing_key_live;
        let rev_btn = self.ghost("railgun-reveal-vk", rev_lbl, vk_blk, on_vk);
        let vk_ctrls = if rev {
            let copy_cb = self.cx.listener(|t, _, _, cx| {
                let wid = t.window_id.clone();
                let sec = with_window_state(cx, &wid, |s| {
                    s.preview
                        .railgun_viewing_key_revealed
                        .clone()
                        .map(ZeroizingText::new)
                });
                if let Some(sec) = sec {
                    copy_owned_secret_to_clipboard(cx, &wid, &t.service, &sec);
                    let m = "Copied RAILGUN viewing key (auto-scrubs in 30s or on hide/lock).";
                    t.pf_update(cx, |s| s.set_status(m));
                }
            });
            let cp = CopySecretButton::ephemeral(
                "railgun-copy-vk",
                "Copy (Auto-Scrub)",
                false,
                vk_blk,
                copy_cb,
            );
            Btn::pair(cp, rev_btn).into_any_element()
        } else {
            rev_btn.into_any_element()
        };
        let snap_sum = st.preview.railgun_snapshot.as_ref().map(|snap| {
            let priv_str = if snap.private_balances.is_empty() {
                "0 shielded".into()
            } else {
                snap.private_balances
                    .iter()
                    .take(3)
                    .map(|b| format!("{} {}", b.available_decimal, b.symbol))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let masked = mask_if_shielded(&priv_str, st.privacy_shield_hidden);
            format!(
                "Block {} · {masked} · {} spendable / {} POI standby / {} in-flight",
                Format::thousands(snap.synced_block),
                Format::thousands(snap.notes_spendable as u64),
                Format::thousands(snap.notes_poi_standby as u64),
                Format::thousands(snap.notes_in_flight as u64),
            )
        });
        let pv_m = "Preview only. Sync & Prewarm require a live unlocked wallet.".into();
        let (op_m, can_open) = self.wallet_open_cta(chain);
        let id_m = "Sync pool over Tor to reveal private balances, notes, and POI status.";
        let sync_sub = ctx.status_sub(p, false, pv_m, op_m.clone(), snap_sum, id_m);
        let art_note = match &st.preview.railgun_artifacts {
            Some(a) if a.ready => {
                let c = Format::middle_truncate(&a.pinned_commit, 10);
                format!(
                    "Circuits ready ({} cached · commit {c})",
                    Format::thousands(a.cached_circuits.len() as u64)
                )
            }
            Some(a) => format!(
                "{} missing; click Prewarm Artifacts.",
                Format::plural(a.missing_circuits.len(), "circuit", "circuits")
            ),
            None => "Prewarm Groth16 circuit artifacts over Tor before proving.".into(),
        };
        let sy_dis = !net || !ctx.conn || !live || st.privacy_shield_hidden || ctx.busy;
        let sy_style = if ctx.conn { Btn::Primary } else { Btn::Ghost };
        let run_sy = move |s: &DesktopService, sid| s.sync_railgun_pool(cid, sid);
        let app_sy = move |s: &mut PfState, snap: RailgunWalletSnapshot| {
            s.set_status(format!(
                "Synced RAILGUN on {chain} through block {}.",
                snap.synced_block
            ));
            s.preview.railgun_snapshot = Some(snap);
        };
        let sync_btn = self.pool_btn(
            ("railgun-sync-btn", "Syncing…", "Sync Pool"),
            (WalletRead::RailgunSync, sy_style, sy_dis),
            ctx.session,
            run_sy,
            app_sy,
        );
        let pw_dis = !net || !ctx.conn || !live || ctx.busy;
        let run_pw = move |s: &DesktopService, sid| s.prewarm_railgun_artifacts(cid, sid);
        let app_pw = |s: &mut PfState, art: RailgunArtifactStatus| {
            let ok = "RAILGUN proving artifacts verified and cached over Tor.";
            let miss = "RAILGUN artifact prewarm finished with missing circuits.";
            s.set_status(pick(art.ready, ok, miss));
            s.preview.railgun_artifacts = Some(art);
        };
        let pw_btn = self.pool_btn(
            ("railgun-prewarm-btn", "Prewarming…", "Prewarm Artifacts"),
            (WalletRead::RailgunPrewarm, Btn::Ghost, pw_dis),
            ctx.session,
            run_pw,
            app_pw,
        );
        let tx_hint = if !net {
            p.policy.headline.clone()
        } else if live && !ctx.conn {
            op_m
        } else if !live && ctx.amt_res.is_err() {
            format!("Preview only. Enter a {asset} amount to preview a clear-sign review.")
        } else if let Err(ref e) = ctx.amt_res {
            format!("Enter a positive {asset} amount. {e}")
        } else if is_ozk {
            format!(
                "Ready to quote 0zk private transfer of {} on {chain}.",
                ctx.amt_disp
            )
        } else if ctx.evm_addr.is_ok() {
            format!(
                "Ready to quote shield or unshield of {} on {chain}.",
                ctx.amt_disp
            )
        } else {
            format!(
                "Enter {asset} amount to shield, a 0zk address to send, or 0x/.eth to unshield."
            )
        };
        let inputs = self.amt_recip(
            "railgun-edit-ens-input",
            "Amount and 0zk / 0x / .eth recipient…",
            ("railgun-amount-input", 116.),
            ("railgun-ens-input", 180.),
        );
        let is_main = is_known_mainnet(cid);
        let b_ttl = pick(
            is_main,
            "Mainnet Audit & Per-Transaction Opt-In Guard",
            "RAILGUN Sepolia Testnet Live Mode",
        );
        let main_m = "Sepolia is live end-to-end; Ethereum, Arbitrum, and Polygon execution stays \
                      audit-gated until external broadcaster review completes.";
        let sep_m = "Sepolia testnet active — sync, prewarm, shield, private 0zk send, and unshield over Tor.";
        let b_msg = pick(is_main, main_m, sep_m);
        let art_val = st
            .preview
            .railgun_artifacts
            .as_ref()
            .map_or("Unchecked", |a| pick(a.ready, "Ready", "Pending"));
        let ens_def =
            "Checks .eth & Basenames (ENSIP-10) targets against opened deposit EOA over Tor.";
        let ens_msg = st
            .preview
            .railgun_self_link_warning
            .clone()
            .unwrap_or_else(|| ens_def.into());
        let vk_msg = st
            .preview
            .railgun_viewing_key_revealed
            .as_ref()
            .map_or_else(
                || "Hidden by default; clears immediately on hide or teardown.".into(),
                |vk| format!("Active key (clears on hide/lock/switch): {vk}"),
            );
        let act_t = format!("Shield / Private Send / Unshield ({chain} · {asset})");
        let pool_t = format!("RAILGUN Pool ({chain})");
        let ens_t = "ENS Self-Linkability Guard";
        let vk_t = "Viewing Key Export (Owner Presence)";
        let tx_m = is_ozk || ctx.evm_addr.is_ok();
        let ens_m = st.ppv2.ens_resolved.is_some();
        let sels = self.pool_selectors(&ctx);
        let status = self.status_row();
        let ens_b = self.ens_btn();
        let ozk = (!self.w.is_any_break_ui_active(self.cx))
            .then(|| {
                st.runtime
                    .private_address
                    .as_deref()
                    .filter(|a| a.starts_with("0zk"))
            })
            .flatten();
        let open_rg = (live && net && !ctx.conn && can_open)
            .then(|| self.open_vault_btn("railgun-open-vault-seed"));
        let pool_bar = UiSurface::bar()
            .children(open_rg)
            .child(sync_btn)
            .child(pw_btn);
        let pg = FormPageBuilder::new("railgun-panel")
            .gap(12.)
            .standalone(sels, self.cx)
            .banner(
                NoticeTone::SecurityOrange,
                b_ttl,
                Some(b_msg.into()),
                self.cx,
            )
            .bare_section("railgun-controls", self.cx)
            .row(status)
            .sub(pool_t, sync_sub, pool_bar, self.cx)
            .kv("Groth16 Proving Artifacts", art_note, art_val, self.cx)
            .row(inputs)
            .selectable("railgun-tx-actions", act_t, tx_hint, tx_m, tx_bar, self.cx)
            .selectable("railgun-ens-diag", ens_t, ens_msg, ens_m, ens_b, self.cx)
            .selectable(
                "railgun-viewing-key-readout",
                vk_t,
                vk_msg,
                rev,
                vk_ctrls,
                self.cx,
            );
        let pg = self.add_qr(
            pg,
            "railgun-0zk-addr",
            "Your RAILGUN 0zk Receive Address QR",
            ozk,
        );
        pg.finish(self.cx)
    }

    fn panel_unavailable_rail(&mut self) -> Stateful<Div> {
        let (st, rail) = (self.p.state, self.p.state.active_rail);
        let mut status_rows = vec![self.status_row()];
        let (reason, rows, action) = match rail {
            Rail::PqaiEthereum => {
                let lock = pick(
                    PQAI_MAINNET_LOCKED,
                    "LOCKED OFF (Mainnet/Base/Sepolia blocked)",
                    "Audited",
                );
                let dev = format!("Chain {HEGOTA_DEVNET_CHAIN_ID} (hegota-devnet-0 · 7 clients)");
                let mut pq = vec![("Pinned Devnet Chain", dev), ("Mainnet Lock", lock.into())];
                #[cfg(feature = "pack-private-crypto")]
                pq.push((
                    "Post-Quantum Pool",
                    "SEAL Sepolia preview is available for post-quantum shielded testing.".into(),
                ));
                if let Some(lp) = &st.preview.lean_pcs_status {
                    let zk = pick(lp.is_zero_knowledge, "Yes", "No (non-ZK lab)");
                    let v = format!(
                        "{} ({}) · ZK: {zk} · {}",
                        lp.profile_id, lp.hiding_mode, lp.note
                    );
                    pq.push(("leanPCS / WHIR Status", v));
                }
                let dis = !self.p.policy.network_allowed
                    || !st.wallet_sidecar_ready()
                    || st.wallet_views.pending.is_some()
                    || !self.live();
                let app = |s: &mut PfState, lp: LeanPcsStatusSummary| {
                    s.set_status(lp.note.clone());
                    s.preview.lean_pcs_status = Some(lp);
                };
                let btn = self.view_btn(
                    ("pqai-check-leanpcs", "Checking…", "Check leanPCS Status"),
                    (WalletRead::LeanPcsStatus, Btn::Ghost, dis),
                    |s| s.lean_pcs_status(None),
                    app,
                );
                let def = "Query cloak-wallet read-only leanPCS posture (non-ZK lab status).";
                let sub = st
                    .preview
                    .lean_pcs_status
                    .as_ref()
                    .map_or_else(|| def.into(), |lp| lp.note.clone());
                status_rows.push(Row::sub(
                    "leanPCS / WHIR Experimental Probe",
                    sub,
                    btn,
                    self.cx,
                ));
                let pq_act = cfg!(feature = "pack-private-crypto").then(|| {
                    let on_seal = self
                        .cx
                        .listener(|t, _, w, cx| t.open_rail(Rail::Seal, w, cx));
                    Btn::ghost("pqai-crosslink-seal", "Open SEAL (Sepolia) →", on_seal)
                });
                let msg = "PQAI Ethereum hegota-devnet-0 / EIP-8182 / leanPCS frame signing is locked \
                           off mainnet; upstream ZK-WHIR over GF(2^128) remains research-stage.";
                (msg, pq, pq_act)
            }
            _ => {
                let spec = rail.spec();
                let r = vec![
                    ("Network", spec.network_label.into()),
                    ("Privacy", spec.privacy_disclosure.into()),
                ];
                ("Available in the optional private-crypto pack.", r, None)
            }
        };
        let action = action.or_else(|| {
            rail_website(rail).map(|url| {
                let id = format!("pf-unavail-site-{}", rail.key());
                let cb = self
                    .cx
                    .listener(move |t, _, w, cx| t.review_rail_website(url, w, cx));
                Btn::ghost(id, "Review Documentation…", cb)
            })
        });
        self.w
            .build_unavailable_rail_page(rail, status_rows, reason, rows, action, self.cx)
    }

    fn render_safe_zodiac_group(&mut self) -> Stateful<Div> {
        let st = self.p.state;
        let amt = parse_positive_micro_usd(&st.amount_draft);
        let req = amt.as_ref().copied().ok();
        let cid = st
            .safe_live_state
            .as_ref()
            .map(|s| s.chain_id)
            .or(st.runtime.chain_id)
            .unwrap_or(1);
        let nonce = st.safe_live_state.as_ref().map_or(0, |s| s.nonce);
        let cap = SAFE_ZODIAC_CAP_MICRO_USD;
        let pol = evaluate_safe_zodiac_policy(
            SAFE_MULTISEND_CALL_ONLY_V141_HEX,
            1,
            req.unwrap_or(0),
            cap,
        );
        let use_safe = !st.preview.use_eoa_mode;
        let safe_res = parse_nonzero_evm_addr(&st.safe_address_draft);
        let target_res = parse_nonzero_evm_addr(&st.recipient_draft);
        let (draft, missing, f0): (_, _, InputFieldSpec) = if use_safe {
            (
                &st.safe_address_draft,
                "Safe 0x required",
                ("signer-safe-addr-input", 150., |i| &i.safe_addr),
            )
        } else {
            (
                &st.recipient_draft,
                "Target 0x required",
                ("signer-eoa-target-input", 150., |i| &i.recipient),
            )
        };
        let valid_st = pick(
            parse_nonzero_evm_addr(draft).is_ok(),
            "Valid EIP-55",
            "Invalid 0x",
        );
        let addr_st = pick(draft.trim().is_empty(), missing, valid_st);
        let edit = if st.safe_address_draft.trim().is_empty() {
            "Enter Safe Address, Target & ETH/USD Amount…".into()
        } else {
            format!(
                "Safe: {} · Edit…",
                Format::middle_truncate(&st.safe_address_draft, 16)
            )
        };
        let eth = parse_positive_decimal_units(&st.amount_draft, 18);
        let wei = eth
            .as_ref()
            .map_or_else(|_| "0".into(), |u| u.to_dec_string());
        let amt_lbl = eth
            .as_ref()
            .map(|u| {
                let tag = if use_safe {
                    format!("Safe nonce {nonce}")
                } else {
                    "Direct EOA".into()
                };
                format!("{} ETH ({tag})", format_exact_decimal(*u, 18, true))
            })
            .unwrap_or_default();
        let op = pick(use_safe, "safe.v141.execTransaction", "evm.eoa.call");
        let head = pick(
            use_safe,
            "Gnosis Safe v1.4.1 execTransaction",
            "Direct EOA Clear-Sign Transfer",
        );
        let note = "Live Safe nonce queried over Tor; atomic DeFi MultiSendCallOnly batches available in Local DeFi.";
        let dest = target_res.as_deref().unwrap_or_default();
        let meta = (cid, is_known_mainnet(cid));
        let mut spec =
            RailClearSignSpec::simple(Rail::NativeSignerDefi, op, head, meta, dest, amt_lbl, note);
        spec.value_wei_dec = Some(wei.clone());
        spec.production_opted_in = true;
        spec.token = Some(("ETH".into(), 18));
        spec.requested_micro_usd = req;
        if use_safe && let (Ok(sa), Ok(to)) = (&safe_res, &target_res) {
            spec.safe_tx = Some(safe_tx_core(cid, sa.clone(), to.clone(), wei, nonce));
        }
        let can_stage = self.p.policy.network_allowed
            && eth.is_ok()
            && target_res.is_ok()
            && (!use_safe || safe_res.is_ok());
        let cap_sub = if st.amount_draft.trim().is_empty() {
            "Enter amount to evaluate against Zodiac Roles daily spend cap.".into()
        } else if let Err(ref e) = amt {
            format!("Invalid amount: {e}")
        } else {
            pol.reason
        };
        let loading = st.safe_state_gen.is_some();
        let tr12 = |s: &str| Format::middle_truncate(s, 12);
        let wallet_gap = st.runtime.status_loaded && !st.wallet_sidecar_ready();
        let def_d = if wallet_gap {
            st.runtime
                .all
                .wallet_sidecar
                .as_ref()
                .map(|s| s.detail.as_str())
                .unwrap_or("Wallet unavailable. Refresh to check again.")
        } else {
            "Query live on-chain Safe nonce, threshold, and owners over Tor before signing."
        };
        let state_desc = st.safe_live_state.as_ref().map_or_else(
            || st.safe_state_status.clone().unwrap_or_else(|| def_d.into()),
            |s| {
                let o = s
                    .owners
                    .iter()
                    .take(2)
                    .map(|x| tr12(x))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "Chain {} · Nonce {} · Threshold {}/{} · Owners: {o}",
                    s.chain_id,
                    s.nonce,
                    s.threshold,
                    s.owners.len()
                )
            },
        );
        let pk = st
            .safe_passkey_status
            .clone()
            .unwrap_or_else(|| self.w.service.safe_passkey_status());
        let pk_desc = match (&pk.qx_hex, &pk.qy_hex) {
            (Some(qx), Some(qy)) => format!("{} · qx {} / qy {}", pk.backend, tr12(qx), tr12(qy)),
            _ => format!("{} · {}", pk.backend, pk.detail),
        };
        let fields = [
            f0,
            ("signer-safe-recipient-input", 130., |i| &i.recipient),
            ("signer-amount-input", 104., |i| &i.amount),
        ];
        let tail = Some(UiSurface::quiet(addr_st, self.cx).into_any_element());
        let safe_inputs = self.inputs("signer-edit-safe-addr", edit, &fields, tail);
        let enr_lbl = pick(pk.key_enrolled, "Passkey Ready", "Enroll Passkey");
        let enr_dis = !pk.available || self.w.is_any_break_ui_active(self.cx);
        let on_enr = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.enroll_safe_passkey_key(cx)
        };
        let pk_enr = self.ghost("signer-enroll-passkey", enr_lbl, enr_dis, on_enr);
        let pk_lbl = pick(st.safe_use_passkey, "Use Passkey: ON", "Use Passkey: OFF");
        let pk_msg = "Safe passkey signer toggled — re-stage review.";
        let pk_tog = self.flip_btn(
            "signer-toggle-passkey-mode",
            pk_lbl,
            !pk.key_enrolled,
            |s| &mut s.safe_use_passkey,
            pk_msg,
        );
        let m_lbl = pick(use_safe, "Safe Mode: ON", "EOA Mode");
        let m_msg = "Signer mode changed — re-stage review.";
        let mode_btn = self.flip_btn(
            "signer-toggle-safe-mode",
            m_lbl,
            false,
            |s| &mut s.preview.use_eoa_mode,
            m_msg,
        );
        let ex_lbl = pick(use_safe, "Review Safe Exec…", "Review EOA Call…");
        let exec_btn = self.stage(
            "signer-preview-safe-exec",
            ex_lbl,
            Btn::Primary,
            !can_stage,
            spec,
        );
        let ok_tag = pick(pol.allowed_within_policy, "Policy OK", "Escalation");
        let pol_tag = pick(amt.is_err(), "Enter Amount", ok_tag);
        let ld_dis = !self.p.policy.network_allowed
            || wallet_gap
            || loading
            || safe_res.is_err()
            || self.w.is_any_break_ui_active(self.cx);
        let ld_lbl = pick(loading, "Loading Tor…", "Load Safe State");
        let ld_act = ("signer-load-safe-state", ld_lbl, Btn::Ghost, ld_dis);
        let ms_t = "Gnosis Safe v1.4.1 MultiSendCallOnly (inner DELEGATECALL blocked)";
        let ms_row = self.ro(
            "signer-multisend-addr",
            ms_t,
            SAFE_MULTISEND_CALL_ONLY_V141_HEX,
            pol_tag,
        );
        let on_ld =
            |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| t.load_live_safe_state(cx);
        let pk_pair = Btn::pair(pk_enr, pk_tog);
        let mut pg = FormPageBuilder::new("signer-safe-v141-page")
            .bare_section("signer-safe-v141-group", self.cx)
            .row(ms_row)
            .row(safe_inputs)
            .view_action(
                "On-Chain Safe v1.4.1 State (Tor)",
                state_desc,
                ld_act,
                on_ld,
                self.cx,
            )
            .sub(
                "Safe Passkey Signer (P-256 / EIP-1271)",
                pk_desc,
                pk_pair,
                self.cx,
            );
        if st.safe_use_passkey {
            let f: [InputFieldSpec; 1] =
                [("signer-pk-contract-input", 220., |i| &i.safe_passkey_signer)];
            let lbl = "SafeWebAuthnSigner Contract (0x…)";
            pg = pg.row(self.inputs("signer-edit-pk-contract", lbl, &f, None));
        }
        let cap_v = Format::usd_micros(cap);
        let cap_row = self.ro(
            "signer-zodiac-cap-diag",
            "Zodiac Roles Daily Spend Cap",
            cap_sub,
            cap_v,
        );
        let ex_sub = format!(
            "Live EIP-712 domainSeparator, structHash, safeTxHash (chain {cid}, nonce {nonce})."
        );
        let ex_pair = Btn::pair(mode_btn, exec_btn);
        pg = pg
            .row(cap_row)
            .sub("Safe execTransaction Clear-Sign", ex_sub, ex_pair, self.cx);
        if self.mode() == BreakUiMode::Normal
            && !self.p.session.locked
            && let Some(plan) = &st.cs.plan
        {
            let hide = st.privacy_shield_hidden;
            let mut val = format!(
                "JCS SHA-256: {}",
                mask_if_shielded(&plan.plan_jcs_sha256, hide)
            );
            if let Some(sh) = &plan.safe_hashes {
                val += &format!(
                    "\nsafeTxHash: {}",
                    mask_if_shielded(&sh.safe_tx_hash_hex, hide)
                );
            }
            let ttl = format!("Staged Clear-Sign Digest (Rev {})", plan.revision);
            let tag = format!("Chain {}", plan.chain_id);
            pg = pg.row(self.ro("signer-staged-digest-readout", ttl, val, tag));
        }
        pg.finish(self.cx)
    }

    fn render_local_defi_tab(&mut self) -> AnyElement {
        let st = self.p.state;
        let module = st.preview.defi_module;
        let actions = module.actions();
        let active_idx = st.defi_action_index.min(actions.len().saturating_sub(1));
        let (wire, act_lbl) = actions[active_idx];
        let act_opts: Vec<_> = actions
            .iter()
            .enumerate()
            .map(|(i, (_, l))| (i, *l))
            .collect();
        let (reading_st, building) = (st.defi_read_gen.is_some(), st.defi_plan_gen.is_some());
        let wallet_gap = st.runtime.status_loaded && !st.wallet_sidecar_ready();
        let dis_base =
            !self.p.policy.network_allowed || wallet_gap || self.w.is_any_break_ui_active(self.cx);
        let r_lbl = pick(reading_st, "Reading Tor…", "Refresh State (Tor)");
        let on_ref = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.refresh_live_defi_state(cx)
        };
        let refresh = self.ghost(
            "signer-defi-refresh-state",
            r_lbl,
            dis_base || reading_st,
            on_ref,
        );
        let primary = if module == LocalDefiModule::Ens && wire == "resolve" {
            self.ens_btn()
        } else {
            let idle = pick(
                !st.preview.use_eoa_mode,
                "Build Safe Batch Plan…",
                "Build Clear-Sign Plan…",
            );
            let lbl = pick(building, "Simulating Tor…", idle);
            let on_pl = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
                t.build_and_stage_live_defi_plan(cx)
            };
            self.prim("signer-defi-plan", lbl, dis_base || building, on_pl)
        };
        let diag = if building {
            format!("Building & simulating {act_lbl} over Tor…")
        } else if let Some(s) = &st.defi_status {
            s.clone()
        } else if wallet_gap {
            st.runtime
                .all
                .wallet_sidecar
                .as_ref()
                .map(|s| s.detail.clone())
                .unwrap_or_else(|| "Wallet unavailable. Refresh to check again.".into())
        } else if module == LocalDefiModule::Ens
            && let Some(r) = &st.ens_last_result
        {
            let addr = r.address.as_deref().unwrap_or("none");
            let res = Format::middle_truncate(&r.resolver, 14);
            format!(
                "{} → {addr} ({} · resolver {res})",
                r.name,
                ens_badges_suffix(r)
            )
        } else {
            let m = pick(
                !st.preview.use_eoa_mode,
                "Safe v1.4.1 MultiSendCallOnly",
                "EOA",
            );
            format!("{} · Mode: {m}", module.description())
        };
        let fields: [InputFieldSpec; 3] = [
            ("signer-defi-target", 145., |i| &i.recipient),
            ("signer-defi-param", 130., |i| &i.memo),
            ("signer-defi-amount", 104., |i| &i.amount),
        ];
        let e_lbl = "Enter Target / Vault / .eth, Param & Amount…";
        let inputs = self.inputs("signer-defi-edit", e_lbl, &fields, None);
        let mods = [
            LocalDefiModule::Morpho,
            LocalDefiModule::StakeEth,
            LocalDefiModule::LadderCowTwap,
            LocalDefiModule::Ens,
        ]
        .map(|m| (m, m.label()));
        let on_mod = |s: &mut PfState, m| {
            s.preview.defi_module = m;
            s.defi_action_index = 0;
            s.defi_status = None;
            s.invalidate_clear_sign("DeFi module changed — re-stage review.");
        };
        let on_act = |s: &mut PfState, idx| {
            s.defi_action_index = idx;
            s.defi_status = None;
            s.invalidate_clear_sign("DeFi action changed — re-stage review.");
        };
        let mod_bar = self.tabs("defi-mod", &mods, module, on_mod);
        let act_bar = self.tabs("defi-act", &act_opts, active_idx, on_act);
        let live_fields: Vec<_> = st
            .defi_live_state
            .as_ref()
            .filter(|d| d.module == module.wire_name())
            .into_iter()
            .flat_map(|d| {
                let sub = format!("Chain {} · Tor", d.chain_id);
                d.fields
                    .iter()
                    .take(6)
                    .map(move |(k, v)| (k.clone(), sub.clone(), v.clone()))
            })
            .collect();
        let ttl = format!("{} · {act_lbl}", module.label());
        FormPageBuilder::new("signer-defi-page")
            .gap(8.)
            .standalone(mod_bar, self.cx)
            .standalone(act_bar, self.cx)
            .bare_section("signer-defi-card", self.cx)
            .row(inputs)
            .sub(ttl, diag, Btn::pair(refresh, primary), self.cx)
            .kv_rows(live_fields, self.cx)
            .finish(self.cx)
            .into_any_element()
    }

    fn panel_native_signer(&mut self) -> Stateful<Div> {
        use NativeSignerSubTab::*;
        let st = self.p.state;
        let hide = st.privacy_shield_hidden || self.p.session.locked;
        let body: AnyElement = match st.preview.signer_sub_tab {
            Allowances => {
                let n = allowances_for_mode(&st.allow.items, self.mode()).len();
                let open_l = "Open Virtualized Allowance Manager";
                let open = self.modal(
                    "signer-open-allowances-sheet",
                    open_l,
                    true,
                    Modal::AllowanceManager,
                );
                let ttl = format!(
                    "ERC-20 Allowance Scanner ({})",
                    Format::plural(n, "approval", "approvals")
                );
                let sub = "Honest 4-state: Unlimited, Bounded, Revoke pending, Revoked.";
                let status = self.status_row();
                FormPageBuilder::new("signer-allowances-page")
                    .bare_section("signer-allowances-summary", self.cx)
                    .row(status)
                    .sub(ttl, sub, open, self.cx)
                    .finish(self.cx)
                    .into_any_element()
            }
            SafeZodiac => self.render_safe_zodiac_group().into_any_element(),
            LocalDeFi => self.render_local_defi_tab(),
            HardwareClearSign => {
                let live = self.mode() == BreakUiMode::Normal
                    && !self.p.session.locked
                    && !self.p.session.offline_session_enforced
                    && self.p.session.security_profile != SecurityProfile::LocalOnly;
                let mut extras = Vec::new();
                if live && let Some(p) = &st.cs.plan {
                    let t = format!("Active Clear-Sign JCS Digest (Rev {})", p.revision);
                    let v = format!(
                        "Target: {}\nJCS SHA-256: {}",
                        mask_if_shielded(&p.target_display, hide),
                        mask_if_shielded(&p.plan_jcs_sha256, hide)
                    );
                    let amt = mask_if_shielded(&p.amount_display, hide);
                    extras.push(self.ro("signer-hw-clearsign-digest", t, v, amt));
                }
                if live && let Some(l) = self.w.service.list_clear_sign_outcomes().first() {
                    let tx = l
                        .tx_hash
                        .as_deref()
                        .map(|h| {
                            format!(
                                " · {}",
                                mask_if_shielded(&Format::middle_truncate(h, 14), hide)
                            )
                        })
                        .unwrap_or_default();
                    let t = format!(
                        "Latest transaction · {}",
                        mask_if_shielded(&l.headline, hide)
                    );
                    let v = format!(
                        "{} · {}{tx}",
                        l.outcome.label(),
                        mask_if_shielded(&l.detail, hide)
                    );
                    let amt = mask_if_shielded(&l.amount_display, hide);
                    extras.push(self.ro("signer-last-live-outcome", t, v, amt));
                }
                if live && let Some(l) = st.dry_run_records.first() {
                    let t = format!("Latest dry run · {}", mask_if_shielded(&l.headline, hide));
                    let v = format!("{} · {}", l.id, mask_if_shielded(&l.detail, hide));
                    let amt = mask_if_shielded(&l.amount_display, hide);
                    extras.push(self.ro("signer-last-dryrun-receipt", t, v, amt));
                }
                let hw_btn = self.modal(
                    "signer-open-hw-btn",
                    "Inspect Hardware",
                    true,
                    Modal::HardwareSigner,
                );
                let cs_btn = self.modal(
                    "signer-open-cs-btn",
                    "Open Inspector",
                    false,
                    Modal::ClearSign,
                );
                let hw_s = "USB-only enforcement, Nano S EOL block, honest boundary.";
                let cs_s = "Inspect active decoded calldata, JCS digest, mutation lock.";
                FormPageBuilder::new("signer-hw-page")
                    .bare_section("signer-hw-cs-links", self.cx)
                    .sub(
                        "USB HID Hardware Signer (Ledger & Trezor)",
                        hw_s,
                        hw_btn,
                        self.cx,
                    )
                    .sub("ERC-7730 Clear-Sign Inspector", cs_s, cs_btn, self.cx)
                    .rows(extras)
                    .finish(self.cx)
                    .into_any_element()
            }
        };
        let tabs = [
            (Allowances, "Allowances (4-State)"),
            (SafeZodiac, "Safe v1.4.1 & Zodiac"),
            (LocalDeFi, "Local DeFi (4 Modules)"),
            (HardwareClearSign, "Hardware & Clear-Sign"),
        ];
        let tab_bar = self.tabs("signer-tab", &tabs, st.preview.signer_sub_tab, |s, t| {
            s.preview.signer_sub_tab = t
        });
        FormPageBuilder::new("signer-panel")
            .gap(12.)
            .standalone(tab_bar, self.cx)
            .standalone(body, self.cx)
            .finish(self.cx)
    }
}

impl WorkspaceWindow {
    fn pf_tor_prep<T>(
        &self,
        on_blk: impl FnOnce(&mut PfState),
        prep: impl FnOnce(&mut PfState) -> Option<T>,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        if self.is_any_break_ui_active(cx) {
            return None;
        }
        let live = self.service.snapshot().ok()?;
        if !funds_session_open(&live) || !live.tor_available {
            self.pf_update(cx, on_blk);
            return None;
        }
        let out = with_window_state(cx, &self.window_id, prep);
        cx.notify();
        out
    }

    fn pf_tor_bg<I: Send + 'static, T: Send + 'static>(
        &self,
        slots: TorBgSlots,
        blk_msg: &'static str,
        prep: impl FnOnce(&mut PfState) -> Option<I>,
        work: impl FnOnce(DesktopService, I) -> Result<T, ServiceError> + Send + 'static,
        on_ok: impl FnOnce(&mut PfState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (slot_of, status_of) = slots;
        let blk = move |s: &mut PfState| *status_of(s) = Some(blk_msg.into());
        let Some(input) = self.pf_tor_prep(blk, prep, cx) else {
            return;
        };
        let apply = move |_: &mut Self, s: &mut PfState, res: Result<T, ServiceError>, ok: bool| {
            if !ok {
                *status_of(s) = None;
                return false;
            }
            match res {
                Ok(v) => on_ok(s, v),
                Err(e) => *status_of(s) = Some(e.to_string()),
            }
            true
        };
        self.pf_spawn_bg(true, slot_of, blk, move |svc| work(svc, input), apply, cx);
    }

    fn private_qr_slot<'a>(&self, cx: &'a App) -> Option<&'a PrivateFundsQrSlot> {
        cx.try_global::<PrivateFundsQrGlobal>()?
            .0
            .windows
            .get(&self.window_id)?
            .as_ref()
    }

    pub(crate) fn evict_private_funds_qr_slot(&self, cx: &mut App) {
        if self.private_qr_slot(cx).is_some() {
            *cx.default_global::<PrivateFundsQrGlobal>()
                .0
                .entry_mut(&self.window_id) = None;
        }
    }

    pub(super) fn render_receive_qr_row(
        &self,
        key: &'static str,
        title: impl Into<SharedString>,
        payload: &str,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ctx = qr_context(panel.state, panel.session);
        let live = |t: &Self, cx: &mut Context<Self>| {
            let s = t.session.read(cx).clone();
            with_window_state(cx, &t.window_id, |st| qr_context(st, &s))
        };
        let cached = self
            .private_qr_slot(cx)
            .filter(|s| {
                s.card_key == key && s.payload.as_ref() == payload && Some(s.context) == ctx
            })
            .map(|s| s.matrix.clone());
        let arc: Arc<str> = Arc::from(payload);
        let (copy_arc, wid, dis) = (Arc::clone(&arc), self.window_id.clone(), ctx.is_none());
        let is_recv = matches!(key, "overview-wallet-eoa" | "zcash-unified-addr");
        let show = pick(is_recv, "Show Receive QR", "Show Destination QR");
        let copy_cb = cx.listener(move |t, _, _, cx| {
            if live(t, cx).is_some() {
                copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &copy_arc);
            }
        });
        let c_id = format!("pf-qr-copy-{key}");
        let copy = CopySecretButton::ephemeral(c_id, "Copy", false, dis, copy_cb);
        let tog_cb = move |t: &mut Self, cx: &mut Context<Self>| {
            let Some(c) = live(t, cx) else {
                t.evict_private_funds_qr_slot(cx);
                return cx.notify();
            };
            let slot = cx
                .default_global::<PrivateFundsQrGlobal>()
                .0
                .entry_mut(&t.window_id);
            let same = slot
                .as_ref()
                .is_some_and(|s| s.card_key == key && s.payload == arc && s.context == c);
            *slot = (!same).then(|| PrivateFundsQrSlot {
                card_key: key,
                payload: Arc::clone(&arc),
                context: c,
                matrix: QrCard::encode(arc.as_bytes()),
            });
            cx.notify();
        };
        let (t_id, t_lbl) = (
            format!("pf-qr-toggle-{key}"),
            pick(cached.is_some(), "Hide QR", show),
        );
        let tog = Btn::view(t_id, t_lbl, Btn::Ghost, dis, tog_cb, cx);
        let hide = panel.state.privacy_shield_hidden || panel.session.locked;
        let masked = mask_if_shielded(payload, hide);
        let hook = WindowStore::mount_hook(move |w, cx| {
            WindowStore::ensure_eviction::<Option<PrivateFundsQrSlot>, PrivateFundsQrGlobal>(
                &wid, w, cx,
            );
        });
        let a_id = format!("pf-qr-addr-{key}");
        let row = Row::selectable(a_id, title, masked, true, Btn::pair(copy, tog), cx);
        let mut out = v_flex().w_full().min_w_0().child(hook).child(row);
        if let Some(matrix) = cached {
            let sub = Some("Verify address characters carefully before sending funds.".into());
            let spec = (format!("pf-qr-card-{key}"), matrix, 136.);
            let card = qr_detail_row(spec, "Verify Address QR", sub, None, h_flex(), cx);
            out = out.child(div().px_3().pb_3().child(card));
        }
        out.into_any_element()
    }

    pub(super) fn render_active_rail_content(
        &self,
        st: &PfState,
        sess: &AppSession,
        funds: &FundsStore,
        p: &PrivateFundsPostureDecision,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = qr_context(st, sess);
        if self
            .private_qr_slot(cx)
            .is_some_and(|s| Some(s.context) != context)
        {
            self.evict_private_funds_qr_slot(cx);
        }
        let panel = RailPanel {
            state: st,
            session: sess,
            policy: p,
        };
        let mut ui = RailCx {
            w: self,
            p: panel,
            cx,
        };
        match st.active_rail {
            Rail::Overview => {
                use OverviewTab::*;
                let content = match st.overview_tab {
                    Balances | PrivateMoney => {
                        let private = st.overview_tab == PrivateMoney;
                        let title = if private { "Private Money" } else { "Accounts" };
                        let header = PageHeader::new(title).compact().render(ui.cx);
                        let gallery = if private {
                            ui.money_gallery(true).into_any_element()
                        } else {
                            ui.panel_overview(funds).into_any_element()
                        };
                        return UiSurface::col()
                            .child(header)
                            .child(gallery)
                            .into_any_element();
                    }
                    Payments => ui.payment_reviews(),
                    _ if context.is_none() => {
                        let m = pick(
                            st.privacy_shield_hidden,
                            "Select Show Balances to view details.",
                            &p.headline,
                        );
                        UiSurface::quiet(m.to_owned(), ui.cx).into_any_element()
                    }
                    Activity => ui.panel_activity(),
                    FundAi | Swaps => ui.panel_wallet_quote(),
                };
                let opts = [
                    (Payments, "Review"),
                    (Activity, "Activity"),
                    (FundAi, "Fund AI"),
                    (Swaps, "Swaps"),
                ];
                let tabs = ui.tabs(
                    "pf-overview",
                    &opts,
                    st.overview_tab,
                    PfState::select_overview,
                );
                UiSurface::col()
                    .gap_3()
                    .child(tabs)
                    .child(content)
                    .into_any_element()
            }
            Rail::PrivacyPoolsV2 => ui.panel_ppv2().into_any_element(),
            Rail::Railgun => ui.panel_railgun().into_any_element(),
            Rail::Zcash => ui.panel_zcash().into_any_element(),
            #[cfg(feature = "pack-private-crypto")]
            Rail::Tacit => ui.w.panel_tacit_view(panel, ui.cx).into_any_element(),
            #[cfg(feature = "pack-private-crypto")]
            Rail::Seal => ui.w.panel_seal_view(panel, ui.cx).into_any_element(),
            #[cfg(feature = "pack-private-crypto")]
            Rail::Aztec => ui.w.panel_aztec_view(panel, ui.cx).into_any_element(),
            #[cfg(feature = "pack-private-crypto")]
            Rail::Zama => ui.w.panel_zama_view(panel, ui.cx).into_any_element(),
            #[cfg(feature = "pack-private-crypto")]
            Rail::Monerium => ui.w.panel_monerium_view(panel, ui.cx).into_any_element(),
            #[cfg(not(feature = "pack-private-crypto"))]
            Rail::Tacit | Rail::Seal | Rail::Aztec | Rail::Zama | Rail::Monerium => {
                ui.panel_unavailable_rail().into_any_element()
            }
            Rail::PqaiEthereum => ui.panel_unavailable_rail().into_any_element(),
            Rail::GnosisVpn => ui.w.panel_gnosis_vpn_view(panel, ui.cx).into_any_element(),
            Rail::Coinbase => ui.w.panel_coinbase_view(panel, ui.cx).into_any_element(),
            Rail::NativeSignerDefi => ui.panel_native_signer().into_any_element(),
        }
    }

    pub(super) fn state_button(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        dis: bool,
        f: fn(&mut PfState),
        cx: &mut Context<Self>,
    ) -> Button {
        Btn::view(
            id,
            lbl,
            Btn::Ghost,
            dis,
            move |v, cx| v.pf_update(cx, f),
            cx,
        )
    }

    fn build_unavailable_rail_page(
        &self,
        rail: Rail,
        status_rows: Vec<AnyElement>,
        reason: &str,
        rows: Vec<(&'static str, String)>,
        action: Option<Button>,
        cx: &App,
    ) -> Stateful<Div> {
        let (spec, key) = (rail.spec(), rail.key());
        let card = unavailable_integration_card(
            format!("pf-unavail-card-{key}"),
            spec.title,
            spec.summary,
            reason,
            rows,
            action,
            cx,
        );
        FormPageBuilder::new(format!("pf-unavail-{key}"))
            .gap(12.)
            .bare_section(format!("pf-unavail-status-{key}"), cx)
            .rows(status_rows)
            .standalone(card, cx)
            .finish(cx)
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(super) fn verify_button(
        &self,
        id: &'static str,
        labels: (&'static str, &'static str),
        flags: (bool, Btn, bool),
        verify: impl Fn(&Self) -> Result<String, String> + 'static,
        set_flag: fn(&mut PfState, bool),
        cx: &Context<Self>,
    ) -> Button {
        let cb = cx.listener(move |t, _, _, cx| {
            let res = verify(t);
            t.pf_update(cx, |s| {
                set_flag(s, res.is_ok());
                match res {
                    Ok(m) => s.set_status(m),
                    Err(e) => s.set_error(e),
                }
            });
        });
        Btn::of(id, pick(flags.0, labels.0, labels.1), flags.1, flags.2, cb)
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(super) fn verify_sidecar(
        &self,
        env: &str,
        stem: &str,
        dirs: &[&str],
    ) -> Result<String, String> {
        let name = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
        let path = locate_and_verify_sidecar_binary(env, &[&name], &self.service.data_dir(), dirs)?;
        Ok(format!("Verified {stem} binary ({}).", path.display()))
    }

    pub(super) fn edit_inputs(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let cb = cx.listener(|t, _, w, cx| {
            ensure_window_inputs(w, cx, &t.window_id);
            cx.notify();
        });
        Btn::ghost(id, lbl, cb).into_any_element()
    }

    fn open_rail(&mut self, rail: Rail, window: &mut Window, cx: &mut Context<Self>) {
        scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
        self.service
            .teardown_custody_sidecars("Switched Private Funds rail");
        self.switch_private_rail(rail, window, cx);
    }

    fn rail_status(
        &self,
        st: &PfState,
        rail: Rail,
        preview: bool,
    ) -> (&'static str, NoticeTone, Option<SharedString>, bool) {
        let ov = st.active_rail == Rail::Overview;
        let p = self
            .service
            .evaluate_rail_posture(rail, false, false, false);
        let pack_unavail = overview_card::rail_pack_unavailable(rail);
        let (badge, tone, detail) = match st.rail_runtime_status(rail) {
            _ if preview => (
                "Preview",
                NoticeTone::InfoBlue,
                Some("Live status checks pause during preview.".into()),
            ),
            _ if p.requires_hard_teardown => (p.short_human_status(), NoticeTone::Neutral, None),
            _ if pack_unavail => (
                "Optional pack",
                NoticeTone::Neutral,
                Some(
                    format!(
                        "{} requires the optional private-crypto pack.",
                        rail.spec().short_label
                    )
                    .into(),
                ),
            ),
            _ if !p.network_allowed => (p.short_human_status(), NoticeTone::Neutral, None),
            Some(rt) => {
                use RailConnectionState as C;
                let tone = match rt.connection {
                    C::ConnectedSynced => NoticeTone::LiveGreen,
                    C::ConnectedAwaitingSync | C::StagedDisconnected => NoticeTone::InfoBlue,
                    C::NotConnected => NoticeTone::SecurityOrange,
                };
                let detail = match &rt.balance_summary {
                    Some(b) if !ov => {
                        format!(
                            "{} · {}",
                            mask_if_shielded(b, st.privacy_shield_hidden),
                            rt.detail
                        )
                    }
                    _ => rt.detail.clone(),
                };
                let is_pp = rail == Rail::PrivacyPoolsV2 && rt.connection == C::ConnectedSynced;
                (
                    pick(is_pp, "Wallet connected", rt.connection.label()),
                    tone,
                    Some(detail.into()),
                )
            }
            None if st.runtime.status_gen.is_some() => (
                "Checking…",
                NoticeTone::InfoBlue,
                Some("Checking wallet and rail status…".into()),
            ),
            None => (
                "Not connected",
                NoticeTone::Neutral,
                Some(rail.spec().summary.into()),
            ),
        };
        (
            badge,
            tone,
            detail,
            p.requires_hard_teardown || preview || pack_unavail,
        )
    }

    pub(super) fn rail_runtime_status_row(
        &self,
        st: &PfState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rail = st.active_rail;
        let preview = self.is_any_break_ui_active(cx);
        let (badge, tone, detail, teardown) = self.rail_status(st, rail, preview);
        let probing = st.runtime.status_gen.is_some();
        let cb = move |t: &mut Self, cx: &mut Context<Self>| {
            if rail == Rail::PrivacyPoolsV2 {
                t.refresh_all_stores(cx);
            }
            t.refresh_private_rails_runtime_status(cx);
            #[cfg(feature = "pack-private-crypto")]
            match rail {
                Rail::Tacit => t.tacit_refresh_journal(cx),
                Rail::Zama => t.zama_refresh_snapshot(cx),
                Rail::Aztec => t.aztec_refresh_snapshot(cx),
                Rail::Monerium => t.monerium_refresh_snapshot(cx),
                _ => {}
            }
        };
        let (id, lbl) = (
            format!("pf-rail-refresh-{}", rail.key()),
            pick(probing, "Checking…", "Refresh"),
        );
        let dis = probing || teardown || preview || st.sync.locked || self.session.read(cx).locked;
        let act = Btn::view(id, lbl, Btn::Ghost, dis, cb, cx);
        let right = Btn::pair(StatusPill::label(badge, tone, cx), act);
        Row::custom(rail.spec().title, detail, right, cx).into_any_element()
    }

    fn review_rail_website(&self, url: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        open_external_url_confirm_dialog(
            &self.service,
            self.window_id.clone(),
            "private-site",
            url.to_owned(),
            window,
            cx,
        );
    }

    fn resolve_private_ens_over_tor(&self, rail: Rail, cx: &mut Context<Self>) {
        let name = with_window_state(cx, &self.window_id, |s| s.recipient_draft.trim().to_owned());
        if name.is_empty() || !name.to_ascii_lowercase().ends_with(".eth") {
            let err = "Enter a .eth name in the target input field to resolve over Tor.";
            return self.pf_update(cx, |s| s.set_error(err));
        }
        let req = name.clone();
        self.pf_update(cx, |s| {
            s.set_status(format!("Resolving {name} strictly over isolated Tor…"))
        });
        let blk = |s: &mut PfState| {
            let m = "Unlock Money and connect to the Tor proxy before resolving an ENS name.";
            s.set_error(m);
        };
        let apply = move |_: &mut Self, s: &mut PfState, res, ok: bool| {
            if !ok || !s.recipient_draft.trim().eq_ignore_ascii_case(&name) {
                return false;
            }
            apply_ens_result(s, rail, res);
            true
        };
        let work = move |s: DesktopService| s.resolve_ens_over_tor(&req);
        self.pf_spawn_bg(true, |s| &mut s.ens_resolve_gen, blk, work, apply, cx);
    }

    fn reveal_railgun_viewing_key_live(&mut self, cx: &mut Context<Self>) {
        if !self
            .service
            .snapshot()
            .is_ok_and(|s| funds_session_open(&s))
        {
            return;
        }
        let Some(hide) = with_window_state(cx, &self.window_id, |s| {
            if s.preview.railgun_viewing_key_revealed.is_some() {
                wipe_opt_secret(&mut s.preview.railgun_viewing_key_revealed);
                s.set_status("RAILGUN viewing key hidden and wiped from RAM.");
                return Some(true);
            }
            if s.preview.railgun_vk_busy_gen.is_some() {
                return None;
            }
            s.set_status("Confirm your identity to reveal the RAILGUN 0zk viewing key…");
            Some(false)
        }) else {
            return;
        };
        if hide {
            scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
            return cx.notify();
        }
        self.pf_rail_presence(
            "Confirm it is you to export your RAILGUN 0zk viewing key.".into(),
            false,
            |s| &mut s.preview.railgun_vk_busy_gen,
            |svc, p| svc.reveal_railgun_viewing_key(&p).map(ZeroizingText::new),
            |t, res, cx| {
                t.pf_apply_result(
                    res,
                    |s, mut vk| {
                        s.preview.railgun_viewing_key_revealed = Some(vk.take());
                        "RAILGUN viewing key revealed in volatile RAM (wipes on hide/lock/switch)."
                            .into()
                    },
                    cx,
                );
            },
            cx,
        );
    }

    fn load_live_safe_state(&self, cx: &mut Context<Self>) {
        let blk = "Unlock Money and connect to Tor before loading Safe state.";
        let prep = |s: &mut PfState| match parse_nonzero_evm_addr(&s.safe_address_draft) {
            Ok(a) => {
                s.safe_state_status = Some("Loading Safe v1.4.1 nonce & owners over Tor…".into());
                Some(a)
            }
            Err(e) => {
                s.safe_state_status = Some(format!("Enter a valid Safe address: {e}"));
                None
            }
        };
        let on_ok = |s: &mut PfState, st: LiveSafeState| {
            let m = format!(
                "Loaded Safe v1.4.1 on chain {} · nonce {} · threshold {}/{} (Tor).",
                st.chain_id,
                st.nonce,
                st.threshold,
                st.owners.len()
            );
            s.safe_state_status = Some(m);
            s.safe_live_state = Some(st);
        };
        let work = |svc: DesktopService, a: String| svc.fetch_safe_state(&a);
        let slot: fn(&mut PfState) -> &mut Option<u64> = |s| &mut s.safe_state_gen;
        let st_s: fn(&mut PfState) -> &mut Option<String> = |s| &mut s.safe_state_status;
        self.pf_tor_bg((slot, st_s), blk, prep, work, on_ok, cx);
    }

    fn enroll_safe_passkey_key(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let res = self.service.ensure_safe_passkey();
        self.pf_update(cx, |s| match res {
            Ok(st) => {
                s.safe_state_status = Some(st.detail.clone());
                s.safe_passkey_status = Some(st);
            }
            Err(e) => s.set_error(e.to_string()),
        });
    }

    fn refresh_live_defi_state(&self, cx: &mut Context<Self>) {
        type DefiIn = (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let blk = "Unlock Money and connect to Tor before reading DeFi state.";
        let prep = |s: &mut PfState| -> Option<DefiIn> {
            let (tgt, m) = (s.recipient_draft.trim().to_owned(), s.preview.defi_module);
            let owner = (!s.preview.use_eoa_mode)
                .then(|| parse_nonzero_evm_addr(&s.safe_address_draft).ok())
                .flatten()
                .or_else(|| s.runtime.public_address.clone());
            s.defi_status = Some(format!("Reading {} state over Tor…", m.label()));
            let morpho = m == LocalDefiModule::Morpho;
            let vault = (morpho && tgt.starts_with("0x") && tgt.len() == 42).then(|| tgt.clone());
            let market = (morpho && tgt.starts_with("0x") && tgt.len() == 66).then(|| tgt.clone());
            let ens = (m == LocalDefiModule::Ens && tgt.to_ascii_lowercase().ends_with(".eth"))
                .then_some(tgt);
            Some((m.wire_name().to_owned(), owner, vault, market, ens))
        };
        let work = |svc: DesktopService, (m, o, v, k, e): DefiIn| {
            svc.read_defi_state(&m, o.as_deref(), v.as_deref(), k.as_deref(), e.as_deref())
        };
        let on_ok = |s: &mut PfState, st: LiveDefiState| {
            s.defi_status = Some(st.summary.clone());
            s.defi_live_state = Some(st);
        };
        let slot: fn(&mut PfState) -> &mut Option<u64> = |s| &mut s.defi_read_gen;
        let st_s: fn(&mut PfState) -> &mut Option<String> = |s| &mut s.defi_status;
        self.pf_tor_bg((slot, st_s), blk, prep, work, on_ok, cx);
    }

    fn build_and_stage_live_defi_plan(&self, cx: &mut Context<Self>) {
        let blk = |s: &mut PfState| {
            let m = "Unlock Money and connect to Tor before building a DeFi plan.";
            s.defi_status = Some(m.into());
        };
        let prep = |s: &mut PfState| match build_defi_plan_req(s) {
            Ok((req, h, tok, d)) => {
                let rev = s.cs.bump_revision();
                s.defi_status = None;
                Some((rev, req, (h, tok, d)))
            }
            Err(m) => {
                s.defi_status = Some(m);
                None
            }
        };
        let Some((rev, req, meta)) = self.pf_tor_prep(blk, prep, cx) else {
            return;
        };
        let done = move |t: &mut Self, res, cx: &mut Context<Self>| {
            let spec = with_window_state(cx, &t.window_id, |s| apply_defi_plan(s, rev, res, meta));
            if let Some(spec) = spec {
                t.stage_rail_clear_sign(spec, None, cx);
            }
        };
        let work = move |svc: DesktopService| svc.build_defi_plan(&req);
        self.pf_rail_bg(true, |s| &mut s.defi_plan_gen, work, done, cx);
    }
}
