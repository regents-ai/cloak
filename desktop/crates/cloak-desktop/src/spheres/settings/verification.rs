//! What this running copy can show in Settings → Status & Proofs.
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::host_fs_ops::{
    ReleaseVerificationInfo as Release, inspect_running_release_verification,
};
use cloak_ui_kit::{BrandMark, CopySecretButton, Format, LucideIcon, Row, ThemeTokens, UiSurface};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Default)]
pub(super) enum Verification {
    #[default]
    Idle,
    Reading,
    Ready(Release),
}

impl WorkspaceWindow {
    pub(super) fn open_update_checksum(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::updater::{UpdaterState, updater_snapshot};
        use cloak_ui_kit::{ActionBar, Btn, ConfirmSheet};
        use gpui_kit::component::WindowExt as _;
        let UpdaterState::Verified(update) = updater_snapshot(cx).state else {
            return;
        };
        self.open_settings_dialog("Verify Download", 560., true, window, cx, move |ws, w, cx| {
            let done = Btn::ghost("updater-checksum-done", "Done", |_, w, cx| w.close_dialog(cx)).primary();
            let footer = ActionBar::new("updater-checksum-footer").primary(done).render(cx).into_any_element();
            let live = matches!(updater_snapshot(cx).state, UpdaterState::Verified(ref v) if v == &update);
            if !live || ws.session.read(cx).locked {
                return (div().child("This download is no longer selected.").into_any_element(), footer);
            }
            let name = update.path.file_name().and_then(|s| s.to_str()).unwrap_or("Installer");
            let caps = ws.service.platform_capabilities();
            let (shell, command) = caps.file_checksum_command(&update.path.to_string_lossy());
            let value = |id: &'static str, label: &'static str, text: &str| {
                h_flex().w_full().min_w_0().items_start().gap_2().p_2()
                    .bg(cx.theme().secondary).rounded_md()
                    .child(div().flex_1().min_w_0().whitespace_normal().text_xs()
                        .font_family(cx.theme().mono_font_family.clone()).child(text.to_owned()))
                    .child(CopySecretButton::plain(id, label, label, text.to_owned(), false))
            };
            let mut body = ConfirmSheet::clamped_scroll("updater-checksum-scroll", w)
                .gap_2().text_sm()
                .child(div().font_medium().child(name.to_owned()))
                .child(format!("1. Run this command in {shell}."))
                .child(value("updater-copy-command", "Copy command", &command));
            let hash = value("updater-copy-sha256", "Copy SHA-256", &update.sha256);
            if update.has_signed_checksum() && let Ok(url) = update.release.checksums_url() {
                let link = ws.s_btn(
                    "updater-checksum-github", "SHA256SUMS.txt on GitHub", ws.session.read(cx).offline_session_enforced,
                    move |this, w, cx| {
                        w.close_dialog(cx);
                        this.open_update_url(&url, w, cx);
                    },
                    cx,
                ).child(BrandMark::icon(LucideIcon::ExternalLink, 12.));
                body = body.child("2. Find this filename in the signed checksum list.")
                    .child(link)
                    .child("3. Compare all 64 characters with the command output and the SHA-256 below.");
            } else {
                body = body.child("2. Compare the command output with the SHA-256 Cloak calculated below.");
            }
            let body = body.child(hash).child("If they differ, don’t install the update.");
            (body.into_any_element(), footer)
        });
    }

    pub(super) fn verification_rows(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let db = self.service.db_path();
        let (exp, state) = {
            let st = SettingsGlobal::ensure(&self.window_id, &db, cx).0;
            (st.show_commands, st.verification.clone())
        };
        if matches!(state, Verification::Idle) {
            SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |u| {
                u.verification = Verification::Reading
            });
            self.spawn_settings_bg_guarded(
                AsyncSlot::Verification,
                false,
                async { inspect_running_release_verification() },
                |ws, r, cx| ws.update_settings_ui(cx, |s| s.verification = Verification::Ready(r)),
                cx,
            );
        }
        let pending = !matches!(state, Verification::Ready(_));
        let info = match state {
            Verification::Ready(r) => r,
            _ => Release {
                executable: std::env::current_exe().unwrap_or_default(),
                ..Default::default()
            },
        };
        let preview = self.is_any_break_ui_active(cx);
        let cmp = UiSurface::row_wrap()
            .gap_2()
            .child(self.s_link(
                "settings-compare-releases",
                "GitHub Releases",
                crate::updater::RELEASES_PAGE_URL,
                cx,
            ))
            .child(self.s_link(
                "settings-compare-website",
                "Website",
                "https://regents.sh/cloak/install",
                cx,
            ));
        let chev = if exp {
            LucideIcon::ChevronDown
        } else {
            LucideIcon::ChevronRight
        };
        let cmd_btn = self
            .s_btn(
                "settings-verify-commands",
                "Terminal Commands",
                info.executable.as_os_str().is_empty(),
                |ws, _, cx| ws.tog_ui(cx, |s| &mut s.show_commands),
                cx,
            )
            .ghost()
            .m_2()
            .child(BrandMark::icon(chev, 13.));
        let copy_row = |id, lbl, note: &str, val: Option<String>, hint| {
            let lim = if narrow {
                16
            } else if note.is_empty() {
                35
            } else {
                23
            };
            let txt = if pending {
                "Calculating…"
            } else if note.is_empty() {
                "Unavailable"
            } else {
                note
            };
            let right = h_flex()
                .gap_1()
                .items_center()
                .min_w_0()
                .min_h(px(20.))
                .when(!note.is_empty() || val.is_none(), |el| {
                    el.child(UiSurface::quiet(txt.to_owned(), cx))
                })
                .when_some(val, |el, text| {
                    let tip = format!("{hint} · {text}");
                    let m = div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(11.))
                        .font_features(ThemeTokens::tabular_nums());
                    el.child(m.child(Format::middle_truncate(&text, lim)))
                        .child(CopySecretButton::plain(id, hint, tip, text, preview))
                });
            Row::custom(lbl, None, right, cx).into_any_element()
        };
        let mut rows = vec![copy_row(
            "settings-fingerprint",
            "Fingerprint",
            "",
            info.sha256,
            "Copy fingerprint",
        )];
        if self
            .service
            .platform_capabilities()
            .supports_apple_code_signature()
        {
            let note = Format::pick(info.release_key.is_some(), "Pinned", "Not enrolled");
            rows.push(copy_row(
                "settings-signature",
                "Apple Signature",
                &info.signature,
                info.cd_hash,
                "Copy signature hash",
            ));
            rows.push(copy_row(
                "settings-release-key",
                "Release Key",
                note,
                info.release_key,
                "Copy release key fingerprint",
            ));
        }
        rows.push(Row::custom("Compare", None, cmp, cx).into_any_element());
        rows.push(cmd_btn.into_any_element());
        if exp && let Some(p) = info.executable.to_str().filter(|s| !s.is_empty()) {
            for (t, c) in
                cloak_platform::PlatformCapabilities::current().app_fingerprint_commands(p)
            {
                rows.push(copy_row(t, t, "", Some(c), "Copy command"));
            }
        }
        rows
    }
}
