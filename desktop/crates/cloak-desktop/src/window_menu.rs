//! Native application menus and standard shortcuts. Workspace actions run in the focused window.
use crate::request_quit;
use crate::shared_shell::{
    CloseWindow, FindInPage, FocusMainWindow, HideApp, HideOtherApps, MinimizeWindow, NewLocalChat,
    QuitCloak, ShowAllApps, ShowSettings, ToggleChatSidebar, TogglePopOutChat, ZoomWindow,
};
use crate::state::CloakSphere;
use crate::workspace::{WorkspaceWindow, dispatch_tray_action_on_app, pick_live_workspace_target};
use cloak_desktop_service::DesktopService;
use cloak_platform::TrayAction;
use cloak_platform::chrome::ShellCommand;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

fn on_active_window(cx: &mut App, f: impl FnOnce(&mut Window)) {
    if let Some(active) = cx.active_window() {
        let _ = cx.update_window(active, |_, w, _| f(w));
    }
}

// A native menu action can originate in any window. Run it once on the
// workspace after the focused window has finished handling the event.
fn on_workspace(
    cx: &mut App,
    reopen: TrayAction,
    run: impl FnOnce(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) + 'static,
) {
    let source = cx.active_window();
    cx.defer(move |cx| {
        if let Some(from) = source
            && cx
                .update_window(from, |_, w, cx| w.has_active_dialog(cx))
                .unwrap_or(false)
        {
            return;
        }
        let Some((handle, owner)) = pick_live_workspace_target(cx) else {
            dispatch_tray_action_on_app(reopen, cx);
            return;
        };
        let _ = cx.update_window(handle, |_, w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                if ws.can_use_workspace_menu(w, cx) {
                    if !matches!(reopen, TrayAction::OpenSettings) && Some(handle) != source {
                        cx.activate(true);
                        w.activate_window();
                    }
                    run(ws, w, cx);
                }
            });
        });
    });
}

pub fn install_window_actions(service: DesktopService, cx: &mut App) {
    use MenuItem as Item;
    use cloak_platform::PlatformCapabilities;
    use gpui_kit::component::input as edit;

    let is_macos = PlatformCapabilities::current().is_macos();
    let sc = |k: &str, a: Box<dyn Action>| {
        KeyBinding::load(k, a, None, false, None, cx).expect("standard platform shortcut")
    };
    let mut keys = vec![
        sc("secondary-,", Box::new(ShowSettings)),
        sc("secondary-w", Box::new(CloseWindow)),
        sc("secondary-q", Box::new(QuitCloak)),
        sc("secondary-n", Box::new(NewLocalChat)),
        sc("secondary-f", Box::new(FindInPage)),
    ];
    let mut app_items = vec![Item::action("Settings…", ShowSettings), Item::separator()];
    if is_macos {
        keys.extend([
            sc("secondary-h", Box::new(HideApp)),
            sc("secondary-alt-h", Box::new(HideOtherApps)),
            sc("secondary-m", Box::new(MinimizeWindow)),
            sc("secondary-alt-s", Box::new(ToggleChatSidebar)),
        ]);
        cx.on_action(|_: &HideApp, cx| cx.hide());
        cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
        app_items.extend([
            Item::action("Hide Cloak", HideApp),
            Item::action("Hide Others", HideOtherApps),
            Item::action("Show All", ShowAllApps),
            Item::separator(),
        ]);
    }
    app_items.push(Item::action("Quit Cloak", QuitCloak));
    cx.bind_keys(keys);
    cx.on_action(move |_: &QuitCloak, cx| request_quit(service.clone(), cx));
    cx.on_action(|_: &MinimizeWindow, cx| on_active_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &ZoomWindow, cx| on_active_window(cx, |w| w.zoom_window()));
    cx.on_action(|_: &FocusMainWindow, cx| {
        cx.defer(|cx| dispatch_tray_action_on_app(TrayAction::OpenCloak, cx));
    });
    cx.on_action(|_: &ShowSettings, cx| {
        on_workspace(cx, TrayAction::OpenSettings, |ws, w, cx| {
            ws.select_sphere(CloakSphere::Settings, w, cx);
            if ws.active_sphere() == CloakSphere::Settings {
                cx.activate(true);
                w.activate_window();
            }
        })
    });
    cx.on_action(|_: &NewLocalChat, cx| {
        on_workspace(cx, TrayAction::OpenChat, |ws, w, cx| {
            ws.dispatch_shell_command(ShellCommand::NewLocalChat, w, cx);
        })
    });
    cx.on_action(|_: &ToggleChatSidebar, cx| {
        on_workspace(cx, TrayAction::OpenChat, |ws, w, cx| {
            if ws.active_sphere == CloakSphere::Chat && !ws.help_open {
                ws.toggle_chat_sidebar(cx);
            } else {
                ws.select_sphere(CloakSphere::Chat, w, cx);
            }
        })
    });
    cx.set_menus([
        Menu::new("Cloak").items(app_items),
        Menu::new("File").items([
            Item::action("New Chat", NewLocalChat),
            Item::separator(),
            Item::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            Item::os_action("Undo", edit::Undo, OsAction::Undo),
            Item::os_action("Redo", edit::Redo, OsAction::Redo),
            Item::separator(),
            Item::os_action("Cut", edit::Cut, OsAction::Cut),
            Item::os_action("Copy", edit::Copy, OsAction::Copy),
            Item::os_action("Paste", edit::Paste, OsAction::Paste),
            Item::os_action("Select All", edit::SelectAll, OsAction::SelectAll),
            Item::separator(),
            Item::action("Find…", FindInPage),
        ]),
        Menu::new("Chat").items([
            Item::action("Toggle Sidebar", ToggleChatSidebar),
            Item::action("Pop Out / Dock Conversation", TogglePopOutChat),
        ]),
        Menu::new("Window").items([
            Item::action("Minimize", MinimizeWindow),
            Item::action("Zoom", ZoomWindow),
            Item::separator(),
            Item::action("Main Window", FocusMainWindow),
        ]),
    ]);
}
