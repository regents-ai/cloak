//! Native application menus and standard shortcuts. Workspace actions run in the focused window.
use crate::request_quit;
use cloak_desktop_service::DesktopService;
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
        if let Some((handle, _)) = crate::workspace::pick_live_workspace_target(cx) {
            cx.activate(true);
            let _ = cx.update_window(handle, |_, w, _| w.activate_window());
        }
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
