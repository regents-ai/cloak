//! Shared integration & rail shell for Cloud, Private Funds, and Regents.
//!
//! Domain isolation guarantees:
//! - Private Funds enforces its own mandatory Tor policy (never substituting Cloud `token_tor`).
//! - All async tasks carry monotonic generation tokens, abort handles, and session lock/epoch fences.
//! - Sensitive clipboard writes use salted digests + automatic timer/teardown scrub.

use std::future::Future;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{Ordering, compiler_fence};
use std::time::Duration;

use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{SecretStore, reject_symlink_path};
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    OWNED_CLIPBOARD_MARKER, random_clipboard_salt, salted_clipboard_digest,
};
use cloak_desktop_service::{DesktopService, PresenceEvidence, ServiceError, ServiceSnapshot};
use cloak_ui_kit::{
    BreakUiMode, Btn, GalleryGrid, NoticeTone, PrivacyBadgeTone, QrMatrix, act_btn, banner, btn,
    btn_pair, card_box, col, empty_state_card, gallery_search, grouped_rows, kv_row,
    middle_truncate, pick, privacy_pill, qr_code_card, quiet_value, row_wrap, section_heading_sm,
    section_heading_xs, selectable_row, wrap_bar,
};
use gpui_kit::component::{WindowExt as _, button::Button, h_flex, input::InputState, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use crate::state::AbortSlot;

/// Explicit domain posture badges so Private Funds never substitutes Cloud `token_tor`.
pub(crate) const PRIVATE_FUNDS_TOR_BADGE: (&str, PrivacyBadgeTone) =
    ("Tor Mandatory", PrivacyBadgeTone::AnonymousTor);
pub(crate) const REGENTS_ONLINE_BADGE: (&str, PrivacyBadgeTone) =
    ("Regents Online", PrivacyBadgeTone::Neutral);

pub(crate) type ClipboardDigest = ([u8; 16], [u8; 32]);

pub(crate) fn wipe_bytes(bytes: &mut [u8]) {
    bytes
        .iter_mut()
        .for_each(|b| unsafe { std::ptr::write_volatile(b, 0) });
    compiler_fence(Ordering::SeqCst);
}

pub(crate) fn wipe_secret_string(secret: &mut String) {
    unsafe { wipe_bytes(secret.as_bytes_mut()) };
    secret.clear();
}

pub(crate) fn wipe_opt_secret(opt: &mut Option<String>) {
    if let Some(mut s) = opt.take() {
        wipe_secret_string(&mut s);
    }
}

pub(crate) fn make_clipboard_digest(secret: &str) -> ClipboardDigest {
    let salt = random_clipboard_salt();
    (salt, salted_clipboard_digest(&salt, secret))
}

pub(crate) fn wipe_clipboard_digest((salt, digest): &mut ClipboardDigest) {
    wipe_bytes(salt);
    wipe_bytes(digest);
}

pub(crate) fn scrub_clipboard_digest(cx: &mut App, mut target: ClipboardDigest) {
    if let Some(mut cur) = cx.read_from_clipboard().and_then(|i| i.text()) {
        let hit = salted_clipboard_digest(&target.0, &cur) == target.1;
        wipe_secret_string(&mut cur);
        if hit {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        }
    }
    wipe_clipboard_digest(&mut target);
}

pub(crate) fn copy_ephemeral_secret(
    cx: &mut App,
    service: &DesktopService,
    secret: &str,
    ttl: Duration,
) -> Task<()> {
    let target = make_clipboard_digest(secret);
    cx.write_to_clipboard(ClipboardItem::new_string(secret.to_owned()));
    let _ = service.set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
    let svc = service.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(ttl).await;
        cx.update(|cx| {
            scrub_clipboard_digest(cx, target);
            let _ = svc.set_owned_clipboard_secret(None);
        });
    })
}

/// Unified monotonic generation + busy flag + RAII `AbortSlot` for guarded async operations.
#[derive(Clone, Default)]
pub(crate) struct AsyncSlot {
    pub gen_id: u64,
    pub busy: bool,
    pub abort: AbortSlot,
}

impl AsyncSlot {
    pub(crate) fn begin(&mut self) -> u64 {
        self.abort.abort_now();
        self.gen_id = self.gen_id.saturating_add(1);
        self.busy = true;
        self.gen_id
    }
    pub(crate) fn cancel(&mut self) {
        self.abort.abort_now();
        self.gen_id = self.gen_id.saturating_add(1);
        self.busy = false;
    }
    pub(crate) fn finish_if(&mut self, gen_id: u64) -> bool {
        if self.gen_id != gen_id {
            return false;
        }
        self.busy = false;
        self.abort.disarm();
        true
    }
}

pub(crate) fn session_online_unlocked(s: &ServiceSnapshot) -> bool {
    !s.locked && !s.offline_session_enforced && s.security_profile != SecurityProfile::LocalOnly
}

pub(crate) fn session_fence_matches(
    now: &ServiceSnapshot,
    sgen: u64,
    epoch: u64,
    require_tor: bool,
) -> bool {
    session_online_unlocked(now)
        && (!require_tor || now.tor_available)
        && now.service_generation == sgen
        && now.policy_epoch == epoch
}

pub(crate) fn spawn_slot_tokio<V: 'static, T: Send + 'static>(
    view: &mut V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot_of: fn(&mut V) -> &mut AsyncSlot,
    work: impl Future<Output = T> + Send + 'static,
    apply: impl FnOnce(&mut V, u64, T, &mut Context<V>) + 'static,
) -> u64 {
    let slot = slot_of(view);
    let op_gen = slot.begin();
    let abort = slot.abort.clone();
    cx.notify();
    spawn_tokio_checked(
        cx,
        service,
        &abort,
        move |v, _| slot_of(v).gen_id == op_gen,
        work,
        move |v, out, cx| {
            if slot_of(v).finish_if(op_gen) {
                apply(v, op_gen, out, cx);
            }
        },
    );
    op_gen
}

pub(crate) fn set_opt_input(
    slot: &Option<Entity<InputState>>,
    val: impl Into<SharedString>,
    w: &mut Window,
    cx: &mut App,
) {
    if let Some(inp) = slot {
        inp.update(cx, |s, cx| s.set_value(val.into(), w, cx));
    }
}

pub(crate) fn read_opt_input(slot: &Option<Entity<InputState>>, cx: &App) -> String {
    slot.as_ref()
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_default()
}

pub(crate) fn spawn_tokio_checked<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    is_still_valid: impl Fn(&mut V, &App) -> bool + 'static,
    work: impl Future<Output = T> + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    slot.abort_now();
    let join = service.runtime_bridge().spawn(work);
    let abort = join.abort_handle();
    slot.arm(move || abort.abort());
    let slot_handle = slot.clone();
    cx.spawn(async move |weak, cx| {
        let Ok(out) = join.await else { return };
        let _ = weak.update(cx, |view, cx| {
            if is_still_valid(view, cx) {
                slot_handle.disarm();
                apply(view, out, cx);
            }
        });
    })
    .detach();
}

pub(crate) fn spawn_bg_ui<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |weak, cx| {
        let out = cx.background_executor().spawn(async move { work() }).await;
        let _ = weak.update(cx, |view, cx| apply(view, out, cx));
    })
    .detach();
}

pub(crate) fn spawn_bg_fenced<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    service: &DesktopService,
    (sgen, epoch, require_tor): (u64, u64, bool),
    work: impl FnOnce(DesktopService) -> T + Send + 'static,
    apply: impl FnOnce(&mut V, T, bool, &mut Context<V>) + 'static,
) {
    let (svc_work, svc_check) = (service.clone(), service.clone());
    spawn_bg_ui(
        cx,
        move || work(svc_work),
        move |view, out, cx| {
            let ok = svc_check
                .snapshot()
                .is_ok_and(|now| session_fence_matches(&now, sgen, epoch, require_tor));
            apply(view, out, ok, cx);
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_owner_presence_op<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    service: &DesktopService,
    prompt: String,
    (sgen, epoch, require_tor): (u64, u64, bool),
    on_auth_err: impl FnOnce(&mut V, String, bool, &mut Context<V>) + 'static,
    before_work: impl FnOnce(&mut V, Option<&ServiceSnapshot>, &mut Context<V>) -> bool + 'static,
    work: impl FnOnce(DesktopService, PresenceEvidence) -> Result<T, ServiceError> + Send + 'static,
    on_done: impl FnOnce(&mut V, Result<T, ServiceError>, bool, &mut Context<V>) + 'static,
) {
    let svc = service.clone();
    let rx = svc.request_owner_presence_async(prompt, sgen);
    let check = move |s: &DesktopService| {
        s.snapshot()
            .is_ok_and(|now| session_fence_matches(&now, sgen, epoch, require_tor))
    };
    cx.spawn(async move |weak, cx| {
        let presence = match rx.recv().await {
            Ok(Ok(p)) => p,
            res => {
                let msg = res.map_or_else(
                    |_| "Owner authentication did not complete.".into(),
                    |r| r.unwrap_err().to_string(),
                );
                let _ = weak.update(cx, |v, cx| on_auth_err(v, msg, check(&svc), cx));
                return;
            }
        };
        if !weak
            .update(cx, |view, cx| {
                let now = svc.snapshot().ok();
                let valid = now
                    .as_ref()
                    .filter(|s| session_fence_matches(s, sgen, epoch, require_tor));
                if valid.is_none() {
                    svc.teardown_custody_sidecars("Posture changed during Owner Presence");
                }
                before_work(view, valid, cx)
            })
            .unwrap_or(false)
        {
            return;
        }
        let svc_bg = svc.clone();
        let res = cx
            .background_executor()
            .spawn(async move { work(svc_bg, presence) })
            .await;
        let _ = weak.update(cx, |v, cx| on_done(v, res, check(&svc), cx));
    })
    .detach();
}

macro_rules! ensure {
    ($cond:expr, $msg:expr) => {
        if !($cond) {
            return Err($msg.into());
        }
    };
}
pub(crate) use ensure;

macro_rules! default_struct {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                $fvis:vis $field:ident: $ty:ty $(= $init:expr)?,
            )*
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $(
                $(#[$fmeta])*
                $fvis $field: $ty,
            )*
        }
        impl Default for $name {
            fn default() -> Self {
                Self {
                    $(
                        $(#[$fmeta])*
                        $field: $crate::spheres::shared_integration::default_struct!(@v $($init)?),
                    )*
                }
            }
        }
    };
    (@v $init:expr) => { $init };
    (@v) => { Default::default() };
}
pub(crate) use default_struct;

macro_rules! tor_http_client {
    ($via_tor:expr, $tor_proxy:expr, $tor_err:expr) => {
        cloak_core::TorSocksResolver::new($tor_proxy).build_http_client(
            $via_tor,
            std::time::Duration::from_secs(12),
            Some("Regents-Cloak-Desktop/1.0"),
            $tor_err,
            |e| e,
            |e| cloak_core::diagnostics::redact_diagnostic_text(&e),
        )
    };
}
pub(crate) use tor_http_client;

macro_rules! send_bounded_http {
    ($req:expr, $limit:expr, $label:expr) => {{
        async {
            let limit: usize = $limit;
            let too_large = format!(
                "{} exceeded {} MiB safety limit.",
                $label,
                limit / 1_048_576
            );
            let mut resp = $req
                .send()
                .await
                .map_err($crate::spheres::shared_integration::redacted_error)?;
            let code = resp.status().as_u16();
            if resp.content_length().is_some_and(|n| n > limit as u64) {
                return Err(too_large);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err($crate::spheres::shared_integration::redacted_error)?
            {
                if bytes.len().saturating_add(chunk.len()) > limit {
                    return Err(too_large);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok::<(u16, Vec<u8>), String>((code, bytes))
        }
        .await
    }};
}
pub(crate) use send_bounded_http;

pub(crate) fn redacted_error(error: impl std::fmt::Display) -> String {
    redact_diagnostic_text(&error.to_string())
}

pub(crate) fn nonempty_json_str(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn format_countdown_secs(secs: i64) -> String {
    let s = secs.max(0);
    format!("{}m {:02}s", s / 60, s % 60)
}

pub(crate) fn open_existing_vault(
    data_dir: &Path,
) -> Result<Option<EncryptedCredentialStore>, String> {
    let path = data_dir.join("credentials.enc");
    let bytes = EncryptedCredentialStore::read_sealed_if_present(&path).map_err(redacted_error)?;
    bytes
        .map(|b| EncryptedCredentialStore::open_from_bytes(path, SecretStore::new(data_dir), &b))
        .transpose()
        .map_err(redacted_error)
}

pub(crate) fn with_vault_lock<T>(
    data_dir: &Path,
    action: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let path = data_dir.join("credentials.enc");
    reject_symlink_path(&path).map_err(redacted_error)?;
    cloak_core::storage::with_file_lock(&path, || Ok::<_, std::io::Error>(action(&path)))
        .map_err(redacted_error)?
}

pub(crate) fn readout_row(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    value: impl Into<String>,
    tag: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    selectable_row(id, title, value, true, quiet_value(tag, cx), cx)
}

pub(crate) fn plain_sel_row(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    value: impl Into<String>,
    cx: &App,
) -> AnyElement {
    selectable_row(id, title, value, true, div(), cx)
}

pub(crate) fn integration_posture_banner(
    (badge, badge_tone): (&'static str, PrivacyBadgeTone),
    tone: NoticeTone,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    action: Option<Button>,
    cx: &App,
) -> Div {
    let footer = row_wrap()
        .items_center()
        .child(privacy_pill(badge, badge_tone, cx))
        .when_some(action, |row, b| row.child(b));
    banner(tone, title, detail, cx).child(footer)
}

pub(crate) fn unavailable_integration_card(
    id: impl Into<ElementId>,
    title: &str,
    subtitle: &str,
    reason: &str,
    rows: Vec<(&'static str, String)>,
    action: Option<Button>,
    cx: &App,
) -> Stateful<Div> {
    let notice = banner(
        NoticeTone::SecurityOrange,
        format!("{title} unavailable in this build"),
        reason.to_owned(),
        cx,
    )
    .when_some(action, |b, btn| b.child(h_flex().child(btn)));
    let kv: Vec<_> = rows
        .into_iter()
        .map(|(k, v)| kv_row(k, None, v, cx))
        .collect();
    card_box(id, cx).child(
        v_flex()
            .gap_3()
            .min_w_0()
            .child(
                col()
                    .gap_1()
                    .child(section_heading_sm(title.to_owned()))
                    .child(quiet_value(subtitle.to_owned(), cx)),
            )
            .child(notice)
            .when(!kv.is_empty(), |el| {
                el.child(grouped_rows(format!("unavail-kv-{title}"), kv, cx))
            }),
    )
}

pub(crate) fn qr_detail_row(
    (id, matrix, size): (impl Into<ElementId>, Option<Arc<QrMatrix>>, f32),
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    url: Option<&str>,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
    let info = v_flex()
        .flex_1()
        .min_w(px(160.))
        .gap_1p5()
        .child(section_heading_xs(title))
        .when_some(detail, |c, note| c.child(quiet_value(note, cx)))
        .when_some(url, |c, link| {
            c.child(quiet_value(middle_truncate(link, 56), cx))
        })
        .child(actions);
    h_flex()
        .px_3()
        .py_2()
        .gap_3()
        .flex_wrap()
        .child(qr_code_card(id, matrix, size, cx))
        .child(info)
}

type ExtraClearCb = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct SearchableGallery {
    ids: [&'static str; 4],
    copy: [&'static str; 4],
    generation: u64,
    heading: Option<(String, Option<usize>)>,
    trailing_note: Option<&'static str>,
    extra: Option<(Stateful<Div>, bool, ExtraClearCb)>,
    card_width: (f32, f32, f32),
    cards: Vec<(String, Stateful<Div>)>,
}

impl SearchableGallery {
    /// `ids`: `[filter_id, grid_id, empty_id, clear_id]`,
    /// `copy`: `[placeholder, clear_label, empty_title, empty_detail]`.
    pub(crate) fn new(
        ids: [&'static str; 4],
        copy: [&'static str; 4],
        generation: u64,
        card_width: (f32, f32, f32),
        cards: Vec<(String, Stateful<Div>)>,
    ) -> Self {
        Self {
            ids,
            copy,
            generation,
            heading: None,
            trailing_note: None,
            extra: None,
            card_width,
            cards,
        }
    }
    pub(crate) fn heading(mut self, title: impl Into<String>, total: Option<usize>) -> Self {
        self.heading = Some((title.into(), total));
        self
    }
    pub(crate) fn trailing(mut self, note: &'static str) -> Self {
        self.trailing_note = Some(note);
        self
    }
    pub(crate) fn extra(
        mut self,
        bar: Stateful<Div>,
        active: bool,
        on_clear: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.extra = Some((bar, active, Rc::new(on_clear)));
        self
    }
}

impl RenderOnce for SearchableGallery {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let [filter_id, grid_id, empty_id, clear_id] = self.ids;
        let [placeholder, clear_label, empty_title, empty_detail] = self.copy;
        let (filter, search) = gallery_search(filter_id, placeholder, self.generation, window, cx);
        let query = filter.read(cx).value().trim().to_lowercase();
        let cards: Vec<_> = self
            .cards
            .into_iter()
            .filter_map(|(h, c)| (query.is_empty() || h.contains(&query)).then_some(c))
            .collect();
        let filtered = self.extra.as_ref().is_some_and(|e| e.1) || !query.is_empty();
        let top = match (self.heading, self.trailing_note) {
            (Some((h, total)), _) => {
                let title = match total {
                    Some(t) if filtered => format!("{h} · {} of {t}", cards.len()),
                    Some(_) => format!("{h} · {}", cards.len()),
                    None => h,
                };
                wrap_bar()
                    .justify_between()
                    .child(section_heading_sm(title))
                    .child(search)
            }
            (None, Some(note)) => wrap_bar()
                .justify_between()
                .child(search)
                .child(quiet_value(note, cx).min_w_0().max_w_full()),
            (None, None) => wrap_bar().justify_end().child(search),
        };
        let mk_clear = |f: Entity<InputState>, cb: Option<ExtraClearCb>| {
            act_btn(clear_id, clear_label, Btn::Ghost, move |_, w, cx| {
                f.update(cx, |s, cx| s.set_value("", w, cx));
                if let Some(cb) = cb.as_ref() {
                    cb(w, cx);
                }
            })
        };
        let has_extra = self.extra.is_some();
        let (extra_bar, extra_cb) = match self.extra {
            Some((bar, _, cb)) => (
                Some(bar.when(filtered, |r| {
                    r.child(mk_clear(filter.clone(), Some(cb.clone())))
                })),
                Some(cb),
            ),
            None => (None, None),
        };
        let body: AnyElement = if cards.is_empty() {
            let clear = (!has_extra).then(|| mk_clear(filter, extra_cb).into_any_element());
            empty_state_card(empty_id, empty_title, empty_detail, clear, cx).into_any_element()
        } else {
            let (min, max, gap) = self.card_width;
            GalleryGrid {
                id: grid_id,
                min,
                max,
                gap,
                cards,
            }
            .into_any_element()
        };
        col()
            .gap(px(10.))
            .child(top)
            .when_some(extra_bar, |el, b| el.child(b))
            .child(body)
    }
}

/// Shared cross-platform GPUI confirmation dialog before opening any external web URL.
///
/// Re-verifies live posture (`!locked`, `!offline_session_enforced`, `PrivateCloud`,
/// matching `(service_generation, policy_epoch)`, non-fixture mode, and normal BreakUI)
/// at confirm time so stale dialogs never bypass privacy posture changes.
pub(crate) fn open_external_url_confirm_dialog(
    service: &DesktopService,
    window_id: String,
    id_prefix: &'static str,
    url: String,
    window: &mut Window,
    cx: &mut App,
) {
    let browser_ok = |s: &ServiceSnapshot| {
        !s.locked
            && !s.offline_session_enforced
            && s.security_profile == SecurityProfile::PrivateCloud
    };
    let in_break_ui = cloak_ui_kit::break_ui_mode_for(&window_id, cx) != BreakUiMode::Normal;
    let sess = service
        .snapshot()
        .ok()
        .filter(|s| browser_ok(s) && !in_break_ui && !service.is_fixture_mode())
        .map(|s| (s.service_generation, s.policy_epoch));
    let svc = service.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let copy_url = url.clone();
        let copy_svc = svc.clone();
        let copy_win = window_id.clone();
        let copy_dis = in_break_ui || svc.snapshot().is_ok_and(|s| s.locked);
        let copy = btn(
            format!("{id_prefix}-copy"),
            "Copy Link",
            Btn::Ghost,
            copy_dis,
            move |_, w, cx| {
                w.close_dialog(cx);
                let ok = cloak_ui_kit::break_ui_mode_for(&copy_win, cx) == BreakUiMode::Normal
                    && copy_svc.snapshot().is_ok_and(|s| !s.locked);
                if ok {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                }
            },
        );
        let open_url = url.clone();
        let open_svc = svc.clone();
        let open_win = window_id.clone();
        let open = btn(
            format!("{id_prefix}-open"),
            "Open Browser",
            Btn::Primary,
            sess.is_none(),
            move |_, w, cx| {
                w.close_dialog(cx);
                let ok = cloak_ui_kit::break_ui_mode_for(&open_win, cx) == BreakUiMode::Normal
                    && !open_svc.is_fixture_mode()
                    && sess.is_some_and(|(g, e)| {
                        open_svc.snapshot().is_ok_and(|s| {
                            browser_ok(&s) && s.service_generation == g && s.policy_epoch == e
                        })
                    });
                if ok && !cfg!(test) {
                    cx.open_url(&open_url);
                }
            },
        );
        let cancel = act_btn(
            format!("{id_prefix}-cancel"),
            "Cancel",
            Btn::Ghost,
            |_, w, cx| w.close_dialog(cx),
        );
        let msg = pick(
            sess.is_some(),
            "Your browser will connect directly outside Cloak.",
            "Browser access is unavailable in this mode.",
        );
        dialog
            .title("Open external link?")
            .centered()
            .w(px(440.))
            .child(quiet_value(msg, cx))
            .child(cloak_ui_kit::selectable_text(
                format!("{id_prefix}-url"),
                url.clone(),
                cx,
            ))
            .footer(h_flex().gap_2().child(copy).child(btn_pair(cancel, open)))
    });
}
