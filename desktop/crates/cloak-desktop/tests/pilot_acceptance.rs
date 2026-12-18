//! Deterministic GPUI Kit 1.0 UI & accessibility acceptance suite for Changes A–C.

extern crate gpui_kit as gpui;

use cloak_desktop::{CloakSphere, WorkspaceWindow};
use cloak_desktop_service::{DesktopService, LifecycleEvent};
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, Window};
use tempfile::TempDir;
use wallet_clear_sign_core::{DecimalParseError, U256, types::GLOBAL_INBOX_WALLET_SUMMARY};

fn open_test_workspace(
    cx: &mut TestAppContext,
    svc: DesktopService,
) -> (VisualTestContext, Entity<WorkspaceWindow>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let mut view_holder: Option<Entity<WorkspaceWindow>> = None;
    let window = cx.add_window(|window: &mut Window, cx| {
        let view = cx.new(|cx| WorkspaceWindow::new(svc, "test-win-1", window, cx));
        view_holder = Some(view.clone());
        Root::new(view, window, cx)
    });
    let mut visual_cx = VisualTestContext::from_window(window.into(), cx);
    visual_cx.update(|window, cx| {
        window.render_frame(cx);
    });
    (visual_cx, view_holder.expect("view initialized"))
}

#[gpui_kit::test]
fn decision_demo_mutation_ack_clearing_safe_focus_and_restart_survival(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());

    // 1. Global Agent Home inbox shows strictly redacted rows ("Wallet review requested").
    let inbox = vcx.read(|cx| view.read(cx).inbox_items(cx));
    assert_eq!(inbox.len(), 4);
    assert!(
        inbox
            .iter()
            .all(|i| i.summary_label == GLOBAL_INBOX_WALLET_SUMMARY)
    );

    // 2. Open p1 (rev 7) preview-only: NO confirm execution button exists!
    vcx.update(|window, cx| {
        window.click("inbox-row-p1", cx);
        window.render_frame(cx);
        assert!(window.try_find("wallet-review-confirm").is_none());
        assert!(window.find("wallet-review-decline").visible());
        assert_eq!(
            window.find("wallet-review-decline").role(),
            Some(gpui_kit::Role::Button)
        );
    });

    // 3. Mutate p1 rev 7 -> rev 8 (+1 atomic unit -> 25.000001): diff displayed, acks cleared!
    vcx.update(|window, cx| {
        window.click("wallet-mutate-p1-amount", cx);
        window.render_frame(cx);
        // Late rev-7 callback ignored without creating an attempt.
        window.click("wallet-stale-rev7-callback", cx);
        window.render_frame(cx);
    });
    let r8 = vcx.read(|cx| view.read(cx).active_review().unwrap().clone());
    assert_eq!(r8.revision, 8);
    assert!(
        r8.projection
            .diff_from_previous
            .iter()
            .any(|d| d.field == "Amount" && d.after.contains("25.000001"))
    );
    assert!(r8.checked_acks.is_empty());
    assert_eq!(svc.worker_broadcast_count(), 0);

    // 4. Decline p1 rev 8 cleanly -> zero effect, decline button becomes disabled & clicking it is a no-op!
    vcx.update(|window, cx| {
        window.click("wallet-review-decline", cx);
        window.render_frame(cx);
        let decline_snap = window.find("wallet-review-decline");
        assert_eq!(decline_snap.disabled(), Some(true));
        // Exercise the disabled control directly (§3 Accessibility requirement).
        window.click("wallet-review-decline", cx);
        window.render_frame(cx);
    });
    assert_eq!(svc.worker_broadcast_count(), 0);

    // 5. Open p3 (Simulated Test Transfer):
    //    - Safe initial focus: pressing Enter MUST NOT confirm!
    //    - Confirm button is DISABLED before risk ack checkbox; clicking it does NOTHING!
    //    - Esc closes review WITHOUT approving!
    vcx.update(|window, cx| {
        window.click("inbox-row-p3", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
    });
    assert_eq!(svc.worker_broadcast_count(), 0);

    vcx.update(|window, cx| {
        let confirm_before = window.find("wallet-review-confirm");
        assert_eq!(confirm_before.disabled(), Some(true));
        assert_eq!(confirm_before.role(), Some(gpui_kit::Role::Button));
        // Exercise disabled confirm control -> must NOT execute!
        window.click("wallet-review-confirm", cx);
        window.render_frame(cx);
    });
    assert_eq!(svc.worker_broadcast_count(), 0);

    // Esc closes review safely without approving.
    vcx.update(|window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
    });
    assert!(vcx.read(|cx| view.read(cx).active_review().is_none()));
    assert_eq!(svc.worker_broadcast_count(), 0);

    // Reopen p3, check required ack checkbox via real UI click, then click Confirm test transfer!
    vcx.update(|window, cx| {
        window.click("inbox-row-p3", cx);
        window.render_frame(cx);
        let ack_box = window.find("wallet-ack-ack_sim_test_transfer_p3");
        assert_eq!(ack_box.checked(), Some(false));
        window.click("wallet-ack-ack_sim_test_transfer_p3", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("wallet-ack-ack_sim_test_transfer_p3").checked(),
            Some(true)
        );
        assert_ne!(window.find("wallet-review-confirm").disabled(), Some(true));
        window.click("wallet-review-confirm", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| {
            view.read(cx)
                .active_review()
                .unwrap()
                .projection
                .operation
                .as_ref()
                .unwrap()
                .execution_stage
                .clone()
        }),
        "confirmed"
    );
    assert_eq!(svc.worker_broadcast_count(), 1);

    // 6. Verify p2 private two-tx fixture renders status + "Check status" with ZERO retry/confirm!
    vcx.update(|window, cx| {
        window.click("inbox-row-p2", cx);
        window.render_frame(cx);
        assert!(window.try_find("wallet-review-confirm").is_none());
        assert!(window.find("wallet-check-status").visible());
    });

    // 7. Chat streams smoothly while reviews open and draft text is preserved across sphere switches!
    vcx.update(|window, cx| {
        window.click("sphere-chat", cx);
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.chat_input_entity()
                .update(cx, |inp, cx| inp.set_value("keep my draft", window, cx));
            v.poll_service_and_chat(cx);
        });
        window.click("sphere-apps", cx);
        window.render_frame(cx);
        window.click("sphere-chat", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).chat_input_value(cx)),
        "keep my draft"
    );
    assert!(vcx.read(|cx| view.read(cx).chat_chunks(cx)) >= 1);

    // 8. Drop window & service, restart fresh on the SAME temp SQLite directory:
    //    exactly ONE confirmed result survives restart with zero duplicate sends!
    drop(vcx);
    drop(svc);
    let restarted_svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx2, view2) = open_test_workspace(cx, restarted_svc.clone());
    vcx2.update(|window, cx| {
        window.click("inbox-row-p3", cx);
        window.render_frame(cx);
        assert!(window.try_find("wallet-review-confirm").is_none());
    });
    let op = vcx2
        .read(|cx| {
            view2
                .read(cx)
                .active_review()
                .unwrap()
                .projection
                .operation
                .clone()
        })
        .unwrap();
    assert_eq!(op.execution_stage, "confirmed");
    assert_eq!(restarted_svc.worker_broadcast_count(), 1);
}

#[gpui_kit::test]
fn checked_decimal_text_input_and_private_funds_teardown(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());

    // Open p1 and exercise exact checked decimal text parsing via InputState (NO NumberInput f64!).
    // First type live keyboard characters into the focused GPUI Input ("25" -> "25.000001")!
    vcx.update(|window, cx| {
        window.click("inbox-row-p1", cx);
        window.render_frame(cx);
        window.click("wallet-amount-input", cx);
        window.input(".000001", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view
            .read(cx)
            .active_review()
            .unwrap()
            .amount_check_result
            .clone()),
        Ok(U256::from_u64(25_000_001))
    );

    // Incomplete edit preserved cleanly without silent rewrite.
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.set_amount_text_and_validate("25.", window, cx);
        });
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view
            .read(cx)
            .active_review()
            .unwrap()
            .amount_check_result
            .clone()),
        Err(DecimalParseError::IncompleteEdit)
    );

    // Ambiguous comma separator rejected.
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.set_amount_text_and_validate("1,000", window, cx);
        });
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view
            .read(cx)
            .active_review()
            .unwrap()
            .amount_check_result
            .clone()),
        Err(DecimalParseError::AmbiguousSeparator)
    );

    // Excess fractional digits (> 6 decimals) rejected without silent rounding!
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.set_amount_text_and_validate("25.0000001", window, cx);
        });
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view
            .read(cx)
            .active_review()
            .unwrap()
            .amount_check_result
            .clone()),
        Err(DecimalParseError::ExcessPrecision {
            max_decimals: 6,
            got: 7
        })
    );

    svc.set_owned_clipboard_secret(Some("fixture-secret-addr".into()))
        .unwrap();
    vcx.update(|window, cx| {
        window.click("sphere-private-funds", cx);
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_sphere(), CloakSphere::PrivateFunds);
        window.click("sphere-apps", cx);
        window.render_frame(cx);
        assert!(window.try_find("wallet-unlock-btn").is_none());
    });
    assert!(!svc.snapshot().unwrap().clipboard_has_owned_secret);
    assert!(!svc.snapshot().unwrap().locked);

    // Sleep hard-lock closes any open review immediately.
    vcx.update(|window, cx| {
        window.click("inbox-row-p1", cx);
        window.render_frame(cx);
        assert!(view.read(cx).active_review().is_some());
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SystemSleep);
        view.update(cx, |v, cx| v.poll_service_and_chat(cx));
        window.render_frame(cx);
        assert!(view.read(cx).active_review().is_none());
        assert!(window.find("wallet-unlock-btn").visible());
    });
}

#[gpui_kit::test]
fn juniper_pottery_ai_profile_chat_disclosure_apply_gate_and_connected_apps_share(
    cx: &mut TestAppContext,
) {
    use cloak_desktop_service::{JUNIPER_DEFAULT_CANDIDATE_TEXT, JUNIPER_PLAIN_LANGUAGE_REPLY};

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());

    // 1. Local → AI Profile → How I work: save the pending Juniper Pottery candidate preference.
    vcx.update(|window, cx| {
        window.click("sphere-local", cx);
        window.render_frame(cx);
        assert!(window.find("pref-candidate-save").visible());
        window.click("pref-candidate-save", cx);
        window.render_frame(cx);
        // Saving a Cloak preference NEVER touches external app files!
        assert!(!svc.disposable_apps_home().exists());
        // Opt saved item into Claude Code sharing & select the optional Writing guide.
        window.click("pref-share-claude-0", cx);
        window.click("pref-guide-toggle-writing", cx);
        window.render_frame(cx);
    });

    // 2. Chat / Agent: run Juniper Pottery check, inspect Details → Preferences used, verify Apply gate.
    vcx.update(|window, cx| {
        window.click("sphere-chat", cx);
        window.render_frame(cx);
        window.click("juniper-run-check", cx);
        window.render_frame(cx);
        window.click("chat-prefs-details-toggle", cx);
        window.render_frame(cx);
        assert!(window.find("chat-prefs-turn-off").visible());
    });

    let run1 = vcx
        .read(|cx| view.read(cx).preferences_state(cx).last_juniper_run.clone())
        .expect("juniper run recorded");
    assert_eq!(run1.reply_text, JUNIPER_PLAIN_LANGUAGE_REPLY);
    assert_eq!(
        run1.captured_prompt
            .matches(JUNIPER_DEFAULT_CANDIDATE_TEXT)
            .count(),
        1
    );
    assert!(run1.captured_prompt.contains("Guide: Writing"));
    assert!(!run1.patch_applied);
    assert!(svc.juniper_project().homepage_md.contains("10 am"));

    // Only explicit Apply modifies homepage.md!
    vcx.update(|window, cx| {
        window.click("juniper-apply-patch", cx);
        window.render_frame(cx);
    });
    assert!(svc.juniper_project().homepage_md.contains("2 pm"));
    assert!(vcx.read(|cx| {
        view.read(cx)
            .preferences_state(cx)
            .last_juniper_run
            .unwrap()
            .patch_applied
    }));

    // Revoking active preferences disables Apply and shows "Changes apply to new conversations."
    vcx.update(|window, cx| {
        window.click("juniper-revoke-prefs", cx);
        window.render_frame(cx);
        assert_eq!(window.find("juniper-apply-patch").disabled(), Some(true));
    });

    // 3. Connected Apps → Share preferences (preview, approve & copy, check, preview & remove).
    let claude_dir = svc.disposable_apps_home().join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let claude_md = claude_dir.join("CLAUDE.md");
    std::fs::write(&claude_md, "# User notes\nKeep outside markers.\n").unwrap();

    vcx.update(|window, cx| {
        window.click("sphere-apps", cx);
        window.render_frame(cx);
        window.click("apps-share-preview-claude", cx);
        window.render_frame(cx);
        assert!(window.find("apps-share-apply").visible());
        window.click("apps-share-apply", cx);
        window.render_frame(cx);
        window.click("apps-share-check", cx);
        window.render_frame(cx);
    });

    let shared_text = std::fs::read_to_string(&claude_md).unwrap();
    assert!(shared_text.contains("Keep outside markers."));
    assert!(shared_text.contains(JUNIPER_DEFAULT_CANDIDATE_TEXT));
    assert!(vcx.read(|cx| {
        view.read(cx)
            .preferences_state(cx)
            .last_share_check
            .unwrap()
            .ok
    }));

    vcx.update(|window, cx| {
        window.click("apps-share-remove-preview", cx);
        window.render_frame(cx);
        window.click("apps-share-remove-apply", cx);
        window.render_frame(cx);
    });
    let removed_text = std::fs::read_to_string(&claude_md).unwrap();
    assert!(removed_text.contains("Keep outside markers."));
    assert!(!removed_text.contains("onefold:begin"));
}

#[gpui_kit::test]
fn pending_candidate_editor_tracks_active_id_across_dismiss_save_and_reopen(
    cx: &mut TestAppContext,
) {
    use cloak_core::ai_profile::AiProfileCategory;
    use cloak_desktop_service::JUNIPER_DEFAULT_CANDIDATE_TEXT;
    use cloak_preferences::{PreferenceScope, PreferenceStatus};

    // Case 1: Two distinct pending candidates (A and B) -> edit A's draft, verify unrelated
    // refreshes preserve it, dismiss A, save B untouched, reopen from disk -> ONLY B's own text approved!
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let cand_b_text = "Keep bullet lists to three short points.";
    let cand_b = svc
        .add_candidate_preference(
            AiProfileCategory::HowIWork,
            cand_b_text,
            PreferenceScope::OnThisDeviceCloakAgent,
            "Juniper Pottery",
        )
        .unwrap();

    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    vcx.update(|window, cx| {
        window.click("sphere-local", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).candidate_input_value(cx)),
        JUNIPER_DEFAULT_CANDIDATE_TEXT
    );

    // Edit A's draft and trigger unrelated refreshes -> draft MUST be preserved!
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.candidate_input_entity().update(cx, |inp, cx| {
                inp.set_value("Edited draft for A", window, cx)
            });
            v.poll_service_and_chat(cx);
        });
        window.click("pref-guide-toggle-writing", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).candidate_input_value(cx)),
        "Edited draft for A"
    );

    // Dismiss A -> editor MUST immediately switch to B's exact text (NOT A's draft!).
    vcx.update(|window, cx| {
        window.click("pref-candidate-dismiss", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).candidate_input_value(cx)),
        cand_b_text
    );

    // Save B untouched -> editor clears cleanly since no pending candidates remain.
    vcx.update(|window, cx| {
        window.click("pref-candidate-save", cx);
        window.render_frame(cx);
    });
    assert_eq!(vcx.read(|cx| view.read(cx).candidate_input_value(cx)), "");

    // Drop window & service, reopen fresh on the SAME SQLite dir -> verify ONLY B's own text is Approved!
    drop(vcx);
    drop(svc);
    let reopened = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let items = reopened.preferences_snapshot().items;
    let approved: Vec<_> = items
        .iter()
        .filter(|i| i.status == PreferenceStatus::Approved)
        .collect();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].id, cand_b.id);
    assert_eq!(approved[0].text, cand_b_text);
    assert!(items.iter().any(
        |i| i.text == JUNIPER_DEFAULT_CANDIDATE_TEXT && i.status == PreferenceStatus::Dismissed
    ));

    // Case 2: Saving C when D is also pending MUST load D's text into the editor (NOT leave it empty!).
    let dir2 = TempDir::new().unwrap();
    let svc2 = DesktopService::open_fixture_pilot(dir2.path()).unwrap();
    let cand_d_text = "Use plain headings for release summaries.";
    let _cand_d = svc2
        .add_candidate_preference(
            AiProfileCategory::MyInstructions,
            cand_d_text,
            PreferenceScope::OnThisDeviceCloakAgent,
            "Juniper Pottery",
        )
        .unwrap();
    let (mut vcx2, view2) = open_test_workspace(cx, svc2.clone());
    vcx2.update(|window, cx| {
        window.click("sphere-local", cx);
        window.render_frame(cx);
        window.click("pref-candidate-save", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx2.read(|cx| view2.read(cx).candidate_input_value(cx)),
        cand_d_text
    );
    vcx2.update(|window, cx| {
        window.click("pref-candidate-save", cx);
        window.render_frame(cx);
    });
    let approved2: Vec<String> = svc2
        .preferences_snapshot()
        .items
        .into_iter()
        .filter(|i| i.status == PreferenceStatus::Approved)
        .map(|i| i.text)
        .collect();
    assert_eq!(
        approved2,
        vec![
            JUNIPER_DEFAULT_CANDIDATE_TEXT.to_owned(),
            cand_d_text.to_owned()
        ]
    );
}

#[gpui_kit::test]
fn change_d_deeplinks_models_packs_tray_actions_and_offline_update_gate(cx: &mut TestAppContext) {
    use cloak_desktop::LocalSubTab;
    use cloak_desktop_service::TrayMenuAction;

    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());

    // 1. Navigate to Settings, verify Offline Session toggle blocks updates & tray Pause toggles parity.
    vcx.update(|window, cx| {
        window.click("sphere-settings", cx);
        window.render_frame(cx);
        assert!(window.find("tray-action-toggle-pause").visible());
        window.click("tray-action-toggle-pause", cx);
        window.click("tray-action-check-updates", cx);
        window.render_frame(cx);
    });
    assert!(svc.snapshot().unwrap().apps_paused);
    let note = vcx
        .read(|cx| view.read(cx).host_readonly_state(cx).last_notification)
        .expect("update check notification recorded");
    assert!(note.title.contains("blocked"));

    // 2. Deep-link button (`cloak://local-models`) switches directly to Local -> Models & Offline Packs!
    vcx.update(|window, cx| {
        window.click("deeplink-open-models", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).active_sphere()),
        CloakSphere::Local
    );
    assert_eq!(
        vcx.read(|cx| view.read(cx).host_readonly_state(cx).local_sub_tab),
        LocalSubTab::ModelsAndPacks
    );
    assert!(!vcx.read(|cx| {
        view.read(cx)
            .host_readonly_state(cx)
            .host
            .local_models
            .is_empty()
    }));
    assert!(!vcx.read(|cx| {
        view.read(cx)
            .host_readonly_state(cx)
            .host
            .offline_packs
            .is_empty()
    }));

    // 3. OAuth callback deep link redacts secret query token cleanly and never exposes it!
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            assert!(v.apply_deep_link(
                "cloak://oauth/orbio/callback?code=SUPER_SECRET_OAUTH_123",
                window,
                cx,
            ));
            // Invalid external scheme rejected cleanly!
            assert!(!v.apply_deep_link("https://malicious.example", window, cx));
        });
        window.render_frame(cx);
    });
    let host_state = vcx.read(|cx| view.read(cx).host_readonly_state(cx));
    assert!(
        !host_state
            .last_notification
            .as_ref()
            .unwrap()
            .body
            .contains("SUPER_SECRET_OAUTH_123")
    );

    // 4. Tray LockNow hard-locks the surface and Regents + Cloud spheres mount live read-only views!
    vcx.update(|window, cx| {
        window.click("sphere-cloud", cx);
        window.render_frame(cx);
        window.click("sphere-regents", cx);
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.execute_tray_action(TrayMenuAction::LockNow, window, cx);
        });
        window.render_frame(cx);
    });
    assert!(svc.snapshot().unwrap().locked);

    // 5. WorkspaceWindow holds SingleInstanceLock alive and consumes posted activation signals!
    let lock_dir = TempDir::new().unwrap();
    let lock = std::sync::Arc::new(
        cloak_desktop_service::SingleInstanceLock::acquire(lock_dir.path()).unwrap(),
    );
    let (mut vcx_lock, view_lock) = {
        cx.update(gpui_kit::init);
        let mut holder: Option<Entity<WorkspaceWindow>> = None;
        let svc_c = svc.clone();
        let lock_c = std::sync::Arc::clone(&lock);
        let win = cx.add_window(|window: &mut Window, cx| {
            let v = cx.new(|cx| {
                WorkspaceWindow::new_with_first_frame_probe(
                    svc_c,
                    "lock-owner-win",
                    None,
                    Some(lock_c),
                    window,
                    cx,
                )
            });
            holder = Some(v.clone());
            Root::new(v, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.update(|window, cx| window.render_frame(cx));
        (vcx, holder.unwrap())
    };
    drop(lock); // Only WorkspaceWindow holds the Arc<SingleInstanceLock> now!
    assert!(matches!(
        cloak_desktop_service::SingleInstanceLock::acquire(lock_dir.path()),
        Err(cloak_desktop_service::HostReadOnlyError::AlreadyRunning { .. })
    ));
    // Locked window consumes the activation signal to focus without routing a deep link.
    cloak_desktop_service::SingleInstanceLock::post_activation_signal(
        lock_dir.path(),
        Some("cloak://local-models".into()),
        None,
    )
    .unwrap();
    vcx_lock.update(|window, cx| {
        assert!(view_lock.update(cx, |v, cx| v.poll_activation_signal(window, cx)));
        window.render_frame(cx);
        assert_ne!(view_lock.read(cx).active_sphere(), CloakSphere::Local);
        window.click("wallet-unlock-btn", cx);
        window.render_frame(cx);
    });
    cloak_desktop_service::SingleInstanceLock::post_activation_signal(
        lock_dir.path(),
        Some("cloak://local-models".into()),
        None,
    )
    .unwrap();
    vcx_lock.update(|window, cx| {
        let consumed = view_lock.update(cx, |v, cx| v.poll_activation_signal(window, cx));
        assert!(consumed);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx_lock.read(|cx| view_lock.read(cx).active_sphere()),
        CloakSphere::Local
    );
    assert_eq!(
        vcx_lock.read(|cx| view_lock.read(cx).host_readonly_state(cx).local_sub_tab),
        LocalSubTab::ModelsAndPacks
    );
}

#[gpui_kit::test]
fn offline_help_guide_f1_search_navigation_and_settings_deep_link(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
    let (mut vcx, view) = open_test_workspace(cx, svc.clone());
    let profile_before = svc.snapshot().unwrap().security_profile;

    // 1. Open bundled offline Cloak Guide via sidebar button and search "turn off cloud".
    vcx.update(|window, cx| {
        window.click("sidebar-open-help", cx);
        window.render_frame(cx);
        assert!(view.read(cx).is_help_open());
        assert!(window.find("help-search-input").visible());
        assert!(window.find("help-close").visible());
        view.update(cx, |v, cx| {
            v.set_help_search_query("turn off cloud", window, cx);
        });
        window.render_frame(cx);
        window.click("help-page-cloak-desktop-workflow", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).active_help_key().to_owned()),
        "cloak/desktop-workflow"
    );

    // 2. Back/Forward history works cleanly inside the offline reader.
    vcx.update(|window, cx| {
        window.click("help-back", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).active_help_key().to_owned()),
        "cloak"
    );
    vcx.update(|window, cx| {
        window.click("help-forward", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        vcx.read(|cx| view.read(cx).active_help_key().to_owned()),
        "cloak/desktop-workflow"
    );

    // 3. Clicking a settings deep link navigates to Settings WITHOUT changing security policy!
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_help_link_click("cloak://settings/preferences", window, cx);
        });
        window.render_frame(cx);
    });
    assert!(!vcx.read(|cx| view.read(cx).is_help_open()));
    assert_eq!(
        vcx.read(|cx| view.read(cx).active_sphere()),
        CloakSphere::Settings
    );
    assert_eq!(svc.snapshot().unwrap().security_profile, profile_before);
}

#[gpui_kit::test]
fn lock_flushes_animated_dialog_immediately_and_restores_reduce_motion(cx: &mut TestAppContext) {
    use gpui_kit::{
        ParentElement as _,
        component::{WindowExt as _, dialog::DialogEntrance},
    };
    let dir = TempDir::new().unwrap();
    let svc = DesktopService::open_fixture_pilot(dir.path()).expect("open fixture pilot");
    let (mut vcx, _view) = open_test_workspace(cx, svc.clone());

    vcx.update(|window, cx| {
        assert!(!cx.reduce_motion());
        window.open_dialog(cx, |d, _, _| {
            d.entrance(DialogEntrance::SlideDown)
                .title("Sensitive waiting question")
                .child("Half edited secret draft")
        });
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
    });

    svc.handle_lifecycle_event(LifecycleEvent::SessionLock)
        .expect("lock");
    vcx.run_until_parked();

    vcx.update(|window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "animated dialog must be cleared immediately on lock even without waiting for frames"
        );
        assert!(!cx.reduce_motion());
        let accepted = _view.update(cx, |v, cx| {
            v.dispatch_shell_command(
                cloak_platform::chrome::ShellCommand::ToggleQuickBar,
                window,
                cx,
            ) || v.dispatch_shell_command(
                cloak_platform::chrome::ShellCommand::ToggleCommandWheel,
                window,
                cx,
            ) || v.dispatch_shell_command(
                cloak_platform::chrome::ShellCommand::NewLocalChat,
                window,
                cx,
            )
        });
        assert!(
            !accepted,
            "mutating/overlay shell commands must be blocked while locked"
        );
    });

    // A quit-recovery dialog opened AFTER lock must survive an already-locked lifecycle event.
    vcx.update(|window, cx| {
        window.open_dialog(cx, |d, _, _| d.title("Unsaved work").child("Locked quit"));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
    });
    svc.handle_lifecycle_event(LifecycleEvent::SessionLock)
        .expect("repeat lock");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
    });
}
