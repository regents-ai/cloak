//! Active account, archive and the recovery options for each wallet type.
use super::*;

fn account_label(a: &Account) -> String {
    match a.wallet_id {
        Some(_) => a.label.clone(),
        None => format!("{} · Existing key", a.label),
    }
}

impl Panel<'_> {
    pub(super) fn address(
        &self,
        account: &Account,
        page: Page,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let id = account.id;
        let addr = account.address.clone();
        let expected = self.scope;
        let mut actions = UiSurface::row_wrap().child(Btn::view(
            "wallet-copy",
            "Copy address",
            Btn::Secondary,
            false,
            move |view: &mut WorkspaceWindow, cx| {
                if view.wallet_scope(cx) == Some(expected) {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                }
            },
            cx,
        ));
        if page != Page::Accounts {
            actions = actions.child(Btn::v_ghost(
                "wallet-select",
                "Change account",
                |view: &mut WorkspaceWindow, cx| {
                    view.update_cloud_ui(cx, |ui| {
                        let center = &mut ui.wallet_center;
                        center.select(center.selected, Page::Accounts);
                    });
                },
                cx,
            ));
        } else {
            if !account.default {
                actions = actions.child(self.change(
                    "wallet-default",
                    "Make default",
                    format!(
                        "Use {} for new connections by default? Existing connections keep \
                        their account.",
                        account.address
                    ),
                    move || Mutation::Default { account_id: id },
                    cx,
                ));
            }
            if let Some(wallet_id) = account.wallet_id {
                actions = actions
                    .child(self.change(
                        "wallet-new-address",
                        "New address",
                        format!(
                            "Add an Ethereum address to {}? It shares this wallet’s recovery \
                        phrase. Back up again to include the new address index.",
                            account.label
                        ),
                        move || Mutation::NewAddress { wallet_id },
                        cx,
                    ))
                    .child(self.edit_button(Form::Backup(wallet_id), cx));
            }
            actions = actions.child(self.change(
                "wallet-archive",
                "Archive",
                format!(
                    "Archive {}? Check balances, open payments, approvals and deposits \
                    first. Funds stay at this address. App connections and agent \
                    permissions will be revoked.",
                    account.address
                ),
                move || Mutation::Archive { account_id: id },
                cx,
            ));
        }
        UiSurface::card("wallet-current", cx)
            .child(UiSurface::heading_sm(account_label(account)))
            .child(UiSurface::quiet(
                if account.default {
                    "Default · EVM address"
                } else {
                    "Selected · EVM address"
                },
                cx,
            ))
            .child(UiSurface::selectable_mono(
                "wallet-current-address",
                account.address.clone(),
                cx,
            ))
            .child(actions)
    }

    pub(super) fn accounts(
        &self,
        current: Option<&Account>,
        offset: usize,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Div {
        let mut list = UiSurface::col().gap_2();
        let accounts = &self.snapshot.accounts;
        let offset = if offset >= accounts.len() { 0 } else { offset };
        if accounts.is_empty() {
            list = list
                .child(UiSurface::heading_sm("Set up Personal"))
                .child(UiSurface::quiet(
                    "Create a wallet or add your own recovery phrase. To restore a \
                    .cloakvault file, open Recovery.",
                    cx,
                ));
        }
        list = list.child(
            UiSurface::row_wrap()
                .child(self.edit_button(Form::Create, cx))
                .child(self.edit_button(Form::Import, cx))
                .child(self.edit_button(Form::Restore, cx)),
        );
        if !accounts.is_empty() {
            list = list
                .child(UiSurface::heading_xs("All accounts"))
                .child(UiSurface::quiet(
                    "Selecting an account changes this view. Apps keep their own connections.",
                    cx,
                ));
        }
        for a in accounts.iter().skip(offset).take(PAGE_SIZE) {
            let id = a.id;
            let button = if a.archived {
                self.change(
                    format!("wallet-recover-{id}"),
                    "Unarchive",
                    format!(
                        "Show {} in the account picker again? Check app permissions after \
                    restoring.",
                        a.address
                    ),
                    move || Mutation::Unarchive { account_id: id },
                    cx,
                )
            } else {
                let selected = current.is_some_and(|v| v.id == id);
                Btn::view(
                    format!("wallet-select-{id}"),
                    if selected { "Selected" } else { "Select" },
                    Btn::Ghost,
                    selected,
                    move |view: &mut WorkspaceWindow, cx| {
                        view.update_cloud_ui(cx, |ui| ui.wallet_center.selected = Some(id))
                    },
                    cx,
                )
            };
            let title = if a.archived {
                format!("{} · Archived", account_label(a))
            } else {
                account_label(a)
            };
            list = list.child(Row::sub(title, a.address.clone(), button, cx));
        }
        list = list.child(pager(offset, accounts.len(), cx));
        if !accounts.is_empty() {
            list = list.child(Row::sub(
                "Start fresh",
                "Create a new independent wallet. Keep old accounts and decide which apps to move.",
                self.edit_button(Form::Fresh, cx),
                cx,
            ));
        }
        list
    }

    pub(super) fn recovery(&self, offset: usize, cx: &mut Context<WorkspaceWindow>) -> Div {
        let mut page = UiSurface::col()
            .gap_2()
            .child(UiSurface::heading_sm("Shared wallets"))
            .child(UiSurface::quiet(
                "Save each .cloakseed file offline. Restore it under Accounts. Existing \
                independent .cloakvault keys stay separate.",
                cx,
            ));
        let roots = self
            .snapshot
            .accounts
            .iter()
            .filter(|a| a.index == 0)
            .filter_map(|a| a.wallet_id.map(|id| (id, a)));
        let total = roots.clone().count();
        let start = if offset >= total { 0 } else { offset };
        for (id, a) in roots.skip(start).take(PAGE_SIZE) {
            page = page.child(Row::sub(
                a.label.clone(),
                a.address.clone(),
                self.edit_button(Form::Backup(id), cx),
                cx,
            ));
        }
        page = page.child(pager(start, total, cx));
        page = page.child(UiSurface::heading_sm("Other recovery methods"));
        for (id, title, hint, sub) in [
            (
                "private",
                "Shielded EVM",
                "12 words or original signing device",
                Rail::PrivacyPools,
            ),
            (
                "zcash",
                "Zcash",
                "24 words and birthday height",
                Rail::Zcash,
            ),
            (
                "tacit",
                "Tacit Starfish",
                "Original Ethereum account, Tacit root or .cloakstar backup",
                Rail::Tacit,
            ),
            (
                "seal",
                "SEAL",
                "Save recovery words and the protocol backup separately",
                Rail::Seal,
            ),
            (
                "aztec",
                "Aztec",
                "Use an encrypted .cloakaztec backup",
                Rail::Aztec,
            ),
        ] {
            if !cfg!(feature = "pack-private-crypto")
                && !matches!(sub, Rail::PrivacyPools | Rail::Zcash)
            {
                continue;
            }
            page = page.child(Row::sub(
                title,
                hint,
                Btn::v_win_act(
                    format!("wallet-recovery-{id}"),
                    "Open…",
                    Btn::Ghost,
                    move |view: &mut WorkspaceWindow, w, cx| {
                        view.navigate_destination(CloakDestination::PrivateFunds { sub }, w, cx);
                    },
                    cx,
                ),
                cx,
            ));
        }
        page
    }
}
