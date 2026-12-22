//! What this running copy can show in Settings → Status & Proofs.
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::host_fs_ops::{
    ReleaseVerificationInfo as Release, inspect_running_release_verification,
};
use cloak_ui_kit::{BrandMark, CopySecretButton, Format, LucideIcon, Row, ThemeTokens, UiSurface};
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
