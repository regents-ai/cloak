//! What this running copy can show in Settings → Status & Proofs.
use super::engine::{copy_btn, label_row};
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_ui_kit::{LucideIcon, lucide_icon, middle_truncate, pick, quiet_value};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;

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
    #[cfg(target_os = "macos")]
    signature: String,
    #[cfg(target_os = "macos")]
    cd_hash: Option<String>,
    #[cfg(target_os = "macos")]
    release_key: Option<String>,
}

impl Release {
    fn read() -> Self {
        let mut info = Self::default();
        if let Ok(path) = std::env::current_exe() {
            info.sha256 = sha256_file_hex(&path).ok();
            info.executable = path;
            #[cfg(target_os = "macos")]
            info.read_macos();
        }
        info
    }

    #[cfg(target_os = "macos")]
    fn read_macos(&mut self) {
        use cloak_core::trust_bundle::{decode_standard_base64, sha256_hex};
        use std::process::Command;

        if let Some(contents) = self.executable.parent().and_then(|d| d.parent())
            && contents.ends_with("Contents")
            && let Ok(val) = Command::new("/usr/bin/plutil")
                .args(["-extract", "RegentsPQReleasePublicKey", "raw", "-o", "-"])
                .arg(contents.join("Info.plist"))
                .output()
            && val.status.success()
            && let Ok(bytes) = decode_standard_base64(String::from_utf8_lossy(&val.stdout).trim())
            && bytes.len() == 1952
        {
            self.release_key = Some(sha256_hex(&bytes));
        }

        self.signature = "Unavailable".into();
        let cs = |args: &[&str]| {
            Command::new("/usr/bin/codesign")
                .args(args)
                .arg(&self.executable)
                .output()
        };
        let Ok(details) = cs(&["--display", "--verbose=4"]) else {
            return;
        };
        let text = String::from_utf8_lossy(&details.stderr);
        if !details.status.success() {
            if text.contains("not signed at all") {
                self.signature = "Unsigned".into();
            }
            return;
        }
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k));
        self.cd_hash = field("CDHash=").map(str::to_owned);
        let Ok(check) = cs(&["--verify"]) else { return };
        self.signature = if !check.status.success() {
            "Invalid".into()
        } else if field("Signature=") == Some("adhoc") {
            "Ad-hoc (Dev)".into()
        } else if let Some(team) = field("TeamIdentifier=").filter(|s| *s != "not set") {
            format!("Team {team}")
        } else {
            "Signed".into()
        };
    }

    fn commands(&self) -> Vec<(&'static str, String)> {
        let Some(path) = self.executable.to_str().filter(|s| !s.is_empty()) else {
            return vec![];
        };
        #[cfg(windows)]
        return vec![(
            "App fingerprint",
            format!(
                "Get-FileHash -Algorithm SHA256 -LiteralPath '{}'",
                path.replace('\'', "''")
            ),
        )];
        #[cfg(unix)]
        let path = path.replace('\'', "'\\''");
        #[cfg(all(unix, not(target_os = "macos")))]
        return vec![("App fingerprint", format!("sha256sum '{path}'"))];
        #[cfg(target_os = "macos")]
        vec![
            ("App fingerprint", format!("shasum -a 256 '{path}'")),
            (
                "Apple signature",
                format!("codesign -dvv --strict '{path}'"),
            ),
            (
                "Check signature",
                format!("codesign --verify --verbose '{path}'"),
            ),
        ]
    }
}

impl WorkspaceWindow {
    pub(super) fn verification_rows(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let db = self.service.db_path();
        let (st, _) = SettingsGlobal::ensure(&self.window_id, &db, cx);
        let (expanded, state) = (st.d.show_commands, st.d.verification.clone());
        if matches!(state, Verification::Idle) {
            SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |ui| {
                ui.d.verification = Verification::Reading
            });
            self.spawn_settings_bg_guarded(
                AsyncSlot::Verification,
                false,
                async { Release::read() },
                |ws, rel, cx| {
                    ws.update_settings_ui(cx, |s| s.d.verification = Verification::Ready(rel))
                },
                cx,
            );
        }
        let pending = !matches!(state, Verification::Ready(_));
        let info = match state {
            Verification::Ready(info) => info,
            _ => Release {
                executable: std::env::current_exe().unwrap_or_default(),
                ..Default::default()
            },
        };
        let preview = self.is_any_break_ui_active(cx);
        let compare = h_flex()
            .gap_2()
            .flex_wrap()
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
        let cmd_btn = self
            .s_btn(
                "settings-verify-commands",
                "Terminal Commands",
                info.executable.as_os_str().is_empty(),
                |ws, _, cx| ws.update_settings_ui(cx, |s| s.d.show_commands = !s.d.show_commands),
                cx,
            )
            .ghost()
            .m_2()
            .child(lucide_icon(
                if expanded {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                },
                13.,
            ));
        let controls = [label_row("Compare", compare), cmd_btn.into_any_element()];
        let copy_row = |id: &'static str,
                        lbl: &'static str,
                        note: &str,
                        val: Option<String>,
                        hint: &'static str| {
            let lim = if narrow {
                16
            } else if note.is_empty() {
                35
            } else {
                23
            };
            label_row(
                lbl,
                h_flex()
                    .gap_1()
                    .items_center()
                    .min_w_0()
                    .min_h(px(20.))
                    .when(!note.is_empty() || val.is_none(), |el| {
                        let txt = if pending {
                            "Calculating…"
                        } else if note.is_empty() {
                            "Unavailable"
                        } else {
                            note
                        };
                        el.child(quiet_value(txt.to_owned(), cx))
                    })
                    .when_some(val, |el, text| {
                        let tip = format!("{hint} · {text}");
                        el.child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(11.))
                                .child(middle_truncate(&text, lim)),
                        )
                        .child(copy_btn(id, hint, tip, text, preview))
                    }),
            )
        };
        let commands = expanded.then(|| info.commands());
        let mut rows = vec![copy_row(
            "settings-fingerprint",
            "Fingerprint",
            "",
            info.sha256,
            "Copy fingerprint",
        )];
        #[cfg(target_os = "macos")]
        {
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
                pick(info.release_key.is_some(), "Pinned", "Not enrolled"),
                info.release_key,
                "Copy release key fingerprint",
            ));
        }
        rows.extend(controls);
        if let Some(cmds) = commands {
            rows.extend(
                cmds.into_iter()
                    .map(|(t, cmd)| copy_row(t, t, "", Some(cmd), "Copy command")),
            );
        }
        rows
    }
}
