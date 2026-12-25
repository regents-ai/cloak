//! Present the shared tray actions as native menus. The submenu is navigation only.
use super::*;
use crate::TrayMenuEntry;

const PROVIDERS: i32 = -1;

struct Row {
    entry: TrayMenuEntry,
    symbol: &'static str,
    subtitle: String,
    badge: &'static str,
    checked: bool,
}

impl Row {
    fn new(entry: TrayMenuEntry) -> Self {
        Self {
            entry,
            symbol: "",
            subtitle: String::new(),
            badge: "",
            checked: false,
        }
    }

    fn provider_menu(state: &TrayMenuState) -> Self {
        let mut row = Self::new(TrayMenuEntry {
            tag: PROVIDERS,
            label: "Provider & Limits".into(),
            enabled: true,
            is_separator: false,
            key_equivalent: "",
        });
        row.symbol = "slider.horizontal.3";
        let (route, _) = state.route_names();
        row.subtitle = if state.cloud_routing_enabled {
            format!("{route} · {}", state.transport_label())
        } else {
            route.to_owned()
        };
        row
    }
}

fn layout(state: &TrayMenuState) -> (Vec<Row>, Vec<Row>) {
    use TrayAction::*;
    let mut main = Vec::new();
    let mut options = Vec::new();
    let mut chat = None;
    let mut apps = None;
    for entry in build_native_tray_menu(state, true) {
        let mut row = Row::new(entry);
        let Some(action) = TrayAction::from_tag(row.entry.tag as isize) else {
            main.push(row);
            continue;
        };
        row.symbol = match action {
            OpenCloak => {
                row.badge = concat!("v", env!("CARGO_PKG_VERSION"));
                ""
            }
            OpenChat => "bubble.left",
            ToggleDoor => {
                row.entry.label = "App Requests".into();
                row.badge = state.door_status().0;
                if row.entry.enabled {
                    row.subtitle = format!("localhost:{}", state.door_port);
                }
                "point.3.connected.trianglepath.dotted"
            }
            ToggleCloudRouting => {
                row.entry.label = "Cloud Inference Routing".into();
                row.badge = if state.door_paused && !state.locked && !state.offline_session {
                    "Paused"
                } else if state.locked || state.offline_session {
                    ""
                } else if state.cloud_routing_enabled {
                    "On"
                } else {
                    "Off"
                };
                "cloud"
            }
            PickNear | PickVenice | PickTempo | PickZkapi => {
                if let Some(title) = row.entry.label.strip_prefix("✓ ") {
                    row.checked = true;
                    row.entry.label = title.to_owned();
                }
                ""
            }
            CycleCloudProvider => {
                row.entry.label = format!("Switch to {}", state.route_names().1);
                "arrow.triangle.2.circlepath"
            }
            ToggleCloudTor => {
                if !state.cloud_routing_enabled {
                    row.subtitle = state.transport_label().into();
                }
                "network"
            }
            CloudAllowance => {
                row.entry.label = "Spending Limits…".into();
                if !state.locked && !state.cloud_has_active_session {
                    row.subtitle = state.cloud_allowance_label.clone();
                }
                "creditcard"
            }
            StopCloudSession => {
                row.entry.label = "Stop Session".into();
                row.subtitle = state.cloud_allowance_label.clone();
                "stop.circle"
            }
            ConnectCodingAgents => {
                row.entry.label = "Connected Apps".into();
                "cable.connector"
            }
            OpenQuickBar => "magnifyingglass",
            OpenCommandWheel => {
                row.entry.label = "Command Wheel".into();
                row.badge = "⌥⇧Space";
                "circle.grid.cross"
            }
            ShowLocal => "laptopcomputer",
            ShowWork => "briefcase",
            ShowCloud => "cloud",
            ShowPrivateFunds => "lock.shield",
            CheckUpdates => "arrow.down.circle",
            OpenSettings => "gearshape",
            LockNow => "lock",
            Quit => "power",
        };
        match action {
            PickNear | PickVenice | PickTempo | PickZkapi | CycleCloudProvider | ToggleCloudTor => {
                if options.is_empty() {
                    main.push(Row::provider_menu(state));
                } else if action == ToggleCloudTor {
                    options.push(Row::new(TrayMenuEntry::SEPARATOR));
                }
                options.push(row);
            }
            CloudAllowance if !options.is_empty() => {
                options.push(row);
            }
            OpenChat => chat = Some(row),
            OpenQuickBar => {
                main.extend(chat.take());
                main.push(row);
            }
            ConnectCodingAgents => apps = Some(row),
            ShowPrivateFunds => {
                main.push(row);
                main.extend(apps.take());
            }
            _ => main.push(row),
        }
    }
    (main, options)
}

objc_method!(fn responds_to(method: *mut c_void) -> i8);
objc_method!(fn msg_ptr_arg(arg: *const c_void) -> *mut c_void);

unsafe fn decorate(item: *mut c_void, row: &Row) {
    unsafe {
        set_cf_str(item, c"setTitle:", &row.entry.label);
        send_void_bool(item, c"setEnabled:", row.entry.enabled);
        msg_void_isize(item, sel(c"setState:"), isize::from(row.checked));
        set_cf_str(item, c"setSubtitle:", &row.subtitle);
        if row.badge.is_empty() {
            send_void_ptr(item, c"setBadge:", ptr::null());
        } else if let Some(label) = CfStr::new(row.badge) {
            let alloc = send_ptr(cls(c"NSMenuItemBadge"), c"alloc");
            let badge = msg_ptr_arg(alloc, sel(c"initWithString:"), label.as_ptr());
            send_void_ptr(item, c"setBadge:", badge);
            objc_release(badge);
        }
    }
}

unsafe fn icon(item: *mut c_void, row: &Row) {
    unsafe {
        let img = if row.entry.tag == TrayAction::OpenCloak.tag() {
            let copy = send_ptr(send_ptr(NSApp, c"applicationIconImage"), c"copy");
            set_size(copy, sel(c"setSize:"), NSSize(18.0, 18.0));
            send_ptr(copy, c"autorelease")
        } else {
            if row.symbol.is_empty() {
                return;
            }
            let Some(symbol) = CfStr::new(row.symbol) else {
                return;
            };
            msg_ptr_2(
                cls(c"NSImage"),
                sel(c"imageWithSystemSymbolName:accessibilityDescription:"),
                symbol.as_ptr(),
                ptr::null(),
            )
        };
        send_void_ptr(item, c"setImage:", img);
        let visibility = sel(c"setPreferredImageVisibility:");
        if responds_to(item, sel(c"respondsToSelector:"), visibility) != 0 {
            msg_void_isize(item, visibility, 1);
        }
    }
}

// Retain the native items, selection and keyboard focus while the same actions are available.
unsafe fn sync(menu: *mut c_void, target: *mut c_void, rows: &[Row]) {
    unsafe {
        let existing = send_isize(menu, c"numberOfItems") as usize == rows.len()
            && rows.iter().enumerate().all(|(i, row)| {
                let item = msg_ptr_isize(menu, sel(c"itemAtIndex:"), i as isize);
                send_isize(item, c"tag") == row.entry.tag as isize
            });
        if !existing {
            send_void(menu, c"removeAllItems");
        }
        for (index, row) in rows.iter().enumerate() {
            if row.entry.is_separator {
                if !existing {
                    let separator = send_ptr(cls(c"NSMenuItem"), c"separatorItem");
                    send_void_ptr(menu, c"addItem:", separator);
                }
                continue;
            }
            let item = if existing {
                msg_ptr_isize(menu, sel(c"itemAtIndex:"), index as isize)
            } else {
                let (Some(title), Some(key)) = (
                    CfStr::new(&row.entry.label),
                    CfStr::new(row.entry.key_equivalent),
                ) else {
                    continue;
                };
                let action = if row.entry.tag == PROVIDERS {
                    ptr::null_mut()
                } else {
                    sel(c"cloakTrayAction:")
                };
                let item = msg_ptr_3(
                    menu,
                    sel(c"addItemWithTitle:action:keyEquivalent:"),
                    title.as_ptr(),
                    action,
                    key.as_ptr(),
                );
                msg_void_isize(item, sel(c"setTag:"), row.entry.tag as isize);
                if row.entry.tag == PROVIDERS {
                    let sub = alloc_init(cls(c"NSMenu"));
                    send_void_ptr(sub, c"setTitle:", title.as_ptr());
                    send_void_bool(sub, c"setAutoenablesItems:", false);
                    send_void_ptr(item, c"setSubmenu:", sub);
                    objc_release(sub);
                } else {
                    send_void_ptr(item, c"setTarget:", target);
                }
                icon(item, row);
                item
            };
            decorate(item, row);
        }
    }
}

pub(super) unsafe fn refresh(menu: *mut c_void, target: *mut c_void, state: &TrayMenuState) {
    let (main, options) = layout(state);
    unsafe {
        sync(menu, target, &main);
        if !options.is_empty() {
            let parent = msg_ptr_isize(menu, sel(c"itemWithTag:"), PROVIDERS as isize);
            sync(send_ptr(parent, c"submenu"), target, &options);
        }
    }
}
