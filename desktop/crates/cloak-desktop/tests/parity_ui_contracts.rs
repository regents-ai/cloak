//! Table-driven GPUI routing, tab, and posture contract suite for `reference/gpui/parity-matrix.v1.json`.
//!
//! Covers deterministic workspace and pop-out dispatch, route parsing, `render_frame` panic-freedom,
//! interactive element presence, and `LocalOnly`/offline/lock/Tor posture gating (`0` prod LOC).
//! Does NOT stamp visual pixels, live network replies, live inference/STT, or live custody signing
//! (those stay in `J01–J18`). Note `gpui_kit::test::TestWindowExt::find` indexes interactive/leaf
//! `ElementId`s rather than plain wrapper `div().id(...)` containers.

extern crate gpui_kit as gpui;

#[path = "parity/feedback.rs"]
mod feedback;
#[path = "parity/login.rs"]
mod login;

#[path = "parity/expiry.rs"]
mod expiry;

#[path = "parity/market.rs"]
mod market;

#[path = "parity/ledger.rs"]
mod ledger;

#[path = "parity/windows_media.rs"]
mod windows_media;

#[path = "parity/activity.rs"]
mod activity;

#[cfg(feature = "fixture-pilot")]
#[path = "parity/translate.rs"]
mod translate;

#[path = "parity/shielded.rs"]
mod shielded;

#[path = "parity/offline_data.rs"]
mod offline_data;

#[path = "parity/traces.rs"]
mod traces;

#[cfg(feature = "fixture-pilot")]
#[path = "parity/exit.rs"]
mod exit;
#[cfg(feature = "fixture-pilot")]
#[path = "parity/links.rs"]
mod links;

#[cfg(feature = "fixture-pilot")]
#[path = "parity/phone.rs"]
mod phone;

#[path = "parity/local_memory.rs"]
mod local_memory;

#[path = "parity/live_memory.rs"]
mod live_memory;

use cloak_core::hyperv_guest::zkapi_supported_on_platform;
use cloak_core::security_profile::{PlatformKind, SecurityProfile};
use cloak_core::state::{ConnectedAppRecord, generate_app_api_key};
use cloak_desktop::{CloakSphere, WorkspaceWindow};
use cloak_desktop_service::domains::door_gateway::DoorGatewayConfig;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_desktop_service::{DesktopService, LifecycleEvent, TrayMenuAction};
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    RegentsSubRoute, SettingsSubRoute, ShellCommand, ShellSecurityProfile, WorkSubRoute,
};
use gpui_kit::base::Root;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, Window};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tempfile::TempDir;

static EVIDENCE_LOCK: Mutex<()> = Mutex::new(());

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn matrix_ids_for_category(category: &str) -> BTreeSet<String> {
    let raw = fs::read_to_string(repo_root().join("reference/gpui/parity-matrix.v1.json"))
        .expect("read parity-matrix.v1.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse parity-matrix.v1.json");
    doc["outcomes"]
        .as_array()
        .expect("outcomes array")
        .iter()
        .filter(|r| r["category"].as_str() == Some(category))
        .map(|r| r["id"].as_str().expect("row id").to_owned())
        .collect()
}

fn append_evidence(rec: Value) {
    let Ok(out_path) = std::env::var("CLOAK_PARITY_EVIDENCE_OUT") else {
        return;
    };
    let _g = EVIDENCE_LOCK.lock().expect("evidence lock");
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_path)
        .expect("open evidence jsonl");
    writeln!(f, "{rec}").expect("write evidence");
}

fn emit_pass(row_id: &str, test_id: &str) {
    append_evidence(json!({
        "rowId": row_id,
        "platform": current_platform(),
        "status": "pass",
        "kind": "contract-test",
        "testIds": [test_id],
    }));
}

fn emit_inapplicable(row_id: &str, reason: &str, test_id: &str) {
    append_evidence(json!({
        "rowId": row_id,
        "platform": current_platform(),
        "status": "inapplicable",
        "kind": "contract-test",
        "inapplicableReason": reason,
        "unavailableStateTestId": test_id,
    }));
}

fn open_test_workspace(
    cx: &mut TestAppContext,
    svc: DesktopService,
) -> (VisualTestContext, Entity<WorkspaceWindow>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let mut view_holder: Option<Entity<WorkspaceWindow>> = None;
    let window = cx.add_window(|window: &mut Window, cx| {
        let view = cx.new(|cx| WorkspaceWindow::new(svc, "parity-ui-win-1", window, cx));
        view_holder = Some(view.clone());
        Root::new(view, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    (vcx, view_holder.expect("view initialized"))
}

fn unlock_if_locked(
    svc: &DesktopService,
    vcx: &mut VisualTestContext,
    view: &Entity<WorkspaceWindow>,
) {
    if !svc.snapshot().expect("snap").locked {
        return;
    }
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.poll_service_and_chat(cx));
        window.render_frame(cx);
        if window.try_find("wallet-unlock-btn").is_some() {
            window.click("wallet-unlock-btn", cx);
            window.render_frame(cx);
        }
    });
    assert!(!svc.snapshot().expect("snap").locked);
}

fn switch_to_unlocked_private_cloud(
    svc: &DesktopService,
    vcx: &mut VisualTestContext,
    view: &Entity<WorkspaceWindow>,
) {
    unlock_if_locked(svc, vcx, view);
    let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
        SecurityProfile::PrivateCloud,
    ));
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.poll_service_and_chat(cx);
            v.select_sphere(CloakSphere::Apps, window, cx);
        });
        window.render_frame(cx);
    });
    unlock_if_locked(svc, vcx, view);
}

#[gpui_kit::test]
fn sphere_and_settings_route_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::sphere_and_settings_route_contracts";

    for cmd in [
        ShellCommand::LockNow,
        ShellCommand::SetSecurityProfile(ShellSecurityProfile::PrivateCloud),
        ShellCommand::TogglePauseApps,
        ShellCommand::CheckUpdates,
        ShellCommand::Quit,
    ] {
        assert!(!cmd.is_allowed_from_deep_link(), "must block {cmd:?}");
    }
    vcx.update(|window, cx| {
        let ok = view.update(cx, |v, cx| {
            v.apply_deep_link("cloak://wheel/locknow", window, cx)
        });
        assert!(!ok);
    });

    let mac_spheres = matrix_ids_for_category("mac.sphere");
    let tauri_spheres = matrix_ids_for_category("tauri.sphere");
    assert_eq!(mac_spheres.len(), 7);
    assert_eq!(tauri_spheres.len(), 8);

    let sphere_rows: &[(&[&str], CloakSphere, &str, Option<&str>)] = &[
        (
            &["mac.sphere.chat", "tauri.sphere.chat"],
            CloakSphere::Chat,
            "cloak://chat",
            None,
        ),
        (
            &["mac.sphere.local", "tauri.sphere.local"],
            CloakSphere::Local,
            "cloak://local",
            Some("local-pillar-models"),
        ),
        (
            &["mac.sphere.cloudAndCredits", "tauri.sphere.cloud"],
            CloakSphere::Cloud,
            "cloak://cloud",
            None,
        ),
        (
            &["mac.sphere.connectedApps", "tauri.sphere.apps"],
            CloakSphere::Apps,
            "cloak://apps",
            Some("apps-tab-rules"),
        ),
        (
            &["mac.sphere.localWork", "tauri.sphere.localWork"],
            CloakSphere::Work,
            "cloak://work",
            Some("work-tab-overview"),
        ),
        (
            &["mac.sphere.regents", "tauri.sphere.regents"],
            CloakSphere::Regents,
            "cloak://regents",
            Some("regents-slug-gallery"),
        ),
        (
            &["tauri.sphere.settings"],
            CloakSphere::Settings,
            "cloak://settings",
            Some("settings-tab-general"),
        ),
        (
            &["mac.sphere.privateFunds", "tauri.sphere.privateFunds"],
            CloakSphere::PrivateFunds,
            "cloak://private-funds",
            Some("private-terms-accept"),
        ),
    ];
    let mut seen_spheres = BTreeSet::new();
    for &(ids, sphere, url, leaf_id) in sphere_rows {
        vcx.update(|window, cx| {
            assert!(
                view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)),
                "{url}"
            );
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), sphere, "{url}");
            assert!(window.find(sphere.id()).visible(), "rail button for {url}");
            if let Some(dom_id) = leaf_id {
                assert!(window.find(dom_id).visible(), "{dom_id} on {url}");
            }
        });
        for &id in ids {
            assert!(
                mac_spheres.contains(id) || tauri_spheres.contains(id),
                "unknown {id}"
            );
            assert!(seen_spheres.insert(id.to_owned()));
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_spheres.len(), 15);

    let mac_settings = matrix_ids_for_category("mac.settings");
    let tauri_settings = matrix_ids_for_category("tauri.settings");
    assert_eq!(mac_settings.len(), 10);
    assert_eq!(tauri_settings.len(), 4);
    let settings_rows: &[(&[&str], SettingsSubRoute, &str, &str)] = &[
        (
            &["mac.settings.preferences", "tauri.settings.preferences"],
            SettingsSubRoute::General,
            "cloak://settings/preferences",
            "settings-tab-general",
        ),
        (
            &["mac.settings.remoteHosts"],
            SettingsSubRoute::RemoteHosts,
            "cloak://settings/remote-hosts",
            "settings-tab-remote-hosts",
        ),
        (
            &["mac.settings.interface"],
            SettingsSubRoute::Interface,
            "cloak://settings/interface",
            "settings-tab-interface",
        ),
        (
            &["mac.settings.themes"],
            SettingsSubRoute::Themes,
            "cloak://settings/themes",
            "settings-tab-themes",
        ),
        (
            &["mac.settings.shortcuts"],
            SettingsSubRoute::Shortcuts,
            "cloak://settings/shortcuts",
            "settings-tab-shortcuts",
        ),
        (
            &["mac.settings.notifications"],
            SettingsSubRoute::Notifications,
            "cloak://settings/notifications",
            "settings-tab-notifications",
        ),
        (
            &["mac.settings.status", "tauri.settings.status"],
            SettingsSubRoute::StatusAndProofs,
            "cloak://settings/status",
            "settings-tab-status-proofs",
        ),
        (
            &["mac.settings.advanced", "tauri.settings.advanced"],
            SettingsSubRoute::Advanced,
            "cloak://settings/advanced",
            "settings-tab-advanced",
        ),
        (
            &["mac.settings.developer"],
            SettingsSubRoute::Developer,
            "cloak://settings/developer",
            "settings-tab-developer",
        ),
        (
            &["mac.settings.feedback", "tauri.settings.feedback"],
            SettingsSubRoute::Feedback,
            "cloak://settings/feedback",
            "settings-tab-feedback",
        ),
    ];
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.select_sphere(CloakSphere::Settings, window, cx)
        });
        window.render_frame(cx);
    });

    let mut seen_settings = BTreeSet::new();
    for &(ids, sub, url, dom_id) in settings_rows {
        assert_eq!(
            CloakDestination::parse_cloak_url(url).expect(url),
            CloakDestination::Settings { sub }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Settings { sub }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Settings);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Settings { sub })
            );
            assert!(window.find(dom_id).visible(), "{dom_id}");
        });
        for &id in ids {
            assert!(
                mac_settings.contains(id) || tauri_settings.contains(id),
                "unknown {id}"
            );
            assert!(seen_settings.insert(id.to_owned()));
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_settings.len(), 14);
}

#[gpui_kit::test]
fn local_apps_and_regents_route_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::local_apps_and_regents_route_contracts";

    let mac_local = matrix_ids_for_category("mac.local");
    let tauri_local = matrix_ids_for_category("tauri.local");
    assert_eq!(mac_local.len(), 16);
    assert_eq!(tauri_local.len(), 13);
    assert!(mac_local.contains("mac.local.media"));

    let local_rows: &[(&[&str], LocalSubRoute, &str, &str)] = &[
        (
            &["mac.local.models", "tauri.local.models"],
            LocalSubRoute::Models,
            "models",
            "local-page-models",
        ),
        (
            &["mac.local.benchmarks"],
            LocalSubRoute::Benchmarks,
            "benchmarks",
            "local-page-benchmarks",
        ),
        (
            &["mac.local.swarm", "tauri.local.swarm"],
            LocalSubRoute::Swarm,
            "swarm",
            "local-pillar-swarm",
        ),
        (
            &["mac.local.library", "tauri.local.library"],
            LocalSubRoute::Files,
            "library",
            "local-page-library",
        ),
        (
            &["tauri.local.websites"],
            LocalSubRoute::Websites,
            "websites",
            "local-page-websites",
        ),
        (
            &["mac.local.notebooks"],
            LocalSubRoute::Notebooks,
            "notebooks",
            "local-page-notebooks",
        ),
        (
            &["mac.local.recipes"],
            LocalSubRoute::Recipes,
            "recipes",
            "local-page-recipes",
        ),
        (
            &["mac.local.voiceNotes", "tauri.local.voice"],
            LocalSubRoute::Voice,
            "voice-notes",
            "local-pillar-voice-media",
        ),
        (
            &["mac.local.inbox", "tauri.local.inbox"],
            LocalSubRoute::Inbox,
            "inbox",
            "local-page-inbox",
        ),
        (
            &["mac.local.aiProfile", "tauri.local.aiProfile"],
            LocalSubRoute::AiProfile,
            "ai-profile",
            "local-page-ai-profile",
        ),
        (
            &["mac.local.memoryProjects", "tauri.local.memoryProjects"],
            LocalSubRoute::MemoryProjects,
            "memory-projects",
            "local-page-memory-projects",
        ),
        (
            &["mac.local.secretsBroker", "tauri.local.secretsBroker"],
            LocalSubRoute::SecretsBroker,
            "secrets-broker",
            "local-pillar-secrets",
        ),
        (
            &["mac.local.datasets", "tauri.local.datasets"],
            LocalSubRoute::OfflinePacks,
            "datasets",
            "local-page-datasets",
        ),
        (
            &["mac.local.archive", "tauri.local.archive"],
            LocalSubRoute::Archive,
            "archive",
            "local-page-archive",
        ),
        (
            &["mac.local.localAccess", "tauri.local.localAccess"],
            LocalSubRoute::LocalAccess,
            "local-access",
            "local-page-local-access",
        ),
        (
            &["mac.local.overview", "tauri.local.overview"],
            LocalSubRoute::Overview,
            "overview",
            "local-page-overview",
        ),
    ];
    let mut seen_local = BTreeSet::new();
    for &(ids, sub, slug, dom_id) in local_rows {
        let url = format!("cloak://local/{slug}");
        assert_eq!(
            CloakDestination::parse_cloak_url(&url).expect(&url),
            CloakDestination::Local { sub }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Local { sub }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Local);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Local { sub })
            );
            assert!(window.find(dom_id).visible(), "{dom_id}");
            if matches!(sub, LocalSubRoute::Swarm | LocalSubRoute::SecretsBroker) {
                assert!(
                    window.try_find("local-page-models").is_none(),
                    "single-page pillar {slug}"
                );
            }
        });
        for &id in ids {
            assert!(
                mac_local.contains(id) || tauri_local.contains(id),
                "unknown {id}"
            );
            assert!(seen_local.insert(id.to_owned()));
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_local.len(), 28);

    let mac_apps = matrix_ids_for_category("mac.apps");
    let tauri_apps = matrix_ids_for_category("tauri.apps");
    assert_eq!(mac_apps.len(), 4);
    assert_eq!(tauri_apps.len(), 4);
    let apps_rows: &[(&[&str], AppsSubRoute, &str, &str)] = &[
        (
            &["mac.apps.apps", "tauri.apps.apps"],
            AppsSubRoute::AppsAndRules,
            "apps",
            "apps-tab-rules",
        ),
        (
            &["mac.apps.agentHome", "tauri.apps.agentHome"],
            AppsSubRoute::AgentHome,
            "agent-home",
            "apps-tab-agent-home",
        ),
        (
            &["mac.apps.activity", "tauri.apps.activity"],
            AppsSubRoute::LiveActivity,
            "activity",
            "apps-tab-activity",
        ),
        (
            &["mac.apps.permissions", "tauri.apps.permissions"],
            AppsSubRoute::Permissions,
            "permissions",
            "apps-tab-permissions",
        ),
    ];
    let mut seen_apps = BTreeSet::new();
    for &(ids, sub, slug, dom_id) in apps_rows {
        let url = format!("cloak://apps/{slug}");
        assert_eq!(
            CloakDestination::parse_cloak_url(&url).expect(&url),
            CloakDestination::Apps { sub }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Apps { sub }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Apps);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Apps { sub })
            );
            assert!(window.find(dom_id).visible(), "{dom_id}");
        });
        for &id in ids {
            assert!(
                mac_apps.contains(id) || tauri_apps.contains(id),
                "unknown {id}"
            );
            assert!(seen_apps.insert(id.to_owned()));
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_apps.len(), 8);

    let tauri_regents = matrix_ids_for_category("tauri.regents");
    assert_eq!(tauri_regents.len(), 11);
    let regents_rows: &[(&str, RegentsSubRoute, &str, &str)] = &[
        (
            "tauri.regents.gallery",
            RegentsSubRoute::Gallery,
            "gallery",
            "regents-slug-gallery",
        ),
        (
            "tauri.regents.today",
            RegentsSubRoute::Today,
            "today",
            "regents-slug-gallery",
        ),
        (
            "tauri.regents.keyfleet",
            RegentsSubRoute::Keyfleet,
            "keyfleet",
            "regents-slug-keyfleet",
        ),
        (
            "tauri.regents.patchbay",
            RegentsSubRoute::Patchbay,
            "patchbay",
            "regents-slug-patchbay",
        ),
        (
            "tauri.regents.siwa",
            RegentsSubRoute::Siwa,
            "siwa",
            "regents-slug-siwa",
        ),
        (
            "tauri.regents.autolaunch",
            RegentsSubRoute::Autolaunch,
            "autolaunch",
            "regents-slug-autolaunch",
        ),
        (
            "tauri.regents.techtree",
            RegentsSubRoute::Techtree,
            "techtree",
            "regents-slug-techtree",
        ),
        (
            "tauri.regents.chainagent",
            RegentsSubRoute::Chainagent,
            "chainagent",
            "regents-slug-chainagent",
        ),
        (
            "tauri.regents.defend",
            RegentsSubRoute::Defend,
            "defend",
            "regents-slug-defend",
        ),
        (
            "tauri.regents.protocol",
            RegentsSubRoute::Protocol,
            "protocol",
            "regents-slug-protocol",
        ),
        (
            "tauri.regents.mobile",
            RegentsSubRoute::Companion,
            "mobile",
            "regents-slug-mobile",
        ),
    ];
    let mut seen_regents = BTreeSet::new();
    for &(id, sub, slug, dom_id) in regents_rows {
        let url = format!("cloak://regents/{slug}");
        assert_eq!(
            CloakDestination::parse_cloak_url(&url).expect(&url),
            CloakDestination::Regents { sub, item_id: None }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Regents { sub, item_id: None }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Regents);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Regents { sub, item_id: None })
            );
            assert!(window.find(dom_id).visible(), "{dom_id} on {slug}");
        });
        assert!(tauri_regents.contains(id), "unknown {id}");
        assert!(seen_regents.insert(id.to_owned()));
        emit_pass(id, tid);
    }
    assert_eq!(seen_regents, tauri_regents);
}

#[gpui_kit::test]
fn offline_phone_companion_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let tid = "parity_ui_contracts::offline_phone_companion_contracts";
    svc.handle_lifecycle_event(LifecycleEvent::OfflineEnforced(true))
        .unwrap();
    svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
        .unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let files = [
        "phone-handoff.key",
        "phone-handoff.sealed",
        "phone-handoff.sealed.tls.key",
        "phone-handoff.sealed.tls.crt",
        "phone-handoff-tailscale.txt",
    ];
    vcx.update(|window, cx| {
        let url = "cloak://regents/mobile";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)));
        window.render_frame(cx);
        assert!(view.read(cx).session_state(cx).offline_session_enforced);
        assert_eq!(window.find("phone-refresh-status").disabled(), Some(true));
        assert_eq!(window.find("phone-create-qr").disabled(), Some(true));
        assert!(window.try_find("phone-unpair-all").is_none());
    });
    // Even an interrupted removal with only the key left must offer local cleanup.
    fs::write(dir.path().join(files[0]), files[0]).unwrap();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("phone-unpair-all").visible());
        assert_eq!(window.find("phone-refresh-status").disabled(), Some(true));
        assert_eq!(window.find("phone-create-qr").disabled(), Some(true));
    });
    for &file in &files[1..] {
        fs::write(dir.path().join(file), file).unwrap();
    }
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find("phone-unpair-all").disabled(), Some(true));
        // Deliver the click to the still-visible control before the workspace polls the lock.
        svc.handle_lifecycle_event(LifecycleEvent::SessionLock)
            .unwrap();
        assert!(svc.snapshot().unwrap().locked);
        window.click("phone-unpair-all", cx);
        assert_ne!(window.find("phone-unpair-all").disabled(), Some(true));
        view.update(cx, |v, cx| v.poll_service_and_chat(cx));
        window.render_frame(cx);
        assert!(view.read(cx).session_state(cx).locked);
        assert!(window.try_find("phone-unpair-all").is_none());
    });
    vcx.run_until_parked();
    for file in files {
        assert_eq!(fs::read_to_string(dir.path().join(file)).unwrap(), file);
    }
    svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
        .unwrap();
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.poll_service_and_chat(cx));
        window.render_frame(cx);
        assert!(view.read(cx).session_state(cx).offline_session_enforced);
        assert_ne!(window.find("phone-unpair-all").disabled(), Some(true));
        window.click("phone-unpair-all", cx);
        // Redraw before the removal task has had its first poll.
        window.render_frame(cx);
        assert_eq!(window.find("phone-unpair-all").disabled(), Some(true));
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("phone-refresh-status").disabled(), Some(true));
        assert!(window.try_find("phone-unpair-all").is_none());
        assert!(window.find_all_by_label("Unpair").is_empty());
        assert!(window.try_find("phone-approve-pending").is_none());
    });
    for file in files {
        assert!(!dir.path().join(file).try_exists().unwrap(), "{file}");
    }
    let commands = matrix_ids_for_category("tauri.command");
    for id in [
        "tauri.command.regents_companion",
        "tauri.command.phone_companion::revoke_phone_pairing",
    ] {
        assert!(commands.contains(id), "unknown {id}");
        emit_pass(id, tid);
    }
}

fn rendered_preview(window: &Window, id: &'static str) -> String {
    let id = gpui::ElementId::from(id);
    gpui_kit::base::test_support::texts(window)
        .iter()
        .filter(|run| run.path().contains(&id))
        .map(|run| run.text())
        .collect::<Vec<_>>()
        .join("\n")
}

// Both configurations are required for mac.local.media. Neither run alone stamps the row.
fn open_media_fixture(
    cx: &mut TestAppContext,
    svc: &DesktopService,
    folder: &Path,
) -> (VisualTestContext, String) {
    let fixtures = repo_root().join("windows/scripts/fixtures/workspace-media");
    fs::copy(fixtures.join("asset-a.png"), folder.join("chart.png")).unwrap();
    let snapshot = svc
        .workspace_grant_folder_path(folder.to_str().unwrap())
        .unwrap();
    assert_eq!(snapshot.grants.len(), 1);
    let row = format!("live-med-{}-0", snapshot.grants[0].id);
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    vcx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1100.)));
    vcx.update(|window, cx| {
        let url = "cloak://local/media";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)));
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Local);
        assert_eq!(
            view.read(cx).last_routed_destination(cx),
            Some(CloakDestination::Local {
                sub: LocalSubRoute::Media
            })
        );
    });
    vcx.run_until_parked();
    (vcx, row)
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
#[gpui_kit::test]
fn local_media_developer_contract(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let folder = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, row) = open_media_fixture(cx, &svc, folder.path());
    // Windows puts Open first, so Attach lives in the row's More menu.
    let click_action = |vcx: &mut VisualTestContext, action: &str| {
        let id = format!("media-{action}-{row}");
        vcx.update(|window, cx| {
            window.render_frame(cx);
            if window.try_find(id.clone()).is_none() {
                window.within(format!("media-row-{row}")).click("more", cx);
            }
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            assert!(window.find(id.clone()).visible());
            window.click(id, cx);
        });
        vcx.run_until_parked();
    };
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("local-page-voice").visible());
        assert_eq!(window.find("local-page-media").selected(), Some(true));
        assert!(window.find("media-rescan-folders-btn").visible());
        let primary = if cfg!(windows) { "open" } else { "attach" };
        assert!(window.find(format!("media-{primary}-{row}")).visible());
    });

    // The bytes changed after indexing. Attach must refuse until the user rescans.
    let replacement = repo_root().join("windows/scripts/fixtures/workspace-media/asset-b.png");
    let bytes = fs::read(replacement).unwrap();
    fs::write(folder.path().join("chart.png"), &bytes).unwrap();
    click_action(&mut vcx, "attach");
    let thread = svc.workspace_agent_snapshot().active_thread.unwrap();
    assert!(thread.attachments.is_empty());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("media-freshness-rescan-btn").visible());
        window.click("media-rescan-folders-btn", cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("media-freshness-rescan-btn").is_none());
    });
    click_action(&mut vcx, "attach");
    let updated = svc.workspace_thread_by_id(&thread.id).unwrap();
    assert_eq!(updated.attachments.len(), 1);
    let file = &updated.attachments[0];
    assert_eq!(file.filename, "chart.png");
    assert_eq!(file.byte_len, bytes.len() as u64);
    let digest = cloak_core::rag::media::digest(&bytes);
    assert_eq!(file.blob_ref.as_deref(), Some(digest.as_str()));

    click_action(&mut vcx, "verify-copy");
    let copied = vcx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(copied, format!("chart.png\nsha256:{digest}"));
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
#[gpui_kit::test]
fn local_media_public_unavailable_contract(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let folder = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, row) = open_media_fixture(cx, &svc, folder.path());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("local-pillar-voice-media").visible());
        assert!(window.find("voice-dictation-test").visible());
        assert!(window.try_find("local-page-media").is_none());
        assert!(window.try_find("local-page-voice").is_none());
        assert!(window.try_find("media-rescan-folders-btn").is_none());
        assert!(window.try_find(format!("media-attach-{row}")).is_none());
        assert!(
            window
                .try_find(format!("media-verify-copy-{row}"))
                .is_none()
        );
    });
    let thread = svc.workspace_agent_snapshot().active_thread.unwrap();
    assert!(thread.attachments.is_empty());
}

#[gpui_kit::test]
fn license_notices_contract(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let tid = "parity_ui_contracts::license_notices_contract";
    let (mut vcx, view) = open_test_workspace(cx, svc);
    vcx.update(|window, cx| {
        let url = "cloak://settings/status";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)));
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
        window.click("settings-credits", cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        let notices = rendered_preview(window, "settings-attribution");
        assert!(notices.contains("Third-Party Notices & Attributions"));
        assert!(notices.contains("The ggml authors"));
        assert!(notices.contains("Permission is hereby granted, free of charge"));
    });
    let id = "tauri.command.diagnostics::read_license_notices";
    assert!(matrix_ids_for_category("tauri.command").contains(id));
    emit_pass(id, tid);
}

#[gpui_kit::test]
fn session_log_contract(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let tid = "parity_ui_contracts::session_log_contract";
    let (mut vcx, view) = open_test_workspace(cx, svc);
    vcx.update(|window, cx| {
        let activity = "cloak://regents/mobile?item=review-192.0.2.45";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(activity, window, cx)));
        let url = "cloak://settings/developer";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)));
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let session = view.read(cx).session_state(cx);
        assert!(session.last_notice.unwrap().contains("review-192.0.2.45"));
        let log = rendered_preview(window, "dev-session-log-preview");
        assert!(log.contains(&format!(
            "epoch={} gen={} rev={}",
            session.policy_epoch, session.service_generation, session.accounting_revision
        )));
        assert!(log.contains("notice: Opened Regents (mobile) item review-<redacted-ip>"));
        assert!(!log.contains("192.0.2.45"));
        assert!(log.contains("deep_link: Deep link routed to Settings (developer)"));
    });
    let id = "tauri.command.session_log::read_session_log";
    assert!(matrix_ids_for_category("tauri.command").contains(id));
    emit_pass(id, tid);
}

fn open_websites(vcx: &mut VisualTestContext, view: &Entity<WorkspaceWindow>) {
    vcx.update(|window, cx| {
        let url = "cloak://local/websites";
        assert!(view.update(cx, |v, cx| v.apply_deep_link(url, window, cx)));
        window.render_frame(cx);
    });
    vcx.run_until_parked();
}

#[cfg(feature = "fixture-pilot")]
#[gpui_kit::test]
fn save_website_preview_contract(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("websites");
    let library = root.join("library.json");
    let url = "https://docs.invalid/trails";
    let pages = json!([
        {"url": url, "title": "Trails", "text": "Start at the old bridge."},
        {"url": "https://docs.invalid/map", "title": "Map", "text": "Follow the blue markers."}
    ]);
    let mut initial = cx.new_app();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(&mut initial, svc);
    open_websites(&mut vcx, &view);
    vcx.update(|window, cx| window.click("website-scope-1", cx));

    // Supply only the capture result. Every save goes through the rendered review card.
    let save = |vcx: &mut VisualTestContext, preview: &Value| {
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.stage_website_preview_fixture(url, json!({ "pages": preview }), cx)
                    .unwrap();
            });
            window.render_frame(cx);
            assert!(window.find("website-preview-dismiss-btn").visible());
            window.click("local-status-dismiss", cx);
            window.click("website-save-preview-btn", cx);
            assert!(window.try_find("website-save-preview-btn").is_none());
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.render_frame(cx));
    };
    save(&mut vcx, &json!([]));
    vcx.update(|window, cx| {
        assert!(window.find("website-save-preview-btn").visible());
        assert!(window.find("local-status-dismiss").visible());
        window.click("website-preview-dismiss-btn", cx);
    });
    assert!(!library.try_exists().unwrap());
    assert!(!root.join("pages").try_exists().unwrap());

    save(&mut vcx, &pages);
    let saved = fs::read(&library).unwrap();
    let records: Vec<Value> = serde_json::from_slice(&saved).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["url"], url);
    assert_eq!(records[0]["title"], "Trails");
    assert_eq!(records[0]["page_count"], 2);
    let id = records[0]["id"].as_str().unwrap();
    assert!(!id.is_empty());
    let open = format!("website-open-{id}");
    let snapshots = root.join("pages");
    let file = snapshots.join(id).join("pages.json");
    let stored: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(stored, pages);

    save(&mut vcx, &pages);
    vcx.update(|window, _| {
        assert!(window.try_find("website-save-preview-btn").is_none());
        assert_eq!(window.find_all(open.clone()).len(), 1);
    });
    assert_eq!(fs::read(&library).unwrap(), saved);
    assert_eq!(fs::read_dir(&snapshots).unwrap().count(), 1);
    drop(view);
    drop(vcx);
    initial.quit();

    // Recreate both the GPUI state and the service from the same isolated directory.
    let restarted = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, restarted);
    open_websites(&mut vcx, &view);
    vcx.update(|window, cx| window.click("websites-reload-btn", cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all(open.clone()).len(), 1);
        assert!(window.try_find("website-reader-dismiss-btn").is_none());
        window.click(open, cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        // Copy Markdown exposes the selected reader page through GPUI's test clipboard.
        window.click("website-reader-copy-btn", cx);
        let first = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(first, "Start at the old bridge.");
        window.click("website-reader-next-page-btn", cx);
        window.click("website-reader-copy-btn", cx);
        let second = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(second, "Follow the blue markers.");
    });
    let row = "tauri.command.websites::save_website";
    assert!(matrix_ids_for_category("tauri.command").contains(row));
    emit_pass(row, "parity_ui_contracts::save_website_preview_contract");
}

#[gpui_kit::test]
fn saved_website_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let tid = "parity_ui_contracts::saved_website_contracts";
    let (mut vcx, view) = open_test_workspace(cx, svc);
    open_websites(&mut vcx, &view);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("website-capture-btn").disabled(), Some(true));
        assert!(window.try_find("website-open-guide").is_none());
    });

    // Seed an existing snapshot. Saving a new one requires a completed cloak-web preview.
    let root = dir.path().join("websites");
    let library = root.join("library.json");
    let pages = root.join("pages/guide");
    fs::create_dir_all(&pages).unwrap();
    let records = json!([{
        "id": "guide",
        "url": "https://docs.invalid/",
        "title": "Guide",
        "page_count": 2,
        "saved_at": "2026-01-01T00:00:00Z"
    }]);
    let contents = json!([
        {"url": "https://docs.invalid/", "title": "Guide", "text": "First page only."},
        {"url": "https://docs.invalid/map", "title": "Map", "text": "Take the north trail."}
    ]);
    fs::write(&library, records.to_string()).unwrap();
    fs::write(pages.join("pages.json"), contents.to_string()).unwrap();

    vcx.update(|window, cx| window.click("websites-reload-btn", cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("website-open-guide").visible());
        assert!(window.find("website-remove-guide").visible());
        assert!(window.try_find("website-ask-ai-btn").is_none());
        window.click("website-open-guide", cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("website-reader-next-page-btn", cx);
        // The reader passes the selected page into a local draft without sending it.
        window.click("website-ask-ai-btn", cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Chat);
        let draft = view.read(cx).chat_input_value(cx);
        assert!(draft.contains("Map (https://docs.invalid/map)"));
        assert!(draft.contains("Take the north trail."));
        assert!(!draft.contains("First page only."));
    });

    open_websites(&mut vcx, &view);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("website-reader-dismiss-btn", cx);
        window.click("website-remove-guide", cx);
    });
    vcx.run_until_parked();
    assert!(!pages.try_exists().unwrap());
    let remaining: Value = serde_json::from_slice(&fs::read(library).unwrap()).unwrap();
    assert_eq!(remaining, json!([]));
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("website-open-guide").is_none());
        assert!(window.try_find("website-remove-guide").is_none());
    });
    let commands = matrix_ids_for_category("tauri.command");
    for id in [
        "tauri.command.websites::list_websites",
        "tauri.command.websites::read_website",
        "tauri.command.websites::remove_website",
    ] {
        assert!(commands.contains(id), "unknown {id}");
        emit_pass(id, tid);
    }
}

#[gpui_kit::test]
fn website_import_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let tid = "parity_ui_contracts::website_import_contracts";
    svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
        SecurityProfile::PrivateCloud,
    ))
    .unwrap();
    svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
        .unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc);
    open_websites(&mut vcx, &view);
    let url = "https://docs.invalid/guide";
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("website-capture-btn", cx);
        assert_eq!(window.find("website-retry-btn").disabled(), Some(true));
        window.click("website-failed-dismiss-btn", cx);
        window.click("website-capture-url-input", cx);
        window.input(url, cx);

        // Cancel in the same GPUI update, before the executor can discover a helper or resolve DNS.
        window.click("website-capture-btn", cx);
        assert!(window.try_find("website-capture-btn").is_none());
        assert!(window.find("website-cancel-btn").visible());
        window.click("website-cancel-btn", cx);
        assert!(window.try_find("website-cancel-btn").is_none());
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("website-capture-btn").visible());
        assert_eq!(window.find("website-capture-url-input").value(), Some(url));
        assert!(window.try_find("website-retry-btn").is_none());
        assert!(window.try_find("website-save-preview-btn").is_none());
    });
    let library = dir.path().join("websites/library.json");
    assert!(!library.try_exists().unwrap());
    let commands = matrix_ids_for_category("tauri.command");
    for id in [
        "tauri.command.websites::start_website_import",
        "tauri.command.websites::control_website_import",
    ] {
        assert!(commands.contains(id), "unknown {id}");
        emit_pass(id, tid);
    }
}

#[gpui_kit::test]
fn cloud_and_work_route_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::cloud_and_work_route_contracts";

    // Default fixture posture is LocalOnly: cloud tabs stay hidden until PrivateCloud is unlocked.
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.navigate_destination(
                CloakDestination::Cloud {
                    sub: CloudSubRoute::Overview,
                },
                window,
                cx,
            )
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Cloud);
        assert!(window.try_find("cloud-tab-overview").is_none());
    });
    assert!(
        CloakDestination::parse_cloak_url("cloak://pearl").is_ok_and(|d| {
            matches!(
                d,
                CloakDestination::Work {
                    sub: WorkSubRoute::Pearl,
                    ..
                }
            )
        })
    );

    switch_to_unlocked_private_cloud(&svc, &mut vcx, &view);

    let mac_cloud = matrix_ids_for_category("mac.cloud");
    let tauri_cloud = matrix_ids_for_category("tauri.cloud");
    assert_eq!(mac_cloud.len(), 17);
    assert_eq!(tauri_cloud.len(), 17);
    let zkapi_ok = zkapi_supported_on_platform(PlatformKind::current());
    assert_eq!(zkapi_ok, cfg!(target_os = "macos"));

    let cloud_rows: &[(&[&str], CloudSubRoute, &str, &str)] = &[
        (
            &["mac.cloud.wallets", "tauri.cloud.wallets"],
            CloudSubRoute::Overview,
            "wallets",
            "cloud-tab-overview",
        ),
        (
            &["mac.cloud.zkapi", "tauri.cloud.zkapi"],
            CloudSubRoute::ZkApi,
            "zkapi",
            "cloud-tab-zkapi",
        ),
        (
            &["mac.cloud.near", "tauri.cloud.near"],
            CloudSubRoute::Near,
            "near",
            "cloud-tab-near",
        ),
        (
            &["mac.cloud.phala", "tauri.cloud.phala"],
            CloudSubRoute::Phala,
            "phala",
            "cloud-tab-phala",
        ),
        (
            &["mac.cloud.boundless", "tauri.cloud.boundless"],
            CloudSubRoute::Boundless,
            "boundless",
            "cloud-tab-tempo",
        ),
        (
            &["mac.cloud.venice", "tauri.cloud.venice"],
            CloudSubRoute::Venice,
            "venice",
            "cloud-tab-venice",
        ),
        (
            &["mac.cloud.surplus", "tauri.cloud.surplus"],
            CloudSubRoute::Surplus,
            "surplus",
            "cloud-tab-surplus",
        ),
        (
            &["mac.cloud.pearl", "tauri.cloud.pearl"],
            CloudSubRoute::Pearl,
            "pearl",
            "cloud-tab-pearl",
        ),
        (
            &["mac.cloud.primeInference", "tauri.cloud.prime_inference"],
            CloudSubRoute::Prime,
            "prime_inference",
            "cloud-tab-prime_inference",
        ),
        (
            &["mac.cloud.openRouter", "tauri.cloud.openrouter"],
            CloudSubRoute::OpenRouter,
            "openrouter",
            "cloud-tab-openrouter",
        ),
        (
            &["mac.cloud.engy", "tauri.cloud.engy"],
            CloudSubRoute::Engy,
            "engy",
            "cloud-tab-engy",
        ),
        (
            &["mac.cloud.deepInfra", "tauri.cloud.deepinfra"],
            CloudSubRoute::DeepInfra,
            "deepinfra",
            "cloud-tab-deepinfra",
        ),
        (
            &["mac.cloud.akashMl", "tauri.cloud.akashml"],
            CloudSubRoute::AkashMl,
            "akashml",
            "cloud-tab-akashml",
        ),
        (
            &["mac.cloud.malibu", "tauri.cloud.malibu"],
            CloudSubRoute::Malibu,
            "malibu",
            "cloud-tab-malibu",
        ),
        (
            &["mac.cloud.chutes", "tauri.cloud.chutes"],
            CloudSubRoute::Chutes,
            "chutes",
            "cloud-tab-chutes",
        ),
        (
            &["mac.cloud.orbio", "tauri.cloud.orbio"],
            CloudSubRoute::Orbio,
            "orbio",
            "cloud-tab-orbio",
        ),
        (
            &["mac.cloud.openGradient", "tauri.cloud.opengradient"],
            CloudSubRoute::OpenGradient,
            "opengradient",
            "cloud-tab-opengradient",
        ),
    ];
    let mut seen_cloud = BTreeSet::new();
    for &(ids, sub, slug, dom_id) in cloud_rows {
        let url = format!("cloak://cloud/{slug}");
        assert_eq!(
            CloakDestination::parse_cloak_url(&url).expect(&url),
            CloakDestination::Cloud { sub }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Cloud { sub }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Cloud);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Cloud { sub })
            );
            assert!(window.find("cloud-tab-overview").visible());
            if window.try_find(dom_id).is_none()
                && window.try_find("cloud-providers-menu-toggle").is_some()
            {
                window.click("cloud-providers-menu-toggle", cx);
                window.render_frame(cx);
            }
            assert!(window.find(dom_id).visible(), "{dom_id} on {slug}");
        });
        for &id in ids {
            assert!(
                mac_cloud.contains(id) || tauri_cloud.contains(id),
                "unknown {id}"
            );
            assert!(seen_cloud.insert(id.to_owned()));
            if sub == CloudSubRoute::ZkApi && !zkapi_ok {
                emit_inapplicable(
                    id,
                    "zkAPI Sealed VM requires macOS Apple Silicon (zkapi_supported_on_platform == false); unavailable state verified.",
                    tid,
                );
            } else {
                emit_pass(id, tid);
            }
        }
    }
    assert_eq!(seen_cloud.len(), 34);

    let mac_work = matrix_ids_for_category("mac.work");
    let tauri_work = matrix_ids_for_category("tauri.work");
    assert_eq!(mac_work.len(), 11);
    assert_eq!(tauri_work.len(), 6);
    assert_eq!(
        CloakDestination::parse_cloak_url("cloak://work/taskmarket/t-1").unwrap(),
        CloakDestination::Work {
            sub: WorkSubRoute::Taskmarket,
            item_id: Some("t-1".into())
        }
    );
    let mac_silicon = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let work_rows: &[(&[&str], WorkSubRoute, &str, &str)] = &[
        (
            &["mac.work.overview"],
            WorkSubRoute::Overview,
            "overview",
            "work-tab-overview",
        ),
        (
            &["mac.work.darkbloom", "tauri.work.darkbloom"],
            WorkSubRoute::Darkbloom,
            "darkbloom",
            "work-tab-darkbloom",
        ),
        (
            &["mac.work.antseed", "tauri.work.antseed"],
            WorkSubRoute::Antseed,
            "antseed",
            "work-tab-antseed",
        ),
        (
            &["mac.work.malibu"],
            WorkSubRoute::Malibu,
            "malibu",
            "work-tab-malibu",
        ),
        (
            &["mac.work.taskmarket", "tauri.work.taskmarket"],
            WorkSubRoute::Taskmarket,
            "taskmarket",
            "work-tab-taskmarket",
        ),
        (
            &["mac.work.poidh"],
            WorkSubRoute::Poidh,
            "poidh",
            "work-tab-poidh",
        ),
        (
            &["mac.work.arkhai", "tauri.work.arkhai"],
            WorkSubRoute::Arkhai,
            "arkhai",
            "work-tab-arkhai",
        ),
        (
            &["mac.work.yukon", "tauri.work.yukon"],
            WorkSubRoute::Yukon,
            "yukon",
            "work-tab-yukon",
        ),
        (&["mac.work.bio"], WorkSubRoute::Bio, "bio", "work-tab-bio"),
        (
            &["mac.work.pearl", "tauri.work.pearl"],
            WorkSubRoute::Pearl,
            "pearl",
            "work-tab-pearl",
        ),
        (&["mac.work.imd"], WorkSubRoute::Imd, "imd", "work-tab-imd"),
    ];
    let mut seen_work = BTreeSet::new();
    for &(ids, sub, slug, dom_id) in work_rows {
        let url = format!("cloak://work/{slug}");
        assert_eq!(
            CloakDestination::parse_cloak_url(&url).expect(&url),
            CloakDestination::Work { sub, item_id: None }
        );
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Work { sub, item_id: None }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::Work);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::Work { sub, item_id: None })
            );
            assert!(window.find(dom_id).visible(), "{dom_id}");
            if sub == WorkSubRoute::Darkbloom && !mac_silicon {
                assert!(window.find("darkbloom-nonhost-open-taskmarket").visible());
            }
        });
        for &id in ids {
            assert!(
                mac_work.contains(id) || tauri_work.contains(id),
                "unknown {id}"
            );
            assert!(seen_work.insert(id.to_owned()));
            // Darkbloom's Idle Earn page renders across all OSes (with darkbloom-nonhost-actions
            // when Apple Silicon MLX hosting is unavailable); MLX hosting is tracked separately.
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_work.len(), 17);
}

fn record_local_door_request(svc: &DesktopService) {
    let key = generate_app_api_key();
    let app = ConnectedAppRecord::new("Activity check", &key);
    fs::write(
        svc.data_dir().join("connected-apps.json"),
        serde_json::to_vec(&[app]).unwrap(),
    )
    .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let door = svc.door_gateway_apply_config(DoorGatewayConfig {
        enabled: Some(true),
        port: Some(port),
        ..Default::default()
    });
    assert_eq!(door.bound_port, Some(port));
    svc.runtime_bridge().block_on(async {
        let client =
            cloak_core::build_strict_loopback_client(None, std::time::Duration::from_secs(5))
                .unwrap();
        let response = client
            .post(format!("http://127.0.0.1:{port}/v1/decisions"))
            .bearer_auth(key)
            .json(&json!({"input": "A note", "predicate": "contains_proprietary_secrets"}))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
    });
    svc.door_gateway_apply_config(DoorGatewayConfig {
        enabled: Some(false),
        ..Default::default()
    });
}

fn open_private_funds(vcx: &mut VisualTestContext, view: &Entity<WorkspaceWindow>) {
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.navigate_destination(
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Overview,
                },
                window,
                cx,
            )
        });
        window.render_frame(cx);
        if window.try_find("private-terms-accept").is_some() {
            window.click("private-terms-accept", cx);
            window.render_frame(cx);
        }
    });
}

#[cfg(feature = "fixture-pilot")]
#[gpui_kit::test]
fn wallet_tab_contracts(cx: &mut TestAppContext) {
    use cloak_desktop_service::{ActivityOutcome, ClearSignActivityRecord};

    fn simulate_quote(
        vcx: &mut VisualTestContext,
        tab: &'static str,
        target: &str,
        recipient: Option<&str>,
    ) {
        vcx.update(|window, cx| {
            window.click(tab, cx);
            assert_eq!(window.find("pf-quote-target-1").label(), Some(target));
            window.click("pf-quote-target-1", cx);
            assert_eq!(window.find("pf-quote-target-1").selected(), Some(true));
            window.click("pf-quote-amount", cx);
            window.input("12", cx);
        });
        if let Some(address) = recipient {
            vcx.update(|window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("pf-quote-preview").disabled(), Some(true));
                window.click("pf-quote-address", cx);
                window.input(address, cx);
            });
        }
        vcx.update(|window, cx| {
            window.click("pf-quote-preview", cx);
            window.click("pf-quote-simulate", cx);
            assert!(window.try_find("pf-quote-simulate").is_none());
        });
    }

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::wallet_tab_contracts";
    switch_to_unlocked_private_cloud(&svc, &mut vcx, &view);
    open_private_funds(&mut vcx, &view);
    svc.record_clear_sign_outcome(&ClearSignActivityRecord {
        attempt_id: "review-1".into(),
        proposal_id: "proposal-1".into(),
        rail_key: "Overview".into(),
        headline: "Fixture review".into(),
        detail: "Private memo".into(),
        amount_display: "12 USDC".into(),
        outcome: ActivityOutcome::Submitted,
        tx_hash: None,
        updated_at: "2026-12-17T12:00:00Z".into(),
    })
    .unwrap();
    vcx.update(|window, cx| window.click("pf-overview-1", cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.click("pf-activity-filter-3", cx);
        assert_eq!(window.find("pf-activity-export").disabled(), Some(true));
        window.click("pf-activity-filter-1", cx);
        assert_eq!(window.find("pf-activity-filter-1").selected(), Some(true));
        window.click("pf-activity-export", cx);
    });
    // The export uses the same status label as the non-interactive Activity row.
    let export = dir.path().join("reviews.csv");
    vcx.simulate_new_path_selection(|_| Some(export.clone()));
    vcx.run_until_parked();
    let csv = fs::read_to_string(export).unwrap();
    assert_eq!(csv.lines().count(), 2);
    assert!(csv.contains(",Reviews,Fixture,Broadcast · Receipt pending,12 USDC,"));
    assert!(!csv.contains("Private memo") && !csv.contains("Dry-run only"));
    emit_pass("tauri.wallet.activity", tid);

    let sweep = "Simulate sweep to my pool";
    simulate_quote(&mut vcx, "pf-overview-2", "Venice", None);
    vcx.update(|window, cx| {
        window.click("private-open-audit", cx);
        assert!(window.find_by_label(sweep).visible());
    });
    emit_pass("tauri.wallet.fundAi", tid);

    vcx.update(|window, cx| {
        window.click("private-toggle-shield", cx);
        assert!(window.try_find_by_label(sweep).is_none());
        assert_eq!(window.find("pf-audit-refresh").disabled(), Some(true));
        window.click("private-toggle-shield", cx);
        assert!(window.find_by_label(sweep).visible());
        window.click("private-audit-modal-close", cx);
        assert!(window.try_find("pf-audit-refresh").is_none());
    });
    emit_pass("tauri.wallet.vaultsAudit", tid);

    simulate_quote(
        &mut vcx,
        "pf-overview-3",
        "Ethereum ETH",
        Some("0x1111111111111111111111111111111111111111"),
    );
    emit_pass("tauri.wallet.swaps", tid);

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.apply_private_funds_sub_route(Some("pool"), None, window, cx)
        });
    });
    unlock_if_locked(&svc, &mut vcx, &view);
    // Unlock starts a rail status refresh. Presets stay disabled until it finishes.
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.click("ppv2-chain-2", cx);
        assert_eq!(window.find("ppv2-chain-2").selected(), Some(true));
        window.click("ppv2-amount-500", cx);
        assert_eq!(window.find("ppv2-amount-input").value(), Some("500"));
        assert_eq!(window.find("ppv2-stage-shield").disabled(), Some(true));
    });
    emit_pass("tauri.wallet.pool", tid);
}

#[gpui_kit::test]
fn conversation_window_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut main, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::conversation_window_contracts";
    let draft = "Keep this draft in the detached chat";
    let parent = main.update(|window, cx| {
        cx.set_reduce_motion(true);
        assert!(view.update(cx, |v, cx| v.open_local_chat_with_draft(draft, window, cx)));
        window.window_handle()
    });
    let thread = svc.workspace_agent_snapshot().active_thread_id;
    let button = format!("chat-thread-popout-{thread}");
    let pop_out = |main: &mut VisualTestContext| {
        assert_eq!(main.windows(), [parent]);
        main.update(|window, cx| window.click(button.clone(), cx));
        main.run_until_parked();
        let windows = main.windows();
        assert_eq!(windows.len(), 2);
        let handle = windows.into_iter().find(|h| *h != parent).unwrap();
        main.update(|window, cx| {
            assert!(cloak_desktop::spheres::chat::is_chat_popout(handle, cx));
            assert!(!cloak_desktop::spheres::chat::is_chat_popout(parent, cx));
            window.render_frame(cx);
            assert_eq!(window.find(button.clone()).label(), Some("Focus Window"));
        });
        handle
    };
    let handle = pop_out(&mut main);
    let mut popout = VisualTestContext::from_window(handle, cx);
    popout.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("popout-chat-dock-btn").visible());
        assert_eq!(window.find_by_label("Message").value(), Some(draft));
    });
    emit_pass("mac.window.popOutConversation", tid);

    main.update(|window, cx| {
        window.activate_window();
        assert_eq!(cx.active_window(), Some(parent));
        window.click(button.clone(), cx);
        assert_eq!(cx.active_window(), Some(handle));
    });
    main.run_until_parked();
    assert_eq!(main.windows().len(), 2);
    emit_pass("mac.window.focusPoppedOutConversation", tid);

    let other_draft = "Other draft";
    main.update(|window, cx| {
        let opened = view.update(cx, |v, cx| {
            v.open_local_chat_with_draft(other_draft, window, cx)
        });
        assert!(opened);
        window.render_frame(cx);
        assert_eq!(window.find_by_label("Message").value(), Some(other_draft));
    });
    let other = svc.workspace_agent_snapshot().active_thread_id;
    assert_ne!(other, thread);
    popout.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_by_label("Message").value(), Some(draft));
        window.click("popout-chat-dock-btn", cx);
    });
    main.run_until_parked();
    assert_eq!(main.windows(), [parent]);
    assert_eq!(svc.workspace_agent_snapshot().active_thread_id, thread);
    assert_eq!(svc.workspace_thread_by_id(&thread).unwrap().draft, draft);
    main.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(cx.active_window(), Some(parent));
        assert_eq!(window.find(button.clone()).label(), Some("Pop Out"));
        assert_eq!(window.find_by_label("Message").value(), Some(draft));
    });
    emit_pass("mac.window.dockPoppedOutConversation", tid);

    pop_out(&mut main);
    main.update(|window, cx| {
        window.click("chat-thread-delete", cx);
        assert!(svc.workspace_thread_by_id(&thread).is_some());
        window.click("chat-remove-confirm", cx);
    });
    main.run_until_parked();
    assert_eq!(main.windows(), [parent]);
    assert!(svc.workspace_thread_by_id(&thread).is_none());
    assert_ne!(svc.workspace_agent_snapshot().active_thread_id, thread);
    assert_eq!(
        svc.workspace_thread_by_id(&other).unwrap().draft,
        other_draft
    );
    main.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(button).is_none());
        assert!(window.try_find("chat-remove-confirm").is_none());
    });
    emit_pass("mac.window.handleConversationDeleted", tid);
}

#[gpui_kit::test]
fn wallet_and_window_dispatch_contracts(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let tid = "parity_ui_contracts::wallet_and_window_dispatch_contracts";
    open_private_funds(&mut vcx, &view);

    let mac_wallet = matrix_ids_for_category("mac.wallet");
    let tauri_wallet = matrix_ids_for_category("tauri.wallet");
    assert_eq!(mac_wallet.len(), 9);
    assert_eq!(tauri_wallet.len(), 8);
    let wallet_rows: &[(&[&str], PrivateFundsSubRoute, PrivateFundsRailId, &str)] = &[
        (
            &["mac.wallet.overview", "tauri.wallet.overview"],
            PrivateFundsSubRoute::Overview,
            PrivateFundsRailId::Overview,
            "private-rail-nav-overview",
        ),
        (
            &["mac.wallet.privacyPools", "tauri.wallet.privacyPools"],
            PrivateFundsSubRoute::PrivacyPools,
            PrivateFundsRailId::PrivacyPoolsV2,
            "private-rail-nav-privacy-pools-v2",
        ),
        (
            &["mac.wallet.railgun"],
            PrivateFundsSubRoute::Railgun,
            PrivateFundsRailId::Railgun,
            "private-rail-nav-railgun",
        ),
        (
            &["mac.wallet.zcash"],
            PrivateFundsSubRoute::Zcash,
            PrivateFundsRailId::Zcash,
            "private-rail-nav-zcash",
        ),
        (
            &["mac.wallet.pqaiEthereum"],
            PrivateFundsSubRoute::PqaiEthereum,
            PrivateFundsRailId::PqaiEthereum,
            "private-rail-nav-pqai-ethereum",
        ),
        (
            &["mac.wallet.aztec"],
            PrivateFundsSubRoute::Aztec,
            PrivateFundsRailId::Aztec,
            "private-rail-nav-aztec-zkmoney",
        ),
        (
            &["mac.wallet.tacit"],
            PrivateFundsSubRoute::Tacit,
            PrivateFundsRailId::Tacit,
            "private-rail-nav-tacit",
        ),
        (
            &["mac.wallet.seal"],
            PrivateFundsSubRoute::Seal,
            PrivateFundsRailId::Seal,
            "private-rail-nav-seal-sepolia",
        ),
        (
            &["mac.wallet.zama"],
            PrivateFundsSubRoute::Zama,
            PrivateFundsRailId::Zama,
            "private-rail-nav-zama-sepolia",
        ),
        (
            &["tauri.wallet.signerDeFi"],
            PrivateFundsSubRoute::HardwareCustody,
            PrivateFundsRailId::NativeSignerDefi,
            "private-rail-nav-native-signer-defi",
        ),
    ];
    let mut seen_wallet = BTreeSet::new();
    for &(ids, sub, rail_id, dom_id) in wallet_rows {
        assert_eq!(sub.canonical_slug(), rail_id.key());
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::PrivateFunds { sub }, window, cx)
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), CloakSphere::PrivateFunds);
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(CloakDestination::PrivateFunds { sub })
            );
            if window.try_find("wallet-unlock-btn").is_some() {
                window.click("wallet-unlock-btn", cx);
                window.render_frame(cx);
            }
            assert!(window.find(dom_id).visible(), "{dom_id}");
        });
        for &id in ids {
            assert!(
                mac_wallet.contains(id) || tauri_wallet.contains(id),
                "unknown {id}"
            );
            assert!(seen_wallet.insert(id.to_owned()));
            emit_pass(id, tid);
        }
    }
    assert_eq!(seen_wallet.len(), 12);

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.select_sphere(CloakSphere::Apps, window, cx));
        window.render_frame(cx);
    });
    assert!(!svc.snapshot().expect("snap").locked);

    let mac_window = matrix_ids_for_category("mac.window");
    assert_eq!(mac_window.len(), 35);
    let stamp_win = |id: &str| {
        assert!(mac_window.contains(id), "unknown {id}");
        emit_pass(id, tid);
    };

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let _ = v.poll_activation_signal(window, cx);
            v.select_sphere(CloakSphere::Local, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Local);
    });
    stamp_win("mac.window.showMainWindow");
    stamp_win("mac.window.showMain");

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let _ = v.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx);
            let _ = v.dispatch_shell_command(ShellCommand::NewCloudChat, window, cx);
            v.execute_tray_action(TrayMenuAction::ShowChat, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Chat);
    });
    stamp_win("mac.window.openNewChat");
    stamp_win("mac.window.showChat");

    vcx.update(|window, cx| {
        assert!(!view.read(cx).is_quick_bar_open(cx));
        view.update(cx, |v, cx| {
            let _ = v.dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx);
        });
        window.render_frame(cx);
        assert!(view.read(cx).is_quick_bar_open(cx));
        view.update(cx, |v, cx| {
            let _ = v.dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx);
        });
        window.render_frame(cx);
        assert!(!view.read(cx).is_quick_bar_open(cx));
    });
    stamp_win("mac.window.toggleQuickBar");

    let nav_win: &[(&str, CloakDestination, CloakSphere)] = &[
        (
            "mac.window.showCloudAndFunds",
            CloakDestination::Cloud {
                sub: CloudSubRoute::Overview,
            },
            CloakSphere::Cloud,
        ),
        (
            "mac.window.showFunds",
            CloakDestination::Cloud {
                sub: CloudSubRoute::Overview,
            },
            CloakSphere::Cloud,
        ),
        (
            "mac.window.showAgents",
            CloakDestination::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            CloakSphere::Apps,
        ),
        (
            "mac.window.showFirewallRules",
            CloakDestination::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            CloakSphere::Apps,
        ),
        (
            "mac.window.showPermissions",
            CloakDestination::Apps {
                sub: AppsSubRoute::Permissions,
            },
            CloakSphere::Apps,
        ),
        (
            "mac.window.showActivityDashboard",
            CloakDestination::Apps {
                sub: AppsSubRoute::LiveActivity,
            },
            CloakSphere::Apps,
        ),
        (
            "mac.window.showAdvancedPortSettings",
            CloakDestination::Settings {
                sub: SettingsSubRoute::Developer,
            },
            CloakSphere::Settings,
        ),
        (
            "mac.window.showDetails",
            CloakDestination::Settings {
                sub: SettingsSubRoute::StatusAndProofs,
            },
            CloakSphere::Settings,
        ),
        (
            "mac.window.openLocalModels",
            CloakDestination::Local {
                sub: LocalSubRoute::Models,
            },
            CloakSphere::Local,
        ),
        (
            "mac.window.showLocalWorkspace",
            CloakDestination::Local {
                sub: LocalSubRoute::Overview,
            },
            CloakSphere::Local,
        ),
        (
            "mac.window.showLocalWork",
            CloakDestination::Work {
                sub: WorkSubRoute::Yukon,
                item_id: None,
            },
            CloakSphere::Work,
        ),
        (
            "mac.window.showRegents",
            CloakDestination::Regents {
                sub: RegentsSubRoute::Today,
                item_id: None,
            },
            CloakSphere::Regents,
        ),
        (
            "mac.window.showSettings",
            CloakDestination::Settings {
                sub: SettingsSubRoute::General,
            },
            CloakSphere::Settings,
        ),
        (
            "mac.window.showVoiceNotes",
            CloakDestination::Local {
                sub: LocalSubRoute::Voice,
            },
            CloakSphere::Local,
        ),
        (
            "mac.window.showGeneralSettings",
            CloakDestination::Settings {
                sub: SettingsSubRoute::Themes,
            },
            CloakSphere::Settings,
        ),
        (
            "mac.window.showPrivateCloudSettings",
            CloakDestination::Cloud {
                sub: CloudSubRoute::Venice,
            },
            CloakSphere::Cloud,
        ),
        (
            "mac.window.showCredits",
            CloakDestination::Cloud {
                sub: CloudSubRoute::Overview,
            },
            CloakSphere::Cloud,
        ),
        (
            "mac.window.showTrustProofs",
            CloakDestination::Settings {
                sub: SettingsSubRoute::StatusAndProofs,
            },
            CloakSphere::Settings,
        ),
        (
            "mac.window.showShieldedWallet",
            CloakDestination::PrivateFunds {
                sub: PrivateFundsSubRoute::Zcash,
            },
            CloakSphere::PrivateFunds,
        ),
    ];
    for (id, dest, sphere) in nav_win {
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| v.navigate_destination(dest.clone(), window, cx));
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), *sphere, "{id}");
            assert_eq!(
                view.read(cx).last_routed_destination(cx),
                Some(dest.clone()),
                "{id}"
            );
        });
        stamp_win(id);
    }

    vcx.update(|window, cx| {
        for sub in [
            LocalSubRoute::Models,
            LocalSubRoute::Voice,
            LocalSubRoute::LocalAccess,
            LocalSubRoute::MemoryProjects,
            LocalSubRoute::OfflinePacks,
        ] {
            view.update(cx, |v, cx| {
                v.navigate_destination(CloakDestination::Local { sub }, window, cx)
            });
        }
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Local);
        view.update(cx, |v, cx| {
            v.execute_tray_action(TrayMenuAction::CheckUpdates, window, cx)
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Settings);
    });
    stamp_win("mac.window.showLocalModelsSettings");
    stamp_win("mac.window.showUpdatesInSettings");

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.select_sphere(CloakSphere::Apps, window, cx));
        window.render_frame(cx);
    });

    // Wave 6C: open_main_window / window_ready + 4 remaining mac.window hooks (8 total w/ above).
    let tauri_cmd = matrix_ids_for_category("tauri.command");
    for (dest, sphere) in [
        (
            CloakDestination::Local {
                sub: LocalSubRoute::Overview,
            },
            CloakSphere::Local,
        ),
        (
            CloakDestination::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            CloakSphere::Apps,
        ),
        (
            CloakDestination::Settings {
                sub: SettingsSubRoute::General,
            },
            CloakSphere::Settings,
        ),
    ] {
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let _ = v.poll_activation_signal(window, cx);
                v.navigate_destination(dest.clone(), window, cx);
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_sphere(), sphere);
            assert_eq!(view.read(cx).last_routed_destination(cx), Some(dest));
        });
    }
    for id in [
        "tauri.command.open_main_window",
        "tauri.command.window_ready",
    ] {
        assert!(tauri_cmd.contains(id), "unknown {id}");
        emit_pass(id, tid);
    }

    let (seed_tid, _) = svc
        .workspace_new_thread(
            cloak_desktop_service::domains::workspace_agent::ChatMode::Ask,
            Some("Wave 6C Seed".into()),
        )
        .expect("unlocked new thread");
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.select_sphere(CloakSphere::Local, window, cx));
        window.render_frame(cx);
        let dest = CloakDestination::Chat {
            item_id: Some(seed_tid.clone()),
        };
        view.update(cx, |v, cx| v.navigate_destination(dest.clone(), window, cx));
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Chat);
        assert_eq!(view.read(cx).last_routed_destination(cx), Some(dest));
    });
    assert_eq!(svc.workspace_agent_snapshot().active_thread_id, seed_tid);
    stamp_win("mac.window.continueLastChat");

    vcx.update(|window, cx| {
        let opened = view.update(cx, |v, cx| {
            v.open_local_chat_with_draft("Wave 6C draft check", window, cx)
        });
        assert!(opened);
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Chat);
    });
    let snap_after_draft = svc.workspace_agent_snapshot();
    assert_ne!(snap_after_draft.active_thread_id, seed_tid);
    assert_eq!(
        snap_after_draft
            .active_thread
            .as_deref()
            .map(|t| t.draft.as_str()),
        Some("Wave 6C draft check")
    );
    stamp_win("mac.window.openLocalChatWithDraft");

    let generation = svc.snapshot().unwrap().service_generation;
    assert!(svc.door_recent_activity(generation).unwrap().is_empty());
    record_local_door_request(&svc);
    let recent = svc.door_recent_activity(generation).unwrap();
    assert_eq!(recent.len(), 1);
    let request = &recent[0];
    let id = request.id;
    vcx.update(|window, cx| {
        let inspect = |target, window: &mut Window, cx: &mut gpui::App| {
            view.update(cx, |v, cx| {
                v.inspect_door_request(target, &recent, window, cx)
            });
            window.render_frame(cx);
        };
        inspect(uuid::Uuid::nil(), window, cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Apps);
        assert_eq!(
            view.read(cx).last_routed_destination(cx),
            Some(CloakDestination::Apps {
                sub: AppsSubRoute::LiveActivity
            })
        );
        assert_eq!(
            window.find("apps-missing-request").label(),
            Some("Request not found in recent activity")
        );
        assert!(window.try_find("apps-inspected-request").is_none());
        window.click("apps-show-all-activity", cx);
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
        let detail = window.find("apps-inspected-request");
        assert!(detail.visible());
        assert_eq!(detail.label(), Some(format!("Request {id}").as_str()));
        let summary = format!(
            "Activity check · POST /v1/decisions · answered · HTTP 200 · {} ms · {}",
            request.duration_ms,
            request.timestamp.to_rfc3339()
        );
        assert_eq!(detail.description(), Some(summary.as_str()));

        // Keep the window on the old session until the next poll.
        let locked = svc
            .handle_lifecycle_event(LifecycleEvent::SessionLock)
            .unwrap();
        assert!(svc.door_recent_activity(locked.service_generation).is_err());
        window.render_frame(cx);
        assert!(window.try_find("apps-inspected-request").is_none());
        inspect(id, window, cx);
        assert!(window.try_find("apps-show-all-activity").is_none());
        svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence)
            .unwrap();
        assert!(svc.door_recent_activity(generation).is_err());
        inspect(id, window, cx);
        assert!(window.try_find("apps-inspected-request").is_none());
        assert!(window.try_find(id).is_none());
        view.update(cx, |v, cx| v.poll_service_and_chat(cx));
        window.render_frame(cx);
        assert!(window.find(id).visible());
    });
    emit_pass("mac.window.inspectDoorRequest", tid);

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.navigate_destination(
                CloakDestination::Work {
                    sub: WorkSubRoute::Taskmarket,
                    item_id: None,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.open_taskmarket_draft(
                "tm-w6c-1",
                "Verify release notes",
                Some(8453),
                "Check checksums",
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Chat);

        view.update(cx, |v, cx| {
            v.select_sphere(CloakSphere::Settings, window, cx)
        });
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.open_taskmarket_draft(
                "tm-w6c-2",
                "Background draft",
                Some(8453),
                "Do not steal focus",
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::Settings);
    });
    let ws_tm = svc.workspace_agent_snapshot();
    for want_task in ["tm-w6c-1", "tm-w6c-2"] {
        assert!(
            ws_tm.thread_summaries.iter().any(|s| {
                svc.workspace_thread_by_id(&s.id)
                    .is_some_and(|t| t.work_task_id.as_deref() == Some(want_task))
            }),
            "missing isolated taskmarket thread for {want_task}"
        );
    }
    stamp_win("mac.window.openTaskmarketDraft");

    vcx.update(|window, cx| {
        assert!(!view.read(cx).is_onboarding_open());
        view.update(cx, |v, cx| v.replay_onboarding_and_tour(window, cx));
        window.render_frame(cx);
        assert!(view.read(cx).is_onboarding_open());
    });
    stamp_win("mac.window.showTour");
}
