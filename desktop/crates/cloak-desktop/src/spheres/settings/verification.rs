//! What this running copy can show in Settings → Status & Proofs.
use super::{BtnStyle, schema::SettingsGlobal, tabs_system::label_row};
use crate::workspace::WorkspaceWindow;
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_ui_kit::{LucideIcon, lucide_icon, middle_truncate, quiet_value};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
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

        // Match the ML-DSA-65 key in PostQuantumReleaseSignature.swift, independent of the updater feed.
        const PUBLIC_KEY_BYTES: usize = 1952;
        if let Some(contents) = self.executable.parent().and_then(|dir| dir.parent())
            && contents.ends_with("Contents")
            && let Ok(value) = Command::new("/usr/bin/plutil")
                .args(["-extract", "RegentsPQReleasePublicKey", "raw", "-o", "-"])
                .arg(contents.join("Info.plist"))
                .output()
            && value.status.success()
            && let Ok(bytes) = decode_standard_base64(String::from_utf8_lossy(&value.stdout).trim())
            && bytes.len() == PUBLIC_KEY_BYTES
        {
            self.release_key = Some(sha256_hex(&bytes));
        }

        self.signature = "Unavailable".into();
        let codesign = |args: &[&str]| {
            Command::new("/usr/bin/codesign")
                .args(args)
                .arg(&self.executable)
                .output()
        };
        let Ok(details) = codesign(&["--display", "--verbose=4"]) else {
            return;
        };
        let text = String::from_utf8_lossy(&details.stderr);
        if !details.status.success() {
            if text.contains("not signed at all") {
                self.signature = "Unsigned".into();
            }
            return;
        }
        let field = |key: &str| text.lines().find_map(|line| line.strip_prefix(key));
        self.cd_hash = field("CDHash=").map(str::to_owned);
        let Ok(check) = codesign(&["--verify"]) else {
            return;
        };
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
        let commands = vec![(
            "App fingerprint",
            format!(
                "Get-FileHash -Algorithm SHA256 -LiteralPath '{}'",
                path.replace('\'', "''")
            ),
        )];
        #[cfg(unix)]
        let path = path.replace('\'', "'\\''");
        #[cfg(all(unix, not(target_os = "macos")))]
        let commands = vec![("App fingerprint", format!("sha256sum '{path}'"))];
        #[cfg(target_os = "macos")]
        let commands = vec![
            ("App fingerprint", format!("shasum -a 256 '{path}'")),
            (
                "Apple signature",
                format!("codesign -dvv --strict '{path}'"),
            ),
            (
                "Check signature",
                format!("codesign --verify --verbose '{path}'"),
            ),
        ];
        commands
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
        let expanded = st.d.show_commands;
        let state = st.d.verification.clone();
        if matches!(state, Verification::Idle) {
            SettingsGlobal::mutate_ui(&self.window_id, &db, cx, |ui| {
                ui.d.verification = Verification::Reading
            });
            cx.spawn(async move |owner, cx| {
                let release = cx
                    .background_executor()
                    .spawn(async { Release::read() })
                    .await;
                let _ = owner.update(cx, |ws, cx| {
                    ws.update_settings_ui(cx, |s| s.d.verification = Verification::Ready(release))
                });
            })
            .detach();
        }
        // Keep the controls in place while the file is still being read.
        let pending = !matches!(state, Verification::Ready(_));
        let info = match state {
            Verification::Ready(info) => info,
            _ => Release {
                executable: std::env::current_exe().unwrap_or_default(),
                ..Release::default()
            },
        };
        let preview = self.is_any_break_ui_active(cx);
        let compare = h_flex()
            .gap_2()
            .flex_wrap()
            .child(self.settings_link(
                "settings-compare-releases",
                "GitHub Releases",
                crate::updater::RELEASES_PAGE_URL,
                BtnStyle::Default,
                cx,
            ))
            .child(self.settings_link(
                "settings-compare-website",
                "Website",
                "https://regents.sh/cloak/install",
                BtnStyle::Default,
                cx,
            ));
        let controls = [
            label_row("Compare", compare),
            self.action_btn(
                "settings-verify-commands",
                "Terminal Commands",
                BtnStyle::Ghost,
                info.executable.as_os_str().is_empty(),
                |ws, _, cx| ws.update_settings_ui(cx, |s| s.d.show_commands = !s.d.show_commands),
                cx,
            )
            .m_2()
            .child(lucide_icon(
                if expanded {
                    LucideIcon::ChevronDown
                } else {
                    LucideIcon::ChevronRight
                },
                13.,
            ))
            .into_any_element(),
        ];
        let copy_row = |id: &'static str,
                        label: &'static str,
                        note: &str,
                        value: Option<String>,
                        hint: &'static str| {
            let limit = if narrow {
                16
            } else if note.is_empty() {
                35
            } else {
                23
            };
            label_row(
                label,
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .min_h(px(20.))
                    .when(!note.is_empty() || value.is_none(), |el| {
                        el.child(quiet_value(
                            if pending {
                                "Calculating…"
                            } else if note.is_empty() {
                                "Unavailable"
                            } else {
                                note
                            }
                            .to_owned(),
                            cx,
                        ))
                    })
                    .when_some(value, |el, text| {
                        el.child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(11.))
                                .child(middle_truncate(&text, limit)),
                        )
                        .child(
                            Button::new(id)
                                .ghost()
                                .xsmall()
                                .disabled(preview)
                                .accessibility_label(hint)
                                .tooltip(format!("{hint} · {text}"))
                                .child(lucide_icon(LucideIcon::Copy, 13.))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                                }),
                        )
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
            let enrolled = if info.release_key.is_some() {
                "Pinned"
            } else {
                "Not enrolled"
            };
            rows.push(copy_row(
                "settings-release-key",
                "Release Key",
                enrolled,
                info.release_key,
                "Copy release key fingerprint",
            ));
        }
        rows.extend(controls);
        if let Some(commands) = commands {
            rows.extend(
                commands
                    .into_iter()
                    .map(|(title, cmd)| copy_row(title, title, "", Some(cmd), "Copy command")),
            );
        }
        rows
    }
}
