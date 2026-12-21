//! Pillar 5 (`inbox`, `memory_projects`), Pillar 6 (`secrets_broker` + Local PQC
//! Audit), and Pillar 7 (`datasets`, `archive` + PRD §11.2 Legacy Chat History Continuity,
//! `local_access`, `overview`) renderers.

use crate::runtime_packs::offline_data::{DATASETS, DatasetAction};
use crate::runtime_packs::{
    PackPolicy, RuntimePackStatus, RuntimePacksGlobal, find_spec as find_runtime_pack_spec,
    pack_action_view,
};
use crate::spheres::local::break_ui::{
    LocalInboxEntry, SnapshotRow, apply_packs_break_ui, inbox_items_for_mode, pqc_report_for_mode,
    snapshots_for_mode,
};
use crate::spheres::local::catalog::{
    CategorizedOfflinePack, OfflinePackGroup, build_categorized_offline_packs,
    build_local_model_catalog, detect_host_hardware, friendly_os_name,
};
use crate::spheres::local::content_tools::read_input_raw;
use crate::spheres::local::registry::{
    LocalPage, render_inline_mode_switch_bar, render_virtual_or_empty, render_virtual_rows,
    render_wrapped_url_row, vrow_line,
};
use crate::spheres::local::state::{LocalUiState, local_ui_entity};
use crate::spheres::settings::SettingsAnchor;
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_core::knowledge_history::{KnowledgeHistoryStore, KnowledgeSnapshotKind};
use cloak_core::pqc_audit::{
    self, PqcAuditMode, PqcCookbookEntry, PqcFinding, PqcStatus, PqcTlsProbeRequest,
};
use cloak_core::private_inbox::{
    PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus, PrivateInboxStore,
    is_refused_secret_file, safe_library_slug,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    default_data_dir, file_stamp, read_bounded_regular_file_if_present, reject_symlink_path,
};
use cloak_desktop_service::domains::legacy_chat_import::{
    LegacyChatImportReport, LegacyChatSource, LegacyStoreKind,
};
use cloak_desktop_service::{
    DesktopService, LifecycleEvent, SecretsBrokerPolicyUpdate, SecretsBrokerRuntimeSnapshot,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, MetricStrip, NoticeTone, PageHeader,
    PostureBanner, PrivacyBadgeTone, Row, StatusPill, UiSurface, act_btn, action_group, action_row,
    banner, btn, btn_pair, capped_input, choice_btn, col, end_truncate,
    ensure_global_window_eviction, format_bytes, grouped_rows, header_bar, human_plural, input_bar,
    inset_text_box, kv_sub, metrics_rows, middle_truncate, page_header, pick, quiet_value, row_sub,
    row_wrap, section_card, section_sub, selectable_mono, toggle_btn, wrap_bar,
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn profile_page(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    actions: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::scroll_pane(id).child(
        PageHeader::new(title)
            .subtitle(subtitle)
            .maybe_right(actions)
            .render(cx),
    )
}

fn profile_notices(
    notices: impl IntoIterator<Item = (NoticeTone, &'static str, Option<String>)>,
    cx: &App,
) -> impl Iterator<Item = Div> {
    notices.into_iter().filter_map(move |(tone, title, body)| {
        body.map(|body| PostureBanner::new(tone, title).body(body).render(cx))
    })
}

fn unlocked_copy_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    text: String,
    notice: &'static str,
    locked: bool,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    Btn::of(
        id,
        label,
        Btn::Ghost,
        locked,
        cx.listener(move |this, _, _, cx| {
            if this.local_unlocked_generation(cx).is_none() {
                return;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.set_local_status_notice(notice.into(), cx);
        }),
    )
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
    match item.source_label.as_deref() {
        Some(label) if !label.trim().is_empty() => format!("{base} · {label}"),
        _ => base.to_owned(),
    }
}

fn inbox_status_str(status: PrivateInboxStatus) -> &'static str {
    match status {
        PrivateInboxStatus::Inbox => "Inbox",
        PrivateInboxStatus::Triaged => "Triaged",
        PrivateInboxStatus::Archived => "Archived",
    }
}

fn private_inbox_item_to_row(item: PrivateInboxItem) -> LocalInboxEntry {
    let preview: String = item
        .content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    let source_label = inbox_source_label(&item);
    let promoted = !item.promoted_to.is_empty();
    LocalInboxEntry {
        id: item.id.to_string(),
        title: item.title,
        preview,
        content: item.content,
        source_label,
        status: inbox_status_str(item.status),
        created_at: item.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        promoted,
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

cloak_ui_kit::impl_window_store_global!(SecretsBrokerEditorGlobal, Entity<SecretsBrokerEditor>);

fn ensure_broker_editor(
    window_id: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SecretsBrokerEditor> {
    ensure_global_window_eviction::<Entity<SecretsBrokerEditor>, SecretsBrokerEditorGlobal>(
        window_id, window, cx,
    );
    if let Some(existing) = cx
        .try_global::<SecretsBrokerEditorGlobal>()
        .and_then(|g| g.inner.windows.get(window_id).cloned())
    {
        return existing;
    }
    let host_label =
        cx.new(|cx| capped_input(window, cx, "Host label (e.g. local-desktop or devbox)", 40));
    let vaults = cx.new(|cx| {
        capped_input(
            window,
            cx,
            "Allowed 1Password vaults (comma-separated, e.g. Agents)",
            512,
        )
    });
    let ssh_keys = cx.new(|cx| {
        capped_input(
            window,
            cx,
            "Allowed SSH key names (comma-separated, e.g. git-signing, dev)",
            512,
        )
    });
    let remote_host = cx.new(|cx| {
        capped_input(
            window,
            cx,
            "SSH host alias from ~/.ssh/config (e.g. devbox)",
            128,
        )
    });
    let kh_alias = cx.new(|cx| capped_input(window, cx, "Alias (e.g. web01)", 64));
    let kh_addr = cx.new(|cx| capped_input(window, cx, "Address or hostname (e.g. 10.0.0.5)", 128));
    let kh_port = cx.new(|cx| capped_input(window, cx, "Port (22)", 8));
    let created = cx.new(|_| SecretsBrokerEditor {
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
    });
    cx.default_global::<SecretsBrokerEditorGlobal>()
        .inner
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

fn parse_csv_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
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
        match self {
            Self::Refresh => None,
            Self::Start => Some("Starting Secrets & SSH Broker…"),
            Self::Stop => Some("Stopping Secrets & SSH Broker…"),
            Self::RevokeAll => Some("Revoking approvals…"),
            Self::RevokeApproval(_) => Some("Revoking approval…"),
            Self::GitSigningOnly(_) => Some("Updating signing policy…"),
            Self::SavePolicy(_) => Some("Saving broker policy.json…"),
            Self::InstallLocalCli => Some("Installing local op-remote & git-ssh-sign…"),
            Self::InstallRemoteCli(_) => Some("Installing op-remote on remote SSH host…"),
            Self::StartTunnel(_) => Some("Starting reverse SSH tunnel…"),
            Self::StopTunnel => Some("Stopping reverse SSH tunnel…"),
            Self::AddKnownHost { .. } => Some("Scanning ssh-ed25519 host key…"),
            Self::RemoveKnownHost(_) => Some("Removing pinned SSH host…"),
        }
    }

    fn run(
        self,
        svc: &DesktopService,
    ) -> Result<(SecretsBrokerRuntimeSnapshot, Option<String>), String> {
        let (snap, notice) = match self {
            Self::Refresh => return Ok((svc.secrets_broker_snapshot(), None)),
            Self::Start => {
                let snap = svc.secrets_broker_start()?;
                let pid = snap.pid.map(|p| format!(" (PID {p})")).unwrap_or_default();
                let notice = format!(
                    "Secrets & SSH Broker listening on owner-only sockets{pid}: {}",
                    snap.secrets_socket_path
                );
                (snap, notice)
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
            Self::GitSigningOnly(enabled) => (
                svc.secrets_broker_set_git_signing_only(enabled)?,
                format!("Saved git_signing_only={enabled} and revoked active approvals."),
            ),
            Self::SavePolicy(update) => (
                svc.secrets_broker_save_policy(update)?,
                "Saved policy.json and revoked active approvals.".into(),
            ),
            Self::InstallLocalCli => {
                let (snap, msg) = svc.secrets_broker_install_local_cli()?;
                (snap, msg)
            }
            Self::InstallRemoteCli(host) => {
                let (snap, msg) = svc.secrets_broker_install_remote_cli(&host)?;
                (snap, msg)
            }
            Self::StartTunnel(host) => {
                let (snap, msg) = svc.secrets_broker_start_tunnel(&host)?;
                (snap, msg)
            }
            Self::StopTunnel => (
                svc.secrets_broker_stop_tunnel(),
                "Stopped reverse SSH tunnel.".into(),
            ),
            Self::AddKnownHost {
                alias,
                address,
                port,
            } => {
                let (snap, msg) =
                    svc.secrets_broker_add_known_host(&alias, &address, port, false)?;
                (snap, msg)
            }
            Self::RemoveKnownHost(alias) => (
                svc.secrets_broker_remove_known_host(&alias)?,
                format!("Removed pinned SSH host '{alias}'."),
            ),
        };
        Ok((snap, Some(notice)))
    }
}

impl WorkspaceWindow {
    fn local_unlocked_generation(&self, cx: &App) -> Option<u64> {
        if self.session.read(cx).locked {
            return None;
        }
        let live = self.service.snapshot().ok()?;
        (!live.locked).then_some(live.service_generation)
    }

    fn copy_with_local_notice(&mut self, text: String, notice: String, cx: &mut Context<Self>) {
        if self.local_unlocked_generation(cx).is_none() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_local_status_notice(notice, cx);
    }
}

fn broker_pill(label: &str, available: bool, cx: &App) -> Div {
    let tone = if available {
        PrivacyBadgeTone::LocalOnly
    } else {
        PrivacyBadgeTone::Neutral
    };
    super::registry::local_boundary_pill(label, tone, cx)
}

impl WorkspaceWindow {

    pub(super) fn local_action_generation(&self, cx: &App) -> Option<u64> {
        if self.is_any_break_ui_active(cx) {
            return None;
        }
        self.local_unlocked_generation(cx)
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
        if let Err(err) = reject_symlink_path(&items_path) {
            ui_ent.update(cx, |s, _| {
                s.inbox_items.clear();
                s.inbox_file_stamp = None;
                s.inbox_disk_loaded = true;
                s.inbox_selected_id = None;
                s.inbox_corrupt_notice =
                    Some(format!("Private Inbox path refused for safety: {err}"));
            });
            return;
        }
        let live_stamp = file_stamp(&items_path);
        let ui = ui_ent.read(cx);
        let same = ui.inbox_file_stamp == live_stamp;
        if !force && ui.inbox_disk_loaded && same {
            return;
        }
        if same
            && live_stamp.is_some()
            && ui.inbox_corrupt_notice.is_some()
            && read_bounded_regular_file_if_present(&items_path, 4 * 1024 * 1024, "private inbox")
                .ok()
                .flatten()
                .and_then(|b| serde_json::from_slice::<Vec<PrivateInboxItem>>(&b).ok())
                .is_none()
        {
            return;
        }
        let store = PrivateInboxStore::open(&data_dir);
        let corrupt = store.is_corrupted().then(|| {
            let reason = store.corrupt_reason().unwrap_or("unreadable items.json");
            if reason.contains("quarantined") {
                format!("Private Inbox could not be read: {reason}")
            } else {
                let q = store
                    .quarantined_path()
                    .map(|p| format!(" (preserved at {})", p.display()))
                    .unwrap_or_default();
                format!("Private Inbox could not be read: {reason}{q}")
            }
        });
        let rows: Vec<LocalInboxEntry> = store
            .list()
            .into_iter()
            .map(private_inbox_item_to_row)
            .collect();
        ui_ent.update(cx, |s, _| {
            s.inbox_items = rows;
            s.inbox_file_stamp = live_stamp;
            s.inbox_disk_loaded = true;
            s.inbox_corrupt_notice = corrupt;
            if let Some(ref sel) = s.inbox_selected_id
                && !s.inbox_items.iter().any(|i| &i.id == sel)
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
        let store = match self.local_snapshot_store() {
            Ok(store) => store,
            Err(err) => {
                ui_ent.update(cx, |s, _| {
                    s.snapshots.clear();
                    s.snapshots_disk_loaded = true;
                    s.status_notice = Some(format!("Could not read snapshots: {err}"));
                });
                return;
            }
        };
        let rows: Vec<SnapshotRow> = store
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
            .collect();
        ui_ent.update(cx, |s, _| {
            s.snapshots = rows;
            s.snapshots_disk_loaded = true;
        });
    }

    fn apply_inbox_mutation(&mut self, id_str: &str, op: InboxMutation, cx: &mut Context<Self>) {
        let Ok(uid) = Uuid::parse_str(id_str) else {
            return;
        };
        let Some(data_dir) = self.guard_inbox_mutation_dir(cx) else {
            return;
        };
        let mut store = PrivateInboxStore::open(&data_dir);
        let res = match op {
            InboxMutation::SetStatus(st) => store.set_status(uid, st).map(|_| {
                if st == PrivateInboxStatus::Archived {
                    "Archived Private Inbox item.".into()
                } else {
                    format!("Updated item status to {}.", inbox_status_str(st))
                }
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
        result: Result<String, impl ToString>,
        cx: &mut Context<Self>,
    ) {
        self.sync_private_inbox_from_disk(result.is_ok(), cx);
        self.set_local_status_notice(result.unwrap_or_else(|err| err.to_string()), cx);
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
            return self.set_local_status_notice(
                "Private Inbox file needs recovery before saving new notes.".into(),
                cx,
            );
        }
        let mut store = PrivateInboxStore::open(&data_dir);
        let result = store
            .add_item(None, body, PrivateInboxSource::Note, None)
            .map(|added| {
                if let Some(inp) = note_input {
                    inp.update(cx, |s, cx| s.set_value("", window, cx));
                }
                format!("Saved '{}' to Private Inbox.", added.title)
            });
        self.finish_inbox_mutation(result, cx);
    }

    pub(crate) fn render_local_inbox_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.sync_private_inbox_from_disk(false, cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let items = inbox_items_for_mode(&ui.inbox_items, self.break_ui_mode(cx));
        let refused_notice = ui.inbox_refused_notice.clone();
        let corrupt_notice = ui.inbox_corrupt_notice.clone();
        let inbox_scroll = ui.inbox_scroll.clone();
        let selected_id = ui.inbox_selected_id.clone();
        let note_input = ui.inbox_note_input.clone();
        let selected_entry = selected_id
            .as_deref()
            .and_then(|sid| items.iter().find(|i| i.id == sid))
            .cloned();
        let note_for_save = note_input.clone();
        let locked = self.session.read(cx).locked;
        let read_only = locked || self.is_any_break_ui_active(cx);

        let actions = UiSurface::row_wrap()
            .child(Btn::v_ghost(
                "inbox-refresh-btn",
                "Refresh",
                |this, cx| {
                    this.sync_private_inbox_from_disk(true, cx);
                    cx.notify();
                },
                cx,
            ))
            .child(Btn::v_ghost(
                "inbox-test-secret-guard",
                "Verify .env Guard",
                |this, cx| {
                    let (b_env, b_pem) = (
                        is_refused_secret_file(Path::new(".env.local")),
                        is_refused_secret_file(Path::new("server.pem")),
                    );
                    this.update_local_ui(cx, |s| {
                        s.inbox_refused_notice = Some(format!(
                            "Secret-file guard active: .env.local refused={b_env}, \
                             server.pem refused={b_pem}. Sensitive files are never ingested."
                        ));
                    });
                },
                cx,
            ))
            .child(Btn::v_primary(
                "inbox-open-ai-profile",
                "AI Profile",
                false,
                |this, cx| this.navigate_local_page(LocalPage::AiProfile, cx),
                cx,
            ))
            .into_any_element();

        profile_page(
            "local-inbox-page",
            "Private Inbox",
            "Backed directly by <data_dir>/private-inbox/items.json (0600). \
             Notes saved from Quick Bar appear here immediately and persist across restarts.",
            Some(actions),
            cx,
        )
        .children(profile_notices([
            (NoticeTone::ErrorRed, "Private Inbox File Protected (Needs Recovery)", corrupt_notice),
            (NoticeTone::SecurityOrange, "Automatic Secret-File Refusal Guard", refused_notice),
        ], cx))
        .child(UiSurface::input_bar(
            "inbox-quick-note-input",
            note_input.as_ref(),
            Btn::of(
                "inbox-add-note-btn",
                "Save Note",
                Btn::Primary,
                read_only,
                cx.listener(move |this, _, window, cx| {
                    this.save_private_inbox_note(&note_for_save, window, cx);
                }),
            ),
        ))
        .when_some(selected_entry, |el, entry| {
            el.child(render_inbox_detail_card(entry, locked, cx))
        })
        .child(render_virtual_or_empty(
            items,
            (
                "inbox-empty-state",
                "Private Inbox is clear",
                "Use Save to Inbox in Quick Bar or capture a local note above. Items stay on this device in private-inbox/items.json.",
                None,
            ),
            "local-inbox-virtual",
            (if narrow_320 { 172.0 } else { 92.0 }, 360.0),
            &inbox_scroll,
            cx,
            move |_this, item, _ix, _win, cx| {
                render_inbox_row(item, narrow_320, selected_id.as_deref(), locked, read_only, cx)
            },
        ))
    }

    fn capture_knowledge_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        let store = match self.local_snapshot_store() {
            Ok(store) => store,
            Err(err) => {
                return self
                    .set_local_status_notice(format!("Could not open snapshots: {err}"), cx);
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
                let ent = local_ui_entity(&self.window_id, cx);
                let existed = ent.read(cx).snapshots.iter().any(|e| e.id == id);
                self.sync_snapshots_from_disk(true, cx);
                if existed {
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
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let snaps = snapshots_for_mode(&ui.snapshots, self.break_ui_mode(cx));
        let snaps_scroll = ui.snapshots_scroll.clone();
        let blocked = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let actions = Btn::pair(
            Btn::v_primary(
                "local-projects-try-sample",
                "Try sample (Juniper Pottery)",
                blocked,
                |this, cx| {
                    if this.local_action_generation(cx).is_none() {
                        return;
                    }
                    let notice = match this.service.workspace_try_juniper_sample() {
                        Ok(_) => "Opened Juniper Pottery sample in a new local chat.".into(),
                        Err(e) => format!("Could not open Juniper sample: {e}"),
                    };
                    this.set_local_status_notice(notice, cx);
                },
                cx,
            ),
            Btn::view(
                "local-snapshot-capture",
                "Capture Snapshot",
                Btn::Ghost,
                blocked,
                Self::capture_knowledge_snapshot,
                cx,
            ),
        )
        .into_any_element();

        profile_page(
            "local-memory-projects-surface",
            "Memory & Projects",
            "Edit local notes and review project access and saved preferences.",
            Some(actions),
            cx,
        )
        .child(memory)
        .when(ws.grants.is_empty(), |el| {
            el.child(
                EmptyState::new(
                    "projects-grants-empty",
                    "No project folders granted yet",
                    "Use Try sample above or grant a project folder in Chat Agent mode.",
                )
                .render(cx),
            )
        })
        .children(ws.grants.into_iter().map(|grant| {
            let grant_id = grant.id;
            let state_label = if grant.revoked {
                "Revoked"
            } else if grant.disposable_sample {
                "Active · Disposable sample"
            } else {
                "Active · Scoped folder"
            };
            UiSurface::group_box(format!("project-grant-{grant_id}"), cx).child(Row::sub(
                format!("{} · {state_label}", grant.name),
                format!(
                    "{} · gen {} · excluded: {}",
                    Format::middle_truncate(&grant.root_path.display().to_string(), 54),
                    grant.generation,
                    grant.excluded_patterns.join(", ")
                ),
                div().when(!grant.revoked, |row| {
                    row.child(Btn::view(
                        format!("revoke-grant-{grant_id}"),
                        "Revoke access",
                        Btn::Danger,
                        blocked,
                        move |this, cx| {
                            if this.local_action_generation(cx).is_none() {
                                return;
                            }
                            let _ = this.service.workspace_revoke_grant(&grant_id);
                            cx.notify();
                        },
                        cx,
                    ))
                }),
                cx,
            ))
        }))
        .child(UiSurface::section_header(
            format!(
                "Knowledge Snapshots ({})",
                Format::plural(snaps.len(), "snapshot", "snapshots")
            ),
            Some(
                ("Save up to 50 versions of your preferences. Saved snapshots are read-only.")
                    .into(),
            ),
            cx,
        ))
        .child(render_virtual_or_empty(
            snaps,
            (
                "snapshots-empty",
                "No Knowledge Snapshots saved",
                "Choose Capture Snapshot to save your current preferences.",
                None,
            ),
            "local-snapshots-virtual",
            (if narrow_320 { 110.0 } else { 76.0 }, 260.0),
            &snaps_scroll,
            cx,
            |_this, s, _ix, _win, cx| {
                let sid = &s.id;
                vrow_line(
                    format!("snapshot-row-{sid}"),
                    format!("[{}] {}", s.kind, Format::end_truncate(&s.label, 48)),
                    format!(
                        "{} · sha256:{} · {}",
                        s.created_at,
                        Format::middle_truncate(&s.sha256_short, 16),
                        Format::bytes(s.bytes)
                    ),
                    Btn::of(
                        format!("snapshot-rollback-{sid}"),
                        "Read-only",
                        Btn::Ghost,
                        true,
                        |_, _, _| {},
                    ),
                    cx,
                )
            },
        ))
    }

    pub(crate) fn refresh_secrets_broker_snapshot_async(&self, cx: &mut Context<Self>) {
        self.run_secrets_broker_action(BrokerAction::Refresh, cx);
    }

    fn run_secrets_broker_action(&self, action: BrokerAction, cx: &mut Context<Self>) {
        let pending = action.pending_label();
        let refresh = matches!(action, BrokerAction::Refresh);
        let generation = if refresh {
            self.local_unlocked_generation(cx)
        } else {
            self.local_action_generation(cx)
        };
        let Some(expected_svc_gen) = generation else {
            return;
        };
        let svc = self.service.clone();
        let ent = local_ui_entity(&self.window_id, cx);
        if refresh && ent.read(cx).secrets_broker_busy {
            return;
        }
        let captured_gen = ent.update(cx, |s, cx| {
            s.secrets_broker_gen = s.secrets_broker_gen.saturating_add(1);
            if let Some(msg) = pending {
                s.secrets_broker_busy = true;
                s.status_notice = Some(msg.into());
                cx.notify();
            } else {
                s.secrets_broker_loaded = true;
            }
            s.secrets_broker_gen
        });
        cx.spawn(async move |weak, cx| {
            let (snap, notice) = cx
                .background_spawn(async move {
                    action
                        .run(&svc)
                        .unwrap_or_else(|err| (svc.secrets_broker_snapshot(), Some(err)))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let allowed = this.local_unlocked_generation(cx) == Some(expected_svc_gen);
                this.update_local_ui(cx, |s| {
                    if s.secrets_broker_gen != captured_gen {
                        return;
                    }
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
                });
            });
        })
        .detach();
    }

    fn ensure_pqc_probe_input_subscription(&self, cx: &mut Context<Self>) {
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        if ui._pqc_probe_input_sub.is_none()
            && let Some(input) = ui.pqc_probe_host_input.clone()
        {
            let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::PressEnter { .. })
                    && !local_ui_entity(&this.window_id, cx)
                        .read(cx)
                        .pqc_probe_running
                {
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
        let caps = self.service.platform_capabilities();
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
        let snap_clone = ui_ent.read(cx).secrets_broker_snapshot.clone();
        if !sess.locked
            && let Some(ref snap) = snap_clone
            && !editor.read(cx).hydrated_once
        {
            editor.update(cx, |ed, cx| {
                ed.host_label
                    .update(cx, |i, cx| i.set_value(snap.host_label.clone(), window, cx));
                ed.vaults.update(cx, |i, cx| {
                    i.set_value(snap.allowed_vaults.join(", "), window, cx)
                });
                ed.ssh_keys.update(cx, |i, cx| {
                    i.set_value(snap.ssh_keys.join(", "), window, cx)
                });
                ed.remote_host.update(cx, |i, cx| {
                    i.set_value(snap.remote_host.clone(), window, cx)
                });
                ed.git_signing_only = snap.git_signing_only;
                ed.approval_cache_seconds = snap.approval_cache_seconds;
                ed.ssh_approval_max_minutes = snap.ssh_approval_max_minutes;
                ed.hydrated_once = true;
            });
        }
        let ui = ui_ent.read(cx);
        let ed = editor.read(cx);
        let busy = ui.secrets_broker_busy;
        let broker = ui.secrets_broker_snapshot.as_ref();
        let running = !sess.locked && broker.is_some_and(|s| s.is_running);
        let preview = self.is_any_break_ui_active(cx);
        let pqc_running = ui.pqc_audit_running;
        let scan_disabled = pqc_running || sess.locked || preview;
        let scan_label = Format::pick(caps.os == "macos", "Scan This Mac", "Scan This Device");
        let live_probe = render_pqc_live_probe(ui, &sess, preview, cx);
        let cookbook = ui
            .pqc_selected_cookbook
            .as_deref()
            .and_then(pqc_audit::lookup_cookbook);
        let git_only = broker.is_some_and(|s| s.git_signing_only);
        let blocked_start_reason = if sess.locked {
            Some("Session is locked. Broker sockets are stopped and approvals revoked.")
        } else if sess.offline_session_enforced {
            Some("Offline Session is enforced. Broker sockets remain stopped.")
        } else if sess.security_profile == SecurityProfile::LocalOnly {
            Some(
                "Local only keeps Secrets & SSH Broker sockets stopped. Switch to Anonymous cloud \
                 or Private cloud to start owner-only local sockets.",
            )
        } else {
            None
        };
        let remote_blocked_reason = if sess.locked {
            Some("Unlock Cloak before using remote SSH broker actions.")
        } else if sess.offline_session_enforced {
            Some("Offline Session blocks outbound SSH connections and host-key scans.")
        } else if !sess.security_profile.allows_cloud_integrations() {
            Some(
                "Remote SSH setup and reverse tunnels require Private cloud in Settings -> General.",
            )
        } else {
            None
        };
        let pid_badge = match broker.and_then(|s| s.pid) {
            Some(pid) if running => format!("Running · PID {pid}"),
            _ => "Stopped".into(),
        };
        let secrets_sock = broker.map_or("<data_dir>/op-broker/secrets.sock", |s| {
            s.secrets_socket_path.as_str()
        });
        let agent_sock = broker.map_or("<data_dir>/op-broker/agent.sock", |s| {
            s.agent_socket_path.as_str()
        });
        let default_upstream = match caps.os {
            "macos" => "~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock",
            "windows" => r"\\.\pipe\openssh-ssh-agent",
            _ => "~/.1password/agent.sock",
        };
        let upstream_sock = broker.map_or(default_upstream, |s| s.upstream_agent_path.as_str());
        let upstream_avail = broker.is_some_and(|s| s.upstream_agent_available);
        let op_cli_path = broker.and_then(|s| s.op_cli_path.as_deref());
        let upstream_label = match (upstream_avail, op_cli_path.is_some()) {
            (true, true) => "Agent & op detected",
            (true, false) => "SSH Agent detected",
            (false, true) => "1Password CLI detected",
            (false, false) => "Not detected",
        };
        let configured_ssh_keys = broker.map_or(0, |s| s.configured_ssh_keys_count);
        let known_hosts_path = broker.map_or("<data_dir>/op-broker/known_hosts", |s| {
            s.known_hosts_path.as_str()
        });
        let known_hosts = broker.map(|s| s.known_hosts.clone()).unwrap_or_default();
        let known_hosts_count = broker.map_or(0, |s| s.known_hosts_count);
        let active_approvals = broker
            .map(|s| s.active_approvals.clone())
            .unwrap_or_default();
        let active_approvals_count = active_approvals.len();
        let recent_audit = broker
            .map(|s| s.recent_audit.as_slice())
            .unwrap_or_default();
        let local_cli_installed = broker.is_some_and(|s| s.local_cli_installed);
        let tunnel_state = broker.map(|s| s.tunnel_state.as_str()).unwrap_or("stopped");
        let tunnel_active = tunnel_state != "stopped";
        let tunnel_host = broker.and_then(|s| s.tunnel_host.clone());
        let tunnel_detail = broker.and_then(|s| s.tunnel_detail.clone());
        let tunnel_badge = match (tunnel_state, tunnel_host.as_deref()) {
            ("running", Some(h)) => format!("Running · {h}"),
            ("connecting", Some(h)) => format!("Connecting · {h}"),
            ("retrying", Some(h)) => format!("Retrying · {h}"),
            ("error", _) => "Error".into(),
            _ => "Stopped".into(),
        };
        let snippet_text = broker
            .map(|s| s.agent_instructions_snippet.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| cloak_core::secrets_broker::AGENT_INSTRUCTIONS_SNIPPET.into());
        let (toggle, toggle_label) = if running {
            (BrokerAction::Stop, "Stop Broker")
        } else {
            (BrokerAction::Start, "Start Broker")
        };
        let (signing_label, signing_summary) = if configured_ssh_keys == 0 {
            (
                "No SSH Keys Configured",
                "0 SSH keys configured in policy.json (all SSH keys are blocked by \
                 default). Add SSH key names below before toggling Git Signing Only."
                    .to_owned(),
            )
        } else {
            let keys = Format::plural(
                configured_ssh_keys,
                "configured SSH key",
                "configured SSH keys",
            );
            (
                Format::pick(git_only, "Git Signing Only: ON", "Git Signing Only: OFF"),
                format!(
                    "Applies to all {keys} in policy.json (blocks remote login and \
                     revokes active approvals on change)."
                ),
            )
        };
        let broker_action = |action: BrokerAction| {
            cx.listener(move |this, _, _, cx| this.run_secrets_broker_action(action.clone(), cx))
        };
        let ed_git_only = ed.git_signing_only;
        let ed_cache_secs = ed.approval_cache_seconds;
        let ed_ssh_max_mins = ed.ssh_approval_max_minutes;
        let ed_show_snippet = ed.show_agent_snippet;
        let host_label_inp = ed.host_label.clone();
        let vaults_inp = ed.vaults.clone();
        let ssh_keys_inp = ed.ssh_keys.clone();
        let remote_host_inp = ed.remote_host.clone();
        let kh_alias_inp = ed.kh_alias.clone();
        let kh_addr_inp = ed.kh_addr.clone();
        let kh_port_inp = ed.kh_port.clone();
        let editor_for_save = editor.clone();
        let editor_for_reload = editor.clone();
        let editor_for_git = editor.clone();
        let editor_for_snippet = editor.clone();
        let remote_for_install = remote_host_inp.clone();
        let remote_for_tunnel = remote_host_inp.clone();
        let kh_alias_for_add = kh_alias_inp.clone();
        let kh_addr_for_add = kh_addr_inp.clone();
        let kh_port_for_add = kh_port_inp.clone();
        let copy_snippet = snippet_text.clone();
        let controls_disabled = busy || preview || sess.locked;

        let broker_actions = UiSurface::row_wrap()
            .child(Btn::of(
                "secrets-broker-toggle",
                Format::pick(busy, "Working…", toggle_label),
                Btn::Primary,
                busy || preview || (!running && blocked_start_reason.is_some()),
                broker_action(toggle),
            ))
            .child(Btn::of(
                "secrets-broker-revoke-all",
                "Revoke Approvals",
                Btn::Danger,
                busy || preview || !running,
                broker_action(BrokerAction::RevokeAll),
            ))
            .child(Btn::of(
                "secrets-broker-refresh",
                "Refresh",
                Btn::Ghost,
                busy || sess.locked,
                broker_action(BrokerAction::Refresh),
            ))
            .into_any_element();

        profile_page(
            "local-secrets-broker-page",
            "Secrets & SSH Broker",
            "Real owner-only local sockets (secrets.sock + agent.sock) with OS owner \
             presence approval, hostbound SSH verification, and post-quantum readiness checks.",
            Some(broker_actions),
            cx,
        )
        .children(profile_notices(
            [
                (
                    NoticeTone::Neutral,
                    "Broker Stopped Under Current Security Posture",
                    blocked_start_reason.map(str::to_owned),
                ),
                (
                    NoticeTone::ErrorRed,
                    "Broker policy.json Invalid (All Requests Blocked)",
                    broker.and_then(|s| s.policy_error.clone()),
                ),
                (
                    NoticeTone::ErrorRed,
                    "Broker Socket Error",
                    broker.and_then(|s| s.last_error.clone()),
                ),
            ],
            cx,
        ))
        .child(UiSurface::group_rows(
            "secrets-broker-policy-group",
            [
                Row::sub(
                    "Broker Socket Lifecycle & Active Approvals",
                    format!(
                        "Secrets socket: {} · SSH agent socket: {} · {} active timed {}",
                        Format::middle_truncate(secrets_sock, 48),
                        Format::middle_truncate(agent_sock, 48),
                        active_approvals_count,
                        Format::pick(active_approvals_count == 1, "approval", "approvals")
                    ),
                    StatusPill::privacy(
                        &pid_badge,
                        if running {
                            PrivacyBadgeTone::LocalOnly
                        } else {
                            PrivacyBadgeTone::Neutral
                        },
                        cx,
                    ),
                    cx,
                ),
                Row::sub(
                    "Upstream SSH Agent & 1Password CLI (op)",
                    format!(
                        "Agent ({}): {} · 1Password CLI: {}",
                        friendly_os_name(caps.os),
                        Format::middle_truncate(upstream_sock, 48),
                        op_cli_path
                            .map(|p| Format::middle_truncate(p, 36))
                            .unwrap_or_else(|| "Not detected".into())
                    ),
                    StatusPill::privacy(
                        upstream_label,
                        if upstream_avail || op_cli_path.is_some() {
                            PrivacyBadgeTone::LocalOnly
                        } else {
                            PrivacyBadgeTone::Neutral
                        },
                        cx,
                    ),
                    cx,
                ),
                Row::sub(
                    "Git Signing Only Guard (policy.json)",
                    signing_summary,
                    Btn::of(
                        "secrets-git-signing-only",
                        signing_label,
                        if git_only { Btn::Primary } else { Btn::Ghost },
                        controls_disabled || configured_ssh_keys == 0,
                        broker_action(BrokerAction::GitSigningOnly(!git_only)),
                    ),
                    cx,
                ),
                Row::kv_sub(
                    "Pinned known_hosts & Secret-Free Audit Log",
                    format!(
                        "Hostbound OpenSSH 8.9+ verification · {} pinned · {}",
                        Format::plural(known_hosts_count, "host", "hosts"),
                        Format::middle_truncate(known_hosts_path, 52)
                    ),
                    format!(
                        "{} audit {}",
                        recent_audit.len(),
                        Format::pick(recent_audit.len() == 1, "entry", "entries")
                    ),
                    cx,
                ),
            ],
            cx,
        ))
        .child(
            section_card(
                "secrets-broker-policy-editor",
                "Policy Editor (policy.json)",
                Some(
                    "Configure allowed 1Password vaults, SSH key names, and approval TTLs. \
                     Saving writes policy.json (0600) and revokes active approvals."
                        .into(),
                ),
                cx,
            )
            .child(input_bar(
                "secrets-host-label-bar",
                Some(&host_label_inp),
                btn(
                    "secrets-policy-reload",
                    "Reload",
                    Btn::Ghost,
                    controls_disabled,
                    cx.listener(move |this, _, _, cx| {
                        editor_for_reload.update(cx, |ed, _| ed.hydrated_once = false);
                        this.run_secrets_broker_action(BrokerAction::Refresh, cx);
                    }),
                ),
            ))
            .child(Input::new(&vaults_inp).small())
            .child(Input::new(&ssh_keys_inp).small())
            .child(
                wrap_bar()
                    .child(quiet_value("Secret cache TTL:", cx))
                    .children(
                        [(0u64, "Ask each time"), (300, "5m"), (900, "15m"), (3600, "1h")]
                            .into_iter()
                            .map(|(secs, label)| {
                                let ed_ref = editor.clone();
                                btn(
                                    format!("secrets-cache-ttl-{secs}"),
                                    label,
                                    if ed_cache_secs == secs {
                                        Btn::Primary
                                    } else {
                                        Btn::Ghost
                                    },
                                    controls_disabled,
                                    cx.listener(move |_, _, _, cx| {
                                        ed_ref.update(cx, |e, cx| {
                                            e.approval_cache_seconds = secs;
                                            cx.notify();
                                        });
                                    }),
                                )
                            }),
                    ),
            )
            .child(
                wrap_bar()
                    .child(quiet_value("Max timed SSH approval:", cx))
                    .children(
                        [(0usize, "Off"), (15, "15m"), (30, "30m"), (60, "60m")]
                            .into_iter()
                            .map(|(mins, label)| {
                                let ed_ref = editor.clone();
                                btn(
                                    format!("secrets-ssh-max-{mins}"),
                                    label,
                                    if ed_ssh_max_mins == mins {
                                        Btn::Primary
                                    } else {
                                        Btn::Ghost
                                    },
                                    controls_disabled,
                                    cx.listener(move |_, _, _, cx| {
                                        ed_ref.update(cx, |e, cx| {
                                            e.ssh_approval_max_minutes = mins;
                                            cx.notify();
                                        });
                                    }),
                                )
                            }),
                    ),
            )
            .child(
                row_wrap()
                    .child(btn(
                        "secrets-editor-git-only",
                        pick(ed_git_only, "Git Signing Only: ON", "Git Signing Only: OFF"),
                        if ed_git_only {
                            Btn::Primary
                        } else {
                            Btn::Ghost
                        },
                        controls_disabled,
                        cx.listener(move |_, _, _, cx| {
                            editor_for_git.update(cx, |e, cx| {
                                e.git_signing_only = !e.git_signing_only;
                                cx.notify();
                            });
                        }),
                    ))
                    .child(btn(
                        "secrets-policy-save",
                        "Save Policy",
                        Btn::Primary,
                        controls_disabled,
                        cx.listener(move |this, _, _, cx| {
                            let ed = editor_for_save.read(cx);
                            let update = SecretsBrokerPolicyUpdate {
                                host_label: ed.host_label.read(cx).value().to_string(),
                                allowed_vaults: parse_csv_list(
                                    ed.vaults.read(cx).value().as_ref(),
                                ),
                                ssh_keys: parse_csv_list(
                                    ed.ssh_keys.read(cx).value().as_ref(),
                                ),
                                git_signing_only: ed.git_signing_only,
                                approval_cache_seconds: ed.approval_cache_seconds,
                                ssh_approval_max_minutes: ed.ssh_approval_max_minutes,
                            };
                            this.run_secrets_broker_action(BrokerAction::SavePolicy(update), cx);
                        }),
                    )),
            ),
        )
        .when(!active_approvals.is_empty(), |el| {
            el.child(
                section_card(
                    "secrets-broker-approvals-card",
                    format!("Active Timed Approvals ({})", active_approvals.len()),
                    Some("Hostbound SSH approvals currently cached in memory.".into()),
                    cx,
                )
                .children(active_approvals.into_iter().enumerate().map(|(ix, ap)| {
                    let ap_id = ap.id.clone();
                    row_sub(
                        format!("{} ({}s left)", ap.hosts.join(", "), ap.seconds_left),
                        format!("Keys: {} · {}", ap.keys.join(", "), ap.why),
                        btn(
                            format!("secrets-revoke-approval-{ix}"),
                            "Revoke",
                            Btn::Danger,
                            controls_disabled,
                            broker_action(BrokerAction::RevokeApproval(ap_id)),
                        ),
                        cx,
                    )
                })),
            )
        })
        .child(
            section_card(
                "secrets-broker-remote-card",
                "Local CLI, Agent Snippet & Reverse SSH Tunnel",
                Some(
                    "Install op-remote + git-ssh-sign locally (~/.local/bin) or on a remote SSH \
                     host, then forward broker sockets over a supervised reverse SSH (-R) tunnel."
                        .into(),
                ),
                cx,
            )
            .child(row_sub(
                "Local Agent CLI (~/.local/bin/op-remote & git-ssh-sign)",
                pick(
                    local_cli_installed,
                    "Installed and linked to ~/.op-broker sockets.",
                    "Not installed yet. Install once so local coding agents can invoke op-remote.",
                ),
                row_wrap()
                    .child(btn(
                        "secrets-install-local-cli",
                        pick(local_cli_installed, "Reinstall Local CLI", "Install Local CLI"),
                        Btn::Ghost,
                        controls_disabled,
                        broker_action(BrokerAction::InstallLocalCli),
                    ))
                    .child(btn(
                        "secrets-copy-agent-snippet",
                        "Copy Agent Instructions",
                        Btn::Ghost,
                        sess.locked,
                        cx.listener(move |this, _, _, cx| {
                            this.copy_with_local_notice(
                                copy_snippet.clone(),
                                "Copied op-broker agent instructions to clipboard.".into(),
                                cx,
                            );
                        }),
                    ))
                    .child(toggle_btn(
                        "secrets-toggle-agent-snippet",
                        pick(ed_show_snippet, "Hide Snippet", "Show Snippet"),
                        ed_show_snippet,
                        cx.listener(move |_, _, _, cx| {
                            editor_for_snippet.update(cx, |e, cx| {
                                e.show_agent_snippet = !e.show_agent_snippet;
                                cx.notify();
                            });
                        }),
                    )),
                cx,
            ))
            .when(ed_show_snippet, |card| {
                card.child(selectable_mono(
                    "secrets-agent-snippet-box",
                    snippet_text.clone(),
                    cx,
                ))
            })
            .when_some(remote_blocked_reason, |card, reason| {
                card.child(banner(
                    NoticeTone::Neutral,
                    "Remote SSH Actions Restricted by Privacy Posture",
                    reason,
                    cx,
                ))
            })
            .child(row_sub(
                "Reverse SSH Tunnel Status",
                tunnel_detail.unwrap_or_else(|| {
                    "Forwards secrets.sock and agent.sock to <host>:~/.op-broker/.".into()
                }),
                broker_pill(&tunnel_badge, tunnel_state == "running", cx),
                cx,
            ))
            .child(input_bar(
                "secrets-remote-host-bar",
                Some(&remote_host_inp),
                row_wrap()
                    .child(btn(
                        "secrets-install-remote-cli",
                        "Install Remote CLI",
                        Btn::Ghost,
                        controls_disabled || remote_blocked_reason.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            let host = remote_for_install.read(cx).value().to_string();
                            this.run_secrets_broker_action(BrokerAction::InstallRemoteCli(host), cx);
                        }),
                    ))
                    .child(if tunnel_active {
                        btn(
                            "secrets-tunnel-stop",
                            "Disconnect Tunnel",
                            Btn::Danger,
                            controls_disabled,
                            broker_action(BrokerAction::StopTunnel),
                        )
                    } else {
                        btn(
                            "secrets-tunnel-start",
                            "Connect Tunnel",
                            Btn::Primary,
                            controls_disabled || remote_blocked_reason.is_some(),
                            cx.listener(move |this, _, _, cx| {
                                let host = remote_for_tunnel.read(cx).value().to_string();
                                this.run_secrets_broker_action(BrokerAction::StartTunnel(host), cx);
                            }),
                        )
                    }),
            )),
        )
        .child(
            section_card(
                "secrets-broker-known-hosts-card",
                format!("Pinned SSH Hosts ({})", known_hosts.len()),
                Some(
                    "Pin ssh-ed25519 host keys so OpenSSH 8.9+ hostbound SSH requests verify the \
                     exact destination host before prompting."
                        .into(),
                ),
                cx,
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&kh_alias_inp).small()))
                    .child(div().flex_1().child(Input::new(&kh_addr_inp).small()))
                    .child(div().w(px(92.0)).child(Input::new(&kh_port_inp).small()))
                    .child(btn(
                        "secrets-known-host-pin",
                        "Scan & Pin",
                        Btn::Primary,
                        controls_disabled,
                        cx.listener(move |this, _, _, cx| {
                            let alias = kh_alias_for_add.read(cx).value().to_string();
                            let address = kh_addr_for_add.read(cx).value().to_string();
                            let port_raw = kh_port_for_add.read(cx).value().to_string();
                            let port = if port_raw.trim().is_empty() {
                                None
                            } else {
                                match port_raw.trim().parse::<u16>() {
                                    Ok(p) if p >= 1 => Some(p),
                                    _ => {
                                        this.update_local_ui(cx, |s| {
                                            s.status_notice = Some(
                                                "Enter a valid TCP port between 1 and 65535."
                                                    .into(),
                                            );
                                        });
                                        return;
                                    }
                                }
                            };
                            this.run_secrets_broker_action(
                                BrokerAction::AddKnownHost {
                                    alias,
                                    address,
                                    port,
                                },
                                cx,
                            );
                        }),
                    )),
            )
            .children(known_hosts.into_iter().enumerate().map(|(ix, kh)| {
                let alias = kh.alias.clone();
                row_sub(
                    format!("{} · {}", kh.alias, kh.key_type),
                    kh.fingerprint,
                    btn(
                        format!("secrets-remove-known-host-{ix}"),
                        "Remove",
                        Btn::Ghost,
                        controls_disabled,
                        broker_action(BrokerAction::RemoveKnownHost(alias)),
                    ),
                    cx,
                )
            })),
        )
        .when(!recent_audit.is_empty(), |el| {
            el.child(
                UiSurface::titled_card(
                    "secrets-broker-audit-card",
                    format!("Recent Broker Audit ({})", recent_audit.len()),
                    Some("Secret-free rotating audit.log (owner-only 0600).".into()),
                    None,
                    cx,
                )
                .children(recent_audit.iter().take(6).enumerate().map(
                    |(ix, entry)| {
                        UiSurface::selectable_mono(
                            format!("secrets-audit-row-{ix}"),
                            format!(
                                "[{}] {} · {} · {} ({})",
                                entry.ts, entry.kind, entry.decision, entry.summary, entry.host
                            ),
                            cx,
                        )
                    },
                )),
            )
        })
        .child(
            PageHeader::new("Post-Quantum Readiness")
                .compact()
                .subtitle(
                    "Checks SSH, OpenSSL, CLI tools, and project folders offline. Read-only and \
                     sends nothing.",
                )
                .right(Btn::pair(
                    Btn::v_primary(
                        "local-pqc-audit-run",
                        Format::pick(pqc_running, "Scanning…", scan_label),
                        scan_disabled,
                        |this, cx| this.trigger_offline_pqc_audit(cx),
                        cx,
                    ),
                    Btn::view(
                        "local-pqc-audit-folder",
                        "Scan Folder…",
                        Btn::Ghost,
                        scan_disabled,
                        |this, cx| this.trigger_offline_pqc_repo_scan(cx),
                        cx,
                    ),
                ))
                .render(cx),
        )
        .child(render_pqc_report(
            &ui_ent,
            self.break_ui_mode(cx),
            caps.os,
            narrow_320,
            sess.locked,
            cx,
        ))
        .when_some(cookbook, |el, cb| {
            el.child(render_pqc_cookbook(cb, sess.locked, cx))
        })
        .child(live_probe)
    }

    pub(crate) fn render_local_datasets_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let policy = PackPolicy::from_session(self.session.read(cx));
        let data_dir = self.service.data_dir();
        let pack_snap =
            RuntimePacksGlobal::sync_and_snapshot(&self.window_id, &data_dir, policy, cx);
        let pack_notice = RuntimePacksGlobal::notice(&self.window_id, cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let break_mode = self.break_ui_mode(cx);
        let mut pack_levels = ui.offline_pack_levels.clone();
        for (&id, disk) in &pack_snap.dataset_installed {
            if let Some(level) = disk.level {
                pack_levels.insert(id.to_owned(), level);
            }
        }
        let packs_scroll = ui.packs_scroll.clone();
        let return_link = ui.return_deep_link;
        let tor_ready = policy.tor_available && !policy.offline;
        let packs = apply_packs_break_ui(
            build_categorized_offline_packs(
                &pack_levels,
                &pack_snap.card_meta,
                &pack_snap.dataset_installed,
                &pack_snap.statuses,
            ),
            break_mode,
        );
        let page = UiSurface::scroll_pane("local-offline-packs-page")
            .child(self.mount_runtime_packs_lifecycle_hook(cx))
            .when_some(return_link, |el, (ret_label, ret_url)| {
                let ret_note = if ret_url == "cloak://chat" {
                    format!("Opened from {ret_label} · Pending review stays preserved")
                } else {
                    format!("Opened from {ret_label} · Return route: {ret_url}")
                };
                el.child(
                    PostureBanner::new(NoticeTone::Neutral, ret_note)
                        .action(Btn::act(
                            "local-packs-return-btn",
                            format!("← Return to {ret_label}"),
                            Btn::Primary,
                            cx.listener(move |this, _, window, cx| {
                                this.update_local_ui(cx, |st| st.return_deep_link = None);
                                let _ = this.service.workspace_refresh_execution_guest();
                                let _ = this.apply_deep_link(ret_url, window, cx);
                            }),
                        ))
                        .render(cx)
                        .id("local-packs-return-bar"),
                )
            })
            .child(
                PageHeader::new("Offline Data")
                    .subtitle(
                        "Datasets download directly from their publishers. Runtime packs are \
                         verified before use.",
                    )
                    .posture(
                        Format::pick(tor_ready, "Tor available for Private Money", "Tor offline"),
                        if tor_ready {
                            PrivacyBadgeTone::AnonymousTor
                        } else {
                            PrivacyBadgeTone::Neutral
                        },
                    )
                    .right(Btn::v_ghost(
                        "local-pack-rescan-disk",
                        "Rescan Disk",
                        |this, cx| this.rescan_runtime_packs_on_disk(cx),
                        cx,
                    ))
                    .render(cx),
            )
            .when_some(pack_notice, |el, msg| {
                el.child(self.render_runtime_pack_notice_banner(
                    "local-pack-notice-dismiss",
                    msg,
                    cx,
                ))
            })
            .when(!policy.downloads_allowed(), |el| {
                el.child(render_inline_mode_switch_bar(
                    "offline-packs-mode-switch",
                    "Offline Pack installation",
                    policy.profile,
                    policy.offline,
                    cx,
                ))
            })
            .when(
                policy.profile == SecurityProfile::AnonCloud && !policy.offline,
                |el| {
                    let (tone, title, body) = if tor_ready {
                        (
                            NoticeTone::InfoBlue,
                            "Anonymous Cloud Active · Runtime Packs Route Over Tor",
                            "All runtime pack downloads route strictly over Tor while Anonymous Cloud is active.",
                        )
                    } else {
                        (
                            NoticeTone::SecurityOrange,
                            "Start Tor to Install Runtime Packs in Anonymous Cloud",
                            "Clearnet downloads are blocked in Anonymous Cloud. Start Tor to install, or verify on-disk packs offline.",
                        )
                    };
                    el.child(PostureBanner::new(tone, title).body(body).render(cx))
                },
            );
        if packs.is_empty() || break_mode == BreakUiMode::Huge {
            return page.child(render_virtual_or_empty(
                packs,
                (
                    "offline-packs-empty",
                    "No Offline Packs listed",
                    "Optional packs stay hidden when empty or switch back to Live mode.",
                    None,
                ),
                "offline-packs-huge-virtual",
                (if narrow_320 { 118.0 } else { 86.0 }, 360.0),
                &packs_scroll,
                cx,
                |_this, p, _ix, _win, cx| {
                    vrow_line(
                        format!("pack-vrow-{}", p.id),
                        pack_title(p, &Format::end_truncate(&p.name, 52), &p.size_label),
                        Format::end_truncate(&p.summary, 110),
                        UiSurface::quiet(
                            Format::pick(p.requires_tor, "Over Tor", "Direct HTTPS"),
                            cx,
                        ),
                        cx,
                    )
                },
            ));
        }
        page.children(OfflinePackGroup::ALL.iter().filter_map(|&group| {
            render_offline_pack_group(
                group,
                &packs,
                &pack_levels,
                &pack_snap.statuses,
                policy,
                self.service.has_external_readonly_host(),
                cx,
            )
        }))
    }

    fn trigger_legacy_chat_import(
        &mut self,
        path_override: String,
        kind_override: Option<LegacyStoreKind>,
        cx: &mut Context<Self>,
    ) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        let dir_override =
            (!path_override.trim().is_empty()).then(|| PathBuf::from(path_override.trim()));
        if let Some(ref explicit) = dir_override
            && !explicit.exists()
        {
            let msg = format!(
                "Selected legacy path does not exist: {}",
                explicit.display()
            );
            return self.update_local_ui(cx, |s| {
                s.legacy_import_report = None;
                s.legacy_import_error = Some(msg.clone());
                s.status_notice = Some(msg);
            });
        }
        let source = LegacyChatSource::detect_for_dir(dir_override, kind_override, false);
        let service = self.service.clone();
        let Some(expected_svc_gen) = self.local_unlocked_generation(cx) else {
            return;
        };
        let db_path = service.db_path().to_path_buf();
        let ent = local_ui_entity(&self.window_id, cx);
        let captured_gen = ent.update(cx, |s, cx| {
            s.legacy_import_gen = s.legacy_import_gen.saturating_add(1);
            s.legacy_import_running = true;
            s.legacy_import_error = None;
            s.status_notice = Some(format!(
                "Inspecting {} at {} (read-only on source)…",
                source.store_kind().label(),
                source.source_dir().display()
            ));
            cx.notify();
            s.legacy_import_gen
        });
        cx.notify();
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            let res = cx
                .background_spawn(async move { service.import_legacy_chat_history(&source) })
                .await;
            let allowed = weak_self
                .update(cx, |this, cx| {
                    this.local_unlocked_generation(cx) == Some(expected_svc_gen)
                })
                .unwrap_or(false);
            let _ = weak_ent.update(cx, |s, cx| {
                if s.legacy_import_gen != captured_gen {
                    return;
                }
                s.legacy_import_running = false;
                if !allowed {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(rep) => {
                        crate::spheres::settings::reload_persisted_settings_if_healthy(
                            &db_path, cx,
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
                cx.notify();
            });
            let _ = weak_self.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn render_local_archive_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let read_only = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let import_running = ui.legacy_import_running;
        let import_kind = ui.legacy_import_kind;
        let import_report = ui.legacy_import_report.clone();
        let import_error = ui.legacy_import_error.clone();
        let import_path_input = ui.legacy_import_path_input.clone();
        let path_for_btn = import_path_input.clone();

        let active_save = self.service.workspace_agent_snapshot().save_history_enabled;
        FormPageBuilder::new("local-archive-page")
            .standalone(
                PageHeader::new("Backup, Restore & Chat Import")
                    .subtitle(
                        "Back up files from approved folders or import chats from Cloak 0.11.x.",
                    )
                    .posture(".cloaklibrary v1", PrivacyBadgeTone::LocalOnly)
                    .render(cx),
                cx,
            )
            .section_sub(
                "legacy-chat-import-group",
                "Legacy Chat History Continuity (0.11.x -> Encrypted Storage)",
                "Imports macOS .conversation (ChaCha20-Poly1305) and Windows/Linux \
                 chat-history.sqlite3 losslessly with deterministic IDs (zero duplicates on \
                 re-run). Never generates a replacement key over locked or unreadable stores.",
                cx,
            )
            .row(self.local_choice_row(
                "Legacy Store Format",
                "Auto-detect chooses the format present in the folder (or current OS default).",
                (
                    "legacy-import-kind",
                    &[
                        (None, "Auto-detect"),
                        (
                            Some(LegacyStoreKind::MacOsConversations),
                            "macOS (.conversation)",
                        ),
                        (
                            Some(LegacyStoreKind::WindowsLinuxSqlite),
                            "Windows / Linux (SQLite)",
                        ),
                    ],
                    import_kind,
                ),
                |st, k| st.legacy_import_kind = k,
                cx,
            ))
            .sub(
                "Legacy 0.11.x Folder (Read-Only)",
                format!(
                    "Blank uses default OS path: {}",
                    Format::middle_truncate(&default_data_dir().display().to_string(), 62)
                ),
                div()
                    .w(px(300.))
                    .max_w_full()
                    .when_some(import_path_input, |wrap, inp| {
                        wrap.child(
                            Input::new(&inp)
                                .id("legacy-chat-import-path-input")
                                .w_full(),
                        )
                    }),
                cx,
            )
            .view_action(
                "Import Legacy Encrypted Chat History",
                "Preserves message order, timestamps, roles, continued_from links, \
                 attachments, and unsaved drafts. On first clean import, seeds your \
                 new-chat saving default only if no local choice is saved yet.",
                (
                    "legacy-chat-import-run-btn",
                    Format::pick(import_running, "Importing…", "Import Legacy Chats"),
                    Btn::Primary,
                    import_running || read_only,
                ),
                move |this, cx| {
                    let path_val = read_input_raw(&path_for_btn, cx);
                    this.trigger_legacy_chat_import(path_val, import_kind, cx);
                },
                cx,
            )
            .when_some(import_error, |f, err| {
                f.banner(
                    NoticeTone::ErrorRed,
                    "Legacy Import Error",
                    Some(err.into()),
                    cx,
                )
            })
            .when_some(import_report, |f, rep| {
                f.standalone(render_legacy_import_report(rep, active_save, cx), cx)
            })
            .section_sub(
                "archive-v2-group",
                "Encrypted Folder Archives",
                "Each .cloaklibrary v1 archive contains only the indexed files from one \
                 approved folder.",
                cx,
            )
            .view_action(
                "Export a Folder",
                "Set a passphrase and keep it for when you restore the files.",
                (
                    "archive-v2-export",
                    "Export in Files & Search",
                    Btn::Primary,
                    read_only,
                ),
                |this, cx| this.navigate_local_page(LocalPage::Library, cx),
                cx,
            )
            .view_action(
                "Restore a Folder",
                "Enter the archive passphrase and choose where to create the new folder.",
                (
                    "archive-v2-restore",
                    "Restore in Files & Search",
                    Btn::Ghost,
                    read_only,
                ),
                |this, cx| this.navigate_local_page(LocalPage::Library, cx),
                cx,
            )
            .finish_scroll(cx)
    }

    pub(crate) fn render_local_access_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let host = self.host_readonly.read(cx).host.clone();
        profile_page(
            "local-access-page",
            "Local Access",
            "Control loopback API binding, Strict Offline enforcement, and local folder permissions.",
            None,
            cx,
        )
        .child(UiSurface::group_rows(
            "local-access-group",
            [
                Row::sub(
                    "CloakDoor Loopback Listener",
                    format!(
                        "Always bound to 127.0.0.1:{} (never 0.0.0.0) · Apps paused: {}. \
                         Use Settings -> Remote Hosts for encrypted tunnels.",
                        host.door_port,
                        Format::pick(sess.apps_paused, "Yes", "No")
                    ),
                    Btn::pair(
                        StatusPill::privacy("127.0.0.1 loopback-only", PrivacyBadgeTone::LocalOnly, cx),
                        Btn::act(
                            "local-access-open-remote-hosts",
                            "Open Settings",
                            Btn::Ghost,
                            cx.listener(|this, _, window, cx| {
                                this.open_settings_at(SettingsAnchor::RemoteHosts, window, cx);
                            }),
                        ),
                    ),
                    cx,
                ),
                Row::view_action(
                    "Strict Offline Session",
                    "Blocks all external network egress across models, packs, websites, and cloud routes immediately.",
                    (
                        "local-access-toggle-offline",
                        Format::pick(
                            sess.offline_session_enforced,
                            "Turn Off Offline Session",
                            "Enable Strict Offline",
                        ),
                        Btn::Primary,
                        sess.locked,
                    ),
                    |this, cx| {
                        if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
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
                ),
            ],
            cx,
        ))
    }

    pub(crate) fn render_local_overview_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_private_inbox_from_disk(false, cx);
        self.sync_snapshots_from_disk(false, cx);
        let host = self.host_readonly.read(cx).host.clone();
        let prefs = self.prefs.read(cx).doc.clone();
        let ws = self.service.workspace_agent_snapshot();
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if !ui_ent.read(cx).local_models_dir_scanned {
            self.refresh_local_models_disk_status(cx);
        }
        let policy = PackPolicy::from_session(self.session.read(cx));
        let data_dir = self.service.data_dir();
        let pack_snap =
            RuntimePacksGlobal::sync_and_snapshot(&self.window_id, &data_dir, policy, cx);
        let ui = ui_ent.read(cx);
        let catalog = build_local_model_catalog(
            &host.local_models,
            &ui.observed_model_statuses,
            &detect_host_hardware(),
        );
        let active_datasets = pack_snap
            .dataset_installed
            .values()
            .filter(|d| d.complete)
            .count();
        let (inst_m, inst_p, inbox_n, snap_n, pref_n, guide_n) = match self.break_ui_mode(cx) {
            BreakUiMode::Empty => (0, 0, 0, 0, 0, 0),
            BreakUiMode::One => (1, 1, 1, 1, 1, 1),
            BreakUiMode::Huge => (42, 12, 1_284, 1_024, 1_024, 64),
            _ => (
                catalog.iter().filter(|m| m.installed).count(),
                active_datasets
                    + pack_snap
                        .statuses
                        .values()
                        .filter(|s| s.is_on_disk())
                        .count(),
                ui.inbox_items
                    .iter()
                    .filter(|i| i.status == "Inbox")
                    .count(),
                ui.snapshots.len(),
                prefs.items.len(),
                prefs
                    .guides
                    .iter()
                    .filter(|g| g.status != cloak_preferences::PreferenceStatus::Dismissed)
                    .count(),
            ),
        };
        const JUMPS: &[(&str, LocalPage)] = &[
            ("Open Models", LocalPage::Models),
            ("Open Benchmarks", LocalPage::Benchmarks),
            ("Open Private Inbox", LocalPage::Inbox),
            ("Open AI Profile", LocalPage::AiProfile),
            ("Open Backup & Legacy Import", LocalPage::Archive),
            ("Open Secrets & PQC", LocalPage::SecretsBroker),
            ("Open Offline Packs", LocalPage::Datasets),
        ];

        let grants = ws.grants.iter().filter(|g| !g.revoked).count();
        let guides = Format::plural(guide_n, "optional guide", "optional guides");
        let snapshots = Format::plural(snap_n, "snapshot", "snapshots");
        let packs = Format::plural(inst_p, "pack", "packs");
        let metrics = [
            (
                "Local Models",
                inst_m,
                format!("{} cataloged", catalog.len()),
            ),
            ("AI Profile", pref_n, guides),
            ("Project Grants", grants, snapshots),
            ("Private Inbox", inbox_n, format!("{packs} active")),
        ];
        profile_page(
            "local-overview-page",
            "Local Workspace Summary",
            "Unified readiness across all 7 Local pillars on this device.",
            None,
            cx,
        )
        .child(MetricStrip::tuples(
            metrics.map(|(title, count, detail)| (title, count.to_string(), detail)),
            cx,
        ))
        .child(
            UiSurface::bar().children(JUMPS.iter().enumerate().map(|(ix, &(lbl, target))| {
                Btn::v_ghost(
                    format!("overview-jump-{ix}"),
                    lbl,
                    move |this, cx| this.navigate_local_page(target, cx),
                    cx,
                )
            })),
        )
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
            let Ok(Ok(Some(mut paths))) = picker.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if this.local_action_generation(cx) == Some(expected_svc_gen) {
                    this.start_offline_pqc_scan(Some(path), expected_svc_gen, cx);
                }
            });
        })
        .detach();
    }

    fn start_offline_pqc_scan(
        &self,
        folder: Option<PathBuf>,
        expected_svc_gen: u64,
        cx: &mut Context<Self>,
    ) {
        let captured_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            s.pqc_audit_gen = s.pqc_audit_gen.saturating_add(1);
            s.pqc_audit_running = true;
            s.pqc_audit_error = None;
            cx.notify();
            s.pqc_audit_gen
        });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    match folder {
                        Some(path) => pqc_audit::scan_repo(&path),
                        None => Ok(pqc_audit::scan_machine()),
                    }
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let allowed = this.local_unlocked_generation(cx) == Some(expected_svc_gen);
                this.update_local_ui(cx, |s| {
                    if s.pqc_audit_gen != captured_gen {
                        return;
                    }
                    s.pqc_audit_running = false;
                    if allowed {
                        match result {
                            Ok(report) => {
                                s.pqc_audit_report = Some(report);
                                s.pqc_audit_error = None;
                                s.status_notice = Some(
                                    "Offline Post-Quantum Audit complete (0 bytes sent).".into(),
                                );
                            }
                            Err(err) => s.pqc_audit_error = Some(err.to_string()),
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn trigger_pqc_tls_probe(&mut self, cx: &mut Context<Self>) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let host = read_input_raw(&ui.pqc_probe_host_input, cx)
            .trim()
            .to_owned();
        if host.is_empty() {
            self.update_local_ui(cx, |s| {
                s.pqc_probe_result = None;
                s.pqc_probe_error = Some("Enter a plain public domain such as example.com.".into());
            });
            return;
        }
        let expected_profile = live.security_profile;
        let expected_offline = live.offline_session_enforced;
        let expected_epoch = live.policy_epoch;
        let expected_tor = expected_profile == SecurityProfile::AnonCloud || ui.pqc_probe_via_tor;
        let tor_available = live.tor_available;
        let captured_gen = ui_ent.update(cx, |s, cx| {
            s.invalidate_pqc_probe();
            s.pqc_probe_running = true;
            cx.notify();
            s.pqc_probe_gen
        });
        cx.notify();
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    let tor_socks_proxy = expected_tor
                        .then(|| svc.discover_managed_tor_endpoint(tor_available))
                        .flatten();
                    let req = PqcTlsProbeRequest {
                        host,
                        port: Some(443),
                        security_profile: expected_profile,
                        offline_session_enforced: expected_offline,
                        via_tor: expected_tor,
                        tor_socks_proxy,
                    };
                    pqc_audit::probe_tls_endpoint(&req).map_err(|err| err.to_string())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let allowed = this.local_unlocked_generation(cx) == Some(expected_svc_gen)
                    && this.service.snapshot().is_ok_and(|now| {
                        now.security_profile == expected_profile
                            && now.offline_session_enforced == expected_offline
                            && now.policy_epoch == expected_epoch
                    });
                this.update_local_ui(cx, |s| {
                    if s.pqc_probe_gen != captured_gen {
                        return;
                    }
                    s.pqc_probe_running = false;
                    let via_tor =
                        expected_profile == SecurityProfile::AnonCloud || s.pqc_probe_via_tor;
                    if allowed && via_tor == expected_tor {
                        match result {
                            Ok(res) => s.pqc_probe_result = Some(res),
                            Err(err) => s.pqc_probe_error = Some(err),
                        }
                    }
                });
            });
        })
        .detach();
    }
}

fn render_inbox_detail_card(
    entry: LocalInboxEntry,
    locked: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let mut subtitle = format!("{} · {}", entry.source_label, entry.created_at);
    if !entry.promoted_to.is_empty() {
        subtitle.push_str(&format!(" · Promoted: {}", entry.promoted_to.join(", ")));
    }
    UiSurface::titled_card(
        "inbox-selected-detail-card",
        format!("{} · {}", entry.title, entry.status),
        Some(subtitle.into()),
        None,
        cx,
    )
    .child(UiSurface::inset_text(entry.content.clone(), false, cx))
    .child(Btn::pair(
        unlocked_copy_btn(
            "inbox-detail-copy",
            "Copy Full Text",
            entry.content,
            "Copied Private Inbox note to clipboard.",
            locked,
            cx,
        ),
        Btn::v_ghost(
            "inbox-detail-close",
            "Close",
            |this, cx| this.update_local_ui(cx, |s| s.inbox_selected_id = None),
            cx,
        ),
    ))
}

fn render_inbox_row(
    item: &LocalInboxEntry,
    narrow_320: bool,
    selected_id: Option<&str>,
    locked: bool,
    read_only: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    use InboxMutation::{Delete, Promote, SetStatus};
    use PrivateInboxStatus::{Archived, Inbox, Triaged};

    let item_id = &item.id;
    let status = item.status;
    let is_open = selected_id == Some(item_id.as_str());
    let mutation_btn = |op: InboxMutation| {
        let (prefix, label, kind) = match op {
            SetStatus(Triaged) => ("handle", "Mark Handled", Btn::Ghost),
            SetStatus(Inbox) => ("handle", "Reopen", Btn::Ghost),
            SetStatus(Archived) => ("archive", "Archive", Btn::Ghost),
            Promote(_) => (
                "promote",
                Format::pick(item.promoted, "Promoted", "Promote"),
                Btn::Primary,
            ),
            Delete => ("delete", "Delete", Btn::Danger),
        };
        let id = item_id.clone();
        let disabled = read_only || !item.is_live || (item.promoted && matches!(op, Promote(_)));
        Btn::of(
            format!("inbox-{prefix}-{id}"),
            label,
            kind,
            disabled,
            cx.listener(move |this, _, _, cx| this.apply_inbox_mutation(&id, op.clone(), cx)),
        )
    };
    let id_open = item_id.clone();
    let body_copy = item.content.clone();
    let next_status = if status == "Inbox" { Triaged } else { Inbox };
    let collapse = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let full_title = format!("{} · {}", collapse(&item.title), status);
    let full_sub = format!(
        "{} · {} · {}",
        collapse(&item.preview),
        collapse(&item.source_label),
        collapse(&item.created_at)
    );
    let row_id = format!("inbox-row-{item_id}");
    let actions = UiSurface::row_wrap()
        .gap_1()
        .w_full()
        .child(Btn::act(
            format!("inbox-open-{item_id}"),
            Format::pick(is_open, "Hide", "Open"),
            Btn::Ghost,
            cx.listener(move |this, _, _, cx| {
                this.update_local_ui(cx, |s| {
                    s.inbox_selected_id =
                        (s.inbox_selected_id.as_ref() != Some(&id_open)).then(|| id_open.clone());
                });
            }),
        ))
        .child(unlocked_copy_btn(
            format!("inbox-copy-{item_id}"),
            "Copy",
            body_copy,
            "Copied Private Inbox item to clipboard.",
            locked,
            cx,
        ))
        .child(mutation_btn(SetStatus(next_status)))
        .when(status != "Archived", |row| {
            row.child(mutation_btn(SetStatus(Archived)))
        })
        .child(mutation_btn(Promote(safe_library_slug(&item.title))))
        .child(mutation_btn(Delete));
    if narrow_320 {
        return UiSurface::col()
            .id(row_id)
            .px_3()
            .py_2()
            .gap_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(Format::end_truncate(&full_title, 48)),
            )
            .child(
                UiSurface::quiet(Format::end_truncate(&full_sub, 84), cx)
                    .w_full()
                    .min_w_0()
                    .line_height(px(16.))
                    .max_h(px(32.))
                    .overflow_hidden(),
            )
            .child(actions);
    }
    vrow_line(
        row_id,
        Format::end_truncate(&full_title, 64),
        Format::end_truncate(&full_sub, 110),
        actions,
        cx,
    )
}

fn pqc_status(status: PqcStatus) -> (&'static str, PrivacyBadgeTone) {
    match status {
        PqcStatus::UpgradeRecommended => ("Upgrade", PrivacyBadgeTone::Caution),
        PqcStatus::ManualCheck => ("Check", PrivacyBadgeTone::Neutral),
        PqcStatus::QuantumReady => ("Ready", PrivacyBadgeTone::LocalOnly),
    }
}

fn pqc_actions(f: &PqcFinding, compact: bool, locked: bool, cx: &Context<WorkspaceWindow>) -> Div {
    let (label, tone) = pqc_status(f.status);
    let tech = f.cookbook_id.clone();
    UiSurface::row_wrap()
        .child(StatusPill::privacy(label, tone, cx))
        .when(!f.verify_command.is_empty(), |row| {
            row.child(unlocked_copy_btn(
                format!("local-pqc-copy-{}", f.id),
                Format::pick(compact, "Copy", "Copy verify"),
                f.verify_command.clone(),
                "Copied verification command.",
                locked,
                cx,
            ))
        })
        .child(Btn::act(
            format!("local-pqc-guide-{}", f.id),
            "Guide",
            Btn::Ghost,
            cx.listener(move |this, _, _, cx| {
                this.update_local_ui(cx, |s| {
                    s.pqc_selected_cookbook =
                        (s.pqc_selected_cookbook.as_ref() != Some(&tech)).then(|| tech.clone());
                });
            }),
        ))
}

fn render_pqc_report(
    ui_ent: &Entity<LocalUiState>,
    mode: BreakUiMode,
    os: &str,
    narrow_320: bool,
    locked: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let ui = ui_ent.read(cx);
    let mut body = UiSurface::col().when_some(ui.pqc_audit_error.clone(), |el, err| {
        el.child(
            PostureBanner::new(NoticeTone::ErrorRed, "Scan stopped")
                .body(err)
                .render(cx)
                .id("local-pqc-error"),
        )
    });
    let Some(rep) = pqc_report_for_mode(ui.pqc_audit_report.clone(), mode) else {
        return if ui.pqc_audit_running {
            body.child(UiSurface::quiet(
                "Scanning locally (offline, read-only)…",
                cx,
            ))
        } else {
            body.child(
                EmptyState::new(
                    "pqc-audit-empty",
                    "Not scanned yet",
                    "Audits run locally on this device and send nothing over the network.",
                )
                .render(cx),
            )
        };
    };
    let pqc_scroll = ui.pqc_scroll.clone();
    let show_not_in_use = ui.pqc_show_not_in_use;
    let target = if rep.mode == PqcAuditMode::OfflineMachine {
        Format::pick(os == "macos", "This Mac", "This Device")
    } else {
        rep.target_label.as_str()
    };
    let summary = &rep.summary;
    let mut details = vec![target.to_owned(), rep.platform];
    for (n, singular, plural) in [
        (summary.files_scanned, "file scanned", "files scanned"),
        (
            summary.symlinks_skipped,
            "symlink skipped",
            "symlinks skipped",
        ),
    ] {
        if n > 0 {
            details.push(Format::plural(n, singular, plural));
        }
    }
    details.push(format!("{} bytes sent", summary.bytes_sent));
    let metrics = [
        (
            "Needs Upgrade",
            summary.upgrade_recommended,
            "Classical defaults or pins",
        ),
        (
            "Manual Check",
            summary.manual_check,
            "Review version or vendor",
        ),
        (
            "Quantum-Ready",
            summary.quantum_ready,
            "Hybrid ML-KEM capable",
        ),
    ];
    body = body
        .child(MetricStrip::tuples(
            metrics.map(|(title, count, detail)| (title, count.to_string(), detail)),
            cx,
        ))
        .child(UiSurface::quiet(details.join(" · "), cx));

    let count = rep.findings.len();
    let row = move |f: &PqcFinding, cx: &Context<WorkspaceWindow>| {
        let mut title = f.title.clone();
        if f.owner == "vendor" {
            title.push_str(" · Vendor-managed");
        }
        let subtitle = format!("{} — {}", f.evidence, f.summary);
        (title, subtitle, pqc_actions(f, count > 8, locked, cx))
    };
    if count == 0 {
        body = body.child(UiSurface::quiet(
            format!("No cryptographic findings detected in {target}."),
            cx,
        ));
    } else if count > 8 {
        body = body.child(render_virtual_rows(
            "local-pqc-virtual",
            count,
            if narrow_320 { 118.0 } else { 86.0 },
            320.0,
            &pqc_scroll,
            cx,
            move |_, ix, _, cx| {
                let f = &rep.findings[ix];
                let (title, subtitle, actions) = row(f, cx);
                // Grouped actions live in the More menu, so keep the status visible here too.
                let (label, _) = pqc_status(f.status);
                vrow_line(
                    format!("pqc-row-{}", f.id),
                    format!("{label} · {title}"),
                    subtitle,
                    actions,
                    cx,
                )
            },
        ));
    } else {
        let rows = rep.findings.iter().map(|f| {
            let (title, subtitle, actions) = row(f, cx);
            Row::sub(title, subtitle, actions, cx)
        });
        body = body.child(UiSurface::group_rows("local-pqc-findings-group", rows, cx));
    }
    if !rep.not_in_use.is_empty() {
        body = body.child(Btn::v_toggle(
            "local-pqc-not-in-use",
            "Not installed",
            show_not_in_use,
            |this, cx| {
                this.update_local_ui(cx, |s| s.pqc_show_not_in_use = !s.pqc_show_not_in_use);
            },
            cx,
        ));
        if show_not_in_use {
            body = body.child(UiSurface::quiet(rep.not_in_use.join(" · "), cx));
        }
    }
    let (url, license) = pqc_audit::catalog_attribution();
    body.children(rep.notes.into_iter().map(|note| UiSurface::quiet(note, cx)))
        .child(render_wrapped_url_row(
            "local-pqc-attribution",
            &format!("Inspired by ({license} License)"),
            url,
            cx,
        ))
}

fn render_pqc_cookbook(
    cb: PqcCookbookEntry,
    locked: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let subtitle = format!(
        "Read-only guide · {} -> {}",
        cb.problem_algorithm, cb.solution_algorithm
    );
    let mut card = UiSurface::titled_card(
        "local-pqc-cookbook-card",
        cb.title,
        Some(subtitle.into()),
        None,
        cx,
    )
    .child(UiSurface::inset_text(cb.summary, false, cx))
    .children(
        cb.steps
            .iter()
            .enumerate()
            .map(|(i, step)| UiSurface::quiet(format!("{}. {step}", i + 1), cx)),
    );
    if !cb.verify_command.is_empty() {
        card = card
            .child(UiSurface::selectable_mono(
                "local-pqc-cookbook-cmd",
                cb.verify_command.clone(),
                cx,
            ))
            .child(unlocked_copy_btn(
                "local-pqc-cookbook-copy",
                "Copy Verify Command",
                cb.verify_command,
                "Copied verification command.",
                locked,
                cx,
            ));
    }
    for note in cb.quiet_failures {
        card = card.child(UiSurface::quiet(format!("Watch out: {note}"), cx));
    }
    for (i, url) in cb.sources.iter().enumerate() {
        card = card.child(render_wrapped_url_row(
            format!("local-pqc-source-{i}"),
            "Source",
            url,
            cx,
        ));
    }
    card.child(Btn::v_ghost(
        "local-pqc-cookbook-close",
        "Close",
        |this, cx| this.update_local_ui(cx, |s| s.pqc_selected_cookbook = None),
        cx,
    ))
}

fn render_pqc_live_probe(
    ui: &LocalUiState,
    sess: &AppSession,
    preview: bool,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let expanded = ui.pqc_show_live_probe;
    let body = UiSurface::col().child(Btn::toggle(
        "local-pqc-show-probe",
        Format::pick(
            expanded,
            "Hide Live Website Check (TLS)",
            "Optional: Check a Live Website (TLS)",
        ),
        expanded,
        cx.listener(|this, _, _, cx| {
            this.update_local_ui(cx, |s| s.pqc_show_live_probe = !s.pqc_show_live_probe);
        }),
    ));
    if !expanded {
        return body;
    }
    let tor_required = sess.security_profile == SecurityProfile::AnonCloud;
    let blocked = if sess.locked {
        Some("Unlock Cloak to check a live website.")
    } else if sess.offline_session_enforced {
        Some("Disabled while Offline Session is active.")
    } else if sess.security_profile == SecurityProfile::LocalOnly {
        Some("Disabled in Local only mode. Offline device and folder audits remain available.")
    } else if tor_required && !sess.tor_available {
        Some("Start Tor first to check a live website in Anonymous cloud mode.")
    } else {
        None
    };
    if let Some(reason) = blocked {
        return body.child(
            PostureBanner::new(NoticeTone::Neutral, "Live Website Check Unavailable")
                .body(reason)
                .render(cx),
        );
    }
    let check_btn = Btn::of(
        "local-pqc-probe-run",
        Format::pick(ui.pqc_probe_running, "Checking…", "Check Endpoint"),
        Btn::Primary,
        ui.pqc_probe_running || sess.locked || preview,
        cx.listener(|this, _, _, cx| this.trigger_pqc_tls_probe(cx)),
    );
    let route = if tor_required {
        UiSurface::row_wrap().child(StatusPill::privacy(
            "Tor required",
            PrivacyBadgeTone::AnonymousTor,
            cx,
        ))
    } else {
        UiSurface::row_wrap().child(Btn::toggle(
            "local-pqc-probe-tor",
            Format::pick(
                ui.pqc_probe_via_tor,
                "Route via Tor: ON",
                "Route via Tor: OFF",
            ),
            ui.pqc_probe_via_tor,
            cx.listener(|this, _, _, cx| {
                this.update_local_ui(cx, |s| {
                    s.pqc_probe_via_tor = !s.pqc_probe_via_tor;
                    s.invalidate_pqc_probe();
                });
            }),
        ))
    };
    body.child(UiSurface::input_bar(
        "local-pqc-probe-bar",
        ui.pqc_probe_host_input.as_ref(),
        check_btn,
    ))
    .child(route)
    .child(UiSurface::quiet(
        "Tests whether a public HTTPS host negotiates TLS 1.3 hybrid X25519MLKEM768. \
             Private and loopback addresses are blocked.",
        cx,
    ))
    .when_some(ui.pqc_probe_error.clone(), |el, err| {
        el.child(
            PostureBanner::new(NoticeTone::ErrorRed, "Endpoint check failed")
                .body(err)
                .render(cx),
        )
    })
    .when_some(ui.pqc_probe_result.as_ref(), |el, res| {
        el.child(Row::sub(
            format!("{}:{} · {}", res.host, res.port, res.route_label),
            res.summary.clone(),
            pqc_actions(&res.finding, false, sess.locked, cx),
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
    runtime_statuses: &BTreeMap<&'static str, RuntimePackStatus>,
    policy: PackPolicy,
    read_only: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<Div> {
    let mut matching = packs.iter().filter(|p| p.group == group).peekable();
    matching.peek()?;
    let checking = RuntimePackStatus::Refreshing(BreakUiMode::Normal);
    let section = UiSurface::col()
        .child(UiSurface::section_header(
            group.title(),
            Some((group.subtitle()).into()),
            cx,
        ))
        .when(group == OfflinePackGroup::PrivateMoneyTor, |el| {
            el.child(
                PostureBanner::new(
                    NoticeTone::InfoBlue,
                    "Strict Tor-Only Boundary · Private Money Packs",
                )
                .body(
                    "Private Money packs never download directly on clearnet. \
                 Tor must be running and Offline Session must be off.",
                )
                .render(cx),
            )
        });
    let cards = matching.map(|pack| {
        let pid = &pack.id;
        let (title, summary, footnote, controls) = if let Some(spec) = find_runtime_pack_spec(pid) {
            let status = runtime_statuses.get(spec.id).unwrap_or(&checking);
            let view = pack_action_view(spec, status, policy);
            let controls = WorkspaceWindow::render_runtime_pack_action_btn(
                spec,
                &view,
                "pack-install",
                Btn::Primary,
                cx,
            );
            let note = Format::pick(
                spec.requires_tor,
                "Transport: Over Tor only (opt-in · SHA-256 verified)",
                "Signed runtime bundle (SHA-256 verified before activation)",
            );
            (
                pack_title(pack, spec.title, &view.status_label),
                view.summary_note,
                note,
                controls,
            )
        } else {
            let note = Format::pick(
                pack.searchable,
                "Reference documents",
                "Offline reference dataset",
            );
            (
                pack_title(pack, &pack.name, &pack.size_label),
                pack.summary.clone(),
                note,
                dataset_controls(pack, pack_levels, runtime_statuses, policy, read_only, cx),
            )
        };
        UiSurface::titled_card(
            format!("pack-card-{pid}"),
            title,
            Some(summary.into()),
            None,
            cx,
        )
        .child(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::quiet(footnote, cx))
                .child(controls),
        )
        .child(render_wrapped_url_row(
            format!("pack-url-{pid}"),
            "Source",
            &pack.source_url,
            cx,
        ))
    });
    Some(section.children(cards))
}

fn dataset_controls(
    pack: &CategorizedOfflinePack,
    levels: &BTreeMap<String, u8>,
    statuses: &BTreeMap<&'static str, RuntimePackStatus>,
    policy: PackPolicy,
    read_only: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    use DatasetAction::*;
    let Some(ds) = DATASETS.iter().find(|ds| ds.id == pack.id) else {
        return div().into_any_element();
    };
    if read_only {
        return UiSurface::quiet("Read-only workspace", cx).into_any_element();
    }
    if ds.files.iter().any(|f| f.extract_tar_gz) {
        return UiSurface::quiet("Install this archive manually.", cx).into_any_element();
    }
    let id = ds.id;
    let level = levels.get(id).copied().unwrap_or(1);
    let status = statuses.get(id);
    let action = |a| cx.listener(move |this, _, _, cx| this.dataset_action(ds, a, cx));
    let button = |key: &str, label: &'static str, style, disabled, a| {
        let key = format!("pack-{key}-{id}");
        Btn::of(key, label, style, disabled, action(a))
    };
    let mut row = UiSurface::row_wrap().gap_1();
    if let Some(busy) = status.filter(|s| s.is_busy()) {
        row = row
            .child(UiSurface::quiet(busy.status_label(), cx))
            .child(button("cancel", "Cancel", Btn::Ghost, false, Cancel));
    } else {
        row = row.children((1..=4).map(|n| {
            let key = format!("pack-tier-{id}-{n}");
            Btn::choice(key, format!("L{n}"), level == n, action(Level(n)))
        }));
        if let Some(RuntimePackStatus::Error(msg)) = status {
            row = row.child(UiSurface::quiet(msg.clone(), cx));
        }
        if pack.installed_files < pack.total_files {
            let blocked = !super::direct_downloads_allowed(policy.profile, policy.offline);
            let label = Format::pick(status.is_some(), "Retry", "Download");
            let install = button("install", label, Btn::Primary, blocked, Download(level));
            row = row.child(match status {
                Some(RuntimePackStatus::Error(msg)) => install.tooltip(msg.clone()),
                _ => install,
            });
            if blocked {
                let reason = "Use Private cloud and turn off Offline Session to download.";
                row = row.child(UiSurface::quiet(reason, cx));
            }
        }
        if pack.installed_files > 0 && pack.installed_files == pack.total_files {
            let label = cloak_platform::PlatformCapabilities::current().file_manager_reveal_label();
            row = row.child(button("open", label, Btn::Ghost, false, Open));
        }
        if pack.installed_files > 0 {
            row = row.child(button("remove", "Remove", Btn::Danger, false, Remove));
        }
    }
    let files = ds.files.iter().filter(|file| file.min_level <= level);
    let links = files.map(|file| {
        let name = &file.installed_name;
        render_wrapped_url_row(format!("{id}-{name}"), name, &file.url, cx)
    });
    UiSurface::col()
        .child(row)
        .children(links)
        .into_any_element()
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
    let bytes = Format::bytes(rep.bytes_preserved);
    let records = Format::plural(rep.records_imported, "record", "records");
    let visible = rep.transcripts_visible_after_relaunch;
    let locked = rep.unreadable_entries.len();
    if locked > 0 {
        let entries = Format::plural(
            locked,
            "locked/unreadable entry needs",
            "locked/unreadable entries need",
        );
        format!(
            "Preserved {bytes} untouched; imported {records} ({visible} visible after relaunch); \
             {entries} key recovery."
        )
    } else {
        let transcripts = Format::plural(visible, "transcript", "transcripts");
        format!(
            "Legacy chat import complete: {bytes} preserved, {records} imported, \
             {transcripts} verified visible after relaunch."
        )
    }
}

fn render_legacy_import_report(
    rep: LegacyChatImportReport,
    active_save_history: bool,
    cx: &App,
) -> Div {
    if legacy_import_empty(&rep) {
        return UiSurface::col().child(
            PostureBanner::new(NoticeTone::Neutral, "No Legacy Chat History Found")
                .body(format!(
                    "Scanned {} ({}) with zero existing conversations and zero locked entries.",
                    rep.source_path.display(),
                    rep.store_kind.label()
                ))
                .render(cx),
        );
    }
    let saving_lbl = match rep.chat_saving_preference {
        Some(true) => "On (seeded once when unset)",
        Some(false) => "Off (seeded once when unset)",
        None => "Not specified",
    };
    let active_save_lbl = Format::pick(active_save_history, "On", "Off");
    let mut records = format!(
        "{} new · {} already present",
        rep.conversations_imported, rep.conversations_already_present
    );
    let drifted = rep.conversations_drifted;
    if drifted > 0 {
        records.push_str(&format!(" ({drifted} differ from source; local kept)"));
    }
    let deleted = rep.conversations_skipped_tombstoned;
    if deleted > 0 {
        records.push_str(&format!(" · {deleted} deleted locally"));
    }
    UiSurface::col()
        .child(MetricStrip::tuples(
            [
                (
                    "Bytes Preserved",
                    Format::bytes(rep.bytes_preserved),
                    "Legacy source untouched".to_owned(),
                ),
                (
                    "Records Imported",
                    rep.records_imported.to_string(),
                    records,
                ),
                (
                    "Visible After Relaunch",
                    rep.transcripts_visible_after_relaunch.to_string(),
                    "Verified on encrypted reload".to_owned(),
                ),
                (
                    "Imported Saving Pref",
                    saving_lbl.to_owned(),
                    format!(
                        "Active new-chat setting: {active_save_lbl} (unchanged) · {} · {} · {}",
                        Format::plural(rep.drafts_preserved, "draft", "drafts"),
                        Format::plural(rep.attachments_preserved, "attachment", "attachments"),
                        Format::plural(rep.continued_links_preserved, "link", "links")
                    ),
                ),
            ],
            cx,
        ))
        .when(!rep.unreadable_entries.is_empty(), |box_el| {
            let count = rep.unreadable_entries.len();
            let detail_rows = rep.unreadable_entries.into_iter().map(|u| {
                Row::kv_sub(
                    format!(
                        "Unreadable {} ({})",
                        Format::middle_truncate(&u.legacy_id, 42),
                        Format::bytes(u.byte_len)
                    ),
                    format!("{} — {}", u.reason, u.recovery_guidance),
                    Format::middle_truncate(&u.source_path.display().to_string(), 36),
                    cx,
                )
            });
            box_el
                .child(
                    PostureBanner::new(
                        NoticeTone::SecurityOrange,
                        format!(
                            "Locked or Unreadable Legacy History ({} preserved untouched)",
                            Format::plural(count, "entry", "entries")
                        ),
                    )
                    .body(
                        "These encrypted entries could not be unlocked — they are \
                     distinct from empty history. Source files were kept untouched \
                     and no replacement key was generated. Unlock your OS Keychain / \
                     Secret Service / DPAPI account and click Import Legacy Chats again.",
                    )
                    .render(cx),
                )
                .child(UiSurface::group_rows(
                    "legacy-import-unreadable-group",
                    detail_rows,
                    cx,
                ))
        })
}
