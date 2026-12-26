//! Local account manager. The service is the only source of addresses, bindings and grants.
//! Public snapshots are per window. Wallet material never enters the snapshots or notices.
mod accounts;
mod activity;
mod editor;
mod permissions;

use super::*;
use crate::spheres::shared_integration::AsyncSlot;
use crate::state::CloakSphere;
use cloak_core::shared_wallet::Account;
use cloak_core::wallet_access::Access;
use cloak_desktop_service::domains::shared_wallet::{Action as Mutation, Snapshot};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute as Rail};
use cloak_ui_kit::{InputCap, SearchInput};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputEvent;
use std::sync::Arc;
use uuid::Uuid;

use editor::{Editor, Form};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Accounts,
    Apps,
    Activity,
    Agents,
    Grants,
    Proposals,
    Recovery,
}

impl Page {
    const fn id(self) -> &'static str {
        match self {
            Self::Accounts => "accounts",
            Self::Apps => "apps",
            Self::Activity => "activity",
            Self::Agents => "agents",
            Self::Grants => "grants",
            Self::Proposals => "proposals",
            Self::Recovery => "recovery",
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::spheres::cloud) struct WalletCenter {
    snapshot: Option<Arc<Snapshot>>,
    selected: Option<Uuid>,
    page: Page,
    operation: AsyncSlot,
    editor: Option<Editor>,
    pending_password: Option<Arc<std::sync::Mutex<Option<SecretBuf>>>>,
    status: Option<Result<String, String>>,
    offset: usize,
    search_query: String,
    search_reset_gen: u64,
}

fn active_account(accounts: &[Account], selected: Option<Uuid>) -> Option<&Account> {
    accounts
        .iter()
        .find(|a| !a.archived && Some(a.id) == selected)
        .or_else(|| accounts.iter().find(|a| a.default && !a.archived))
        .or_else(|| accounts.iter().find(|a| !a.archived))
}

impl WalletCenter {
    pub(in crate::spheres::cloud) fn active(&self) -> bool {
        self.snapshot.is_some()
            || self.editor.is_some()
            || self.operation.busy
            || self.status.is_some()
            || !self.search_query.is_empty()
    }

    pub(in crate::spheres::cloud) fn reset(&mut self) {
        self.operation.cancel();
        if let Some(slot) = self.pending_password.take()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
        self.editor = None;
        self.snapshot = None;
        self.selected = None;
        self.status = None;
        self.clear_search();
        self.page = Page::Accounts;
    }

    fn clear_search(&mut self) {
        self.search_query.clear();
        self.offset = 0;
        self.search_reset_gen = self.search_reset_gen.saturating_add(1);
    }

    pub(super) fn refresh_recovery(&mut self) {
        self.reset();
        self.page = Page::Recovery;
    }

    fn select(&mut self, id: Option<Uuid>, page: Page) {
        if self.page != page {
            self.clear_search();
        }
        self.selected = id;
        self.page = page;
        self.offset = 0;
    }
}

// A stale button or an answer from a pre-lock picker must never authorize a newly selected account.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    generation: u64,
    epoch: u64,
    revision: u64,
    sequence: u64,
    selected: Option<Uuid>,
    page: Page,
}

struct Panel<'a> {
    snapshot: &'a Snapshot,
    scope: Scope,
    disabled: bool,
    roots: accounts::RootIndex<'a>,
}

// Withdrawing access must stay available even if the session terms are unchecked.
fn requires_terms(action: &Mutation) -> bool {
    !matches!(
        action,
        Mutation::Revoke { .. } | Mutation::Disconnect { .. } | Mutation::Dismiss { .. }
    )
}

fn confirmation(action: &Mutation) -> &'static str {
    match action {
        Mutation::Create { .. } => {
            "New wallet created. Keep the verified .cloakseed backup and password separate."
        }
        Mutation::Backup { .. } => "Verified .cloakseed backup saved.",
        Mutation::Restore { .. } => {
            "Wallet restored with fresh local IDs. Verify each address and reconnect apps as needed."
        }
        Mutation::Import { .. } => {
            "Wallet imported at address #1. Verify the address before funding it."
        }
        Mutation::NewAddress { .. } => {
            "Address added to this wallet root. Save a new .cloakseed backup to include it."
        }
        Mutation::Archive { .. } => {
            "Account archived. Connections and agent permissions were revoked; funds stay on-chain."
        }
        Mutation::Unarchive { .. } => {
            "Account restored to visibility. Reconnect apps and grants manually if needed."
        }
        Mutation::Default { .. } => {
            "Default updated for future connections. Existing connections and spending rules are unchanged."
        }
        Mutation::AntseedPayer { .. } => "Antseed payer saved. No funds moved.",
        Mutation::Connect { .. } => "Connection updated. No funds moved.",
        Mutation::Disconnect { .. } => {
            "Wallet disconnected from this app. Existing funds, approvals, and agent grants stay separate."
        }
        Mutation::Grant { .. } => {
            "Access granted for 24 hours. Revoke at any time under Agents → Permissions."
        }
        Mutation::Revoke { .. } => "Access revoked.",
        Mutation::Dismiss { .. } => "Unsigned proposal dismissed. No funds moved.",
    }
}

impl Panel<'_> {
    fn change(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        detail: String,
        make: impl Fn() -> Mutation + 'static,
        cx: &Context<WorkspaceWindow>,
    ) -> Button {
        let scope = self.scope;
        Btn::v_win(
            id,
            label,
            Btn::Secondary,
            self.disabled && requires_terms(&make()),
            move |view: &mut WorkspaceWindow, window, cx| {
                if view.wallet_scope(cx) != Some(scope) {
                    return;
                }
                let prompt = window.prompt(
                    PromptLevel::Warning,
                    label,
                    Some(&detail),
                    &["Cancel", label],
                    cx,
                );
                let action = make();
                cx.spawn(async move |weak, cx| {
                    if matches!(prompt.await, Ok(1)) {
                        let _ = weak.update(cx, |view, cx| {
                            view.run_wallet_update(scope, Some(action), cx)
                        });
                    }
                })
                .detach();
            },
            cx,
        )
    }
}

impl WorkspaceWindow {
    // A new address must never be displayed with a previous payer’s balance or quote.
    pub(in crate::spheres::cloud) fn invalidate_wallet_routes(&mut self, cx: &mut Context<Self>) {
        self.openrouter_credits_ui.invalidate_network_state();
        self.boundless_ui.clear_sensitive();
        let windows = &mut cx.default_global::<CloudSphereGlobal>().0.windows;
        for ui in windows.values_mut() {
            ui.refresh_generation = ui.refresh_generation.saturating_add(1);
            ui.invalidate_bridge_quote();
            ui.provider_health.clear();
            ui.venice_live = None;
            ui.vault_snapshot = Default::default();
        }
    }

    pub(super) fn open_wallet_connections(&mut self, cx: &mut Context<Self>) {
        self.select_cloud_tab(CloudTab::Wallets, cx);
        self.update_cloud_ui(cx, |ui| ui.wallet_center.page = Page::Apps);
    }

    pub(super) fn open_wallet_recovery(&mut self, cx: &mut Context<Self>) {
        self.select_cloud_tab(CloudTab::Wallets, cx);
        self.update_cloud_ui(cx, |ui| ui.wallet_center.page = Page::Recovery);
    }

    fn open_cloakvault_recovery(&self, cx: &mut Context<Self>) {
        self.update_cloud_ui(cx, |ui| {
            ui.wallet_center.editor = None;
            ui.wallet_center.status = None;
            ui.wallet_center
                .select(ui.wallet_center.selected, Page::Recovery);
            ui.vault_panel_open = true;
        });
    }

    fn set_wallet_search(&self, page: Page, reset_gen: u64, query: String, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.active_sphere != CloakSphere::Cloud {
            return;
        }
        let should_update = self.cloud_state(cx).is_some_and(|ui| {
            ui.active_tab == CloudTab::Wallets
                && ui.wallet_center.page == page
                && ui.wallet_center.snapshot.is_some()
                && ui.wallet_center.search_reset_gen == reset_gen
                && ui.wallet_center.search_query != query
        });
        if !should_update {
            return;
        }
        self.update_cloud_ui(cx, |ui| {
            ui.wallet_center.search_query = query;
            ui.wallet_center.offset = 0;
        });
    }

    fn clear_wallet_search(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.active_sphere != CloakSphere::Cloud {
            return;
        }
        self.update_cloud_ui(cx, |ui| {
            if ui.active_tab == CloudTab::Wallets {
                ui.wallet_center.clear_search();
            }
        });
    }

    fn wallet_scope(&self, cx: &App) -> Option<Scope> {
        let session = self.cloud_overview_session(cx)?;
        let ui = self.cloud_state(cx)?;
        if self.active_sphere != CloakSphere::Cloud
            || ui.active_tab != CloudTab::Wallets
            || self.service.has_external_readonly_host()
            || self.service.is_fixture_mode()
            || ui.wallet_center.operation.busy
            || ui.vault_op.busy
        {
            return None;
        }
        Some(Scope {
            generation: session.service_generation,
            epoch: session.policy_epoch,
            revision: ui.wallet_center.snapshot.as_ref().map_or(0, |s| s.revision),
            sequence: ui.wallet_center.operation.gen_id,
            selected: ui.wallet_center.selected,
            page: ui.wallet_center.page,
        })
    }

    fn run_wallet_update(&self, scope: Scope, change: Option<Mutation>, cx: &mut Context<Self>) {
        if self.wallet_scope(cx) != Some(scope) {
            return;
        }
        let ui = self.overview_ui_mut(cx);
        let center = &mut ui.wallet_center;
        let saved = change.as_ref().map(confirmation);
        let route_changed = matches!(
            change.as_ref(),
            Some(
                Mutation::Connect { .. }
                    | Mutation::AntseedPayer { .. }
                    | Mutation::Disconnect { .. }
                    | Mutation::Archive { .. }
                    | Mutation::Unarchive { .. }
            )
        );
        if matches!(
            change.as_ref(),
            Some(Mutation::Archive { account_id }) if scope.selected != Some(*account_id)
        ) {
            return;
        }
        if change.as_ref().is_some_and(|action| {
            (!ui.terms_accepted && requires_terms(action)) || center.snapshot.is_none()
        }) {
            return;
        }
        let seq = center.operation.begin();
        center.status = None;
        let service = self.service.clone();
        cx.notify();
        spawn_bg_ui(
            cx,
            move || {
                if !service.snapshot().is_ok_and(|s| {
                    !s.locked
                        && s.service_generation == scope.generation
                        && s.policy_epoch == scope.epoch
                }) {
                    return Err(
                        "Cloak locked or the profile changed. Refresh the wallet list.".into(),
                    );
                }
                match change {
                    Some(action) => service.shared_wallet_apply(scope.revision, action),
                    None => service.shared_wallet_snapshot(),
                }
            },
            move |this, result, cx| {
                if !this
                    .overview_ui_mut(cx)
                    .wallet_center
                    .operation
                    .finish_if(seq)
                {
                    return;
                }
                if this.wallet_scope(cx)
                    != Some(Scope {
                        sequence: seq,
                        ..scope
                    })
                {
                    this.overview_ui_mut(cx).wallet_center.reset();
                    return cx.notify();
                }
                if route_changed {
                    this.invalidate_wallet_routes(cx);
                }
                this.update_cloud_ui(cx, |ui| {
                    let center = &mut ui.wallet_center;
                    match result {
                        Err(msg) => {
                            center.snapshot = None;
                            center.status = Some(Err(redact_diagnostic_text(&msg)));
                        }
                        Ok(snapshot) => {
                            if let Some(msg) = saved {
                                center.status = Some(Ok(msg.into()));
                                if let Some(previous) = center.snapshot.as_ref()
                                    && previous.accounts.len() < snapshot.accounts.len()
                                {
                                    let existing: std::collections::HashSet<_> =
                                        previous.accounts.iter().map(|a| a.id).collect();
                                    if let Some((pos, new)) = snapshot
                                        .accounts
                                        .iter()
                                        .enumerate()
                                        .find(|(_, a)| !existing.contains(&a.id))
                                    {
                                        center.clear_search();
                                        center.select(Some(new.id), Page::Accounts);
                                        center.offset = (pos / PAGE_SIZE) * PAGE_SIZE;
                                    }
                                }
                            }
                            if let Some(id) = center.selected
                                && !snapshot.accounts.iter().any(|a| a.id == id && !a.archived)
                            {
                                center.selected = None;
                            }
                            center.snapshot = Some(Arc::new(snapshot));
                        }
                    }
                });
            },
        );
    }

    pub(in crate::spheres::cloud) fn render_wallet_center(
        &self,
        ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_cloud_session_observer(cx);
        let c = &ui.wallet_center;
        let scope = self.wallet_scope(cx);
        let mut page = UiSurface::col().flex_shrink_0().gap_3();
        let reason = if self.session.read(cx).locked {
            Some("Unlock Cloak to view wallets.")
        } else if self.is_any_break_ui_active(cx) || self.service.is_fixture_mode() {
            Some("Wallets are hidden during previews.")
        } else if self.service.has_external_readonly_host() {
            Some("Open your local Cloak profile to manage wallets.")
        } else {
            None
        };
        if let Some(message) = reason {
            return PostureBanner::note(NoticeTone::Neutral, "Wallets", message, cx)
                .into_any_element();
        }
        let waiting = c.operation.busy || ui.vault_op.busy;
        if let Some(s) = scope
            && c.snapshot.is_none()
            && c.status.is_none()
        {
            self.run_wallet_update(s, None, cx);
        }
        let disabled = scope.is_none() || c.editor.is_some();
        let refresh = Btn::view(
            "wallet-reload",
            if matches!(c.status, Some(Err(_))) {
                "Retry"
            } else {
                "Refresh"
            },
            Btn::Ghost,
            disabled,
            move |this: &mut Self, cx| {
                if let Some(scope) = scope {
                    this.run_wallet_update(scope, None, cx);
                }
            },
            cx,
        );
        page = page.child(
            PageHeader::new("Wallets & Recovery")
                .subtitle(
                    "Owner-only accounts on this device. Each wallet keeps its own keys and backup.",
                )
                .right(refresh)
                .render(cx),
        );
        if let Some(status) = &c.status {
            let (tone, title, msg) = match status {
                Ok(msg) => (NoticeTone::LiveGreen, "Saved", msg),
                Err(msg) => (NoticeTone::ErrorRed, "Wallet update stopped", msg),
            };
            page = page.child(PostureBanner::note(tone, title, msg.clone(), cx));
        }
        if waiting || c.snapshot.is_none() && c.status.is_none() {
            page = page.child(UiSurface::quiet(
                if scope.is_none() && !waiting {
                    "Unlock your local profile to refresh this view."
                } else if c.pending_password.is_some() {
                    "Choose a .cloakseed file in the system dialog or cancel to return."
                } else if c.snapshot.is_none() {
                    "Reading local wallets…"
                } else {
                    "Updating wallets. Check for a verification prompt and keep this window open."
                },
                cx,
            ));
        }
        if let (Some(snapshot), Some(scope)) = (c.snapshot.as_deref(), scope) {
            if let Some(form) = c.editor.as_ref() {
                page = page.child(form.render(snapshot, scope, cx));
            } else {
                let (profile, offline) = {
                    let sess = self.session.read(cx);
                    (sess.security_profile, sess.offline_session_enforced)
                };
                let activity_nav = (
                    cfg!(feature = "pack-p2p-serving")
                        && !self.is_sphere_hidden(CloakSphere::Work, cx),
                    is_cloud_tab_allowed(
                        CloudTab::Provider(CloudProviderKey::OpenRouter),
                        profile,
                        offline,
                    ) && !self.is_sphere_hidden(CloakSphere::Cloud, cx),
                );
                let panel = Panel {
                    snapshot,
                    scope,
                    disabled: !ui.terms_accepted,
                    roots: accounts::RootIndex::new(snapshot),
                };
                if let Some(summary) = panel.attention_summary(cx) {
                    page = page.child(summary);
                }
                let tabs = [
                    (Page::Accounts, "Accounts"),
                    (Page::Apps, "Connected apps"),
                    (Page::Activity, "Activity"),
                    (Page::Agents, "Agents"),
                    (Page::Recovery, "Recovery"),
                ];
                page = page.child(UiSurface::row_wrap().children(tabs.into_iter().map(
                    |(p, label)| {
                        Btn::v_choice(
                            format!("wallet-section-{}", p.id()),
                            label,
                            c.page == p
                                || (p == Page::Agents
                                    && matches!(c.page, Page::Grants | Page::Proposals)),
                            move |this: &mut Self, cx| {
                                this.update_cloud_ui(cx, |ui| {
                                    let c = &mut ui.wallet_center;
                                    c.select(c.selected, p);
                                });
                            },
                            cx,
                        )
                    },
                )));
                let account = active_account(&snapshot.accounts, c.selected);
                if matches!(c.page, Page::Accounts | Page::Agents | Page::Apps) {
                    if !ui.terms_accepted {
                        page = page.child(self.cloud_wallet_terms(false, cx));
                    }
                    if let Some(account) = account {
                        let explicit = c.selected == Some(account.id);
                        page = page.child(panel.address(account, explicit, c.page, cx));
                    } else if c.page != Page::Accounts {
                        page = page.child(UiSurface::quiet(
                            "Create, import, restore, or unarchive an account under Accounts first.",
                            cx,
                        ));
                    }
                }
                page = match c.page {
                    Page::Accounts => page.child(panel.accounts(
                        c.selected,
                        &c.search_query,
                        c.search_reset_gen,
                        c.offset,
                        cx,
                    )),
                    Page::Apps => page.child(panel.connections(account, c.offset, cx)),
                    Page::Activity => page.child(panel.activity(
                        &c.search_query,
                        c.search_reset_gen,
                        c.offset,
                        activity_nav,
                        cx,
                    )),
                    Page::Agents | Page::Grants | Page::Proposals => {
                        page.child(panel.agent_access(c.page, account, c.offset, cx))
                    }
                    Page::Recovery => page
                        .child(self.cloud_wallet_terms(ui.terms_accepted, cx))
                        .child(panel.recovery(c.offset, cx))
                        .child(self.render_terms_and_vault_card(ui, cx)),
                };
            }
        } else if (ui.vault_op.busy && c.page == Page::Recovery)
            || (c.snapshot.is_none() && matches!(c.status, Some(Err(_))))
        {
            page = page
                .child(self.cloud_wallet_terms(ui.terms_accepted, cx))
                .child(self.render_terms_and_vault_card(ui, cx));
        }
        UiSurface::scroll_pane("shared-wallet-center")
            .child(page)
            .into_any_element()
    }
}

const PAGE_SIZE: usize = 10;

struct SearchBoxState {
    input: Entity<InputState>,
    _sub: Subscription,
}

#[derive(IntoElement)]
struct WalletSearchField {
    parent: WeakEntity<WorkspaceWindow>,
    page: Page,
    generation: u64,
    epoch: u64,
    reset_gen: u64,
    placeholder: &'static str,
    initial_query: String,
    has_query: bool,
}

impl RenderOnce for WalletSearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slug = self.page.id();
        let key = format!(
            "wallet-search-{slug}-{}-{}-{}",
            self.generation, self.epoch, self.reset_gen
        );
        let ws = self.parent.clone();
        let (page, reset_gen, ph, initial) = (
            self.page,
            self.reset_gen,
            self.placeholder,
            self.initial_query,
        );
        let state = window.use_keyed_state(key, cx, move |w, cx| {
            let input = cx.new(|cx| {
                let mut st = InputCap::capped_input(w, cx, ph, 120);
                if !initial.is_empty() {
                    st.set_value(initial, w, cx);
                }
                st
            });
            let _sub = cx.subscribe(
                &input,
                move |_: &mut SearchBoxState, ent, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let next = ent.read(cx).value().to_string();
                        let _ =
                            ws.update(cx, |v, cx| v.set_wallet_search(page, reset_gen, next, cx));
                    }
                },
            );
            SearchBoxState { input, _sub }
        });
        let input = state.read(cx).input.clone();
        let field =
            SearchInput::labeled(format!("wallet-{slug}-search-input"), &input, ph, None, cx)
                .flex_1()
                .min_w(px(180.));
        UiSurface::bar().child(field).when(self.has_query, |row| {
            let ws_clear = self.parent;
            row.child(Btn::act(
                format!("wallet-{slug}-search-clear"),
                "Clear",
                Btn::Ghost,
                move |_, w, cx| {
                    input.update(cx, |s, cx| s.set_value("", w, cx));
                    let _ = ws_clear.update(cx, |v, cx| v.clear_wallet_search(cx));
                },
            ))
        })
    }
}

fn clamp_page_offset(offset: usize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let last_page = ((total - 1) / PAGE_SIZE) * PAGE_SIZE;
    ((offset / PAGE_SIZE) * PAGE_SIZE).min(last_page)
}

fn pager(offset: usize, total: usize, cx: &mut Context<WorkspaceWindow>) -> Div {
    let start = clamp_page_offset(offset, total);
    let mut bar = UiSurface::row_wrap();
    if total > PAGE_SIZE {
        let page_num = start / PAGE_SIZE + 1;
        let page_count = total.div_ceil(PAGE_SIZE);
        for (label, pos) in [
            ("Previous", start.checked_sub(PAGE_SIZE)),
            (
                "Next",
                (start + PAGE_SIZE < total).then_some(start + PAGE_SIZE),
            ),
        ] {
            bar = bar.child(Btn::view(
                format!("wallet-page-{label}"),
                label,
                Btn::Ghost,
                pos.is_none(),
                move |this: &mut WorkspaceWindow, cx| {
                    this.update_cloud_ui(cx, |ui| ui.wallet_center.offset = pos.unwrap_or(0))
                },
                cx,
            ));
        }
        bar = bar.child(UiSurface::quiet(
            format!(
                "{}–{} of {total} · Page {page_num} of {page_count}",
                start + 1,
                total.min(start + PAGE_SIZE)
            ),
            cx,
        ));
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::{
        Access, Account, Arc, CloudProviderKey, CloudTab, CloudUiState, Mutation, Page, SecretBuf,
        SecurityProfile, Uuid, active_account, is_cloud_tab_allowed, requires_terms,
    };

    #[test]
    fn a_selection_overrides_the_default_but_never_chooses_an_archive() {
        let legacy = Account {
            id: Uuid::new_v4(),
            label: "Legacy".into(),
            address: "0x1".into(),
            index: 0,
            default: false,
            archived: false,
            wallet_id: None,
            backed_up_count: None,
        };
        let shared = Account {
            id: Uuid::new_v4(),
            wallet_id: Some(Uuid::new_v4()),
            default: true,
            ..legacy.clone()
        };
        let mut accounts = [legacy, shared];
        let id = accounts[0].id;
        let selected = |a: &[Account], s| active_account(a, s).map(|a| a.id);
        assert_eq!(selected(&accounts, None), Some(accounts[1].id));
        assert_eq!(selected(&accounts, Some(id)), Some(id));
        accounts[0].archived = true;
        assert_eq!(selected(&accounts, Some(id)), Some(accounts[1].id));
        accounts[1].archived = true;
        assert_eq!(selected(&accounts, Some(id)), None);
    }

    #[test]
    fn lock_wipes_pending_picker_secrets_and_invalidates_callbacks() {
        let mut ui = CloudUiState::default();
        let pending = Arc::new(std::sync::Mutex::new(Some(SecretBuf::new(
            "test".to_owned(),
        ))));
        let state = &mut ui.wallet_center;
        state.pending_password = Some(pending.clone());
        state.select(Some(Uuid::new_v4()), Page::Agents);
        let before = state.operation.begin();
        ui.on_session_locked();
        assert!(pending.lock().unwrap().is_none());
        assert!(!ui.wallet_center.operation.finish_if(before));
        assert!(!ui.wallet_center.active());
        assert!(ui.wallet_center.selected.is_none());
        assert!(ui.wallet_center.page == Page::Accounts);
    }

    #[test]
    fn local_accounts_are_reachable_while_provider_routes_stay_blocked() {
        let mut ui = CloudUiState::default();
        ui.apply_sub_route(Some("wallets"), None);
        ui.reconcile_posture_persistent(1, 1, SecurityProfile::LocalOnly, true, false);
        assert_eq!(ui.active_tab, CloudTab::Wallets);
        assert!(!ui.needs_reconcile(1, 1, SecurityProfile::LocalOnly, true, false));
        assert!(!is_cloud_tab_allowed(
            CloudTab::Provider(CloudProviderKey::Zkapi),
            SecurityProfile::LocalOnly,
            true
        ));
    }

    #[test]
    fn revocation_does_not_require_accepting_new_terms() {
        let id = Uuid::nil();
        assert!(!requires_terms(&Mutation::Revoke {
            app_id: id,
            account_id: id
        }));
        assert!(!requires_terms(&Mutation::Disconnect {
            app: "example".to_string()
        }));
        assert!(requires_terms(&Mutation::Grant {
            app_id: id,
            account_id: id,
            access: Access::Receive
        }));
    }
}
