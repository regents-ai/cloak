//! Native GPUI Private Funds Aztec + `zk.money` v6 + Oxide + Revolut zkTLS workspace.
//!
//! Enforces guided `AztecActionGraph`, compile-locked mainnet guard, mandatory Tor routing for
//! Testnet & L1 lookups, cryptographic zkTLS verification + OS owner presence + ApprovalBindingV3
//! bound to live PXE settlement, generation tokens, and unconditional secret wipe on teardown.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use cloak_core::aztec::{
    AZTEC_MAINNET_AUDITED, AztecActionState, AztecFiatCurrency as Fiat, AztecNetwork as Net,
    AztecTargetAsset, AztecZkTlsAction, AztecZkTlsCreateRequest, AztecZkTlsScheme as Scheme,
    AztecZkTlsStatus as ZkSt, ZERO_AZTEC_FINGERPRINT, ZkMoneyFundingAsset as FundAsset,
    ZkMoneyFundingQuote, ZkMoneyHandleLookup, ZkMoneyInspectedLink, ZkMoneyProfile,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    AztecSendRequest, AztecServiceSnapshot, DesktopService, PresenceEvidence, ServiceError,
};
use cloak_ui_kit::{
    ActionBar, Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, NoticeTone,
    PostureBanner, QrCard, QrMatrix, Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{qr_detail_row, readout_row, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::models::mask_if_shielded;
use super::rail_panels::RailPanel;
use super::state::{
    InputBinder, PrivateFundsUiState, ensure_rail_inputs, replace_secret, sync_input_pairs,
    with_window_state,
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AztecWorkspaceTab {
    #[default]
    Overview,
    ZkMoney,
    BridgeAndAuth,
    RevolutZkTls,
}

impl AztecWorkspaceTab {
    pub const ALL: &'static [(Self, &'static str)] = &[
        (Self::Overview, "Overview & Send"),
        (Self::ZkMoney, "zk.money & Oxide"),
        (Self::BridgeAndAuth, "Bridge & AuthWit"),
        (Self::RevolutZkTls, "Revolut → zkTLS"),
    ];
}

const NET_OPTS: &[(Net, &str)] = &[
    (Net::Testnet, "Testnet Alpha"),
    (Net::Sandbox, "Local Sandbox"),
];
const ASSET_OPTS: &[(FundAsset, &str)] = &[
    (FundAsset::Dai, "DAI"),
    (FundAsset::Usdc, "USDC"),
    (FundAsset::Usdt, "USDT"),
];
const FIAT_OPTS: &[(Fiat, &str)] = &[(Fiat::Eur, "EUR"), (Fiat::Usd, "USD"), (Fiat::Gbp, "GBP")];
const SCHEME_OPTS: &[(Scheme, &str)] = &[
    (Scheme::PeerTeeNitroV3, "Nitro TEE v3"),
    (Scheme::ZkTlsNotaryV1, "TLSNotary"),
    (Scheme::ZkTlsPrimusV1, "Primus"),
    (Scheme::ZkEmailDkimV1, "DKIM"),
];

const A_RECIP: usize = 0;
const A_TOKEN: usize = 1;
const A_AMT: usize = 2;
const A_MEMO: usize = 3;
const A_HANDLE: usize = 4;
const A_FUND_AMT: usize = 5;
const A_LINK_URL: usize = 6;
const A_REQ_TAG: usize = 7;
const A_REQ_AMT: usize = 8;
const A_BRIDGE_AMT: usize = 9;
const A_AW_CALLER: usize = 10;
const A_AW_ACTION: usize = 11;
const A_BKP_PATH: usize = 12;
const A_BKP_PASS: usize = 13;
const A_REV_AMT: usize = 14;
const A_REV_TAG: usize = 15;
const A_REV_MEMO: usize = 16;

const AZTEC_SPECS: [(&str, usize, bool, &str); 17] = [
    ("Aztec 0x address or name.zk.money…", 128, false, ""),
    (
        "Shielded token address (0x…)",
        80,
        false,
        ZkMoneyProfile::DAI_L2_ADDRESS,
    ),
    ("Atomic amount (e.g. 1000000)", 48, false, ""),
    ("Optional private memo…", 140, false, ""),
    ("Handle (e.g. alice.zk.money)…", 64, false, ""),
    ("Amount (e.g. 250.00)", 32, false, "250"),
    (
        "https://wallet.zk.money/request#… or /paylink#…",
        2_048,
        false,
        "",
    ),
    ("Your tag (e.g. alice)…", 48, false, ""),
    ("DAI amount (e.g. 25)", 32, false, "25"),
    ("Deposit atomic amount…", 48, false, "100"),
    ("Authorized caller 0x…", 80, false, ""),
    (
        "Action label (e.g. transfer_in_private)",
        80,
        false,
        "transfer_in_private",
    ),
    ("Path to .cloakaztec file…", 512, false, ""),
    ("Backup passphrase (>= 12 chars)…", 256, true, ""),
    ("Fiat amount (e.g. 50.00)", 24, false, "50.00"),
    ("Optional @revtag (no IBAN/name)…", 36, false, ""),
    ("Optional short memo tag…", 64, false, ""),
];

fn set_a<const I: usize>(s: &mut PrivateFundsUiState, v: String) {
    let (_, cap, secret, _) = AZTEC_SPECS[I];
    if secret {
        replace_secret(&mut s.aztec.drafts[I], v, cap);
    } else {
        s.aztec.drafts[I] = v;
    }
}

const AZTEC_SETTERS: [fn(&mut PrivateFundsUiState, String); 17] = [
    set_a::<0>,
    set_a::<1>,
    set_a::<2>,
    set_a::<3>,
    set_a::<4>,
    set_a::<5>,
    set_a::<6>,
    set_a::<7>,
    set_a::<8>,
    set_a::<9>,
    set_a::<10>,
    set_a::<11>,
    set_a::<12>,
    set_a::<13>,
    set_a::<14>,
    set_a::<15>,
    set_a::<16>,
];

#[derive(Clone)]
pub(super) struct AztecUiState {
    pub tab: AztecWorkspaceTab,
    pub network: Net,
    pub funding_asset: FundAsset,
    pub fiat_currency: Fiat,
    pub zktls_scheme: Scheme,
    pub snapshot: Option<AztecServiceSnapshot>,
    pub snapshot_loaded: bool,
    pub busy_gen: Option<u64>,
    pub handle_lookup: Option<ZkMoneyHandleLookup>,
    pub funding_quote: Option<ZkMoneyFundingQuote>,
    pub inspected_link: Option<ZkMoneyInspectedLink>,
    pub generated_request_link: Option<String>,
    pub active_handoff_qr: Option<(String, String, Option<Arc<QrMatrix>>)>,
    drafts: [String; 17],
    inputs: Option<[Entity<InputState>; 17]>,
    pub pending_sync_inputs: bool,
}

impl Default for AztecUiState {
    fn default() -> Self {
        Self {
            tab: AztecWorkspaceTab::Overview,
            network: Net::Testnet,
            funding_asset: FundAsset::Dai,
            fiat_currency: Fiat::Eur,
            zktls_scheme: Scheme::PeerTeeNitroV3,
            snapshot: None,
            snapshot_loaded: false,
            busy_gen: None,
            handle_lookup: None,
            funding_quote: None,
            inspected_link: None,
            generated_request_link: None,
            active_handoff_qr: None,
            drafts: std::array::from_fn(|i| AZTEC_SPECS[i].3.to_owned()),
            inputs: None,
            pending_sync_inputs: false,
        }
    }
}

impl Drop for AztecUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl AztecUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        self.busy_gen = None;
    }

    pub(super) fn clear_secrets(&mut self) {
        if !self.drafts[A_BKP_PASS].is_empty() {
            wipe_secret_string(&mut self.drafts[A_BKP_PASS]);
            self.pending_sync_inputs = true;
        }
        self.active_handoff_qr = None;
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.clear_secrets();
        if hard {
            (
                self.snapshot,
                self.snapshot_loaded,
                self.pending_sync_inputs,
            ) = (None, false, true);
            (self.handle_lookup, self.funding_quote) = (None, None);
            (self.inspected_link, self.generated_request_link) = (None, None);
            self.drafts[A_AMT].clear();
            self.drafts[A_MEMO].clear();
        }
    }

    pub(super) fn select_network(&mut self, net: Net) {
        if self.network != net && net.is_mainnet_allowed() {
            self.network = net;
            (self.snapshot, self.snapshot_loaded, self.busy_gen) = (None, false, None);
        }
    }

    pub(super) fn apply_snapshot(&mut self, snap: AztecServiceSnapshot) {
        if snap.network == self.network {
            (self.snapshot, self.snapshot_loaded) = (Some(snap), true);
        }
    }

    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        self.inputs = Some(std::array::from_fn(|i| {
            let (ph, cap, secret, _) = AZTEC_SPECS[i];
            b.field(ph, &self.drafts[i], cap, secret, AZTEC_SETTERS[i])
        }));
        b.finish()
    }
}

pub(super) fn ensure_aztec_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        if st.aztec.drafts[A_BKP_PATH].trim().is_empty() {
            st.aztec.drafts[A_BKP_PATH] = "aztec-wallet.cloakaztec".into();
        }
        st.aztec.inputs.is_none().then(|| st.aztec.create_inputs(b))
    });
}

pub(super) fn sync_aztec_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    let pairs = with_window_state(cx, wid, |s| {
        s.aztec.pending_sync_inputs = false;
        let ins = s.aztec.inputs.as_ref()?;
        let out = std::array::from_fn::<_, 17, _>(|i| (ins[i].clone(), s.aztec.drafts[i].clone()));
        Some(out)
    });
    sync_input_pairs(w, cx, pairs.into_iter().flatten());
}

fn parse_minor_cents(raw: &str) -> Result<i64, String> {
    let t = raw.trim();
    let (w, f) = t.split_once('.').unwrap_or((t, "00"));
    let ok = !w.is_empty()
        && w.bytes().all(|b| b.is_ascii_digit())
        && f.bytes().all(|b| b.is_ascii_digit())
        && f.len() <= 2;
    if !ok {
        return Err("Enter a valid fiat amount with up to 2 decimal places (e.g. 50.00).".into());
    }
    let whole: i64 = w.parse().map_err(|_| "Amount out of range.")?;
    let cents: i64 = format!("{f:0<2}").parse().map_err(|_| "Invalid cents.")?;
    whole
        .checked_mul(100)
        .and_then(|v| v.checked_add(cents))
        .ok_or_else(|| "Amount overflow.".into())
}

#[derive(Clone)]
enum AztecCmd {
    CreateAcct,
    Unlock,
    Sync,
    Reconcile,
    Lock,
    Send,
    Backup(bool),
    VerifyOxide,
    ResolveHandle,
    QuoteFund,
    InspectLink,
    GenReq,
    PrepBridge,
    GrantAw,
    Claim(Option<String>),
    RevokeAw(String),
    CreateRevolut,
    Approve(String),
    Decline(String),
}

impl WorkspaceWindow {
    fn az_apply<T>(
        &self,
        res: Result<T, ServiceError>,
        ok: impl FnOnce(&mut PrivateFundsUiState, T) -> String,
        cx: &mut Context<Self>,
    ) {
        self.pf_update(cx, |s| match res {
            Ok(v) => {
                let m = ok(s, v);
                s.set_status(m);
            }
            Err(e) => s.set_error(e.to_string()),
        });
    }

    fn az_bg<T: Send + 'static>(
        &self,
        tor: bool,
        work: impl FnOnce(DesktopService) -> Result<T, ServiceError> + Send + 'static,
        ok: impl FnOnce(&mut PrivateFundsUiState, T) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = move |t: &mut Self, res, cx: &mut Context<Self>| t.az_apply(res, ok, cx);
        self.pf_rail_bg(tor, |s| &mut s.aztec.busy_gen, work, done, cx);
    }

    fn aztec_refresh_snapshot(&self, cx: &mut Context<Self>) {
        let net = with_window_state(cx, &self.window_id, |s| s.aztec.network);
        let run = move |svc: DesktopService| svc.aztec_snapshot(net);
        let done = |t: &mut Self, snap, cx: &mut Context<Self>| {
            t.pf_update(cx, |s| s.aztec.apply_snapshot(snap));
        };
        self.pf_rail_bg(false, |s| &mut s.aztec.busy_gen, run, done, cx);
    }

    fn az_snap(
        &self,
        tor: bool,
        msg: &'static str,
        work: impl FnOnce(DesktopService, Net) -> Result<AztecServiceSnapshot, ServiceError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let net = with_window_state(cx, &self.window_id, |s| s.aztec.network);
        let run = move |svc| work(svc, net);
        let done = move |t: &mut Self, res, cx: &mut Context<Self>| {
            t.az_apply(
                res,
                |s, snap| {
                    s.aztec.apply_snapshot(snap);
                    msg.into()
                },
                cx,
            );
            t.refresh_private_rails_runtime_status(cx);
        };
        self.pf_rail_bg(
            tor && net == Net::Testnet,
            |s| &mut s.aztec.busy_gen,
            run,
            done,
            cx,
        );
    }

    fn az_presence<T: Send + 'static>(
        &self,
        prompt: String,
        tor: bool,
        exec: impl FnOnce(DesktopService, PresenceEvidence) -> Result<T, ServiceError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, ServiceError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.aztec.busy_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let fence = (live.service_generation, live.policy_epoch, tor);
        self.pf_presence_op(
            prompt,
            super::PresenceGate {
                fence,
                slot_of: |s| &mut s.aztec.busy_gen,
                ui_gen,
                seq,
            },
            |_, _| true,
            exec,
            done,
            cx,
        );
    }

    fn az_send(&self, cx: &mut Context<Self>) {
        let req = with_window_state(cx, &self.window_id, |s| {
            let (d, memo) = (&s.aztec.drafts, s.aztec.drafts[A_MEMO].trim().to_owned());
            AztecSendRequest {
                network: s.aztec.network,
                recipient: d[A_RECIP].trim().to_owned(),
                token_address: d[A_TOKEN].trim().to_owned(),
                amount_atomic: d[A_AMT].trim().to_owned(),
                memo: (!memo.is_empty()).then_some(memo),
            }
        });
        if req.recipient.is_empty() || req.amount_atomic.is_empty() {
            let e = "Enter a recipient address (or resolved zk.money handle) and atomic amount.";
            return self.pf_update(cx, |s| s.set_error(e));
        }
        let rec = Format::middle_truncate(&req.recipient, 22);
        let prompt = format!(
            "Authorize Aztec shielded transfer of {} atomic units to {rec}",
            req.amount_atomic
        );
        let tor = req.network == Net::Testnet;
        let exec = move |svc: DesktopService, pres| svc.aztec_send_shielded(&req, &pres);
        let done = |t: &mut Self, res, cx: &mut Context<Self>| {
            t.az_apply(
                res,
                |s, snap| {
                    s.aztec.drafts[A_AMT].clear();
                    s.aztec.drafts[A_MEMO].clear();
                    s.aztec.pending_sync_inputs = true;
                    s.aztec.apply_snapshot(snap);
                    "Submitted shielded Aztec transfer over Tor.".into()
                },
                cx,
            );
        };
        self.az_presence(prompt, tor, exec, done, cx);
    }

    fn az_approve(&self, sid: String, cx: &mut Context<Self>) {
        let tor = with_window_state(cx, &self.window_id, |s| s.aztec.network == Net::Testnet);
        let p = Format::middle_truncate(&sid, 18);
        let prompt = format!(
            "Approve the Revolut handoff {p} and prepare its Aztec deposit for a separate claim"
        );
        self.az_presence(
            prompt,
            tor,
            move |svc, pres| svc.aztec_approve_and_settle_handoff(&sid, &pres),
            |t, res, cx| {
                t.az_apply(
                    res,
                    |_, done| {
                        let ok = "Deposit prepared. Claim it on Aztec to finish.";
                        let no = "Preparation is unconfirmed. Check the original handoff.";
                        Format::pick(done.can_claim(), ok, no).into()
                    },
                    cx,
                );
                t.aztec_refresh_snapshot(cx);
            },
            cx,
        );
    }

    fn az_backup(&self, restore: bool, cx: &mut Context<Self>) {
        let (net, raw, mut pass) = with_window_state(cx, &self.window_id, |s| {
            s.aztec.pending_sync_inputs = true;
            let p = s.aztec.drafts[A_BKP_PATH].trim().to_owned();
            (
                s.aztec.network,
                p,
                std::mem::take(&mut s.aztec.drafts[A_BKP_PASS]),
            )
        });
        if pass.len() < 12 {
            wipe_secret_string(&mut pass);
            return self.pf_update(cx, |s| {
                s.set_error("Backup passphrase must be at least 12 characters.")
            });
        }
        let target = if PathBuf::from(&raw).is_absolute() {
            PathBuf::from(&raw)
        } else {
            let name = if raw.is_empty() {
                "aztec-wallet.cloakaztec"
            } else {
                &raw
            };
            self.service.data_dir().join("aztec").join(name)
        };
        let work = move |svc: DesktopService| {
            let res = if restore {
                svc.aztec_restore_backup(net, &pass, &target)
                    .map(|snap| (Some(snap), target))
            } else {
                svc.aztec_export_backup(net, &pass, &target)
                    .map(|p| (None, p))
            };
            wipe_secret_string(&mut pass);
            res
        };
        let ok = |s: &mut PrivateFundsUiState,
                  (snap, p): (Option<AztecServiceSnapshot>, PathBuf)| match snap {
            Some(snap) => {
                s.aztec.apply_snapshot(snap);
                format!("Restored Aztec backup from {}.", p.display())
            }
            None => format!(
                "Exported encrypted 0600 .cloakaztec backup to {}.",
                p.display()
            ),
        };
        self.az_bg(false, work, ok, cx);
    }

    fn az_create_revolut(&self, cx: &mut Context<Self>) {
        let (net, curr, sc, raw, tag, memo) = with_window_state(cx, &self.window_id, |s| {
            let d = &s.aztec.drafts;
            let t = d[A_REV_TAG].trim().to_owned();
            let m = d[A_REV_MEMO].trim().to_owned();
            (
                s.aztec.network,
                s.aztec.fiat_currency,
                s.aztec.zktls_scheme,
                d[A_REV_AMT].clone(),
                t,
                m,
            )
        });
        let minor = match parse_minor_cents(&raw) {
            Ok(v) => v,
            Err(e) => return self.pf_update(cx, |s| s.set_error(e)),
        };
        let req = AztecZkTlsCreateRequest {
            action: AztecZkTlsAction::Fund,
            fiat_currency: curr,
            fiat_amount_minor: minor,
            target_asset: AztecTargetAsset::Oxdai,
            network: net.wire_name().into(),
            zk_tls_scheme: sc,
            revolut_revtag: (!tag.is_empty()).then_some(tag),
            memo_tag: (!memo.is_empty()).then_some(memo),
        };
        let fp = self
            .regents_view(cx)
            .read(cx)
            .companion
            .data
            .fingerprint
            .clone()
            .unwrap_or_else(|| ZERO_AZTEC_FINGERPRINT.to_owned());
        let res = self.service.aztec_create_handoff(&req, &fp);
        let ok = res.is_ok();
        self.az_apply(
            res,
            |s, sess| {
                let url = sess.qr_url.clone().unwrap_or_default();
                let qr = (!url.is_empty())
                    .then(|| QrCard::encode(url.as_bytes()))
                    .flatten();
                let sid = sess.session_id.clone();
                let short = Format::middle_truncate(&sid, 14);
                s.aztec.active_handoff_qr = Some((sid, url, qr));
                format!(
                    "Created PII-scrubbed Revolut → zkTLS handoff {short} ({}). \
                     Scan with Regents Mobile.",
                    sess.expected_amount_display
                )
            },
            cx,
        );
        if ok {
            self.aztec_refresh_snapshot(cx);
        }
    }

    fn run_aztec(&self, cmd: AztecCmd, cx: &mut Context<Self>) {
        use AztecCmd as C;
        match cmd {
            C::CreateAcct => {
                let m = "Created Aztec Schnorr account in isolated helper.";
                self.az_snap(false, m, |s, n| s.aztec_create_account(n, "schnorr"), cx);
            }
            C::Unlock => self.az_snap(
                false,
                "Unlocked Aztec account.",
                |s, n| s.aztec_open_account(n),
                cx,
            ),
            C::Sync => {
                let m = "Synced Aztec PXE notes and shielded balances.";
                self.az_snap(true, m, |s, n| s.aztec_sync_and_balances(n), cx);
            }
            C::Reconcile => {
                let m = "Reconciled pending Aztec transactions.";
                self.az_snap(true, m, |s, n| s.aztec_reconcile(n), cx);
            }
            C::Lock => {
                let net = with_window_state(cx, &self.window_id, |s| s.aztec.network);
                let snap = self.service.aztec_lock_account(net);
                self.pf_update(cx, |s| {
                    s.aztec.apply_snapshot(snap);
                    s.set_status("Locked Aztec helper and cleared volatile state.");
                });
            }
            C::Send => self.az_send(cx),
            C::Backup(r) => self.az_backup(r, cx),
            C::VerifyOxide => self.az_bg(
                true,
                |svc| svc.aztec_verify_oxide_enclave(),
                |s, ver| {
                    if let Some(ref mut snap) = s.aztec.snapshot {
                        snap.oxide = Some(ver.clone());
                    }
                    let y = "Oxide AWS Nitro Enclave PCR0 verified on Ethereum L1 over Tor.";
                    let n = "Warning: Onchain Oxide PCR0 does not match pinned v6 release hash!";
                    Format::pick(ver.pcr0_matches_on_chain, y, n).into()
                },
                cx,
            ),
            C::ResolveHandle => {
                let q = with_window_state(cx, &self.window_id, |s| {
                    s.aztec.drafts[A_HANDLE].trim().to_owned()
                });
                if q.is_empty() {
                    let e = "Enter a yourname.zk.money handle to resolve.";
                    return self.pf_update(cx, |s| s.set_error(e));
                }
                let ok = |s: &mut PrivateFundsUiState, lk: ZkMoneyHandleLookup| {
                    if let ZkMoneyHandleLookup::Resolved { ref l2_address, .. } = lk {
                        s.aztec.drafts[A_RECIP] = l2_address.clone();
                        s.aztec.pending_sync_inputs = true;
                    }
                    s.aztec.handle_lookup = Some(lk);
                    "Resolved zk.money handle on Ethereum L1 over Tor.".into()
                };
                self.az_bg(
                    true,
                    move |svc| svc.aztec_resolve_zkmoney_handle(&q),
                    ok,
                    cx,
                );
            }
            C::QuoteFund => {
                let (ast, raw) = with_window_state(cx, &self.window_id, |s| {
                    (s.aztec.funding_asset, s.aztec.drafts[A_FUND_AMT].clone())
                });
                let r = self.service.aztec_quote_zkmoney_funding(ast, &raw);
                let ok = |s: &mut PrivateFundsUiState, q| {
                    s.aztec.funding_quote = Some(q);
                    "Computed Oxide private DAI funding quote.".into()
                };
                self.az_apply(r, ok, cx);
            }
            C::InspectLink => {
                let raw =
                    with_window_state(cx, &self.window_id, |s| s.aztec.drafts[A_LINK_URL].clone());
                let r = self.service.aztec_inspect_zkmoney_link(&raw);
                let ok = |s: &mut PrivateFundsUiState, l| {
                    s.aztec.inspected_link = Some(l);
                    "Decoded zk.money CBOR link offline.".into()
                };
                self.az_apply(r, ok, cx);
            }
            C::GenReq => {
                let (tag, amt, net) = with_window_state(cx, &self.window_id, |s| {
                    (
                        s.aztec.drafts[A_REQ_TAG].clone(),
                        s.aztec.drafts[A_REQ_AMT].clone(),
                        s.aztec.network,
                    )
                });
                let atomic = amt
                    .trim()
                    .parse::<u128>()
                    .unwrap_or(0)
                    .saturating_mul(10u128.pow(18));
                let r = self
                    .service
                    .aztec_encode_request_link(&tag, atomic, "DAI", 18, None, net);
                let ok = |s: &mut PrivateFundsUiState, u| {
                    s.aztec.generated_request_link = Some(u);
                    "Encoded zk.money v3 request link.".into()
                };
                self.az_apply(r, ok, cx);
            }
            C::PrepBridge => {
                let amt = with_window_state(cx, &self.window_id, |s| {
                    s.aztec.drafts[A_BRIDGE_AMT].clone()
                });
                let m = "Prepared deterministic claimSecret L1→L2 bridge deposit.";
                self.az_snap(
                    false,
                    m,
                    move |s, n| s.aztec_prepare_bridge_deposit(n, "OXDAI", &amt),
                    cx,
                );
            }
            C::GrantAw => {
                let (c, a) = with_window_state(cx, &self.window_id, |s| {
                    (
                        s.aztec.drafts[A_AW_CALLER].clone(),
                        s.aztec.drafts[A_AW_ACTION].clone(),
                    )
                });
                let m = "Granted scoped Aztec AuthWit.";
                self.az_snap(
                    false,
                    m,
                    move |s, n| s.aztec_grant_authwit(n, &c, &a, 3600),
                    cx,
                );
            }
            C::Claim(id) => {
                let m = "Check the latest Aztec claim status.";
                self.az_snap(
                    true,
                    m,
                    move |s, n| match id {
                        Some(id) => s.aztec_claim_bridge_deposit(n, &id),
                        None => s.aztec_sync_and_balances(n),
                    },
                    cx,
                );
            }
            C::RevokeAw(id) => {
                self.az_snap(
                    false,
                    "Revoked Aztec AuthWit.",
                    move |s, n| s.aztec_revoke_authwit(n, &id),
                    cx,
                );
            }
            C::CreateRevolut => self.az_create_revolut(cx),
            C::Approve(sid) => self.az_approve(sid, cx),
            C::Decline(sid) => {
                let res = self.service.aztec_decline_handoff(&sid);
                let ok = res.is_ok();
                self.az_apply(res, |_, _| "Declined Revolut handoff.".into(), cx);
                if ok {
                    self.aztec_refresh_snapshot(cx);
                }
            }
        }
    }

    pub(super) fn panel_aztec_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        use AztecCmd as C;
        let (st, sess) = (panel.state, panel.session);
        let a = &st.aztec;
        if !a.snapshot_loaded && a.busy_gen.is_none() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |t, cx| t.aztec_refresh_snapshot(cx));
            });
        }
        let runtime_row = self.rail_runtime_status_row(st, cx);
        let set_tab =
            |t: &mut Self, tab, cx: &mut Context<Self>| t.pf_update(cx, |s| s.aztec.tab = tab);
        let tab_bar =
            SectionTabs::view_choices("aztec-tab", AztecWorkspaceTab::ALL, a.tab, set_tab, cx);
        let set_net = |t: &mut Self, n, cx: &mut Context<Self>| {
            t.pf_update(cx, |s| s.aztec.select_network(n))
        };
        let net_bar = SectionTabs::view_choices("aztec-net", NET_OPTS, a.network, set_net, cx);
        let ast_bar = (a.tab == AztecWorkspaceTab::ZkMoney).then(|| {
            SectionTabs::view_choices(
                "aztec-fund-asset",
                ASSET_OPTS,
                a.funding_asset,
                |t, v, cx| t.pf_update(cx, |s| s.aztec.funding_asset = v),
                cx,
            )
        });
        let rev_bars = (a.tab == AztecWorkspaceTab::RevolutZkTls).then(|| {
            let curr = SectionTabs::view_choices(
                "aztec-fiat",
                FIAT_OPTS,
                a.fiat_currency,
                |t, c, cx| t.pf_update(cx, |s| s.aztec.fiat_currency = c),
                cx,
            );
            let sc = SectionTabs::view_choices(
                "aztec-zktls-scheme",
                SCHEME_OPTS,
                a.zktls_scheme,
                |t, sc, cx| t.pf_update(cx, |s| s.aztec.zktls_scheme = sc),
                cx,
            );
            (curr, sc)
        });
        let cx: &Context<Self> = cx;
        let snap = a.snapshot.as_ref();
        let (busy, hidden, locked) = (a.busy_gen.is_some(), st.privacy_shield_hidden, sess.locked);
        let tor_ok = !locked
            && !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly
            && sess.tor_available;
        let can_net = match a.network {
            Net::Sandbox => !locked && !sess.offline_session_enforced,
            Net::Testnet => tor_ok,
            Net::Mainnet => false,
        };
        let helper_ok = snap.is_some_and(|s| s.helper_staged) || st.preview.aztec_pack_installed;
        let acct_open = snap.is_some_and(|s| s.account_open);
        let has_w = snap.is_some_and(|s| s.has_wallet);
        let needs_rec = snap.is_some_and(|s| s.needs_reconcile);
        let (mid, pick) = (Format::middle_truncate, Format::pick);
        let mk = |id: String, l: &'static str, k: Btn, d: bool, cmd: C| {
            let cb = cx.listener(move |t, _, _, cx| t.run_aztec(cmd.clone(), cx));
            Btn::of(id, l, k, d, cb)
        };
        let pri = |id: &str, l, d, c| mk(id.into(), l, Btn::Primary, d, c);
        let act = |id: &str, l, d, c| mk(id.into(), l, Btn::Ghost, d, c);
        let inp = |id: &'static str, w: f32, s: &Entity<InputState>| {
            UiSurface::flex_input(id, w, s, false).into_any_element()
        };
        let open_row = |ttl, sub, id: &'static str, l: &'static str| {
            let cb = cx.listener(|t, _, w, cx| {
                ensure_aztec_inputs(w, cx, &t.window_id);
                cx.notify();
            });
            Row::sub(ttl, sub, Btn::ghost(id, l, cb), cx)
        };
        let copy = |id: &'static str, l: &'static str, txt: String, m: &'static str| {
            let on =
                move |t: &mut Self, cx: &mut Context<Self>| t.pf_update(cx, |s| s.set_status(m));
            CopySecretButton::view_plain(id, l, txt, false, on, cx)
        };

        let mut top = vec![runtime_row];
        if let Some(s) = snap {
            let g = &s.action_graph;
            let tone = match g.phase_tone.as_str() {
                "positive" => NoticeTone::LiveGreen,
                "warning" => NoticeTone::SecurityOrange,
                _ => NoticeTone::InfoBlue,
            };
            let ttl = format!("Next Step · {} — {}", g.phase_title, g.recommended_title);
            let body = format!("{} ({})", g.recommended_summary, g.recommended_cta);
            top.push(
                PostureBanner::new(tone, ttl)
                    .body(body)
                    .render(cx)
                    .into_any_element(),
            );
            let blocked: Vec<String> = g
                .nodes
                .iter()
                .filter(|n| n.state == AztecActionState::Blocked)
                .take(3)
                .map(|n| format!("{}: {}", n.title, n.unblock_hint))
                .collect();
            if !blocked.is_empty() {
                let ttl = "Guided Action Graph (Blocked Actions)";
                top.push(readout_row(
                    "aztec-action-graph-blockers",
                    ttl,
                    blocked.join("\n"),
                    "Human + Agent",
                    cx,
                ));
            }
        }
        let p_lbls = ("Pack Verified", "Verify Prover Pack");
        let p_flgs = (helper_ok, Btn::Ghost, !panel.policy.network_allowed);
        let p_chk = |t: &Self| t.verify_pack("anon_funds_aztec");
        let p_set = |s: &mut PrivateFundsUiState, ok| s.preview.aztec_pack_installed = ok;
        let pack_btn = self.verify_button("aztec-check-pack", p_lbls, p_flgs, p_chk, p_set, cx);
        let (h_l, t_l) = (
            pick(helper_ok, "Staged", "Missing"),
            pick(sess.tor_available, "Connected", "Offline"),
        );
        let net_sub = format!("Active: {} · Helper {h_l} · Tor {t_l}", a.network.label());
        let net_r = UiSurface::bar().child(net_bar).child(pack_btn);
        top.push(Row::sub(
            "Network & Prover Pack (anon_funds_aztec)",
            net_sub,
            net_r,
            cx,
        ));

        let (sec_id, rows) = match a.tab {
            AztecWorkspaceTab::Overview => {
                let sub = match snap.and_then(|s| s.account_address.as_deref()) {
                    Some(addr) => {
                        let ty = snap
                            .and_then(|s| s.account_type.as_deref())
                            .unwrap_or("schnorr");
                        format!(
                            "{} · {ty} · Block {}",
                            mid(addr, 24),
                            snap.map_or(0, |s| s.synced_block)
                        )
                    }
                    None if has_w => "Encrypted SQLCipher Aztec wallet on disk (locked).".into(),
                    None => "No Aztec account created yet on this network.".into(),
                };
                let (c_dis, s_dis) = (
                    busy || locked || !helper_ok || acct_open,
                    busy || !can_net || !acct_open,
                );
                let c_l = pick(busy, "Working…", "Create Account");
                let acts = UiSurface::bar()
                    .child(pri("aztec-create-schnorr", c_l, c_dis, C::CreateAcct))
                    .child(act("aztec-unlock", "Unlock", c_dis || !has_w, C::Unlock))
                    .child(act("aztec-sync", "Sync Notes", s_dis, C::Sync))
                    .when(needs_rec, |b| {
                        b.child(pri("aztec-reconcile", "Reconcile", s_dis, C::Reconcile))
                    })
                    .when(acct_open, |b| {
                        b.child(act("aztec-lock", "Lock", busy, C::Lock))
                    });
                let mut r = vec![Row::sub("Aztec Custody Account", sub, acts, cx)];
                if let Some(s) = snap {
                    if s.balances.is_empty() {
                        r.push(EmptyState::padded_quiet(
                            "No shielded token balances synced yet.",
                            cx,
                        ));
                    } else {
                        for b in &s.balances {
                            let val = mask_if_shielded(
                                &format!("{} atomic ({})", b.balance_atomic, b.symbol),
                                hidden,
                            );
                            let id = format!("aztec-bal-{}", b.symbol);
                            let ttl = format!("Shielded {}", b.symbol);
                            r.push(readout_row(id, ttl, mid(&b.contract_address, 26), val, cx));
                        }
                    }
                }
                if let Some(ref ins) = a.inputs {
                    let sl = pick(busy, "Proving…", "Send Shielded (OS Presence)");
                    let sb = pri("aztec-send-submit", sl, s_dis || needs_rec, C::Send);
                    r.push(Row::field_strip([
                        inp("aztec-send-recip", 210., &ins[A_RECIP]),
                        inp("aztec-send-amt", 130., &ins[A_AMT]),
                        inp("aztec-send-tok", 180., &ins[A_TOKEN]),
                        inp("aztec-send-memo", 150., &ins[A_MEMO]),
                        sb.into_any_element(),
                    ]));
                    let exp = act(
                        "aztec-export-bkp",
                        "Export 0600 .cloakaztec",
                        busy || locked || !acct_open,
                        C::Backup(false),
                    );
                    let rst = act(
                        "aztec-restore-bkp",
                        "Restore .cloakaztec",
                        busy || locked || !helper_ok,
                        C::Backup(true),
                    );
                    r.push(Row::field_strip([
                        inp("aztec-bkp-path", 200., &ins[A_BKP_PATH]),
                        inp("aztec-bkp-pass", 200., &ins[A_BKP_PASS]),
                        Btn::pair(exp, rst).into_any_element(),
                    ]));
                } else {
                    let s = "Initialize Aztec inputs to send notes or export/restore 0600 .cloakaztec backups.";
                    let ttl = "Send Shielded & Encrypted Backup";
                    r.push(open_row(
                        ttl,
                        s,
                        "aztec-init-inputs",
                        "Open Send & Backup Form",
                    ));
                }
                ("aztec-overview-group", r)
            }
            AztecWorkspaceTab::ZkMoney => {
                let ox = match snap.and_then(|s| s.oxide.as_ref()) {
                    Some(o) if o.pcr0_matches_on_chain => {
                        let rv = o
                            .portal_rollup_version
                            .map_or_else(|| "?".into(), |v| v.to_string());
                        format!(
                            "Verified PCR0 {} · Rollup {rv}",
                            mid(&o.on_chain_pcr0_hash_hex, 18)
                        )
                    }
                    Some(o) => format!("PCR0 MISMATCH ({})", mid(&o.on_chain_pcr0_hash_hex, 18)),
                    None => {
                        "Not verified yet · Checks Ethereum L1 TeeRegistry & DAI Portal over Tor."
                            .into()
                    }
                };
                let ol = pick(busy, "Verifying…", "Verify Oxide PCR0");
                let ob = pri("aztec-verify-oxide", ol, busy || !tor_ok, C::VerifyOxide);
                let mut r = vec![Row::sub(
                    "Oxide AWS Nitro Enclave Attestation (PCR0)",
                    ox,
                    ob,
                    cx,
                )];
                if let (Some(ins), Some(ast_bar)) = (a.inputs.as_ref(), ast_bar) {
                    let rb = pri(
                        "aztec-resolve-handle",
                        "Resolve name.zk.money",
                        busy || !tor_ok,
                        C::ResolveHandle,
                    );
                    let h_in = inp("aztec-handle-q", 220., &ins[A_HANDLE]);
                    r.push(Row::field_strip([h_in, rb.into_any_element()]));
                    if let Some(ref lk) = a.handle_lookup {
                        let (t, d) = match lk {
                            ZkMoneyHandleLookup::Available {
                                handle,
                                name_hash_hex,
                                ..
                            } => (
                                format!("{handle} — Available"),
                                format!("ENS node {}", mid(name_hash_hex, 22)),
                            ),
                            ZkMoneyHandleLookup::ClaimedUnregistered {
                                handle,
                                l1_oxide_account,
                                ..
                            } => (
                                format!("{handle} — Claimed (No L2 metadata)"),
                                format!("L1 Oxide account {}", mid(l1_oxide_account, 22)),
                            ),
                            ZkMoneyHandleLookup::Resolved {
                                handle,
                                l2_address,
                                rollup_version,
                                is_current_rollup,
                                ..
                            } => {
                                let yn = pick(*is_current_rollup, "Yes", "No");
                                let l2 = mid(l2_address, 26);
                                (
                                    format!("{handle} — Resolved (Rollup {rollup_version})"),
                                    format!(
                                        "L2 {l2} · Current v6: {yn} (loaded into Send recipient)"
                                    ),
                                )
                            }
                        };
                        r.push(readout_row("aztec-handle-res", t, d, "L1 Tor", cx));
                    }
                    let qb = act(
                        "aztec-quote-fund",
                        "Quote Private DAI Funding",
                        false,
                        C::QuoteFund,
                    );
                    let f_in = inp("aztec-fund-amt", 130., &ins[A_FUND_AMT]);
                    r.push(Row::field_strip([
                        ast_bar.into_any_element(),
                        f_in,
                        qb.into_any_element(),
                    ]));
                    if let Some(ref q) = a.funding_quote {
                        let ttl = format!(
                            "{} → Private OXDAI ({} atomic)",
                            q.asset.symbol(),
                            q.amount_atomic
                        );
                        let cap = pick(
                            q.within_early_launch_cap,
                            "Within $2,500 Cap",
                            "Over $2,500 Cap",
                        );
                        r.push(readout_row(
                            "aztec-fund-quote-res",
                            ttl,
                            q.disclosure.clone(),
                            cap,
                            cx,
                        ));
                    }
                    let ib = act(
                        "aztec-inspect-link",
                        "Inspect Link Offline",
                        false,
                        C::InspectLink,
                    );
                    let l_in = inp("aztec-link-url", 260., &ins[A_LINK_URL]);
                    r.push(Row::field_strip([l_in, ib.into_any_element()]));
                    if let Some(ref link) = a.inspected_link {
                        let sum = match link {
                            ZkMoneyInspectedLink::PaymentRequest(q) => {
                                let sym = q.token_symbol.as_deref().unwrap_or("DAI");
                                format!(
                                    "Request v{} · To {} · {} atomic {sym} · Net {}",
                                    q.format, q.requester_tag, q.amount_atomic, q.network_id
                                )
                            }
                            ZkMoneyInspectedLink::Paylink(p) => {
                                let v6 = pick(p.rollup_matches_v6, "Yes", "No");
                                format!(
                                    "Paylink ({}) · Chain {} · Rollup {} · v6 match: {v6}",
                                    p.paylink_type, p.chain_id, p.rollup_version
                                )
                            }
                        };
                        r.push(readout_row(
                            "aztec-inspected-link",
                            "Decoded zk.money Link",
                            sum,
                            "Offline CBOR",
                            cx,
                        ));
                    }
                    let gb = act("aztec-gen-req", "Generate Request Link", false, C::GenReq);
                    let rt_in = inp("aztec-req-tag", 150., &ins[A_REQ_TAG]);
                    let ra_in = inp("aztec-req-amt", 110., &ins[A_REQ_AMT]);
                    r.push(Row::field_strip([rt_in, ra_in, gb.into_any_element()]));
                    if let Some(ref url) = a.generated_request_link {
                        let m = "Copied zk.money request link.";
                        let cb = copy("aztec-copy-req-link", "Copy Link", url.clone(), m);
                        r.push(Row::sub(
                            "Generated zk.money v3 Request Link",
                            mid(url, 56),
                            cb,
                            cx,
                        ));
                    }
                } else {
                    let s = "Open inputs to look up name.zk.money handles, quote private DAI, or inspect paylinks.";
                    let ttl = "zk.money Handles, Funding Quotes & Links";
                    r.push(open_row(
                        ttl,
                        s,
                        "aztec-init-zkmoney",
                        "Open zk.money Tools",
                    ));
                }
                ("aztec-zkmoney-group", r)
            }
            AztecWorkspaceTab::BridgeAndAuth => {
                let mut r = Vec::new();
                if let Some(ref ins) = a.inputs {
                    let pb = pri(
                        "aztec-bridge-prep",
                        "Prepare L1→L2 Bridge Deposit",
                        busy || !acct_open,
                        C::PrepBridge,
                    );
                    let b_in = inp("aztec-bridge-amt", 180., &ins[A_BRIDGE_AMT]);
                    r.push(Row::field_strip([b_in, pb.into_any_element()]));
                    let ab = act(
                        "aztec-aw-grant",
                        "Grant AuthWit (1h)",
                        busy || !acct_open,
                        C::GrantAw,
                    );
                    let c_in = inp("aztec-aw-caller", 200., &ins[A_AW_CALLER]);
                    let a_in = inp("aztec-aw-action", 160., &ins[A_AW_ACTION]);
                    r.push(Row::field_strip([c_in, a_in, ab.into_any_element()]));
                } else {
                    let s = "Open inputs to prepare deterministic claimSecret deposits or manage AuthWits.";
                    let ttl = "L1↔L2 Bridge & Scoped AuthWits";
                    r.push(open_row(
                        ttl,
                        s,
                        "aztec-init-bridge",
                        "Open Bridge & AuthWit Forms",
                    ));
                }
                if let Some(s) = snap {
                    for cl in &s.pending_claims {
                        let check_only = matches!(
                            cl.status.as_str(),
                            "claiming" | "claimed" | "outcome_unknown"
                        ) || s
                            .handoffs
                            .iter()
                            .any(|h| h.claim_id.as_ref() == Some(&cl.claim_id) && !h.can_claim());
                        let cid = (!check_only).then(|| cl.claim_id.clone());
                        let id = format!("aztec-claim-{}", cl.claim_id);
                        let lbl = pick(check_only, "Check status", "Claim on L2");
                        let cb = pri(&id, lbl, busy || !can_net || !acct_open, C::Claim(cid));
                        let ttl = format!("Pending Bridge Claim · {}", cl.symbol);
                        let sub = format!("{} atomic · Status: {}", cl.amount_atomic, cl.status);
                        r.push(Row::sub(ttl, sub, cb, cx));
                    }
                    for aw in &s.authwits {
                        let id = format!("aztec-aw-rev-{}", aw.id);
                        let rb = act(
                            &id,
                            "Revoke",
                            busy || !acct_open,
                            C::RevokeAw(aw.id.clone()),
                        );
                        let ttl = format!("AuthWit · {}", aw.action_label);
                        let sub = format!("Caller {} · {}", mid(&aw.caller_address, 22), aw.status);
                        r.push(Row::sub(ttl, sub, rb, cx));
                    }
                }
                ("aztec-bridge-group", r)
            }
            AztecWorkspaceTab::RevolutZkTls => {
                let zk_t = "Cryptographic zkTLS Verification Active (Zero Mock Bypasses)";
                let zk_b = "Accepts verified AWS Nitro COSE_Sign1 ES384 (pinned to AWS Nitro \
                            Root CA G1), TLSNotary/Primus notary attestations, or Revolut DKIM \
                            signatures. Settlement binds OS owner presence + ApprovalBindingV3 \
                            directly to PXE.";
                let mut r = vec![
                    PostureBanner::new(NoticeTone::InfoBlue, zk_t)
                        .body(zk_b)
                        .render(cx)
                        .into_any_element(),
                ];
                if let (Some(ins), Some((curr_bar, sc_bar))) = (a.inputs.as_ref(), rev_bars) {
                    r.push(Row::field_strip([
                        curr_bar.into_any_element(),
                        sc_bar.into_any_element(),
                        inp("aztec-rev-amt", 110., &ins[A_REV_AMT]),
                        inp("aztec-rev-tag", 150., &ins[A_REV_TAG]),
                        inp("aztec-rev-memo", 140., &ins[A_REV_MEMO]),
                    ]));
                    let cb = pri(
                        "aztec-rev-create",
                        "Create Handoff QR",
                        busy || !tor_ok,
                        C::CreateRevolut,
                    );
                    let bar = ActionBar::new("aztec-rev-actions")
                        .padded(true)
                        .primary(cb)
                        .render(cx);
                    r.push(bar.into_any_element());
                } else {
                    let s = "Open inputs to generate a banking-PII-scrubbed handoff QR for Regents Mobile.";
                    let ttl = "Create Revolut → zkTLS Handoff";
                    r.push(open_row(
                        ttl,
                        s,
                        "aztec-init-rev",
                        "Open Revolut Handoff Form",
                    ));
                }
                if let Some((ref sid, ref url, ref qr)) = a.active_handoff_qr {
                    let m = "Copied Revolut → zkTLS handoff link.";
                    let cb = copy("aztec-rev-copy-qr", "Copy Handoff Link", url.clone(), m);
                    let ttl = format!("Active Handoff QR · {}", mid(sid, 16));
                    let note =
                        Some("Scan with Regents Mobile (PII stripped from QR payload)".into());
                    let card = ("aztec-rev-qr-card", qr.clone(), 168.0);
                    let row = qr_detail_row(card, ttl, note, Some(url.as_str()), cb, cx);
                    r.push(row.into_any_element());
                }
                let now_ts = Utc::now().timestamp();
                if let Some(s) = snap {
                    for h in &s.handoffs {
                        let eff = h.effective_status(now_ts);
                        let on_net = h.network == a.network.wire_name();
                        let pending = eff == ZkSt::ProvingAztecNote;
                        let badge = if !on_net {
                            format!("Switch to {} to continue.", h.network)
                        } else if !acct_open && !eff.is_terminal() {
                            "Open your Aztec account to continue.".into()
                        } else if pending && h.can_claim() {
                            "Deposit prepared. Claim it on Aztec to finish.".into()
                        } else if pending {
                            "Claim unconfirmed. Check the original deposit before taking further action.".into()
                        } else if h.local_proof_verified {
                            let ta = h
                                .verified_trust_anchor
                                .as_deref()
                                .unwrap_or(h.zk_tls_scheme.display_label());
                            format!("Cryptographically Verified · {ta}")
                        } else {
                            format!("{} · Awaiting verified proof", eff.display_label())
                        };
                        let dis = busy || !on_net || !can_net || !acct_open;
                        let cid = h.claim_id.clone().filter(|_| h.can_claim());
                        let can_ok = h.local_proof_verified && eff == ZkSt::AwaitingDesktopApproval;
                        let pill = StatusPill::label(eff.display_label(), NoticeTone::InfoBlue, cx);
                        let right = UiSurface::bar()
                            .child(pill)
                            .when(pending, |b| {
                                let id = format!("aztec-h-claim-{}", h.session_id);
                                let l = pick(cid.is_some(), "Claim on L2", "Check status");
                                b.child(pri(&id, l, dis, C::Claim(cid)))
                            })
                            .when(can_ok, |b| {
                                let id = format!("aztec-h-approve-{}", h.session_id);
                                let c = C::Approve(h.session_id.clone());
                                b.child(pri(&id, "Approve & Prepare", dis, c))
                            })
                            .when(!pending && !eff.is_terminal(), |b| {
                                let id = format!("aztec-h-decline-{}", h.session_id);
                                let c = C::Decline(h.session_id.clone());
                                b.child(act(&id, "Decline", busy || locked, c))
                            });
                        let ttl =
                            format!("{} · {}", h.expected_amount_display, mid(&h.session_id, 14));
                        r.push(Row::sub(ttl, badge, right, cx));
                    }
                }
                ("aztec-revolut-group", r)
            }
        };

        let title = pick(
            AZTEC_MAINNET_AUDITED,
            "Aztec Audited Build",
            "Aztec Preview Lock (Testnet Alpha / Local Sandbox)",
        );
        let body = "Aztec UltraHonk uses BN254 — keep preview balances modest. Mainnet L2 \
                    signing stays locked off until audited; public L1 Olla is excluded from \
                    Private Funds.";
        let page = FormPageBuilder::new("aztec-panel")
            .gap(12.)
            .banner(NoticeTone::SecurityOrange, title, Some(body.into()), cx)
            .bare_section("aztec-runtime-group", cx)
            .rows(top)
            .standalone(tab_bar, cx)
            .bare_section(sec_id, cx)
            .rows(rows)
            .finish(cx);
        div().w_full().min_w_0().child(page)
    }
}
