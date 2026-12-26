//! AppKit owns the status popover. Controls project the same snapshot and send
//! actions back to the workspace. Only the workspace changes application state.
use crate::{TrayAction, TrayEventCallback, TrayMenuState};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::Sel, sel,
};
use objc2_app_kit::*;
use objc2_foundation::{NSData, NSObject, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
use std::cell::{Cell, RefCell};

mod controls;
use controls::Layout;

const WIDTH: f64 = 320.;

pub(super) struct PanelData {
    popover: Retained<NSPopover>,
    snapshot: RefCell<Option<TrayMenuState>>,
    room: Cell<f64>,
    dispatch: TrayEventCallback,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CloakTrayPanel"]
    #[thread_kind = MainThreadOnly]
    #[ivars = PanelData]
    pub(super) struct CloakTrayPanel;

    impl CloakTrayPanel {
        #[unsafe(method(togglePanel:))]
        fn toggle(&self, button: &NSButton) {
            let panel = &self.ivars().popover;
            if panel.isShown() {
                self.close();
                return;
            }
            let room = button.window().and_then(|w| w.screen())
                .map_or(620., |s| s.visibleFrame().size.height - 42.);
            self.ivars().room.set(room);
            self.render();
            panel.showRelativeToRect_ofView_preferredEdge(button.bounds(), button, NSRectEdge::MinY);
            if let Some(window) = panel.contentViewController().and_then(|vc| vc.view().window()) {
                window.makeKeyWindow();
            }
        }

        #[unsafe(method(chooseAction:))]
        fn choose(&self, sender: &NSControl) {
            if let Some(action) = TrayAction::from_tag(sender.tag()) {
                self.send(action);
            }
        }

        #[unsafe(method(changeRequests:))]
        fn requests(&self, sender: &NSSwitch) {
            self.send(TrayAction::SetAppRequests(requested_state(sender)));
        }

        #[unsafe(method(changeMask:))]
        fn mask(&self, sender: &NSSwitch) {
            self.send(TrayAction::SetIncognito(requested_state(sender)));
        }

        #[unsafe(method(changeCloud:))]
        fn cloud(&self, sender: &NSSwitch) {
            self.send(TrayAction::SetCloudRouting(requested_state(sender)));
        }

        #[unsafe(method(changeTransport:))]
        fn transport(&self, sender: &NSPopUpButton) {
            let tor = sender.indexOfSelectedItem() == 0;
            if sender.tag() != sender.indexOfSelectedItem() {
                sender.selectItemAtIndex(sender.tag());
                self.send(TrayAction::SetCloudTor(tor));
            }
        }

        #[unsafe(method(pickProvider:))]
        fn pick(&self, sender: &NSPopUpButton) {
            if let Some(item) = sender.selectedItem() {
                let id = item.tag() as usize;
                sender.selectItemWithTag(sender.tag());
                self.send(TrayAction::SelectCloudRoute(id));
            }
        }

        #[unsafe(method(pickMethod:))]
        fn method(&self, sender: &NSButton) {
            sender.setState((sender.state() == 0).into());
            self.send(TrayAction::SelectCloudRoute(sender.tag() as usize));
        }

        #[unsafe(method(reviewLimit:))]
        fn limit(&self, sender: &NSButton) {
            self.send(TrayAction::ReviewDailyCap(u32::try_from(sender.tag()).ok()));
        }

        #[unsafe(method(copyAddress:))]
        fn copy_address(&self, sender: &NSButton) {
            let board = NSPasteboard::generalPasteboard();
            let address = NSString::from_str(&format!("http://127.0.0.1:{}", sender.tag()));
            board.clearContents();
            if board.setString_forType(&address, unsafe { NSPasteboardTypeString }) {
                sender.setImage(symbol("checkmark").as_deref());
                sender.setToolTip(Some(&NSString::from_str("Copied")));
            }
        }
    }
);

// A switch sends its intended value. Keep the last confirmed value visible
// until the workspace responds, including if a setting could not be saved.
fn requested_state(sender: &NSSwitch) -> bool {
    let requested = sender.state() != 0;
    sender.setState((!requested).into());
    requested
}

fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

impl CloakTrayPanel {
    pub(super) fn attach(button: &NSButton, dispatch: TrayEventCallback) -> Retained<Self> {
        let popover = NSPopover::new(button.mtm());
        popover.setBehavior(NSPopoverBehavior::Transient);
        let this = Self::alloc(button.mtm()).set_ivars(PanelData {
            popover,
            snapshot: RefCell::default(),
            room: Cell::new(620.),
            dispatch,
        });
        let target: Retained<Self> = unsafe { msg_send![super(this), init] };
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        target.bind(button, sel!(togglePanel:));
        target
    }

    fn bind(&self, button: &NSControl, selector: Sel) {
        // All selectors here take one sender of the matching AppKit class.
        // The tray retains the target. The controls hold non-owning references.
        unsafe {
            button.setTarget(Some(self));
            button.setAction(Some(selector));
        }
    }

    pub(super) fn close(&self) {
        self.ivars().popover.close();
    }

    fn send(&self, action: TrayAction) {
        use TrayAction::*;
        if !matches!(
            action,
            SetAppRequests(_)
                | SetCloudRouting(_)
                | SetIncognito(_)
                | SetCloudTor(_)
                | SelectCloudRoute(_)
                | StopCloudSession
        ) {
            self.close();
        }
        (self.ivars().dispatch)(action);
    }

    pub(super) fn update(&self, state: &TrayMenuState) -> bool {
        let data = self.ivars();
        if data.snapshot.borrow().as_ref() == Some(state) {
            return false;
        }
        data.snapshot.replace(Some(state.clone()));
        if state.locked {
            data.popover.setAnimates(false);
            self.close();
            data.popover.setContentViewController(None);
            data.popover.setAnimates(true);
        } else if data.popover.isShown() {
            self.render();
        }
        true
    }

    fn render(&self) {
        let data = self.ivars();
        let snapshot = data.snapshot.borrow();
        let Some(state) = snapshot.as_ref() else {
            return;
        };
        let layout = Layout::new(self, state);
        let controller = NSViewController::new(self.mtm());
        let view = layout.finish(data.room.get());
        controller.setView(&view);
        data.popover.setContentViewController(Some(&controller));
        data.popover.setContentSize(view.frame().size);
    }
}
