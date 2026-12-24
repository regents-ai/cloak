//! Pillar 5 (`inbox`, `memory_projects`), Pillar 6 (`secrets_broker` + Local PQC Audit),
//! and Pillar 7 (`datasets`, `archive` + Legacy Chat Continuity, `local_access`, `overview`).

use crate::runtime_packs::offline_data::{DATASETS, DatasetAction};
use crate::runtime_packs::{
    PackPolicy, RuntimePackStatus, RuntimePacksGlobal, find_spec as find_runtime_pack_spec,
    pack_action_view,
};
use crate::spheres::local::{
    break_ui::{
        LocalInboxEntry, SnapshotRow, apply_packs_break_ui, inbox_items_for_mode,
        pqc_report_for_mode, snapshots_for_mode,
    },
    catalog::{
        CategorizedOfflinePack, OfflinePackGroup, build_categorized_offline_packs,
        build_local_model_catalog, detect_host_hardware, friendly_os_name,
    },
    content_tools::read_input_raw,
    registry::{
        LocalPage, render_inline_mode_switch_bar, render_virtual_or_empty, render_virtual_rows,
        render_wrapped_url_row, vrow_line,
    },
    state::{LocalUiState, local_ui_entity},
};
use crate::spheres::settings::SettingsAnchor;
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::{
    knowledge_history::{KnowledgeHistoryStore, KnowledgeSnapshotKind},
    pqc_audit::{self, PqcAuditMode, PqcCookbookEntry, PqcFinding, PqcStatus, PqcTlsProbeRequest},
    private_inbox::{
        PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore,
        is_refused_secret_file, safe_library_slug,
    },
    security_profile::SecurityProfile,
    storage::{
        default_data_dir, file_stamp, read_bounded_regular_file_if_present, reject_symlink_path,
    },
};
use cloak_desktop_service::{
    DesktopService, LifecycleEvent, SecretsBrokerPolicyUpdate, SecretsBrokerRuntimeSnapshot,
    domains::legacy_chat_import::{
        LegacyChatImportReport, LegacyChatSource, LegacyImportError, LegacyStoreKind,
    },
};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, EmptyState, FormPageBuilder, Format as Fmt, InputCap, MetricStrip,
    NoticeTone as Tone, PageHeader, PostureBanner, PrivacyBadgeTone as Badge, Row, StatusPill,
    UiSurface as Ui, WindowStore,
};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

type WinCx<'a, 'b> = &'a mut Context<'b, WorkspaceWindow>;
type WinRef<'a, 'b> = &'a Context<'b, WorkspaceWindow>;

fn mid(s: &str, n: usize) -> String {
    Fmt::middle_truncate(s, n)
}
fn end(s: &str, n: usize) -> String {
    Fmt::end_truncate(s, n)
}
fn plural(n: usize, sg: &str, pl: &str) -> String {
    Fmt::plural(n, sg, pl)
}
fn read_ed(inp: &Entity<InputState>, cx: &App) -> String {
    inp.read(cx).value().to_string()
}
fn flex_in(id: &'static str, w: f32, inp: &Entity<InputState>, dis: bool) -> AnyElement {
    Ui::flex_input(id, w, inp, dis).into_any_element()
}
fn priv_pill(lbl: impl Into<SharedString>, local: bool, cx: &App) -> Div {
    StatusPill::privacy(
        lbl,
        if local {
            Badge::LocalOnly
        } else {
            Badge::Neutral
        },
        cx,
    )
}
fn toggle_opt(slot: &mut Option<String>, val: &str) {
    *slot = (slot.as_deref() != Some(val)).then(|| val.to_owned());
}
fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn parse_csv_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn posture_block(sess: &AppSession, ok: bool, msgs: [&'static str; 3]) -> Option<&'static str> {
    if sess.locked {
        Some(msgs[0])
    } else if sess.offline_session_enforced {
        Some(msgs[1])
    } else if !ok {
        Some(msgs[2])
    } else {
        None
    }
}

pub(super) fn page_form(
    id: &'static str,
    title: &'static str,
    sub: impl Into<SharedString>,
    posture: Option<(SharedString, Badge)>,
    right: Option<AnyElement>,
    cx: &App,
) -> FormPageBuilder {
    let mut hdr = PageHeader::new(title).subtitle(sub).maybe_right(right);
    if let Some((lbl, tone)) = posture {
        hdr = hdr.posture(lbl, tone);
    }
    FormPageBuilder::new(id)
        .gap(12.)
        .standalone(hdr.render(cx), cx)
}

pub(super) fn copy_btn(
    id: impl Into<ElementId>,
    lbl: &'static str,
    text: String,
    notice: &'static str,
    locked: bool,
    cx: WinRef<'_, '_>,
) -> Button {
    let cb = cx.listener(move |this, _, _, cx| {
        if this.local_unlocked_generation(cx).is_some() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.set_local_status_notice(notice.into(), cx);
        }
    });
    Btn::of(id, lbl, Btn::Ghost, locked, cb)
}

fn ui_toggle(
    id: &'static str,
    lbl: &'static str,
    on: bool,
    f: fn(&mut LocalUiState),
    cx: WinRef<'_, '_>,
) -> Button {
    let cb = cx.listener(move |this, _, _, cx| this.update_local_ui(cx, f));
    Btn::toggle(id, lbl, on, cb)
}

fn inbox_source_label(item: &PrivateInboxItem) -> String {
    let base = match item.source {
        PrivateInboxSource::Note => "note",
        PrivateInboxSource::Clipboard => "clipboard",
        PrivateInboxSource::File => "file",
        PrivateInboxSource::Pdf => "pdf",
        PrivateInboxSource::ImageOcr => "image_ocr",
        PrivateInboxSource::AudioTranscript => "audio_transcript",
    };
    item.source_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| base.to_owned(), |lbl| format!("{base} · {lbl}"))
}

fn inbox_status_str(st: PrivateInboxStatus) -> &'static str {
    match st {
        PrivateInboxStatus::Inbox => "Inbox",
        PrivateInboxStatus::Triaged => "Triaged",
        PrivateInboxStatus::Archived => "Archived",
    }
}

fn private_inbox_item_to_row(item: PrivateInboxItem) -> LocalInboxEntry {
    let lines = item
        .content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let preview: String = lines
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    LocalInboxEntry {
        id: item.id.to_string(),
        source_label: inbox_source_label(&item),
        status: inbox_status_str(item.status),
        created_at: item.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        promoted: !item.promoted_to.is_empty(),
        title: item.title,
        preview,
        content: item.content,
        promoted_to: item.promoted_to,
        is_live: true,
    }
}

fn snapshot_kind_str(kind: KnowledgeSnapshotKind) -> &'static str {
    match kind {
        KnowledgeSnapshotKind::Memory => "Memory",
        KnowledgeSnapshotKind::Profile => "Profile",
        KnowledgeSnapshotKind::Inbox => "Inbox",
        KnowledgeSnapshotKind::Projects => "Projects",
        KnowledgeSnapshotKind::Combined => "Combined",
    }
}

#[derive(Clone)]
enum InboxMutation {
    SetStatus(PrivateInboxStatus),
    Promote(String),
    Delete,
}

#[derive(Clone)]
struct SecretsBrokerEditor {
    host_label: Entity<InputState>,
    vaults: Entity<InputState>,
    ssh_keys: Entity<InputState>,
    remote_host: Entity<InputState>,
    kh_alias: Entity<InputState>,
    kh_addr: Entity<InputState>,
    kh_port: Entity<InputState>,
    git_signing_only: bool,
    approval_cache_seconds: u64,
    ssh_approval_max_minutes: usize,
    hydrated_once: bool,
    last_policy_epoch: u64,
    show_agent_snippet: bool,
}

impl SecretsBrokerEditor {
    fn hydrate(&mut self, snap: &SecretsBrokerRuntimeSnapshot, w: &mut Window, cx: &mut App) {
        let pairs = [
            (&self.host_label, snap.host_label.clone()),
            (&self.vaults, snap.allowed_vaults.join(", ")),
            (&self.ssh_keys, snap.ssh_keys.join(", ")),
            (&self.remote_host, snap.remote_host.clone()),
        ];
        for (inp, val) in pairs {
            inp.update(cx, |i, cx| i.set_value(val, w, cx));
        }
        self.git_signing_only = snap.git_signing_only;
        self.approval_cache_seconds = snap.approval_cache_seconds;
        self.ssh_approval_max_minutes = snap.ssh_approval_max_minutes;
        self.hydrated_once = true;
    }

    fn policy_update(&self, cx: &App) -> SecretsBrokerPolicyUpdate {
        SecretsBrokerPolicyUpdate {
            host_label: read_ed(&self.host_label, cx),
            allowed_vaults: parse_csv_list(self.vaults.read(cx).value().as_ref()),
            ssh_keys: parse_csv_list(self.ssh_keys.read(cx).value().as_ref()),
            git_signing_only: self.git_signing_only,
            approval_cache_seconds: self.approval_cache_seconds,
            ssh_approval_max_minutes: self.ssh_approval_max_minutes,
        }
    }
}

cloak_ui_kit::impl_window_store_global!(SecretsBrokerEditorGlobal, Entity<SecretsBrokerEditor>);

fn ensure_broker_editor(
    win_id: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SecretsBrokerEditor> {
    WindowStore::ensure_eviction::<Entity<SecretsBrokerEditor>, SecretsBrokerEditorGlobal>(
        win_id, window, cx,
    );
    WindowStore::entity_or_init::<SecretsBrokerEditor, SecretsBrokerEditorGlobal>(
        win_id,
        cx,
        |cx| {
            let [
                host_label,
                vaults,
                ssh_keys,
                remote_host,
                kh_alias,
                kh_addr,
                kh_port,
            ] = [
                ("Host label (e.g. local-desktop or devbox)", 40),
                (
                    "Allowed 1Password vaults (comma-separated, e.g. Agents)",
                    512,
                ),
                (
                    "Allowed SSH key names (comma-separated, e.g. git-signing, dev)",
                    512,
                ),
                ("SSH host alias from ~/.ssh/config (e.g. devbox)", 128),
                ("Alias (e.g. web01)", 64),
                ("Address or hostname (e.g. 10.0.0.5)", 128),
                ("Port (22)", 8),
            ]
            .map(|(ph, cap)| cx.new(|cx| InputCap::capped_input(window, cx, ph, cap)));
            SecretsBrokerEditor {
                host_label,
                vaults,
                ssh_keys,
                remote_host,
                kh_alias,
                kh_addr,
                kh_port,
                git_signing_only: false,
                approval_cache_seconds: 0,
                ssh_approval_max_minutes: 30,
                hydrated_once: false,
                last_policy_epoch: 0,
                show_agent_snippet: false,
            }
        },
    )
}

#[derive(Clone)]
enum BrokerAction {
    Refresh,
    Start,
    Stop,
    RevokeAll,
    RevokeApproval(String),
    GitSigningOnly(bool),
    SavePolicy(SecretsBrokerPolicyUpdate),
    InstallLocalCli,
    InstallRemoteCli(String),
    StartTunnel(String),
    StopTunnel,
    AddKnownHost {
        alias: String,
        address: String,
        port: Option<u16>,
    },
    RemoveKnownHost(String),
}

impl BrokerAction {
    fn pending_label(&self) -> Option<&'static str> {
        Some(match self {
            Self::Refresh => return None,
            Self::Start => "Starting Secrets & SSH Broker…",
            Self::Stop => "Stopping Secrets & SSH Broker…",
            Self::RevokeAll => "Revoking approvals…",
            Self::RevokeApproval(_) => "Revoking approval…",
            Self::GitSigningOnly(_) => "Updating signing policy…",
            Self::SavePolicy(_) => "Saving broker policy.json…",
            Self::InstallLocalCli => "Installing local op-remote & git-ssh-sign…",
            Self::InstallRemoteCli(_) => "Installing op-remote on remote SSH host…",
            Self::StartTunnel(_) => "Starting reverse SSH tunnel…",
            Self::StopTunnel => "Stopping reverse SSH tunnel…",
            Self::AddKnownHost { .. } => "Scanning ssh-ed25519 host key…",
            Self::RemoveKnownHost(_) => "Removing pinned SSH host…",
        })
    }

    fn run(
        self,
        svc: &DesktopService,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, Option<String>), String> {
        let (snap, msg) = match self {
            Self::Refresh => return Ok((svc.secrets_broker_snapshot(), None)),
            Self::Start => {
                let s = svc.secrets_broker_start()?;
                let pid = s.pid.map(|p| format!(" (PID {p})")).unwrap_or_default();
                let m = format!(
                    "Secrets & SSH Broker listening on owner-only sockets{pid}: {}",
                    s.secrets_socket_path
                );
                (s, m)
            }
            Self::Stop => (
                svc.secrets_broker_stop(),
                "Secrets & SSH Broker and reverse tunnel stopped. Timed approvals revoked.".into(),
            ),
            Self::RevokeAll => (
                svc.secrets_broker_revoke_all(),
                "Revoked all timed SSH and 1Password approvals.".into(),
            ),
            Self::RevokeApproval(id) => (
                svc.secrets_broker_revoke_approval(&id),
                format!("Revoked timed SSH approval {id}."),
            ),
            Self::GitSigningOnly(on) => (
                svc.secrets_broker_set_git_signing_only(on)?,
                format!("Saved git_signing_only={on} and revoked active approvals."),
            ),
            Self::SavePolicy(u) => (
                svc.secrets_broker_save_policy(u)?,
                "Saved policy.json and revoked active approvals.".into(),
            ),
            Self::InstallLocalCli => svc.secrets_broker_install_local_cli()?,
            Self::InstallRemoteCli(h) => svc.secrets_broker_install_remote_cli(&h)?,
            Self::StartTunnel(h) => svc.secrets_broker_start_tunnel(&h)?,
            Self::StopTunnel => (
                svc.secrets_broker_stop_tunnel(),
                "Stopped reverse SSH tunnel.".into(),
            ),
            Self::AddKnownHost {
                alias,
                address,
                port,
            } => svc.secrets_broker_add_known_host(&alias, &address, port, false)?,
            Self::RemoveKnownHost(a) => (
                svc.secrets_broker_remove_known_host(&a)?,
                format!("Removed pinned SSH host '{a}'."),
            ),
        };
        Ok((snap, Some(msg)))
    }
}

struct BrokerUi<'a, 'b> {
    ed: &'a Entity<SecretsBrokerEditor>,
    dis: bool,
    cx: WinRef<'a, 'b>,
}

impl BrokerUi<'_, '_> {
    fn act(
        &self,
        id: impl Into<ElementId>,
        lbl: &'static str,
        k: Btn,
        dis: bool,
        a: BrokerAction,
    ) -> Button {
        Btn::v_win(
            id,
            lbl,
            k,
            dis,
            move |this, _, cx| this.run_secrets_broker_action(a.clone(), cx),
            self.cx,
        )
    }

    fn ed_mut(
        &self,
        id: impl Into<ElementId>,
        lbl: &'static str,
        k: Btn,
        dis: bool,
        f: impl Fn(&mut SecretsBrokerEditor) + 'static,
    ) -> Button {
        let ed = self.ed.clone();
        Btn::v_win(
            id,
            lbl,
            k,
            dis,
            move |_, _, cx| {
                ed.update(cx, |e, cx| {
                    f(e);
                    cx.notify();
                });
                cx.notify();
            },
            self.cx,
        )
    }

    fn ed_act(
        &self,
        id: &'static str,
        lbl: &'static str,
        k: Btn,
        dis: bool,
        build: fn(&SecretsBrokerEditor, &App) -> BrokerAction,
    ) -> Button {
        let ed = self.ed.clone();
        Btn::v_win(
            id,
            lbl,
            k,
            dis,
            move |this, _, cx| {
                let act = build(ed.read(cx), cx);
                this.run_secrets_broker_action(act, cx);
            },
            self.cx,
        )
    }

    fn choices<T: Copy + PartialEq + std::fmt::Display + 'static>(
        &self,
        title: &'static str,
        spec: (&'static str, &[(T, &'static str)], T),
        set: fn(&mut SecretsBrokerEditor, T),
    ) -> AnyElement {
        let (prefix, items, active) = spec;
        let row = Ui::row_wrap().children(items.iter().map(|&(v, lbl)| {
            self.ed_mut(
                format!("{prefix}-{v}"),
                lbl,
                Btn::active_kind(active == v),
                self.dis,
                move |e| set(e, v),
            )
        }));
        Row::custom(title, None, row, self.cx).into_any_element()
    }
}

impl WorkspaceWindow {
    pub(super) fn local_unlocked_generation(&self, cx: &App) -> Option<u64> {
        if self.session.read(cx).locked {
            return None;
        }
        let live = self.service.snapshot().ok()?;
        (!live.locked).then_some(live.service_generation)
    }

    pub(super) fn local_action_generation(&self, cx: &App) -> Option<u64> {
        (!self.is_any_break_ui_active(cx))
            .then(|| self.local_unlocked_generation(cx))
            .flatten()
    }

    pub(super) fn render_return_banner(
        &self,
        id: Option<&'static str>,
        btn_id: &'static str,
        lbl: &'static str,
        url: &'static str,
        refresh_guest: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = if refresh_guest && url == "cloak://chat" {
            format!("Opened from {lbl} · Pending review stays preserved")
        } else {
            format!("Opened from {lbl} · Return route: {url}")
        };
        let btn = Btn::v_win_act(
            btn_id,
            format!("← Return to {lbl}"),
            Btn::Primary,
            move |this, w, cx| {
                this.update_local_ui(cx, |st| st.return_deep_link = None);
                if refresh_guest {
                    let _ = this.service.workspace_refresh_execution_guest();
                }
                let _ = this.apply_deep_link(url, w, cx);
            },
            cx,
        );
        let b = PostureBanner::new(Tone::Neutral, text)
            .action(btn)
            .render(cx);
        match id {
            Some(eid) => b.id(eid).into_any_element(),
            None => b.into_any_element(),
        }
    }

    fn spawn_bg<T: Send + 'static>(
        &self,
        gate: (u64, bool, fn(&mut LocalUiState) -> &mut u64),
        prepare: impl FnOnce(&mut LocalUiState),
        work: impl FnOnce() -> T + Send + 'static,
        commit: impl FnOnce(&mut Self, &mut LocalUiState, T, bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (expected_svc_gen, notify_start, gen_slot) = gate;
        let captured_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, ui_cx| {
            prepare(s);
            let slot = gen_slot(s);
            *slot = slot.saturating_add(1);
            if notify_start {
                ui_cx.notify();
            }
            *slot
        });
        if notify_start {
            cx.notify();
        }
        cx.spawn(async move |weak, cx| {
            let out = cx.background_spawn(async move { work() }).await;
            let _ = weak.update(cx, |this, cx| {
                let allowed = this.local_unlocked_generation(cx) == Some(expected_svc_gen);
                let win_id = this.window_id.clone();
                local_ui_entity(&win_id, cx).update(cx, |s, ui_cx| {
                    if *gen_slot(s) != captured_gen {
                        return;
                    }
                    commit(this, s, out, allowed, ui_cx);
                    ui_cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn guard_inbox_mutation_dir(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        self.local_action_generation(cx)?;
        let data_dir = self.service.data_dir();
        if let Err(err) = reject_symlink_path(&data_dir.join("private-inbox").join("items.json")) {
            self.sync_private_inbox_from_disk(true, cx);
            self.set_local_status_notice(
                format!("Private Inbox path refused for safety: {err}"),
                cx,
            );
            return None;
        }
        Some(data_dir)
    }

    pub(crate) fn sync_private_inbox_from_disk(&self, force: bool, cx: &mut Context<Self>) {
        if self.local_unlocked_generation(cx).is_none() {
            return;
        }
        let data_dir = self.service.data_dir();
        let items_path = data_dir.join("private-inbox").join("items.json");
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let (rows, live_stamp, corrupt) = match reject_symlink_path(&items_path) {
            Err(err) => (
                Vec::new(),
                None,
                Some(format!("Private Inbox path refused for safety: {err}")),
            ),
            Ok(()) => {
                let stamp = file_stamp(&items_path);
                let ui = ui_ent.read(cx);
                let same = ui.inbox_file_stamp == stamp;
                let still_bad = || {
                    read_bounded_regular_file_if_present(
                        &items_path,
                        4 * 1024 * 1024,
                        "private inbox",
                    )
                    .ok()
                    .flatten()
                    .and_then(|b| serde_json::from_slice::<Vec<PrivateInboxItem>>(&b).ok())
                    .is_none()
                };
                if (!force && ui.inbox_disk_loaded && same)
                    || (same && stamp.is_some() && ui.inbox_corrupt_notice.is_some() && still_bad())
                {
                    return;
                }
                let store = PrivateInboxStore::open(&data_dir);
                let corrupt = store.is_corrupted().then(|| {
                    let reason = store.corrupt_reason().unwrap_or("unreadable items.json");
                    let q = (!reason.contains("quarantined"))
                        .then(|| {
                            store
                                .quarantined_path()
                                .map(|p| format!(" (preserved at {})", p.display()))
                        })
                        .flatten()
                        .unwrap_or_default();
                    format!("Private Inbox could not be read: {reason}{q}")
                });
                let rows = store
                    .list()
                    .into_iter()
                    .map(private_inbox_item_to_row)
                    .collect();
                (rows, stamp, corrupt)
            }
        };
        ui_ent.update(cx, |s, _| {
            s.inbox_items = rows;
            s.inbox_file_stamp = live_stamp;
            s.inbox_disk_loaded = true;
            s.inbox_corrupt_notice = corrupt;
            if !s
                .inbox_selected_id
                .as_ref()
                .is_some_and(|sel| s.inbox_items.iter().any(|i| &i.id == sel))
            {
                s.inbox_selected_id = None;
            }
        });
    }

    fn local_snapshot_store(&self) -> std::io::Result<KnowledgeHistoryStore> {
        let data_dir = self.service.data_dir();
        reject_symlink_path(&data_dir.join("history").join("snapshots"))?;
        Ok(KnowledgeHistoryStore::open(&data_dir))
    }

    fn sync_snapshots_from_disk(&self, force: bool, cx: &mut Context<Self>) {
        if self.local_unlocked_generation(cx).is_none() {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if !force && ui_ent.read(cx).snapshots_disk_loaded {
            return;
        }
        let (rows, err_notice) = match self.local_snapshot_store() {
            Ok(store) => (
                store
                    .list()
                    .into_iter()
                    .map(|m| SnapshotRow {
                        id: m.id.to_string(),
                        kind: snapshot_kind_str(m.kind),
                        label: m.label,
                        sha256_short: m.sha256.chars().take(16).collect(),
                        created_at: m.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
                        bytes: m.byte_len as u64,
                    })
                    .collect(),
                None,
            ),
            Err(err) => (Vec::new(), Some(format!("Could not read snapshots: {err}"))),
        };
        ui_ent.update(cx, |s, _| {
            s.snapshots = rows;
            s.snapshots_disk_loaded = true;
            if let Some(msg) = err_notice {
                s.status_notice = Some(msg);
            }
        });
    }

    fn apply_inbox_mutation(&mut self, id_str: &str, op: InboxMutation, cx: &mut Context<Self>) {
        let (Ok(uid), Some(dir)) = (Uuid::parse_str(id_str), self.guard_inbox_mutation_dir(cx))
        else {
            return;
        };
        let mut store = PrivateInboxStore::open(&dir);
        let res = match op {
            InboxMutation::SetStatus(st) => store.set_status(uid, st).map(|_| match st {
                PrivateInboxStatus::Archived => "Archived Private Inbox item.".into(),
                _ => format!("Updated item status to {}.", inbox_status_str(st)),
            }),
            InboxMutation::Promote(slug) => store
                .record_promotion(uid, &format!("library:{slug}"))
                .map(|_| format!("Recorded promotion to approved Library as '{slug}'.")),
            InboxMutation::Delete => store
                .delete(uid)
                .map(|()| "Deleted item from Private Inbox.".into()),
        };
        self.finish_inbox_mutation(res, cx);
    }

    fn finish_inbox_mutation(
        &mut self,
        res: Result<String, impl ToString>,
        cx: &mut Context<Self>,
    ) {
        self.sync_private_inbox_from_disk(res.is_ok(), cx);
        self.set_local_status_notice(res.unwrap_or_else(|e| e.to_string()), cx);
    }

    fn save_private_inbox_note(
        &mut self,
        note_input: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = read_input_raw(note_input, cx);
        let Some(data_dir) = self.guard_inbox_mutation_dir(cx) else {
            return;
        };
        if local_ui_entity(&self.window_id, cx)
            .read(cx)
            .inbox_corrupt_notice
            .is_some()
        {
            let msg = "Private Inbox file needs recovery before saving new notes.";
            return self.set_local_status_notice(msg.into(), cx);
        }
        let mut store = PrivateInboxStore::open(&data_dir);
        let res = store
            .add_item(None, body, PrivateInboxSource::Note, None)
            .map(|added| {
                if let Some(inp) = note_input {
                    inp.update(cx, |s, cx| s.set_value("", window, cx));
                }
                format!("Saved '{}' to Private Inbox.", added.title)
            });
        self.finish_inbox_mutation(res, cx);
    }

    pub(crate) fn render_local_inbox_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.sync_private_inbox_from_disk(false, cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let items = inbox_items_for_mode(&ui.inbox_items, self.break_ui_mode(cx));
        let (refused, corrupt, scroll, sel_id, note_inp) = (
            ui.inbox_refused_notice.clone(),
            ui.inbox_corrupt_notice.clone(),
            ui.inbox_scroll.clone(),
            ui.inbox_selected_id.clone(),
            ui.inbox_note_input.clone(),
        );
        let sel_entry = sel_id
            .as_deref()
            .and_then(|s| items.iter().find(|i| i.id == s))
            .cloned();
        let locked = self.session.read(cx).locked;
        let ro = locked || self.is_any_break_ui_active(cx);
        let note_save = note_inp.clone();
        let actions = ActionBar::new("inbox-header-actions")
            .secondary(Btn::v_win_act(
                "inbox-refresh-btn",
                "Refresh",
                Btn::Ghost,
                |this, _, cx| {
                    this.sync_private_inbox_from_disk(true, cx);
                    cx.notify();
                },
                cx,
            ))
            .secondary(Btn::v_win_act(
                "inbox-test-secret-guard",
                "Verify .env Guard",
                Btn::Ghost,
                |this, _, cx| {
                    let (e, p) = (
                        is_refused_secret_file(Path::new(".env.local")),
                        is_refused_secret_file(Path::new("server.pem")),
                    );
                    let m = format!(
                        "Secret-file guard active: .env.local refused={e}, server.pem refused={p}. Sensitive files are never ingested."
                    );
                    this.update_local_ui(cx, |s| s.inbox_refused_notice = Some(m));
                },
                cx,
            ))
            .primary(Btn::v_win_act(
                "inbox-open-ai-profile",
                "AI Profile",
                Btn::Primary,
                |t, _, cx| t.navigate_local_page(LocalPage::AiProfile, cx),
                cx,
            ))
            .render(cx)
            .into_any_element();
        let save_btn = Btn::v_win(
            "inbox-add-note-btn",
            "Save Note",
            Btn::Primary,
            ro,
            move |this, w, cx| this.save_private_inbox_note(&note_save, w, cx),
            cx,
        );
        let list = render_virtual_or_empty(
            items,
            (
                "inbox-empty-state",
                "Private Inbox is clear",
                "Use Save to Inbox in Quick Bar or capture a local note above. \
                 Items stay on this device in private-inbox/items.json.",
                None,
            ),
            "local-inbox-virtual",
            (if narrow_320 { 172.0 } else { 92.0 }, 360.0),
            &scroll,
            cx,
            move |_, item, _, _, cx| {
                render_inbox_row(item, narrow_320, sel_id.as_deref(), locked, ro, cx)
            },
        );
        page_form(
            "local-inbox-page",
            "Private Inbox",
            "Backed directly by <data_dir>/private-inbox/items.json (0600). \
             Notes saved from Quick Bar appear here immediately and persist across restarts.",
            None,
            Some(actions),
            cx,
        )
        .when_some(corrupt, |f, c| {
            f.banner(
                Tone::ErrorRed,
                "Private Inbox File Protected (Needs Recovery)",
                Some(c.into()),
                cx,
            )
        })
        .when_some(refused, |f, r| {
            f.banner(
                Tone::SecurityOrange,
                "Automatic Secret-File Refusal Guard",
                Some(r.into()),
                cx,
            )
        })
        .standalone(
            Ui::input_bar("inbox-quick-note-input", note_inp.as_ref(), save_btn),
            cx,
        )
        .when_some(sel_entry, |f, e| {
            f.standalone(render_inbox_detail_card(e, locked, cx), cx)
        })
        .standalone(list, cx)
        .finish_scroll(cx)
    }

    fn capture_knowledge_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        let store = match self.local_snapshot_store() {
            Ok(s) => s,
            Err(e) => {
                return self.set_local_status_notice(format!("Could not open snapshots: {e}"), cx);
            }
        };
        let payload = serde_json::to_string_pretty(&self.service.preferences_snapshot())
            .unwrap_or_else(|_| "{}".into());
        let notice = match store.capture(
            KnowledgeSnapshotKind::Combined,
            "Manual local workspace snapshot",
            &payload,
        ) {
            Ok(meta) => {
                let id = meta.id.to_string();
                let seen = local_ui_entity(&self.window_id, cx)
                    .read(cx)
                    .snapshots
                    .iter()
                    .any(|e| e.id == id);
                self.sync_snapshots_from_disk(true, cx);
                if seen {
                    let sha: String = meta.sha256.chars().take(16).collect();
                    format!(
                        "Workspace unchanged since latest snapshot (sha256:{sha} deduplicated)."
                    )
                } else {
                    "Captured owner-only 0600 Knowledge Snapshot \
                     (SHA-256 deduplicated, max 50 retained)."
                        .into()
                }
            }
            Err(e) => format!("Could not capture Knowledge Snapshot: {e}"),
        };
        self.set_local_status_notice(notice, cx);
    }

    pub(crate) fn render_local_memory_and_projects(
        &self,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let memory = self.render_memory_editor(window, cx);
        self.sync_snapshots_from_disk(false, cx);
        let ws = self.service.workspace_agent_snapshot();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (snaps, scroll) = (
            snapshots_for_mode(&ui.snapshots, self.break_ui_mode(cx)),
            ui.snapshots_scroll.clone(),
        );
        let blocked = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let actions = Btn::pair(
            Btn::v_win(
                "local-projects-try-sample",
                "Try sample (Juniper Pottery)",
                Btn::Primary,
                blocked,
                |this, _, cx| {
                    if this.local_action_generation(cx).is_some() {
                        let msg = match this.service.workspace_try_juniper_sample() {
                            Ok(_) => "Opened Juniper Pottery sample in a new local chat.".into(),
                            Err(e) => format!("Could not open Juniper sample: {e}"),
                        };
                        this.set_local_status_notice(msg, cx);
                    }
                },
                cx,
            ),
            Btn::v_win(
                "local-snapshot-capture",
                "Capture Snapshot",
                Btn::Ghost,
                blocked,
                |this, _, cx| this.capture_knowledge_snapshot(cx),
                cx,
            ),
        )
        .into_any_element();
        let snap_count = snaps.len();
        let snap_list = render_virtual_or_empty(
            snaps,
            (
                "snapshots-empty",
                "No Knowledge Snapshots saved",
                "Choose Capture Snapshot to save your current preferences.",
                None,
            ),
            "local-snapshots-virtual",
            (if narrow_320 { 110.0 } else { 76.0 }, 260.0),
            &scroll,
            cx,
            |_, s, _, _, cx| {
                vrow_line(
                    format!("snapshot-row-{}", s.id),
                    format!("[{}] {}", s.kind, end(&s.label, 48)),
                    format!(
                        "{} · sha256:{} · {}",
                        s.created_at,
                        mid(&s.sha256_short, 16),
                        Fmt::bytes(s.bytes)
                    ),
                    Btn::of(
                        format!("snapshot-rollback-{}", s.id),
                        "Read-only",
                        Btn::Ghost,
                        true,
                        |_, _, _| {},
                    ),
                    cx,
                )
            },
        );
        let mut form = page_form(
            "local-memory-projects-surface",
            "Memory & Projects",
            "Edit local notes and review project access and saved preferences.",
            None,
            Some(actions),
            cx,
        )
        .standalone(memory, cx);
        if ws.grants.is_empty() {
            form = form.standalone(
                EmptyState::new(
                    "projects-grants-empty",
                    "No project folders granted yet",
                    "Use Try sample above or grant a project folder in Chat Agent mode.",
                )
                .render(cx),
                cx,
            );
        } else {
            for g in ws.grants {
                let gid = g.id;
                let group = Ui::group_box(format!("project-grant-{gid}"), cx);
                let st = if g.revoked {
                    "Revoked"
                } else if g.disposable_sample {
                    "Active · Disposable sample"
                } else {
                    "Active · Scoped folder"
                };
                let revoke = (!g.revoked).then(|| {
                    Btn::v_win(
                        format!("revoke-grant-{gid}"),
                        "Revoke access",
                        Btn::Danger,
                        blocked,
                        move |this, _, cx| {
                            if this.local_action_generation(cx).is_some() {
                                let _ = this.service.workspace_revoke_grant(&gid);
                                cx.notify();
                            }
                        },
                        cx,
                    )
                });
                let row = Row::sub(
                    format!("{} · {st}", g.name),
                    format!(
                        "{} · gen {} · excluded: {}",
                        mid(&g.root_path.display().to_string(), 54),
                        g.generation,
                        g.excluded_patterns.join(", ")
                    ),
                    div().children(revoke),
                    cx,
                );
                form = form.standalone(group.child(row), cx);
            }
        }
        form.standalone(
            Ui::section_header(
                format!(
                    "Knowledge Snapshots ({})",
                    plural(snap_count, "snapshot", "snapshots")
                ),
                Some(
                    "Save up to 50 versions of your preferences. Saved snapshots are read-only."
                        .into(),
                ),
                cx,
            ),
            cx,
        )
        .standalone(snap_list, cx)
        .finish_scroll(cx)
    }

    pub(crate) fn refresh_secrets_broker_snapshot_async(&self, cx: &mut Context<Self>) {
        self.run_secrets_broker_action(BrokerAction::Refresh, cx);
    }

    fn run_secrets_broker_action(&self, action: BrokerAction, cx: &mut Context<Self>) {
        let pending = action.pending_label();
        let refresh = matches!(action, BrokerAction::Refresh);
        let gen_opt = if refresh {
            self.local_unlocked_generation(cx)
        } else {
            self.local_action_generation(cx)
        };
        let Some(expected_svc_gen) = gen_opt else {
            return;
        };
        if refresh
            && local_ui_entity(&self.window_id, cx)
                .read(cx)
                .secrets_broker_busy
        {
            return;
        }
        let svc = self.service.clone();
        self.spawn_bg(
            (expected_svc_gen, pending.is_some(), |s| {
                &mut s.secrets_broker_gen
            }),
            |s| match pending {
                Some(msg) => {
                    s.secrets_broker_busy = true;
                    s.status_notice = Some(msg.into());
                }
                None => s.secrets_broker_loaded = true,
            },
            move || {
                action
                    .run(&svc)
                    .unwrap_or_else(|e| (svc.secrets_broker_snapshot(), Some(e)))
            },
            move |_, s, (snap, notice), allowed, _| {
                if !refresh {
                    s.secrets_broker_busy = false;
                }
                s.secrets_broker_loaded = allowed;
                if allowed {
                    s.secrets_broker_running = snap.is_running;
                    s.git_signing_only = snap.git_signing_only;
                    s.secrets_broker_snapshot = Some(snap);
                    if notice.is_some() {
                        s.status_notice = notice;
                    }
                } else if pending.is_some() && s.status_notice.as_deref() == pending {
                    s.status_notice = None;
                }
            },
            cx,
        );
    }

    fn ensure_pqc_probe_input_subscription(&self, cx: &mut Context<Self>) {
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let inp = ui
            ._pqc_probe_input_sub
            .is_none()
            .then(|| ui.pqc_probe_host_input.clone())
            .flatten();
        if let Some(input) = inp {
            let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
                let busy = local_ui_entity(&this.window_id, cx)
                    .read(cx)
                    .pqc_probe_running;
                if matches!(ev, InputEvent::PressEnter { .. }) && !busy {
                    this.trigger_pqc_tls_probe(cx);
                }
            });
            ui_ent.update(cx, |s, _| s._pqc_probe_input_sub = Some(sub));
        }
    }

    pub(crate) fn render_local_secrets_page(
        &self,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_local_session_policy_observer(cx);
        self.ensure_pqc_probe_input_subscription(cx);
        let sess = self.session.read(cx).clone();
        let os = self.service.platform_capabilities().os;
        let editor = ensure_broker_editor(&self.window_id, window, cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let epoch_changed = editor.read(cx).last_policy_epoch != sess.policy_epoch;
        if epoch_changed {
            editor.update(cx, |ed, _| {
                ed.last_policy_epoch = sess.policy_epoch;
                if sess.locked {
                    ed.hydrated_once = false;
                }
            });
        }
        if !sess.locked && (!ui_ent.read(cx).secrets_broker_loaded || epoch_changed) {
            self.refresh_secrets_broker_snapshot_async(cx);
        }
        if !sess.locked
            && !editor.read(cx).hydrated_once
            && let Some(snap) = ui_ent.read(cx).secrets_broker_snapshot.clone()
        {
            editor.update(cx, |ed, cx| ed.hydrate(&snap, window, cx));
        }
        let preview = self.is_any_break_ui_active(cx);
        let (pqc_running, cookbook_id, form) = {
            let (ui, ed) = (ui_ent.read(cx), editor.read(cx));
            let (busy, pqc_running) = (ui.secrets_broker_busy, ui.pqc_audit_running);
            let b = ui.secrets_broker_snapshot.as_ref();
            let running = !sess.locked && b.is_some_and(|s| s.is_running);
            let dis = busy || preview || sess.locked;
            let blocked_start = posture_block(
                &sess,
                sess.security_profile != SecurityProfile::LocalOnly,
                [
                    "Session is locked. Broker sockets are stopped and approvals revoked.",
                    "Offline Session is enforced. Broker sockets remain stopped.",
                    "Local only keeps Secrets & SSH Broker sockets stopped. \
                     Switch to Anonymous cloud or Private cloud to start owner-only local sockets.",
                ],
            );
            let (tog_act, tog_lbl) = if running {
                (BrokerAction::Stop, "Stop Broker")
            } else {
                (BrokerAction::Start, "Start Broker")
            };
            let bui = BrokerUi {
                ed: &editor,
                dis,
                cx,
            };
            let actions = ActionBar::new("secrets-broker-header-actions")
                .secondary(bui.act(
                    "secrets-broker-refresh",
                    "Refresh",
                    Btn::Ghost,
                    busy || sess.locked,
                    BrokerAction::Refresh,
                ))
                .danger(bui.act(
                    "secrets-broker-revoke-all",
                    "Revoke Approvals",
                    Btn::Danger,
                    busy || preview || !running,
                    BrokerAction::RevokeAll,
                ))
                .primary(bui.act(
                    "secrets-broker-toggle",
                    Fmt::pick(busy, "Working…", tog_lbl),
                    Btn::Primary,
                    busy || preview || (!running && blocked_start.is_some()),
                    tog_act,
                ))
                .render(cx)
                .into_any_element();
            let form = page_form(
                "local-secrets-broker-page",
                "Secrets & SSH Broker",
                "Real owner-only local sockets (secrets.sock + agent.sock) with OS owner \
                 presence approval, hostbound SSH verification, and post-quantum readiness checks.",
                None,
                Some(actions),
                cx,
            )
            .when_some(blocked_start, |f, r| {
                f.banner(
                    Tone::Neutral,
                    "Broker Stopped Under Current Security Posture",
                    Some(r.into()),
                    cx,
                )
            })
            .when_some(b.and_then(|s| s.policy_error.as_deref()), |f, e| {
                f.banner(
                    Tone::ErrorRed,
                    "Broker policy.json Invalid (All Requests Blocked)",
                    Some(e.to_owned().into()),
                    cx,
                )
            })
            .when_some(b.and_then(|s| s.last_error.as_deref()), |f, e| {
                f.banner(
                    Tone::ErrorRed,
                    "Broker Socket Error",
                    Some(e.to_owned().into()),
                    cx,
                )
            });
            let form = render_broker_policy_sections(form, b, ed, (running, os), &bui);
            let form = render_broker_remote_sections(form, b, ed, &sess, &bui);
            (pqc_running, ui.pqc_selected_cookbook.clone(), form)
        };
        let scan_dis = pqc_running || sess.locked || preview;
        let scan_lbl = Fmt::pick(
            pqc_running,
            "Scanning…",
            Fmt::pick(os == "macos", "Scan This Mac", "Scan This Device"),
        );
        let pqc_hdr = PageHeader::new("Post-Quantum Readiness")
            .compact()
            .subtitle("Checks SSH, OpenSSL, CLI tools, and project folders offline. Read-only and sends nothing.")
            .right(Btn::pair(
                Btn::v_primary("local-pqc-audit-run", scan_lbl, scan_dis, Self::trigger_offline_pqc_audit, cx),
                Btn::view("local-pqc-audit-folder", "Scan Folder…", Btn::Ghost, scan_dis, Self::trigger_offline_pqc_repo_scan, cx),
            ))
            .render(cx);
        let pqc_rep = render_pqc_report(
            &ui_ent,
            self.break_ui_mode(cx),
            os,
            narrow_320,
            sess.locked,
            cx,
        );
        let cb_opt = cookbook_id.as_deref().and_then(pqc_audit::lookup_cookbook);
        let form = form
            .standalone(pqc_hdr, cx)
            .standalone(pqc_rep, cx)
            .when_some(cb_opt, |f, cb| {
                f.standalone(render_pqc_cookbook(cb, sess.locked, cx), cx)
            });
        let probe = render_pqc_live_probe(&ui_ent, &sess, preview, cx);
        form.standalone(probe, cx).finish_scroll(cx)
    }

    pub(crate) fn render_local_datasets_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let policy = PackPolicy::from_session(self.session.read(cx));
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let pack_notice = RuntimePacksGlobal::notice(&self.window_id, cx);
        let mode = self.break_ui_mode(cx);
        let (mut levels, scroll, ret_link) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.offline_pack_levels.clone(),
                ui.packs_scroll.clone(),
                ui.return_deep_link,
            )
        };
        for (&id, disk) in &snap.dataset_installed {
            if let Some(lvl) = disk.level {
                levels.insert(id.to_owned(), lvl);
            }
        }
        let tor_ready = policy.downloads_allowed() && policy.tor_available;
        let connection = if policy.offline {
            "Offline session"
        } else if policy.profile == SecurityProfile::LocalOnly {
            "Local only"
        } else if tor_ready {
            "Tor available for private packs"
        } else {
            "Tor unavailable"
        };
        let packs = apply_packs_break_ui(
            build_categorized_offline_packs(
                &levels,
                &snap.card_meta,
                &snap.dataset_installed,
                &snap.statuses,
            ),
            mode,
        );
        let hdr = PageHeader::new("Offline Data")
            .subtitle("Datasets download directly from their publishers. Runtime packs are verified before use.")
            .posture(
                connection,
                if tor_ready { Badge::AnonymousTor } else { Badge::Neutral },
            )
            .right(Btn::v_ghost("local-pack-rescan-disk", "Rescan Disk", Self::rescan_runtime_packs_on_disk, cx))
            .render(cx);
        let hook = self
            .mount_runtime_packs_lifecycle_hook(cx)
            .into_any_element();
        let mut form = FormPageBuilder::new("local-offline-packs-page")
            .gap(12.)
            .standalone(hook, cx);
        if let Some((lbl, url)) = ret_link {
            let ret = self.render_return_banner(
                Some("local-packs-return-bar"),
                "local-packs-return-btn",
                lbl,
                url,
                true,
                cx,
            );
            form = form.standalone(ret, cx);
        }
        form = form.standalone(hdr, cx);
        if let Some(msg) = pack_notice {
            form = form.standalone(
                self.render_runtime_pack_notice_banner("local-pack-notice-dismiss", msg, cx),
                cx,
            );
        }
        if !policy.downloads_allowed() {
            let sw = render_inline_mode_switch_bar(
                "offline-packs-mode-switch",
                "Offline Pack installation",
                policy.profile,
                policy.offline,
                cx,
            );
            form = form.standalone(sw, cx);
        }
        if policy.profile == SecurityProfile::AnonCloud && !policy.offline {
            let (tone, title, body) = if tor_ready {
                (
                    Tone::InfoBlue,
                    "Anonymous Cloud Active · Runtime Packs Route Over Tor",
                    "All runtime pack downloads route strictly over Tor while Anonymous Cloud is active.",
                )
            } else {
                (
                    Tone::SecurityOrange,
                    "Start Tor to Install Runtime Packs in Anonymous Cloud",
                    "Clearnet downloads are blocked in Anonymous Cloud. \
                     Start Tor to install, or verify on-disk packs offline.",
                )
            };
            form = form.banner(tone, title, Some(body.into()), cx);
        }
        if packs.is_empty() || mode == BreakUiMode::Huge {
            let empty = (
                "offline-packs-empty",
                "No Offline Packs listed",
                "Optional packs stay hidden when empty or switch back to Live mode.",
                None,
            );
            let h = if narrow_320 { 118.0 } else { 86.0 };
            let list = render_virtual_or_empty(
                packs,
                empty,
                "offline-packs-huge-virtual",
                (h, 360.0),
                &scroll,
                cx,
                |_, p, _, _, cx| {
                    let q = Ui::quiet(Fmt::pick(p.requires_tor, "Over Tor", "Direct HTTPS"), cx);
                    vrow_line(
                        format!("pack-vrow-{}", p.id),
                        pack_title(p, &end(&p.name, 52), &p.size_label),
                        end(&p.summary, 110),
                        q,
                        cx,
                    )
                },
            );
            return form.standalone(list, cx).finish_scroll(cx);
        }
        let ro = self.service.has_external_readonly_host();
        for &group in OfflinePackGroup::ALL {
            if let Some(el) =
                render_offline_pack_group(group, &packs, &levels, &snap.statuses, policy, ro, cx)
            {
                form = form.standalone(el, cx);
            }
        }
        form.finish_scroll(cx)
    }

    fn trigger_legacy_chat_import(
        &mut self,
        path_override: String,
        kind_override: Option<LegacyStoreKind>,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let dir = (!path_override.trim().is_empty()).then(|| PathBuf::from(path_override.trim()));
        let dev = crate::updater::current_bundle_identity(cx).is_dev;
        let (svc, db_path) = (self.service.clone(), self.service.db_path());
        self.spawn_bg(
            (expected_svc_gen, true, |s| &mut s.legacy_import_gen),
            move |s| {
                s.legacy_import_running = true;
                s.legacy_import_error = None;
                s.legacy_import_report = None;
                s.status_notice = None;
            },
            move || {
                let dir = dir.or_else(|| dev.then(|| svc.data_dir()));
                if let Some(path) = &dir {
                    path.metadata()
                        .map_err(|err| LegacyImportError::Source(err.to_string()))?;
                }
                let source = LegacyChatSource::detect_for_dir(dir, kind_override, dev);
                svc.import_legacy_chat_history(&source, expected_svc_gen)
            },
            move |_, s, res, allowed, ui_cx| {
                s.legacy_import_running = false;
                if !allowed {
                    return;
                }
                match res {
                    Ok(rep) => {
                        crate::spheres::settings::reload_persisted_settings_if_healthy(
                            &db_path, ui_cx,
                        );
                        s.status_notice = Some(legacy_import_summary(&rep));
                        s.legacy_import_report = Some(rep);
                        s.legacy_import_error = None;
                    }
                    Err(err) => {
                        s.legacy_import_error = Some(err.to_string());
                        s.status_notice = Some(format!("Legacy chat import stopped: {err}"));
                    }
                }
            },
            cx,
        );
    }

    pub(crate) fn render_local_archive_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const KINDS: &[(Option<LegacyStoreKind>, &str)] = &[
            (None, "Auto-detect"),
            (
                Some(LegacyStoreKind::MacOsConversations),
                "macOS (.conversation)",
            ),
            (
                Some(LegacyStoreKind::WindowsLinuxSqlite),
                "Windows / Linux (SQLite)",
            ),
        ];
        const ARCHIVE_ACTIONS: &[(&str, &str, &str, &str, Btn)] = &[
            (
                "Export a Folder",
                "Set a passphrase and keep it for when you restore the files.",
                "archive-v2-export",
                "Export in Files & Search",
                Btn::Primary,
            ),
            (
                "Restore a Folder",
                "Enter the archive passphrase and choose where to create the new folder.",
                "archive-v2-restore",
                "Restore in Files & Search",
                Btn::Ghost,
            ),
        ];
        let ro = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (running, kind) = (ui.legacy_import_running, ui.legacy_import_kind);
        let (report, err, path_inp) = (
            ui.legacy_import_report.clone(),
            ui.legacy_import_error.clone(),
            ui.legacy_import_path_input.clone(),
        );
        let path_btn = path_inp.clone();
        let active_save = self.service.workspace_agent_snapshot().save_history_enabled;
        let def_dir = if crate::updater::current_bundle_identity(cx).is_dev {
            self.service.data_dir()
        } else {
            default_data_dir()
        };
        let def_dir = mid(&def_dir.display().to_string(), 62);
        let run_lbl = Fmt::pick(running, "Importing…", "Import chats");
        let mut form = page_form(
            "local-archive-page",
            "Backup, Restore & Chat Import",
            "Back up files from approved folders or import chats from Cloak 0.11.x.",
            Some((".cloaklibrary v1".into(), Badge::LocalOnly)),
            None,
            cx,
        )
        .section_sub(
            "legacy-chat-import-group",
            "Chats from Cloak 0.11.x",
            "Copies chats into encrypted storage. The originals stay untouched.",
            cx,
        )
        .row(self.local_choice_row(
            "Source format",
            "Choose a format or let Cloak detect it.",
            ("legacy-import-kind", KINDS, kind),
            |st, k| st.legacy_import_kind = k,
            cx,
        ))
        .when_some(path_inp, |f, inp| {
            f.input(
                "Source folder",
                format!("Default folder · {def_dir}"),
                "legacy-chat-import-path-input",
                &inp,
                false,
                cx,
            )
        })
        .view_action(
            "Chat history",
            "Keeps your current saving preference if you’ve set one.",
            (
                "legacy-chat-import-run-btn",
                run_lbl,
                Btn::Primary,
                running || ro,
            ),
            move |this, cx| this.trigger_legacy_chat_import(read_input_raw(&path_btn, cx), kind, cx),
            cx,
        )
        .when_some(err, |f, e| {
            f.banner(Tone::ErrorRed, "Legacy Import Error", Some(e.into()), cx)
        })
        .when_some(report, |f, r| {
            f.standalone(render_legacy_import_report(r, active_save, cx), cx)
        })
        .section_sub(
            "archive-v2-group",
            "Encrypted Folder Archives",
            "Each .cloaklibrary v1 archive contains only the indexed files from one approved folder.",
            cx,
        );
        for &(title, sub, id, lbl, btn_kind) in ARCHIVE_ACTIONS {
            form = form.view_action(
                title,
                sub,
                (id, lbl, btn_kind, ro),
                |this, cx| this.navigate_local_page(LocalPage::Library, cx),
                cx,
            );
        }
        form.finish_scroll(cx)
    }

    pub(crate) fn render_local_access_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let door = self.service.door_gateway_snapshot();
        let port = door.bound_port.unwrap_or(door.configured_port);
        let status = sess.door_status_label(door.paused, &door);
        page_form(
            "local-access-page",
            "Local Access",
            "Manage connections to this device.",
            None,
            None,
            cx,
        )
        .bare_section("local-access-group", cx)
        .sub(
            "Connected Apps",
            format!("{status} · 127.0.0.1:{port}"),
            Btn::pair(
                Btn::v_win_act(
                    "local-access-open-apps",
                    "Manage Apps",
                    Btn::Ghost,
                    |this, w, cx| this.select_sphere(crate::state::CloakSphere::Apps, w, cx),
                    cx,
                ),
                Btn::v_win_act(
                    "local-access-open-remote-hosts",
                    "Remote Hosts",
                    Btn::Ghost,
                    |this, w, cx| {
                        let _ = this.open_settings_at(SettingsAnchor::RemoteHosts, w, cx);
                    },
                    cx,
                ),
            ),
            cx,
        )
        .view_action(
            "Strict Offline Session",
            "Blocks all internet connections across models, packs, websites, and cloud services.",
            (
                "local-access-toggle-offline",
                Fmt::pick(
                    sess.offline_session_enforced,
                    "Turn Off Offline Session",
                    "Enable Strict Offline",
                ),
                Btn::Primary,
                sess.locked,
            ),
            |this, cx| {
                if this.local_action_generation(cx).is_none() {
                    return;
                }
                let next = !this.session.read(cx).offline_session_enforced;
                let _ = this
                    .service
                    .handle_lifecycle_event(LifecycleEvent::OfflineEnforced(next));
                this.refresh_all_stores(cx);
                cx.notify();
            },
            cx,
        )
        .finish_scroll(cx)
    }

    pub(crate) fn render_local_overview_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use cloak_preferences::PreferenceStatus::{Approved, Pending};
        const JUMPS: &[(&str, LocalPage)] = &[
            ("Open Models", LocalPage::Models),
            ("Open Benchmarks", LocalPage::Benchmarks),
            ("Open Private Inbox", LocalPage::Inbox),
            ("Open AI Profile", LocalPage::AiProfile),
            ("Open Backup & Legacy Import", LocalPage::Archive),
            ("Open Secrets & PQC", LocalPage::SecretsBroker),
            ("Open Offline Packs", LocalPage::Datasets),
        ];
        self.sync_private_inbox_from_disk(false, cx);
        self.sync_snapshots_from_disk(false, cx);
        let host = self.host_readonly.read(cx).host.clone();
        let prefs = self.service.preferences_snapshot();
        let grants = self
            .service
            .workspace_agent_snapshot()
            .grants
            .iter()
            .filter(|g| !g.revoked)
            .count();
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if !ui_ent.read(cx).local_models_dir_scanned {
            self.refresh_local_models_disk_status(cx);
        }
        let policy = PackPolicy::from_session(self.session.read(cx));
        let p_snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let mode = self.break_ui_mode(cx);
        let (cat_len, [inst_m, inst_p, inbox_n, snap_n, pref_n, guide_n]) = {
            let ui = ui_ent.read(cx);
            let catalog = build_local_model_catalog(
                &host.local_models,
                &ui.observed_model_statuses,
                &detect_host_hardware(),
            );
            let counts = match mode {
                BreakUiMode::Empty => [0; 6],
                BreakUiMode::One => [1; 6],
                BreakUiMode::Huge => [42, 12, 1_284, 1_024, 1_024, 64],
                _ => [
                    catalog.iter().filter(|m| m.installed).count(),
                    p_snap
                        .dataset_installed
                        .values()
                        .filter(|d| d.complete)
                        .count()
                        + p_snap.statuses.values().filter(|s| s.is_on_disk()).count(),
                    ui.inbox_items
                        .iter()
                        .filter(|i| i.status == "Inbox")
                        .count(),
                    ui.snapshots.len(),
                    prefs.items.iter().filter(|i| i.status == Approved).count(),
                    prefs.guides.iter().filter(|g| g.status == Approved).count(),
                ],
            };
            (catalog.len(), counts)
        };
        let mut ai_sub = plural(guide_n, "optional guide", "optional guides");
        if mode == BreakUiMode::Normal {
            let pending_n = prefs.items.iter().filter(|i| i.status == Pending).count()
                + prefs.guides.iter().filter(|g| g.status == Pending).count();
            if pending_n > 0 {
                ai_sub = format!("{ai_sub} · {pending_n} pending");
            }
            if (pref_n > 0 || guide_n > 0)
                && !prefs.chat_personalization_enabled
                && !prefs.agent_personalization_enabled
            {
                ai_sub.push_str(" · Off");
            }
        }
        let metrics = [
            (
                "Local Models",
                inst_m.to_string(),
                format!("{cat_len} cataloged"),
            ),
            ("AI Profile", pref_n.to_string(), ai_sub),
            (
                "Project Grants",
                grants.to_string(),
                plural(snap_n, "snapshot", "snapshots"),
            ),
            (
                "Private Inbox",
                inbox_n.to_string(),
                format!("{} active", plural(inst_p, "pack", "packs")),
            ),
        ];
        let jumps = Ui::bar().children(JUMPS.iter().enumerate().map(|(ix, &(lbl, target))| {
            Ui::bar()
                .gap_0()
                .child(Btn::v_ghost(
                    format!("overview-jump-{ix}"),
                    lbl,
                    move |t, cx| t.navigate_local_page(target, cx),
                    cx,
                ))
                .children(
                    super::registry::page_spec(target)
                        .value_card()
                        .map(|c| c.info_button()),
                )
        }));
        let sub = "Unified readiness across all 7 Local pillars on this device.";
        page_form(
            "local-overview-page",
            "Local Workspace Summary",
            sub,
            None,
            None,
            cx,
        )
        .standalone(MetricStrip::tuples(metrics, cx), cx)
        .standalone(jumps, cx)
        .finish_scroll(cx)
    }

    pub(crate) fn trigger_offline_pqc_audit(&mut self, cx: &mut Context<Self>) {
        if let Some(expected_svc_gen) = self.local_action_generation(cx) {
            self.start_offline_pqc_scan(None, expected_svc_gen, cx);
        }
    }

    fn trigger_offline_pqc_repo_scan(&mut self, cx: &mut Context<Self>) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder to audit offline".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(mut paths))) = picker.await
                && let Some(path) = paths.pop()
            {
                let _ = weak.update(cx, |this, cx| {
                    if this.local_action_generation(cx) == Some(expected_svc_gen) {
                        this.start_offline_pqc_scan(Some(path), expected_svc_gen, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn start_offline_pqc_scan(
        &self,
        folder: Option<PathBuf>,
        expected_svc_gen: u64,
        cx: &mut Context<Self>,
    ) {
        self.spawn_bg(
            (expected_svc_gen, true, |s| &mut s.pqc_audit_gen),
            |s| {
                s.pqc_audit_running = true;
                s.pqc_audit_error = None;
            },
            move || match folder {
                Some(path) => pqc_audit::scan_repo(&path),
                None => Ok(pqc_audit::scan_machine()),
            },
            |_, s, res, allowed, _| {
                s.pqc_audit_running = false;
                if allowed {
                    match res {
                        Ok(report) => {
                            s.pqc_audit_report = Some(report);
                            s.pqc_audit_error = None;
                            s.status_notice =
                                Some("Offline Post-Quantum Audit complete (0 bytes sent).".into());
                        }
                        Err(err) => s.pqc_audit_error = Some(err.to_string()),
                    }
                }
            },
            cx,
        );
    }

    fn trigger_pqc_tls_probe(&mut self, cx: &mut Context<Self>) {
        let (Some(expected_svc_gen), Ok(live)) =
            (self.local_action_generation(cx), self.service.snapshot())
        else {
            return;
        };
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (host, probe_tor) = (
            read_input_raw(&ui.pqc_probe_host_input, cx)
                .trim()
                .to_owned(),
            ui.pqc_probe_via_tor,
        );
        if host.is_empty() {
            return self.update_local_ui(cx, |s| {
                s.pqc_probe_result = None;
                s.pqc_probe_error = Some("Enter a plain public domain such as example.com.".into());
            });
        }
        let (exp_p, exp_off, exp_ep) = (
            live.security_profile,
            live.offline_session_enforced,
            live.policy_epoch,
        );
        let exp_tor = exp_p == SecurityProfile::AnonCloud || probe_tor;
        let (tor_avail, svc) = (live.tor_available, self.service.clone());
        self.spawn_bg(
            (expected_svc_gen, true, |s| &mut s.pqc_probe_gen),
            |s| {
                s.invalidate_pqc_probe();
                s.pqc_probe_running = true;
            },
            move || {
                let req = PqcTlsProbeRequest {
                    host,
                    port: Some(443),
                    security_profile: exp_p,
                    offline_session_enforced: exp_off,
                    via_tor: exp_tor,
                    tor_socks_proxy: exp_tor
                        .then(|| svc.discover_managed_tor_endpoint(tor_avail))
                        .flatten(),
                };
                pqc_audit::probe_tls_endpoint(&req).map_err(|e| e.to_string())
            },
            move |this, s, res, allowed, _| {
                s.pqc_probe_running = false;
                let same = allowed
                    && this.service.snapshot().is_ok_and(|n| {
                        n.security_profile == exp_p
                            && n.offline_session_enforced == exp_off
                            && n.policy_epoch == exp_ep
                    });
                if same && (exp_p == SecurityProfile::AnonCloud || s.pqc_probe_via_tor) == exp_tor {
                    match res {
                        Ok(r) => s.pqc_probe_result = Some(r),
                        Err(e) => s.pqc_probe_error = Some(e),
                    }
                }
            },
            cx,
        );
    }
}

fn render_broker_policy_sections(
    form: FormPageBuilder,
    b: Option<&SecretsBrokerRuntimeSnapshot>,
    ed: &SecretsBrokerEditor,
    meta: (bool, &str),
    ui: &BrokerUi<'_, '_>,
) -> FormPageBuilder {
    const CACHE_TTLS: &[(u64, &str)] = &[
        (0, "Ask each time"),
        (300, "5m"),
        (900, "15m"),
        (3600, "1h"),
    ];
    const SSH_MAX: &[(usize, &str)] = &[(0, "Off"), (15, "15m"), (30, "30m"), (60, "60m")];
    let (running, os) = meta;
    let def_up = match os {
        "macos" => "~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock",
        "windows" => r"\\.\pipe\openssh-ssh-agent",
        _ => "~/.1password/agent.sock",
    };
    let b_mid = |get: fn(&SecretsBrokerRuntimeSnapshot) -> &str, fb, n| mid(b.map_or(fb, get), n);
    let pid_badge = match b.and_then(|s| s.pid) {
        Some(pid) if running => format!("Running · PID {pid}"),
        _ => "Stopped".into(),
    };
    let (up_avail, op_path) = (
        b.is_some_and(|s| s.upstream_agent_available),
        b.and_then(|s| s.op_cli_path.as_deref()),
    );
    let up_lbl = match (up_avail, op_path.is_some()) {
        (true, true) => "Agent & op detected",
        (true, false) => "SSH Agent detected",
        (false, true) => "1Password CLI detected",
        (false, false) => "Not detected",
    };
    let (git_only, cfg_keys) = (
        b.is_some_and(|s| s.git_signing_only),
        b.map_or(0, |s| s.configured_ssh_keys_count),
    );
    let (sign_lbl, sign_sub) = if cfg_keys == 0 {
        (
            "No SSH Keys Configured",
            "0 SSH keys configured in policy.json (all SSH keys are blocked by default). \
             Add SSH key names below before toggling Git Signing Only."
                .into(),
        )
    } else {
        (
            Fmt::pick(git_only, "Git Signing Only: ON", "Git Signing Only: OFF"),
            format!(
                "Applies to all {} in policy.json (blocks remote login and revokes active approvals on change).",
                plural(cfg_keys, "configured SSH key", "configured SSH keys")
            ),
        )
    };
    let approvals = b.map(|s| s.active_approvals.as_slice()).unwrap_or_default();
    let (dis, ed_r) = (ui.dis, ui.ed.clone());
    let mut form = form
        .bare_section("secrets-broker-policy-group", ui.cx)
        .sub(
            "Broker Socket Lifecycle & Active Approvals",
            format!(
                "Secrets socket: {} · SSH agent socket: {} · {} active timed {}",
                b_mid(
                    |s| &s.secrets_socket_path,
                    "<data_dir>/op-broker/secrets.sock",
                    48
                ),
                b_mid(
                    |s| &s.agent_socket_path,
                    "<data_dir>/op-broker/agent.sock",
                    48
                ),
                approvals.len(),
                Fmt::pick(approvals.len() == 1, "approval", "approvals")
            ),
            priv_pill(&pid_badge, running, ui.cx),
            ui.cx,
        )
        .sub(
            "Upstream SSH Agent & 1Password CLI (op)",
            format!(
                "Agent ({}): {} · 1Password CLI: {}",
                friendly_os_name(os),
                b_mid(|s| &s.upstream_agent_path, def_up, 48),
                op_path.map_or_else(|| "Not detected".into(), |p| mid(p, 36))
            ),
            priv_pill(up_lbl, up_avail || op_path.is_some(), ui.cx),
            ui.cx,
        )
        .sub(
            "Git Signing Only Guard (policy.json)",
            sign_sub,
            ui.act(
                "secrets-git-signing-only",
                sign_lbl,
                Btn::active_kind(git_only),
                dis || cfg_keys == 0,
                BrokerAction::GitSigningOnly(!git_only),
            ),
            ui.cx,
        )
        .kv(
            "Pinned known_hosts & Secret-Free Audit Log",
            format!(
                "Hostbound OpenSSH 8.9+ verification · {} pinned · {}",
                plural(b.map_or(0, |s| s.known_hosts_count), "host", "hosts"),
                b_mid(
                    |s| &s.known_hosts_path,
                    "<data_dir>/op-broker/known_hosts",
                    52
                )
            ),
            plural(
                b.map_or(0, |s| s.recent_audit.len()),
                "audit entry",
                "audit entries",
            ),
            ui.cx,
        )
        .section_sub(
            "secrets-broker-policy-editor",
            "Policy Editor (policy.json)",
            "Configure allowed 1Password vaults, SSH key names, and approval TTLs. \
             Saving writes policy.json (0600) and revokes active approvals.",
            ui.cx,
        )
        .row(Ui::padded(Ui::input_bar(
            "secrets-host-label-bar",
            Some(&ed.host_label),
            Btn::v_win(
                "secrets-policy-reload",
                "Reload",
                Btn::Ghost,
                dis,
                move |this, _, cx| {
                    ed_r.update(cx, |e, _| e.hydrated_once = false);
                    this.run_secrets_broker_action(BrokerAction::Refresh, cx);
                },
                ui.cx,
            ),
        )))
        .field_strip([
            flex_in("secrets-vaults-input", 180., &ed.vaults, dis),
            flex_in("secrets-ssh-keys-input", 180., &ed.ssh_keys, dis),
        ])
        .row(ui.choices(
            "Secret cache TTL",
            ("secrets-cache-ttl", CACHE_TTLS, ed.approval_cache_seconds),
            |e, v| e.approval_cache_seconds = v,
        ))
        .row(ui.choices(
            "Max timed SSH approval",
            ("secrets-ssh-max", SSH_MAX, ed.ssh_approval_max_minutes),
            |e, v| e.ssh_approval_max_minutes = v,
        ))
        .action_bar(
            ActionBar::new("secrets-policy-actions")
                .secondary(ui.ed_mut(
                    "secrets-editor-git-only",
                    Fmt::pick(
                        ed.git_signing_only,
                        "Git Signing Only: ON",
                        "Git Signing Only: OFF",
                    ),
                    Btn::active_kind(ed.git_signing_only),
                    dis,
                    |e| e.git_signing_only = !e.git_signing_only,
                ))
                .primary(ui.ed_act(
                    "secrets-policy-save",
                    "Save Policy",
                    Btn::Primary,
                    dis,
                    |e, cx| BrokerAction::SavePolicy(e.policy_update(cx)),
                )),
            ui.cx,
        );
    if !approvals.is_empty() {
        form = form.section_sub(
            "secrets-broker-approvals-card",
            format!("Active Timed Approvals ({})", approvals.len()),
            "Hostbound SSH approvals currently cached in memory.",
            ui.cx,
        );
        for (ix, ap) in approvals.iter().enumerate() {
            form = form.sub(
                format!("{} ({}s left)", ap.hosts.join(", "), ap.seconds_left),
                format!("Keys: {} · {}", ap.keys.join(", "), ap.why),
                ui.act(
                    format!("secrets-revoke-approval-{ix}"),
                    "Revoke",
                    Btn::Danger,
                    dis,
                    BrokerAction::RevokeApproval(ap.id.clone()),
                ),
                ui.cx,
            );
        }
    }
    form
}

fn render_broker_remote_sections(
    form: FormPageBuilder,
    b: Option<&SecretsBrokerRuntimeSnapshot>,
    ed: &SecretsBrokerEditor,
    sess: &AppSession,
    ui: &BrokerUi<'_, '_>,
) -> FormPageBuilder {
    let rem_blk = posture_block(
        sess,
        sess.security_profile.allows_cloud_integrations(),
        [
            "Unlock Cloak before using remote SSH broker actions.",
            "Offline Session blocks outbound SSH connections and host-key scans.",
            "Remote SSH setup and reverse tunnels require Private cloud in Settings -> General.",
        ],
    );
    let (dis, rem_dis) = (ui.dis, ui.dis || rem_blk.is_some());
    let local_cli = b.is_some_and(|s| s.local_cli_installed);
    let t_state = b.map_or("stopped", |s| s.tunnel_state.as_str());
    let t_badge = match (t_state, b.and_then(|s| s.tunnel_host.as_deref())) {
        ("running", Some(h)) => format!("Running · {h}"),
        ("connecting", Some(h)) => format!("Connecting · {h}"),
        ("retrying", Some(h)) => format!("Retrying · {h}"),
        ("error", _) => "Error".into(),
        _ => "Stopped".into(),
    };
    let snippet = b
        .map(|s| s.agent_instructions_snippet.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| cloak_core::secrets_broker::AGENT_INSTRUCTIONS_SNIPPET.into());
    let b_tun = if t_state != "stopped" {
        ui.act(
            "secrets-tunnel-stop",
            "Disconnect Tunnel",
            Btn::Danger,
            dis,
            BrokerAction::StopTunnel,
        )
    } else {
        ui.ed_act(
            "secrets-tunnel-start",
            "Connect Tunnel",
            Btn::Primary,
            rem_dis,
            |e, cx| BrokerAction::StartTunnel(read_ed(&e.remote_host, cx)),
        )
    };
    let ed_kh = ui.ed.clone();
    let pin_btn = Btn::v_win(
        "secrets-known-host-pin",
        "Scan & Pin",
        Btn::Primary,
        dis,
        move |this, _, cx| {
            let e = ed_kh.read(cx);
            let (alias, address, port_s) = (
                read_ed(&e.kh_alias, cx),
                read_ed(&e.kh_addr, cx),
                read_ed(&e.kh_port, cx),
            );
            let port = match port_s.trim() {
                "" => Ok(None),
                s => s
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p >= 1)
                    .map(Some)
                    .ok_or("Enter a valid TCP port between 1 and 65535."),
            };
            match port {
                Ok(port) => this.run_secrets_broker_action(
                    BrokerAction::AddKnownHost {
                        alias,
                        address,
                        port,
                    },
                    cx,
                ),
                Err(msg) => this.set_local_status_notice(msg.into(), cx),
            }
        },
        ui.cx,
    );
    let known_hosts = b.map(|s| s.known_hosts.as_slice()).unwrap_or_default();
    let recent_audit = b.map(|s| s.recent_audit.as_slice()).unwrap_or_default();
    let mut form = form
        .section_sub(
            "secrets-broker-remote-card",
            "Local CLI, Agent Snippet & Reverse SSH Tunnel",
            "Install op-remote + git-ssh-sign locally (~/.local/bin) or on a remote SSH \
             host, then forward broker sockets over a supervised reverse SSH (-R) tunnel.",
            ui.cx,
        )
        .sub(
            "Local Agent CLI (~/.local/bin/op-remote & git-ssh-sign)",
            Fmt::pick(
                local_cli,
                "Installed and linked to ~/.op-broker sockets.",
                "Not installed yet. Install once so local coding agents can invoke op-remote.",
            ),
            Ui::row_wrap()
                .child(ui.act(
                    "secrets-install-local-cli",
                    Fmt::pick(local_cli, "Reinstall Local CLI", "Install Local CLI"),
                    Btn::Ghost,
                    dis,
                    BrokerAction::InstallLocalCli,
                ))
                .child(copy_btn(
                    "secrets-copy-agent-snippet",
                    "Copy Agent Instructions",
                    snippet.clone(),
                    "Copied op-broker agent instructions to clipboard.",
                    sess.locked,
                    ui.cx,
                ))
                .child(
                    ui.ed_mut(
                        "secrets-toggle-agent-snippet",
                        Fmt::pick(ed.show_agent_snippet, "Hide Snippet", "Show Snippet"),
                        Btn::active_kind(ed.show_agent_snippet),
                        false,
                        |e| e.show_agent_snippet = !e.show_agent_snippet,
                    )
                    .toggled(ed.show_agent_snippet),
                ),
            ui.cx,
        )
        .when(ed.show_agent_snippet, |f| {
            f.row(Ui::padded(Ui::selectable_mono(
                "secrets-agent-snippet-box",
                snippet,
                ui.cx,
            )))
        })
        .when_some(rem_blk, |f, r| {
            f.row(
                PostureBanner::new(
                    Tone::Neutral,
                    "Remote SSH Actions Restricted by Privacy Posture",
                )
                .body(r)
                .padded(ui.cx),
            )
        })
        .sub(
            "Reverse SSH Tunnel Status",
            b.and_then(|s| s.tunnel_detail.clone()).unwrap_or_else(|| {
                "Forwards secrets.sock and agent.sock to <host>:~/.op-broker/.".into()
            }),
            priv_pill(&t_badge, t_state == "running", ui.cx),
            ui.cx,
        )
        .row(Ui::padded(Ui::input_bar(
            "secrets-remote-host-bar",
            Some(&ed.remote_host),
            Btn::pair(
                ui.ed_act(
                    "secrets-install-remote-cli",
                    "Install Remote CLI",
                    Btn::Ghost,
                    rem_dis,
                    |e, cx| BrokerAction::InstallRemoteCli(read_ed(&e.remote_host, cx)),
                ),
                b_tun,
            ),
        )))
        .section_sub(
            "secrets-broker-known-hosts-card",
            format!("Pinned SSH Hosts ({})", known_hosts.len()),
            "Pin ssh-ed25519 host keys so OpenSSH 8.9+ hostbound SSH requests verify the \
             exact destination host before prompting.",
            ui.cx,
        )
        .field_strip([
            flex_in("secrets-kh-alias", 120., &ed.kh_alias, dis),
            flex_in("secrets-kh-addr", 140., &ed.kh_addr, dis),
            div()
                .w(px(92.))
                .flex_shrink_0()
                .child(Ui::flex_input("secrets-kh-port", 60., &ed.kh_port, dis))
                .into_any_element(),
            pin_btn.into_any_element(),
        ]);
    for (ix, kh) in known_hosts.iter().enumerate() {
        form = form.sub(
            format!("{} · {}", kh.alias, kh.key_type),
            kh.fingerprint.clone(),
            ui.act(
                format!("secrets-remove-known-host-{ix}"),
                "Remove",
                Btn::Ghost,
                dis,
                BrokerAction::RemoveKnownHost(kh.alias.clone()),
            ),
            ui.cx,
        );
    }
    if !recent_audit.is_empty() {
        form = form.section_sub(
            "secrets-broker-audit-card",
            format!("Recent Broker Audit ({})", recent_audit.len()),
            "Secret-free rotating audit.log (owner-only 0600).",
            ui.cx,
        );
        for (ix, e) in recent_audit.iter().take(6).enumerate() {
            let line = format!(
                "[{}] {} · {} · {} ({})",
                e.ts, e.kind, e.decision, e.summary, e.host
            );
            form = form.row(div().px_3().py_1p5().child(Ui::selectable_mono(
                format!("secrets-audit-row-{ix}"),
                line,
                ui.cx,
            )));
        }
    }
    form
}

fn render_inbox_detail_card(
    entry: LocalInboxEntry,
    locked: bool,
    cx: WinCx<'_, '_>,
) -> Stateful<Div> {
    let mut sub = format!("{} · {}", entry.source_label, entry.created_at);
    if !entry.promoted_to.is_empty() {
        sub.push_str(&format!(" · Promoted: {}", entry.promoted_to.join(", ")));
    }
    let copy = copy_btn(
        "inbox-detail-copy",
        "Copy Full Text",
        entry.content.clone(),
        "Copied Private Inbox note to clipboard.",
        locked,
        cx,
    );
    let close = Btn::v_ghost(
        "inbox-detail-close",
        "Close",
        |this, cx| this.update_local_ui(cx, |s| s.inbox_selected_id = None),
        cx,
    );
    Ui::titled_card(
        "inbox-selected-detail-card",
        format!("{} · {}", entry.title, entry.status),
        Some(sub.into()),
        None,
        cx,
    )
    .child(Ui::inset_text(entry.content, false, cx))
    .child(Btn::pair(copy, close))
}

fn render_inbox_row(
    item: &LocalInboxEntry,
    narrow_320: bool,
    selected_id: Option<&str>,
    locked: bool,
    read_only: bool,
    cx: WinRef<'_, '_>,
) -> Stateful<Div> {
    use InboxMutation::{Delete, Promote, SetStatus};
    use PrivateInboxStatus::{Archived, Inbox, Triaged};

    let (id, is_open) = (&item.id, selected_id == Some(item.id.as_str()));
    let next_st = if item.status == "Inbox" {
        Triaged
    } else {
        Inbox
    };
    let ops = [
        (
            true,
            "handle",
            Fmt::pick(item.status == "Inbox", "Mark Handled", "Reopen"),
            Btn::Ghost,
            false,
            SetStatus(next_st),
        ),
        (
            item.status != "Archived",
            "archive",
            "Archive",
            Btn::Ghost,
            false,
            SetStatus(Archived),
        ),
        (
            true,
            "promote",
            Fmt::pick(item.promoted, "Promoted", "Promote"),
            Btn::Primary,
            item.promoted,
            Promote(safe_library_slug(&item.title)),
        ),
        (true, "delete", "Delete", Btn::Danger, false, Delete),
    ];
    let id_open = id.clone();
    let actions = Ui::row_wrap()
        .gap_1()
        .w_full()
        .child(Btn::v_win_act(
            format!("inbox-open-{id}"),
            Fmt::pick(is_open, "Hide", "Open"),
            Btn::Ghost,
            move |this, _, cx| {
                this.update_local_ui(cx, |s| toggle_opt(&mut s.inbox_selected_id, &id_open));
            },
            cx,
        ))
        .child(copy_btn(
            format!("inbox-copy-{id}"),
            "Copy",
            item.content.clone(),
            "Copied Private Inbox item to clipboard.",
            locked,
            cx,
        ))
        .children(ops.into_iter().filter(|(show, ..)| *show).map(
            |(_, pre, lbl, kind, extra_dis, op)| {
                let row_id = id.clone();
                Btn::v_win(
                    format!("inbox-{pre}-{id}"),
                    lbl,
                    kind,
                    read_only || !item.is_live || extra_dis,
                    move |this, _, cx| this.apply_inbox_mutation(&row_id, op.clone(), cx),
                    cx,
                )
            },
        ));
    let full_title = format!("{} · {}", collapse_ws(&item.title), item.status);
    let full_sub = format!(
        "{} · {} · {}",
        collapse_ws(&item.preview),
        collapse_ws(&item.source_label),
        collapse_ws(&item.created_at)
    );
    let row_id = format!("inbox-row-{id}");
    if narrow_320 {
        return Row::new(end(&full_title, 48))
            .subtitle(end(&full_sub, 84))
            .stacked(true)
            .trailing(actions)
            .render(cx)
            .id(row_id)
            .border_b_1()
            .border_color(cx.theme().border);
    }
    vrow_line(
        row_id,
        end(&full_title, 64),
        end(&full_sub, 110),
        actions,
        cx,
    )
}

fn pqc_status(status: PqcStatus) -> (&'static str, Badge) {
    match status {
        PqcStatus::UpgradeRecommended => ("Upgrade", Badge::Caution),
        PqcStatus::ManualCheck => ("Check", Badge::Neutral),
        PqcStatus::QuantumReady => ("Ready", Badge::LocalOnly),
    }
}

fn pqc_actions(f: &PqcFinding, compact: bool, locked: bool, cx: WinRef<'_, '_>) -> Div {
    let ((lbl, tone), tech) = (pqc_status(f.status), f.cookbook_id.clone());
    let g_cb = cx.listener(move |this, _, _, cx| {
        this.update_local_ui(cx, |s| toggle_opt(&mut s.pqc_selected_cookbook, &tech))
    });
    let mut row = Ui::row_wrap().child(StatusPill::privacy(lbl, tone, cx));
    if !f.verify_command.is_empty() {
        let c_lbl = Fmt::pick(compact, "Copy", "Copy verify");
        row = row.child(copy_btn(
            format!("local-pqc-copy-{}", f.id),
            c_lbl,
            f.verify_command.clone(),
            "Copied verification command.",
            locked,
            cx,
        ));
    }
    row.child(Btn::act(
        format!("local-pqc-guide-{}", f.id),
        "Guide",
        Btn::Ghost,
        g_cb,
    ))
}

fn render_pqc_report(
    ui_ent: &Entity<LocalUiState>,
    mode: BreakUiMode,
    os: &str,
    narrow_320: bool,
    locked: bool,
    cx: WinCx<'_, '_>,
) -> Div {
    let ui = ui_ent.read(cx);
    let (err, running, show_unused) = (
        ui.pqc_audit_error.clone(),
        ui.pqc_audit_running,
        ui.pqc_show_not_in_use,
    );
    let (live_rep, scroll) = (ui.pqc_audit_report.clone(), ui.pqc_scroll.clone());
    let mut body = Ui::col().when_some(err, |el, e| {
        el.child(PostureBanner::note(Tone::ErrorRed, "Scan stopped", e, cx).id("local-pqc-error"))
    });
    let Some(rep) = pqc_report_for_mode(live_rep, mode) else {
        let fb = if running {
            Ui::quiet("Scanning locally (offline, read-only)…", cx).into_any_element()
        } else {
            EmptyState::new(
                "pqc-audit-empty",
                "Not scanned yet",
                "Audits run locally on this device and send nothing over the network.",
            )
            .render(cx)
            .into_any_element()
        };
        return body.child(fb);
    };
    let target = if rep.mode == PqcAuditMode::OfflineMachine {
        Fmt::pick(os == "macos", "This Mac", "This Device").to_owned()
    } else {
        rep.target_label
    };
    let s = &rep.summary;
    let mut details = vec![target.clone(), rep.platform];
    for (n, sg, pl) in [
        (s.files_scanned, "file scanned", "files scanned"),
        (s.symlinks_skipped, "symlink skipped", "symlinks skipped"),
    ] {
        if n > 0 {
            details.push(plural(n, sg, pl));
        }
    }
    details.push(format!("{} bytes sent", s.bytes_sent));
    let metrics = [
        (
            "Needs Upgrade",
            s.upgrade_recommended.to_string(),
            "Classical defaults or pins",
        ),
        (
            "Manual Check",
            s.manual_check.to_string(),
            "Review version or vendor",
        ),
        (
            "Quantum-Ready",
            s.quantum_ready.to_string(),
            "Hybrid ML-KEM capable",
        ),
    ];
    body = body
        .child(MetricStrip::tuples(metrics, cx))
        .child(Ui::quiet(details.join(" · "), cx));
    let findings = rep.findings;
    let count = findings.len();
    let row = move |f: &PqcFinding, cx: WinRef<'_, '_>| {
        let t = if f.owner == "vendor" {
            format!("{} · Vendor-managed", f.title)
        } else {
            f.title.clone()
        };
        (
            t,
            format!("{} — {}", f.evidence, f.summary),
            pqc_actions(f, count > 8, locked, cx),
        )
    };
    body = if count == 0 {
        body.child(Ui::quiet(
            format!("No cryptographic findings detected in {target}."),
            cx,
        ))
    } else if count > 8 {
        let h = if narrow_320 { 118.0 } else { 86.0 };
        body.child(render_virtual_rows(
            "local-pqc-virtual",
            count,
            h,
            320.0,
            &scroll,
            cx,
            move |_, ix, _, cx| {
                let f = &findings[ix];
                let (t, sub, acts) = row(f, cx);
                vrow_line(
                    format!("pqc-row-{}", f.id),
                    format!("{} · {t}", pqc_status(f.status).0),
                    sub,
                    acts,
                    cx,
                )
            },
        ))
    } else {
        let rows: Vec<_> = findings
            .iter()
            .map(|f| {
                let (t, sub, acts) = row(f, cx);
                Row::sub(t, sub, acts, cx)
            })
            .collect();
        body.child(Ui::group_rows("local-pqc-findings-group", rows, cx))
    };
    if !rep.not_in_use.is_empty() {
        let tog = ui_toggle(
            "local-pqc-not-in-use",
            "Not installed",
            show_unused,
            |s| s.pqc_show_not_in_use = !s.pqc_show_not_in_use,
            cx,
        );
        body = body.child(tog).when(show_unused, |el| {
            el.child(Ui::quiet(rep.not_in_use.join(" · "), cx))
        });
    }
    let (url, license) = pqc_audit::catalog_attribution();
    body.children(rep.notes.into_iter().map(|n| Ui::quiet(n, cx)))
        .child(render_wrapped_url_row(
            "local-pqc-attribution",
            &format!("Inspired by ({license} License)"),
            url,
            cx,
        ))
}

fn render_pqc_cookbook(cb: PqcCookbookEntry, locked: bool, cx: WinRef<'_, '_>) -> Stateful<Div> {
    Ui::titled_card(
        "local-pqc-cookbook-card",
        cb.title,
        Some(
            format!(
                "Read-only guide · {} -> {}",
                cb.problem_algorithm, cb.solution_algorithm
            )
            .into(),
        ),
        None,
        cx,
    )
    .child(Ui::inset_text(cb.summary, false, cx))
    .children(
        cb.steps
            .iter()
            .enumerate()
            .map(|(i, s)| Ui::quiet(format!("{}. {s}", i + 1), cx)),
    )
    .when(!cb.verify_command.is_empty(), |card| {
        card.child(Ui::selectable_mono(
            "local-pqc-cookbook-cmd",
            cb.verify_command.clone(),
            cx,
        ))
        .child(copy_btn(
            "local-pqc-cookbook-copy",
            "Copy Verify Command",
            cb.verify_command,
            "Copied verification command.",
            locked,
            cx,
        ))
    })
    .children(
        cb.quiet_failures
            .into_iter()
            .map(|n| Ui::quiet(format!("Watch out: {n}"), cx)),
    )
    .children(
        cb.sources.iter().enumerate().map(|(i, url)| {
            render_wrapped_url_row(format!("local-pqc-source-{i}"), "Source", url, cx)
        }),
    )
    .child(Btn::v_win_act(
        "local-pqc-cookbook-close",
        "Close",
        Btn::Ghost,
        |this, _, cx| this.update_local_ui(cx, |s| s.pqc_selected_cookbook = None),
        cx,
    ))
}

fn render_pqc_live_probe(
    ui_ent: &Entity<LocalUiState>,
    sess: &AppSession,
    preview: bool,
    cx: WinRef<'_, '_>,
) -> Div {
    let ui = ui_ent.read(cx);
    let exp = ui.pqc_show_live_probe;
    let tog_lbl = Fmt::pick(
        exp,
        "Hide Live Website Check (TLS)",
        "Optional: Check a Live Website (TLS)",
    );
    let body = Ui::col().child(ui_toggle(
        "local-pqc-show-probe",
        tog_lbl,
        exp,
        |s| s.pqc_show_live_probe = !s.pqc_show_live_probe,
        cx,
    ));
    if !exp {
        return body;
    }
    let tor_req = sess.security_profile == SecurityProfile::AnonCloud;
    let blocked = posture_block(
        sess,
        sess.security_profile != SecurityProfile::LocalOnly,
        [
            "Unlock Cloak to check a live website.",
            "Disabled while Offline Session is active.",
            "Disabled in Local only mode. Offline device and folder audits remain available.",
        ],
    )
    .or_else(|| {
        (tor_req && !sess.tor_available)
            .then_some("Start Tor first to check a live website in Anonymous cloud mode.")
    });
    if let Some(reason) = blocked {
        return body.child(PostureBanner::note(
            Tone::Neutral,
            "Live Website Check Unavailable",
            reason,
            cx,
        ));
    }
    let check_btn = Btn::of(
        "local-pqc-probe-run",
        Fmt::pick(ui.pqc_probe_running, "Checking…", "Check Endpoint"),
        Btn::Primary,
        ui.pqc_probe_running || sess.locked || preview,
        cx.listener(|this, _, _, cx| this.trigger_pqc_tls_probe(cx)),
    );
    let route = if tor_req {
        Ui::row_wrap().child(StatusPill::privacy("Tor required", Badge::AnonymousTor, cx))
    } else {
        Ui::row_wrap().child(ui_toggle(
            "local-pqc-probe-tor",
            Fmt::pick(
                ui.pqc_probe_via_tor,
                "Route via Tor: ON",
                "Route via Tor: OFF",
            ),
            ui.pqc_probe_via_tor,
            |s| {
                s.pqc_probe_via_tor = !s.pqc_probe_via_tor;
                s.invalidate_pqc_probe();
            },
            cx,
        ))
    };
    let hint = "Tests whether a public HTTPS host negotiates TLS 1.3 hybrid X25519MLKEM768. \
                Private and loopback addresses are blocked.";
    body.child(Ui::input_bar(
        "local-pqc-probe-bar",
        ui.pqc_probe_host_input.as_ref(),
        check_btn,
    ))
    .child(route)
    .child(Ui::quiet(hint, cx))
    .when_some(ui.pqc_probe_error.clone(), |el, e| {
        el.child(PostureBanner::note(
            Tone::ErrorRed,
            "Endpoint check failed",
            e,
            cx,
        ))
    })
    .when_some(ui.pqc_probe_result.as_ref(), |el, r| {
        el.child(Row::sub(
            format!("{}:{} · {}", r.host, r.port, r.route_label),
            r.summary.clone(),
            pqc_actions(&r.finding, false, sess.locked, cx),
            cx,
        ))
    })
}

fn pack_title(pack: &CategorizedOfflinePack, name: &str, detail: &str) -> String {
    format!(
        "{name} · {}/{} files · {detail}",
        pack.installed_files, pack.total_files
    )
}

fn render_offline_pack_group(
    group: OfflinePackGroup,
    packs: &[CategorizedOfflinePack],
    pack_levels: &BTreeMap<String, u8>,
    statuses: &BTreeMap<&'static str, RuntimePackStatus>,
    policy: PackPolicy,
    read_only: bool,
    cx: WinCx<'_, '_>,
) -> Option<Div> {
    let mut matching = packs.iter().filter(|p| p.group == group).peekable();
    matching.peek()?;
    let checking = RuntimePackStatus::Refreshing(BreakUiMode::Normal);
    let tor_body = "Private Money packs never download directly on clearnet. \
                    Tor must be running and Offline Session must be off.";
    let mut section = Ui::col()
        .child(Ui::section_header(
            group.title(),
            Some(group.subtitle().into()),
            cx,
        ))
        .when(group == OfflinePackGroup::PrivateMoneyTor, |el| {
            el.child(PostureBanner::note(
                Tone::InfoBlue,
                "Strict Tor-Only Boundary · Private Money Packs",
                tor_body,
                cx,
            ))
        });
    for pack in matching {
        let pid = &pack.id;
        let (title, summary, foot, controls) = if let Some(spec) = find_runtime_pack_spec(pid) {
            let view = pack_action_view(spec, statuses.get(spec.id).unwrap_or(&checking), policy);
            let ctrl = WorkspaceWindow::render_runtime_pack_action_btn(
                spec,
                &view,
                "pack-install",
                Btn::Primary,
                cx,
            );
            let foot = Fmt::pick(
                policy.requires_tor_for(spec),
                "Download via Tor only",
                "Checked against the app’s manifest before use",
            );
            (
                pack_title(pack, spec.title, &view.status_label),
                view.summary_note,
                foot,
                ctrl,
            )
        } else {
            let foot = Fmt::pick(
                pack.searchable,
                "Reference documents",
                "Offline reference dataset",
            );
            let ctrl = dataset_controls(pack, pack_levels, statuses, policy, read_only, cx);
            (
                pack_title(pack, &pack.name, &pack.size_label),
                pack.summary.clone(),
                foot,
                ctrl,
            )
        };
        let card = Ui::titled_card(
            format!("pack-card-{pid}"),
            title,
            Some(summary.into()),
            cloak_ui_kit::IntegrationCard::find("offline-datasets").map(|c| {
                c.info_for(format!("pack-info-{pid}"), pack.name.clone())
                    .into_any_element()
            }),
            cx,
        )
        .child(
            Ui::bar()
                .justify_between()
                .child(Ui::quiet(foot, cx))
                .child(controls),
        )
        .child(render_wrapped_url_row(
            format!("pack-url-{pid}"),
            "Source",
            &pack.source_url,
            cx,
        ));
        section = section.child(card);
    }
    Some(section)
}

fn dataset_controls(
    pack: &CategorizedOfflinePack,
    levels: &BTreeMap<String, u8>,
    statuses: &BTreeMap<&'static str, RuntimePackStatus>,
    policy: PackPolicy,
    read_only: bool,
    cx: WinCx<'_, '_>,
) -> AnyElement {
    use DatasetAction::*;
    let Some(ds) = DATASETS.iter().find(|ds| ds.id == pack.id) else {
        return div().into_any_element();
    };
    if read_only {
        return Ui::quiet("Read-only workspace", cx).into_any_element();
    }
    if ds.files.iter().any(|f| f.extract_tar_gz) {
        return Ui::quiet("Install this archive manually.", cx).into_any_element();
    }
    let (id, level, status) = (
        ds.id,
        levels.get(ds.id).copied().unwrap_or(1),
        statuses.get(ds.id),
    );
    let err_msg = match status {
        Some(RuntimePackStatus::Error(msg)) => Some(msg.as_str()),
        _ => None,
    };
    let row = {
        let act = |a| cx.listener(move |this, _, _, cx| this.dataset_action(ds, a, cx));
        let mk =
            |key, lbl, style, dis, a| Btn::of(format!("pack-{key}-{id}"), lbl, style, dis, act(a));
        let mut row = Ui::row_wrap().gap_1();
        if let Some(busy) = status.filter(|s| s.is_busy()) {
            row = row.child(Ui::quiet(busy.status_label(), cx)).child(mk(
                "cancel",
                "Cancel",
                Btn::Ghost,
                false,
                Cancel,
            ));
        } else {
            for n in 1..=4 {
                row = row.child(Btn::choice(
                    format!("pack-tier-{id}-{n}"),
                    format!("L{n}"),
                    level == n,
                    act(Level(n)),
                ));
            }
            if let Some(msg) = err_msg {
                row = row.child(Ui::quiet(msg.to_owned(), cx));
            }
            if pack.installed_files < pack.total_files {
                let blk = !super::direct_downloads_allowed(policy.profile, policy.offline);
                let mut inst = mk(
                    "install",
                    Fmt::pick(status.is_some(), "Retry", "Download"),
                    Btn::Primary,
                    blk,
                    Download(level),
                );
                if let Some(msg) = err_msg {
                    inst = inst.tooltip(msg.to_owned());
                }
                row = row.child(inst).when(blk, |r| {
                    r.child(Ui::quiet(
                        "Use Private cloud and turn off Offline Session to download.",
                        cx,
                    ))
                });
            }
            if pack.installed_files > 0 && pack.installed_files == pack.total_files {
                let lbl =
                    cloak_platform::PlatformCapabilities::current().file_manager_reveal_label();
                row = row.child(mk("open", lbl, Btn::Ghost, false, Open));
            }
            if pack.installed_files > 0 {
                row = row.child(mk("remove", "Remove", Btn::Danger, false, Remove));
            }
        }
        row
    };
    let mut col = Ui::col().child(row);
    for f in ds.files.iter().filter(|f| f.min_level <= level) {
        col = col.child(render_wrapped_url_row(
            format!("{id}-{}", f.installed_name),
            &f.installed_name,
            &f.url,
            cx,
        ));
    }
    col.into_any_element()
}

fn legacy_import_empty(rep: &LegacyChatImportReport) -> bool {
    rep.bytes_preserved == 0
        && rep.records_imported == 0
        && rep.transcripts_visible_after_relaunch == 0
        && rep.unreadable_entries.is_empty()
}

fn legacy_import_summary(rep: &LegacyChatImportReport) -> String {
    if legacy_import_empty(rep) {
        return "No legacy chat history found at the selected folder.".into();
    }
    let chats = plural(rep.conversations_imported, "chat", "chats");
    let locked = rep.unreadable_entries.len();
    if locked > 0 {
        let entries = plural(locked, "entry needs", "entries need");
        format!("Imported {chats}. {entries} key recovery.")
    } else if rep.conversations_imported == 0 && rep.conversations_already_present > 0 {
        "These chats are already here.".into()
    } else {
        format!("Imported {chats}.")
    }
}

fn render_legacy_import_report(rep: LegacyChatImportReport, active_save: bool, cx: &App) -> Div {
    if legacy_import_empty(&rep) {
        let msg = format!(
            "Scanned {} ({}) with zero existing conversations and zero locked entries.",
            rep.source_path.display(),
            rep.store_kind.label()
        );
        return Ui::col().child(PostureBanner::note(
            Tone::Neutral,
            "No Legacy Chat History Found",
            msg,
            cx,
        ));
    }
    let source_setting = match rep.chat_saving_preference {
        Some(true) => "Previously on",
        Some(false) => "Previously off",
        None => "No previous setting",
    };
    let mut recs = format!(
        "{} new · {} already present",
        rep.conversations_imported, rep.conversations_already_present
    );
    if rep.conversations_drifted > 0 {
        recs.push_str(&format!(
            " ({} differ from source; local kept)",
            rep.conversations_drifted
        ));
    }
    if rep.conversations_skipped_tombstoned > 0 {
        recs.push_str(&format!(
            " · {} deleted locally",
            rep.conversations_skipped_tombstoned
        ));
    }
    let metrics = [
        (
            "Source",
            Fmt::bytes(rep.bytes_preserved),
            "Unchanged".to_owned(),
        ),
        (
            "Chats",
            rep.transcripts_visible_after_relaunch.to_string(),
            recs,
        ),
        (
            "Messages added",
            rep.messages_imported.to_string(),
            format!(
                "{} · {} · {}",
                plural(rep.drafts_preserved, "draft", "drafts"),
                plural(rep.attachments_preserved, "attachment", "attachments"),
                plural(rep.continued_links_preserved, "link", "links")
            ),
        ),
        (
            "Save new chats",
            Fmt::pick(active_save, "On", "Off").to_owned(),
            source_setting.to_owned(),
        ),
    ];
    let mut col = Ui::col().child(MetricStrip::tuples(metrics, cx));
    if !rep.unreadable_entries.is_empty() {
        let cnt = plural(rep.unreadable_entries.len(), "entry", "entries");
        let title = format!("Locked or Unreadable Legacy History ({cnt} preserved untouched)");
        let body = "These encrypted entries could not be unlocked — they are distinct from empty \
                    history. Source files were kept untouched and no replacement key was generated. \
                    Unlock your OS Keychain / Secret Service / DPAPI account and click Import chats again.";
        let rows = rep.unreadable_entries.into_iter().map(|u| {
            let t = format!(
                "Unreadable {} ({})",
                mid(&u.legacy_id, 42),
                Fmt::bytes(u.byte_len)
            );
            Row::kv_sub(
                t,
                format!("{} — {}", u.reason, u.recovery_guidance),
                mid(&u.source_path.display().to_string(), 36),
                cx,
            )
        });
        col = col
            .child(PostureBanner::note(Tone::SecurityOrange, title, body, cx))
            .child(Ui::group_rows("legacy-import-unreadable-group", rows, cx));
    }
    col
}
