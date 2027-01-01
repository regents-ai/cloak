//! Visa CLI 5.1.2 GPUI extensions: campaign posting/management, experimental in-memory
//! card checkout forms, and persistent waiting approval handoff helpers.

use super::pick;
use super::visa::{Cx, LinkSource, RunArgs, VisaPanelView};
use cloak_core::visa::{
    self, ActionSpec, CampaignDraft, CampaignManageKind, CampaignManageSpec, CampaignVisibility,
    CardOutcomeSpec, CardPaySpec, CardPayState, CheckoutField, Command, Command::*, EphemeralCard,
    Outcome, WorkerAccess,
};
use cloak_pack_work_markets::visa::{
    VisaAction::*, VisaConfirm, VisaOutcome, VisaPage, VisaSnapshot, format_ousd, format_usd,
    parse_ousd_micros,
};
use cloak_pack_work_markets::visa_view::{VisaActiveHandoffView, VisaCmd};
use cloak_ui_kit::{Btn, Format, InputCap, UiSurface as Ui};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, IntoElement, ParentElement as _, Window, px,
};
use std::time::Instant;
use uuid::Uuid;

pub(super) struct ExtendedInputs {
    pub camp_desc: Entity<TextareaState>,
    pub camp_fields: [Entity<InputState>; 4],
    pub card_fields: [Entity<InputState>; 3],
}

#[derive(Default)]
pub(super) struct CampaignFormOpts {
    pub visibility: CampaignVisibility,
    pub worker_access: WorkerAccess,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PageCheckState {
    #[default]
    Unchecked,
    Confirmed,
}

#[derive(Default)]
pub(super) struct CardFormOpts {
    pub needs_billing_address: bool,
    pub needs_phone: bool,
    pub page_checked: PageCheckState,
}

pub(super) struct ActiveHandoff {
    pub url: String,
    pub summary: String,
    pub checklist: Vec<String>,
    pub agent: Option<String>,
    pub operation: Option<Uuid>,
    pub retry_after_seconds: Option<u64>,
    pub epoch: u64,
    pub issued: Instant,
}

#[derive(Default)]
pub(super) struct ExtendedVisaState {
    pub camp_opts: CampaignFormOpts,
    pub card_opts: CardFormOpts,
    pub active_handoff: Option<ActiveHandoff>,
    pub ephemeral_card: Option<EphemeralCard>,
}

impl ExtendedVisaState {
    pub(super) fn clear_sensitive(&mut self) {
        self.ephemeral_card = None;
        self.active_handoff = None;
    }

    pub(super) fn handoff_view(&self) -> Option<VisaActiveHandoffView<'_>> {
        self.active_handoff.as_ref().map(|h| VisaActiveHandoffView {
            summary: &h.summary,
            checklist: &h.checklist,
            operation: h.operation,
            retry_after_seconds: h.retry_after_seconds,
        })
    }
}

pub(super) fn mount_extended_inputs(w: &mut Window, cx: &mut Cx) -> ExtendedInputs {
    let camp_desc = InputCap::capped_textarea(w, cx, "Describe the campaign work…", 4, 10_000);
    let camp_fields = [
        ("Price per entry in OUSD (e.g. 0.50)", 24),
        ("Entries (e.g. 10)", 12),
        ("Hours (e.g. 72)", 8),
        ("Optional comma-separated tags", 200),
    ]
    .map(|(ph, cap)| cx.new(|cx| InputCap::capped_input(w, cx, ph, cap)));
    let card_fields = [
        ("https://shop.example/checkout", 2048),
        ("Shop name as shown on checkout", 128),
        ("Max USD total (e.g. 12.50)", 24),
    ]
    .map(|(ph, cap)| cx.new(|cx| InputCap::capped_input(w, cx, ph, cap)));
    camp_fields[2].update(cx, |inp, cx| inp.set_value("72", w, cx));
    for inp in camp_fields.iter().chain(card_fields.iter()) {
        cx.subscribe(inp, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
    }
    cx.subscribe(&camp_desc, |_, _, e: &InputEvent, cx| {
        if matches!(e, InputEvent::Change) {
            cx.notify();
        }
    })
    .detach();
    ExtendedInputs {
        camp_desc,
        camp_fields,
        card_fields,
    }
}

pub(super) fn listing_note(mode: Option<&str>, places_left: Option<u64>, free: bool) -> String {
    match (mode, places_left, free) {
        (Some("campaign"), Some(n), true) => format!("Campaign · {n} left · Free (0 OUSD)"),
        (Some("campaign"), None, true) => "Campaign · Free (0 OUSD)".into(),
        (_, _, true) => "Free to submit (0 OUSD)".into(),
        _ => "View only".into(),
    }
}

pub(super) fn valid_external_url(s: &VisaSnapshot, url: &str) -> bool {
    let steps = s.account.as_ref().is_some_and(|a| {
        a.owner_steps
            .iter()
            .any(|st| st.url.as_deref() == Some(url))
    });
    let tasks = s
        .workspace
        .results
        .iter()
        .any(|l| l.task_url.as_deref() == Some(url));
    let camps = s
        .campaigns
        .iter()
        .any(|c| c.record.task_url.as_deref() == Some(url));
    url.starts_with("https://") && (steps || tasks || camps)
}

pub(super) fn op_waiting(s: &VisaSnapshot, id: Uuid) -> bool {
    s.submissions
        .iter()
        .any(|o| o.id == id && o.matches_account && o.outcome == VisaOutcome::Waiting)
        || s.campaigns
            .iter()
            .any(|c| c.record.id == id && c.matches_account && c.record.outcome == Outcome::Waiting)
        || s.card_payments.iter().any(|p| {
            p.record.id == id
                && p.matches_account
                && p.record.state == CardPayState::AwaitingApproval
        })
}

impl VisaPanelView {
    pub(super) fn dispatch_extended_cmd(&mut self, cmd: VisaCmd, cx: &mut Cx) -> bool {
        let (c, args) = match cmd {
            VisaCmd::CheckCampaignOp(id) => (
                CheckCampaign,
                RunArgs {
                    operation: Some(id),
                    ..Default::default()
                },
            ),
            VisaCmd::InspectCampaign(task_id) => (
                CampaignStatus,
                RunArgs {
                    extra: Some(ActionSpec::CampaignStatus { task_id }),
                    ..Default::default()
                },
            ),
            VisaCmd::CheckCardOp(id) => (
                CheckCardPay,
                RunArgs {
                    operation: Some(id),
                    ..Default::default()
                },
            ),
            VisaCmd::CancelCardOp(id) => (
                CancelPayment,
                RunArgs {
                    operation: Some(id),
                    ..Default::default()
                },
            ),
            _ => return false,
        };
        self.run_args(c, args, cx);
        true
    }

    pub(super) fn parse_campaign_form(&self, cx: &App) -> Result<(CampaignDraft, u64), String> {
        let inp = &self
            .ui
            .inputs
            .as_ref()
            .ok_or("Campaign form unavailable.")?
            .ext;
        let description = inp.camp_desc.read(cx).value().trim().to_owned();
        if description.is_empty() || description.chars().count() > 10_000 {
            return Err("Enter a campaign brief up to 10,000 characters.".into());
        }
        let price = parse_ousd_micros(&inp.camp_fields[0].read(cx).value())
            .filter(|&m| m >= 1_000)
            .ok_or("Enter an entry price of at least 0.001 OUSD.")?;
        let entries = inp.camp_fields[1]
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=1_000_000).contains(n))
            .ok_or("Enter between 1 and 1,000,000 entries.")?;
        let duration_hours = inp.camp_fields[2]
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|h| (1..=365 * 24).contains(h))
            .ok_or("Enter a duration between 1 and 8760 hours.")?;
        let total = price
            .checked_mul(entries)
            .ok_or("Total campaign budget is out of range.")?;
        let tags = inp.camp_fields[3]
            .read(cx)
            .value()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .take(32)
            .collect();
        Ok((
            CampaignDraft {
                description,
                entry_price_micros: price,
                entries,
                duration_hours,
                visibility: self.ui.ext.camp_opts.visibility,
                worker_access: self.ui.ext.camp_opts.worker_access,
                tags,
            },
            total,
        ))
    }

    pub(super) fn parse_card_form(&self, cx: &App) -> Result<CardPaySpec, String> {
        let inp = &self
            .ui
            .inputs
            .as_ref()
            .ok_or("Card checkout form unavailable.")?
            .ext;
        let target = inp.card_fields[0].read(cx).value().trim().to_owned();
        if !target.starts_with("https://") || target.len() > 2048 {
            return Err("Enter a valid public HTTPS checkout page URL.".into());
        }
        let merchant_name = inp.card_fields[1].read(cx).value().trim().to_owned();
        if merchant_name.is_empty() || merchant_name.chars().count() > 128 {
            return Err("Enter the shop name as shown on the checkout page.".into());
        }
        let max_micro_usd = parse_ousd_micros(&inp.card_fields[2].read(cx).value())
            .filter(|&m| m > 0)
            .ok_or("Enter a positive maximum USD total (e.g. 12.50).")?;
        let mut checkout_fields = Vec::new();
        if self.ui.ext.card_opts.needs_billing_address {
            checkout_fields.push(CheckoutField::BillingAddress);
        }
        if self.ui.ext.card_opts.needs_phone {
            checkout_fields.push(CheckoutField::Phone);
        }
        let confirmed = self.ui.ext.card_opts.page_checked == PageCheckState::Confirmed;
        if checkout_fields.is_empty() && !confirmed {
            return Err(
                "Confirm you checked the checkout page and need neither address nor phone.".into(),
            );
        }
        Ok(CardPaySpec {
            target,
            merchant_name,
            max_micro_usd,
            checkout_fields,
            confirmed_page_checked: confirmed,
        })
    }

    pub(super) fn confirm_summary(&self, cx: &App) -> Option<String> {
        match self.ui.confirm.as_ref()? {
            VisaConfirm::PostCampaign => {
                let (d, total) = self.parse_campaign_form(cx).ok()?;
                let vis = pick(
                    d.visibility == CampaignVisibility::Public,
                    "Public",
                    "Unlisted",
                );
                let who = pick(
                    d.worker_access == WorkerAccess::VerifiedOnly,
                    "Verified agents",
                    "Any worker",
                );
                Some(format!(
                    "Total OUSD escrow: {} ({} × {} entries · {}h · {vis} · {who})\nBrief: {}",
                    format_ousd(Some(total)),
                    format_ousd(Some(d.entry_price_micros)),
                    d.entries,
                    d.duration_hours,
                    Format::end_truncate(&d.description, 160),
                ))
            }
            VisaConfirm::CardPay => {
                let s = self.parse_card_form(cx).ok()?;
                Some(format!(
                    "Shop: {}\nCheckout URL: {}\nMax USD cap: {}\nExperimental: one-time card stays in memory only.",
                    s.merchant_name,
                    Format::end_truncate(&s.target, 120),
                    format_usd(s.max_micro_usd),
                ))
            }
            _ => None,
        }
    }

    pub(super) fn validate_arm(&self, c: &VisaConfirm, cx: &App) -> Result<(), String> {
        match c {
            VisaConfirm::PostCampaign => self.parse_campaign_form(cx).map(|_| ()),
            VisaConfirm::CardPay => self.parse_card_form(cx).map(|_| ()),
            _ => Ok(()),
        }
    }

    pub(super) fn confirm_extended(&mut self, c: VisaConfirm, cx: &mut Cx) {
        let manage = |v: &mut Self, task_id, action, workers, os_prompt, cx: &mut Cx| {
            v.run_args(
                ManageCampaign,
                RunArgs {
                    os_prompt: Some(os_prompt),
                    extra: Some(ActionSpec::ManageCampaign(CampaignManageSpec {
                        task_id,
                        action,
                        workers,
                    })),
                    ..Default::default()
                },
                cx,
            );
        };
        match c {
            VisaConfirm::SettleTask { op, title } => self.run_args(
                Settle,
                RunArgs {
                    operation: Some(op),
                    os_prompt: Some(format!("Settle overdue Visa task '{title}' (0 OUSD fee).")),
                    ..Default::default()
                },
                cx,
            ),
            VisaConfirm::PostCampaign => match self.parse_campaign_form(cx) {
                Ok((d, total)) => self.run_args(
                    PostCampaign,
                    RunArgs {
                        os_prompt: Some(format!(
                            "Post Taskmarket campaign with real OUSD budget of {}.",
                            format_ousd(Some(total))
                        )),
                        extra: Some(ActionSpec::PostCampaign(d)),
                        ..Default::default()
                    },
                    cx,
                ),
                Err(err) => self.ui.error = Some(err),
            },
            VisaConfirm::SettleEntry { task_id, worker } => {
                let p = format!(
                    "Pay campaign entry for {} on {task_id}. Payment is final.",
                    Format::middle_truncate(&worker, 18)
                );
                manage(
                    self,
                    task_id,
                    CampaignManageKind::SettleEntries,
                    vec![worker],
                    p,
                    cx,
                );
            }
            VisaConfirm::RejectEntry { task_id, worker } => {
                let p = format!(
                    "Reject campaign entry for {} on {task_id}.",
                    Format::middle_truncate(&worker, 18)
                );
                manage(
                    self,
                    task_id,
                    CampaignManageKind::RejectEntries,
                    vec![worker],
                    p,
                    cx,
                );
            }
            VisaConfirm::CloseCampaign { task_id } => {
                let p = format!("End campaign {task_id} and refund unspent OUSD.");
                manage(
                    self,
                    task_id,
                    CampaignManageKind::CloseCampaign,
                    Vec::new(),
                    p,
                    cx,
                );
            }
            VisaConfirm::CardPay => match self.parse_card_form(cx) {
                Ok(s) => self.run_args(
                    CardPay,
                    RunArgs {
                        os_prompt: Some(format!(
                            "Request experimental one-time Visa card for {} up to {}.",
                            s.merchant_name,
                            format_usd(s.max_micro_usd)
                        )),
                        extra: Some(ActionSpec::CardPay(s)),
                        ..Default::default()
                    },
                    cx,
                ),
                Err(err) => self.ui.error = Some(err),
            },
            VisaConfirm::ReportCardOutcome {
                op,
                outcome,
                confirmed_not_pressed,
            } => self.run_args(
                CardCheckoutResult,
                RunArgs {
                    operation: Some(op),
                    extra: Some(ActionSpec::CardOutcome(CardOutcomeSpec {
                        operation: op,
                        outcome,
                        confirmed_not_pressed,
                    })),
                    ..Default::default()
                },
                cx,
            ),
            VisaConfirm::Disconnect | VisaConfirm::ClearFiles | VisaConfirm::Submit => {}
        }
    }

    pub(super) fn finish_extended_snapshot(
        &mut self,
        cmd: Command,
        op: Option<Uuid>,
        epoch: u64,
        s: &mut VisaSnapshot,
    ) {
        let ui = &mut self.ui;
        if let Some(url) = s.link.take() {
            let eff_op = match cmd {
                Submit => ui.selected.as_ref().and_then(|d| s.waiting(d)),
                PostCampaign => s
                    .campaigns
                    .first()
                    .filter(|c| c.record.outcome == Outcome::Waiting)
                    .map(|c| c.record.id),
                CardPay => s
                    .card_payments
                    .first()
                    .filter(|p| p.record.state == CardPayState::AwaitingApproval)
                    .map(|p| p.record.id),
                _ => op,
            };
            if (cmd == Connect || eff_op.is_some() || matches!(cmd, Settle | ManageCampaign))
                && visa::valid_handoff_url(&url, s.account.is_some())
            {
                let summary = s
                    .message
                    .clone()
                    .unwrap_or_else(|| "Approve in Visa, then check status here.".into());
                let (now, agent) = (Instant::now(), s.account.as_ref().map(|a| a.agent.clone()));
                ui.ext.active_handoff = Some(ActiveHandoff {
                    url: url.clone(),
                    summary,
                    checklist: s.checklist.clone(),
                    agent: agent.clone(),
                    operation: eff_op,
                    retry_after_seconds: s.retry_after_seconds,
                    epoch,
                    issued: now,
                });
                ui.pending_url = Some((
                    url,
                    LinkSource::Handoff {
                        agent,
                        operation: eff_op,
                        epoch,
                        issued: now,
                    },
                ));
            } else {
                ui.error = Some("Visa returned an unrecognized link. Reload to continue.".into());
            }
        } else if matches!(
            cmd,
            Connect
                | Refresh
                | Submit
                | Check
                | Settle
                | PostCampaign
                | CheckCampaign
                | ManageCampaign
                | CardPay
                | CheckCardPay
                | CardCheckoutResult
                | CancelPayment
        ) {
            ui.ext.active_handoff = None;
        }
        if let Some(card) = s.ephemeral_card.take() {
            (ui.ext.ephemeral_card, ui.page) = (Some(card), VisaPage::CardPay);
        } else if matches!(
            cmd,
            CardCheckoutResult | CancelPayment | Disable | Disconnect
        ) {
            ui.ext.ephemeral_card = None;
        }
        if matches!(
            cmd,
            PostCampaign | CheckCampaign | CampaignStatus | ManageCampaign
        ) {
            ui.page = VisaPage::Campaigns;
        } else if matches!(
            cmd,
            CardPay | CheckCardPay | CardCheckoutResult | CancelPayment
        ) {
            ui.page = VisaPage::CardPay;
        } else if matches!(cmd, Submit | Check | Settle) {
            ui.page = VisaPage::Activity;
        }
        if matches!(cmd, Disable | Disconnect) {
            ui.ext.clear_sensitive();
        }
        if s.campaign_detail.is_none() && !matches!(cmd, Disable | Disconnect | CampaignStatus) {
            s.campaign_detail = ui
                .snapshot
                .as_mut()
                .and_then(|old| old.campaign_detail.take());
        }
    }

    pub(super) fn build_campaign_form_slot(&self, i: &ExtendedInputs, cx: &Cx) -> AnyElement {
        let dis = self.busy.is_some() || !self.allowed(PostCampaign);
        let parsed = self.parse_campaign_form(cx);
        let preview = match &parsed {
            Ok((d, total)) => format!(
                "Escrow budget: {} ({} × {} entries · {}h)",
                format_ousd(Some(*total)),
                format_ousd(Some(d.entry_price_micros)),
                d.entries,
                d.duration_hours
            ),
            Err(msg) => msg.clone(),
        };
        let is_pub = self.ui.ext.camp_opts.visibility == CampaignVisibility::Public;
        let is_ver = self.ui.ext.camp_opts.worker_access == WorkerAccess::VerifiedOnly;
        let pub_btn = Btn::toggle(
            "visa-camp-vis",
            pick(is_pub, "Visibility: Public", "Visibility: Unlisted"),
            is_pub,
            cx.listener(|v, _, _, cx| {
                v.ui.ext.camp_opts.visibility = pick(
                    v.ui.ext.camp_opts.visibility == CampaignVisibility::Public,
                    CampaignVisibility::Unlisted,
                    CampaignVisibility::Public,
                );
                cx.notify();
            }),
        );
        let who_btn = Btn::toggle(
            "visa-camp-who",
            pick(is_ver, "Workers: Verified only", "Workers: Any worker"),
            is_ver,
            cx.listener(|v, _, _, cx| {
                v.ui.ext.camp_opts.worker_access = pick(
                    v.ui.ext.camp_opts.worker_access == WorkerAccess::VerifiedOnly,
                    WorkerAccess::AnyWorker,
                    WorkerAccess::VerifiedOnly,
                );
                cx.notify();
            }),
        );
        let post_btn = Btn::primary(
            "visa-camp-post-btn",
            "Review & post campaign",
            dis || parsed.is_err(),
            cx.listener(|v, _, w, cx| v.handle(Arm(VisaConfirm::PostCampaign), w, cx)),
        );
        Ui::col()
            .child(Textarea::new(&i.camp_desc).h(px(96.)).disabled(dis))
            .child(
                Ui::bar()
                    .child(Ui::flex_input(
                        "visa-camp-price",
                        150.,
                        &i.camp_fields[0],
                        dis,
                    ))
                    .child(Ui::flex_input(
                        "visa-camp-entries",
                        120.,
                        &i.camp_fields[1],
                        dis,
                    ))
                    .child(Ui::flex_input(
                        "visa-camp-hours",
                        110.,
                        &i.camp_fields[2],
                        dis,
                    )),
            )
            .child(Ui::flex_input(
                "visa-camp-tags",
                180.,
                &i.camp_fields[3],
                dis,
            ))
            .child(Ui::bar().child(pub_btn).child(who_btn).child(post_btn))
            .child(Ui::quiet(preview, cx))
            .into_any_element()
    }

    pub(super) fn build_card_form_slot(&self, i: &ExtendedInputs, cx: &Cx) -> AnyElement {
        let dis = self.busy.is_some() || !self.allowed(CardPay);
        let parsed = self.parse_card_form(cx);
        let (addr, phone) = (
            self.ui.ext.card_opts.needs_billing_address,
            self.ui.ext.card_opts.needs_phone,
        );
        let addr_btn = Btn::toggle(
            "visa-card-need-addr",
            "Needs billing address",
            addr,
            cx.listener(|v, _, _, cx| {
                v.ui.ext.card_opts.needs_billing_address =
                    !v.ui.ext.card_opts.needs_billing_address;
                cx.notify();
            }),
        );
        let phone_btn = Btn::toggle(
            "visa-card-need-phone",
            "Needs phone",
            phone,
            cx.listener(|v, _, _, cx| {
                v.ui.ext.card_opts.needs_phone = !v.ui.ext.card_opts.needs_phone;
                cx.notify();
            }),
        );
        let mut bar = Ui::bar().child(addr_btn).child(phone_btn);
        if !addr && !phone {
            let chk = self.ui.ext.card_opts.page_checked == PageCheckState::Confirmed;
            bar = bar.child(Btn::toggle(
                "visa-card-checked-page",
                "Checked page (no address/phone)",
                chk,
                cx.listener(|v, _, _, cx| {
                    v.ui.ext.card_opts.page_checked = pick(
                        v.ui.ext.card_opts.page_checked == PageCheckState::Confirmed,
                        PageCheckState::Unchecked,
                        PageCheckState::Confirmed,
                    );
                    cx.notify();
                }),
            ));
        }
        bar = bar.child(Btn::primary(
            "visa-card-request-btn",
            "Review & request card",
            dis || parsed.is_err(),
            cx.listener(|v, _, w, cx| v.handle(Arm(VisaConfirm::CardPay), w, cx)),
        ));
        let hint = match &parsed {
            Ok(s) => format!(
                "Will ask Touch ID + Visa approval for {} up to {}.",
                s.merchant_name,
                format_usd(s.max_micro_usd)
            ),
            Err(msg) => msg.clone(),
        };
        Ui::col()
            .child(Ui::flex_input(
                "visa-card-url",
                240.,
                &i.card_fields[0],
                dis,
            ))
            .child(
                Ui::bar()
                    .child(Ui::flex_input(
                        "visa-card-shop",
                        180.,
                        &i.card_fields[1],
                        dis,
                    ))
                    .child(Ui::flex_input(
                        "visa-card-max",
                        140.,
                        &i.card_fields[2],
                        dis,
                    )),
            )
            .child(bar)
            .child(Ui::quiet(hint, cx))
            .into_any_element()
    }
}
