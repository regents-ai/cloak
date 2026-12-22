//! Native application menus and standard shortcuts. Workspace actions run in the focused window.
use crate::request_quit;
use crate::workspace::{dispatch_tray_action_on_app, pick_live_workspace_target};
use cloak_desktop_service::DesktopService;
use cloak_platform::TrayAction;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

gpui_kit::actions!(
    cloak,
    [
        CloseWindow,
        QuitCloak,
        ShowSettings,
        HideApp,
        HideOtherApps,
        ShowAllApps,
        NewLocalChat,
        ToggleChatSidebar,
        TogglePopOutChat,
        MinimizeWindow,
        ZoomWindow,
        FocusMainWindow,
    ]
);

fn on_active_window(cx: &mut App, f: impl FnOnce(&mut Window)) {
    if let Some(active) = cx.active_window() {
        let _ = cx.update_window(active, |_, w, _| f(w));
    }
}

// The focused workspace handles these actions first. A secondary window can
// return them to that same command path once its own dispatch has finished.
fn forward_to_workspace(action: impl Action, reopen: TrayAction, cx: &mut App) {
    let source = cx.active_window();
    cx.defer(move |cx| {
        if let Some(from) = source
            && cx
                .update_window(from, |_, w, cx| w.has_active_dialog(cx))
                .unwrap_or(false)
        {
            return;
        }
        let Some((handle, _)) = pick_live_workspace_target(cx) else {
            dispatch_tray_action_on_app(reopen, cx);
            return;
        };
        if Some(handle) != source {
            cx.activate(true);
            let _ = cx.update_window(handle, |_, window, cx| {
                window.activate_window();
                window.dispatch_action(Box::new(action), cx);
            });
        }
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
        forward_to_workspace(ShowSettings, TrayAction::OpenSettings, cx)
    });
    cx.on_action(|_: &NewLocalChat, cx| {
        forward_to_workspace(NewLocalChat, TrayAction::OpenChat, cx)
    });
    cx.on_action(|_: &ToggleChatSidebar, cx| {
        forward_to_workspace(ToggleChatSidebar, TrayAction::OpenChat, cx)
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
