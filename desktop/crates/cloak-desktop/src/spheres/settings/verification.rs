//! What this running copy can show in Settings → Status & Proofs.
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_core::trust_bundle::{decode_standard_base64, sha256_file_hex, sha256_hex};
use cloak_ui_kit::{BrandMark, CopySecretButton, Format, LucideIcon, Row, ThemeTokens, UiSurface};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::{path::PathBuf, process::Command};

#[derive(Clone, Default)]
pub(super) enum Verification {
    #[default]
    Idle,
    Reading,
    Ready(Release),
}

#[derive(Clone, Default)]
pub(super) struct Release {
    executable: PathBuf,
    sha256: Option<String>,
    signature: String,
    cd_hash: Option<String>,
    release_key: Option<String>,
}

impl Release {
    fn read() -> Self {
        let mut info = Self::default();
        if let Ok(path) = std::env::current_exe() {
            info.sha256 = sha256_file_hex(&path).ok();
            info.executable = path;
            if cloak_platform::PlatformCapabilities::current().supports_apple_code_signature() {
                info.read_apple_signature();
            }
        }
        info
    }

    fn read_apple_signature(&mut self) {
        if let Some(c) = self
            .executable
            .parent()
            .and_then(|d| d.parent())
            .filter(|d| d.ends_with("Contents"))
            && let Ok(o) = Command::new("/usr/bin/plutil")
                .args(["-extract", "RegentsPQReleasePublicKey", "raw", "-o", "-"])
                .arg(c.join("Info.plist"))
                .output()
            && o.status.success()
            && let Ok(b) = decode_standard_base64(String::from_utf8_lossy(&o.stdout).trim())
            && b.len() == 1952
        {
            self.release_key = Some(sha256_hex(&b));
        }
        self.signature = "Unavailable".into();
        let cs = |args: &[&str]| {
            Command::new("/usr/bin/codesign")
                .args(args)
                .arg(&self.executable)
                .output()
        };
        let Ok(det) = cs(&["--display", "--verbose=4"]) else {
            return;
        };
        let txt = String::from_utf8_lossy(&det.stderr);
        if !det.status.success() {
            if txt.contains("not signed at all") {
                self.signature = "Unsigned".into();
            }
            return;
        }
        let fld = |k: &str| txt.lines().find_map(|l| l.strip_prefix(k));
        self.cd_hash = fld("CDHash=").map(str::to_owned);
        let Ok(chk) = cs(&["--verify"]) else { return };
        self.signature = if !chk.status.success() {
            "Invalid".into()
        } else if fld("Signature=") == Some("adhoc") {
            "Ad-hoc (Dev)".into()
        } else if let Some(t) = fld("TeamIdentifier=").filter(|s| *s != "not set") {
            format!("Team {t}")
        } else {
            "Signed".into()
        };
    }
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
                async { Release::read() },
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
