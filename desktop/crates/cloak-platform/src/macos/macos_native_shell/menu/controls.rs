//! Compact 320-point menu. Positions are in points from the top of the document.
use objc2::AnyThread;

use super::*;
use TrayAction::*;

pub(super) struct Layout<'a> {
    owner: &'a CloakTrayPanel,
    doc: Retained<NSView>,
    height: f64,
}

impl<'a> Layout<'a> {
    pub(super) fn new(owner: &'a CloakTrayPanel, state: &TrayMenuState) -> Self {
        let cloud_height = if state.panel.routes.is_empty() && !state.cloud_has_active_session {
            74.
        } else if state.panel.routes.iter().any(|r| r.method.is_some()) {
            171.
        } else {
            147.
        };
        let height = if state.locked {
            124.
        } else {
            132. + cloud_height + 291.
        };
        let doc = NSView::initWithFrame(
            NSView::alloc(owner.mtm()),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, height)),
        );
        let ui = Self { owner, doc, height };
        if state.locked {
            ui.row(12., "Open Cloak", "lock.shield", OpenCloak);
            ui.label([48., 41., 250., 18.], "Locked", 11., false);
            ui.divider(69.);
            ui.row(81., "Quit Cloak", "power", Quit);
        } else {
            ui.requests(state);
            ui.cloud(state, cloud_height);
            ui.navigation(state, 132. + cloud_height);
        }
        ui
    }

    fn rect(&self, [x, y, w, h]: [f64; 4]) -> NSRect {
        NSRect::new(NSPoint::new(x, self.height - y - h), NSSize::new(w, h))
    }

    fn add(&self, view: &NSView, frame: [f64; 4]) {
        view.setFrame(self.rect(frame));
        self.doc.addSubview(view);
    }

    fn divider(&self, y: f64) {
        let line = NSBox::new(self.owner.mtm());
        line.setBoxType(NSBoxType::Separator);
        self.add(&line, [14., y, 292., 1.]);
    }

    fn card(&self, y: f64, h: f64, active: bool) {
        let card = NSBox::new(self.owner.mtm());
        card.setBoxType(NSBoxType::Custom);
        card.setTitlePosition(NSTitlePosition::NoTitle);
        card.setCornerRadius(12.);
        card.setBorderWidth(0.75);
        let color = if active {
            NSColor::systemBlueColor()
        } else {
            NSColor::labelColor()
        };
        card.setBorderColor(&color.colorWithAlphaComponent(if active { 0.32 } else { 0.10 }));
        card.setFillColor(&color.colorWithAlphaComponent(if active { 0.11 } else { 0.045 }));
        self.add(&card, [12., y, 296., h]);
    }

    fn label(&self, frame: [f64; 4], text: &str, size: f64, bold: bool) -> Retained<NSTextField> {
        let label = NSTextField::labelWithString(&NSString::from_str(text), self.owner.mtm());
        let weight = if bold { 0.30 } else { 0.10 };
        label.setFont(Some(&NSFont::systemFontOfSize_weight(size, weight)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setMaximumNumberOfLines(1);
        if !bold {
            label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        }
        self.add(&label, frame);
        label
    }

    fn button(&self, frame: [f64; 4], title: &str, action: Sel, tag: isize) -> Retained<NSButton> {
        let button = NSButton::new(self.owner.mtm());
        button.setTitle(&NSString::from_str(title));
        button.setControlSize(NSControlSize::Small);
        button.setContentTintColor(Some(&NSColor::labelColor()));
        button.setTag(tag);
        button.setBezelStyle(NSBezelStyle::AccessoryBarAction);
        button.setFont(Some(&NSFont::systemFontOfSize_weight(10.5, 0.23)));
        button.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        self.owner.bind(&button, action);
        self.add(&button, frame);
        button
    }

    fn action(&self, frame: [f64; 4], title: &str, action: TrayAction) -> Retained<NSButton> {
        self.button(frame, title, sel!(chooseAction:), action.tag() as isize)
    }

    fn icon(&self, frame: [f64; 4], name: &str, title: &str, action: TrayAction) {
        let button = self.action(frame, "", action);
        button.setImage(symbol(name).as_deref());
        button.setImagePosition(NSCellImagePosition::ImageOnly);
        button.setShowsBorderOnlyWhileMouseInside(true);
        button.setAccessibilityLabel(Some(&NSString::from_str(title)));
        button.setToolTip(Some(&NSString::from_str(title)));
    }

    fn toggle(&self, y: f64, title: &str, action: Sel, on: bool, enabled: bool) {
        let switch = NSSwitch::new(self.owner.mtm());
        switch.setControlSize(NSControlSize::Small);
        switch.setAccessibilityLabel(Some(&NSString::from_str(title)));
        switch.setState(on.into());
        switch.setEnabled(enabled);
        self.owner.bind(&switch, action);
        self.add(&switch, [250., y, 48., 24.]);
    }

    fn requests(&self, state: &TrayMenuState) {
        self.card(12., 112., false);
        let (status, enabled) = state.door_status();
        let app = NSApplication::sharedApplication(self.owner.mtm());
        let open = self.action([19., 18., 32., 31.], "", OpenCloak);
        open.setImage(app.applicationIconImage().as_deref());
        open.setImagePosition(NSCellImagePosition::ImageOnly);
        open.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        open.setBordered(false);
        open.setToolTip(Some(&NSString::from_str("Open Cloak")));
        open.setAccessibilityLabel(Some(&NSString::from_str("Open Cloak")));
        self.label([56., 20., 96., 17.], "App requests", 12., true);
        self.label(
            [149., 22., 90., 14.],
            concat!("v", env!("CARGO_PKG_VERSION")),
            10.,
            false,
        );
        let dot = self.label([56., 35., 10., 14.], "●", 8., false);
        if state.door_running && enabled {
            dot.setTextColor(Some(&NSColor::systemGreenColor()));
        }
        self.label([68., 35., 170., 15.], status, 10., false);
        self.toggle(
            22.,
            "App requests",
            sel!(changeRequests:),
            enabled && !state.door_paused,
            enabled,
        );

        let masks = NSImageView::new(self.owner.mtm());
        masks.setImage(symbol("theatermasks").as_deref());
        masks.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        masks.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        self.add(&masks, [24., 57., 21., 19.]);
        let incognito = self.label([56., 59., 160., 18.], "Incognito", 12., true);
        incognito.setToolTip(Some(&NSString::from_str(
            "Mask personal details in app requests",
        )));
        self.toggle(
            55.,
            "Incognito",
            sel!(changeMask:),
            state.panel.incognito,
            enabled,
        );
        self.divider(84.);
        let address = self.button(
            [18., 91., 148., 24.],
            &format!(" localhost:{}", state.door_port),
            sel!(copyAddress:),
            state.door_port as isize,
        );
        address.setBezelStyle(NSBezelStyle::Toolbar);
        address.setAlignment(NSTextAlignment::Left);
        address.setImage(symbol("doc.on.doc").as_deref());
        address.setImagePosition(NSCellImagePosition::ImageLeading);
        address.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(10.5, 0.2)));
        address.setShowsBorderOnlyWhileMouseInside(true);
        address.setAccessibilityLabel(Some(&NSString::from_str("Copy local address")));
        address.setToolTip(Some(&NSString::from_str("Copy local address")));
        self.icon([173., 91., 25., 24.], "lock", "Lock Now", LockNow);
        self.icon(
            [205., 91., 25., 24.],
            "magnifyingglass",
            "Quick Bar",
            OpenQuickBar,
        );
        self.icon(
            [237., 91., 25., 24.],
            "circle.grid.cross",
            "Command Wheel",
            OpenCommandWheel,
        );
        self.icon(
            [269., 91., 26., 24.],
            "chevron.right",
            "Connected Apps",
            ConnectCodingAgents,
        );
    }

    fn cloud(&self, state: &TrayMenuState, height: f64) {
        let mutable = !state.cloud_routing_blocked && !state.offline_session;
        let enabled = state.cloud_routing_enabled && state.door_running && mutable;
        self.card(132., height, enabled);
        let (route, _) = state.route_names();
        let icon = NSImageView::new(self.owner.mtm());
        let image = state
            .panel
            .provider_logo
            .and_then(|(bytes, template)| {
                let logo = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))?;
                logo.setTemplate(template);
                Some(logo)
            })
            .or_else(|| symbol("cloud"));
        icon.setImage(image.as_deref());
        icon.setContentTintColor(Some(&NSColor::labelColor()));
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        self.add(&icon, [23., 142., 23., 23.]);
        let title = if state.panel.routes.iter().any(|r| r.selected) {
            route
        } else {
            "Cloud Inference Routing"
        };
        self.label([54., 140., 192., 17.], title, 12., true);
        let status = if state.offline_session {
            "Offline".into()
        } else if state.panel.routes.is_empty() {
            "Local only".into()
        } else if state.door_paused {
            "App requests paused".into()
        } else if !state.door_running {
            "App requests stopped".into()
        } else if state.cloud_routing_blocked {
            "Unavailable".into()
        } else if !enabled {
            "Off · Local".into()
        } else {
            format!("On · {}", state.transport_label())
        };
        let summary = self.label([54., 155., 192., 17.], &status, 10., true);
        let color = if !enabled {
            NSColor::secondaryLabelColor()
        } else if state.cloud_tor_enabled && !state.cloud_tor_available {
            NSColor::systemOrangeColor().colorWithSystemEffect(NSColorSystemEffect::DeepPressed)
        } else {
            NSColor::systemGreenColor().colorWithSystemEffect(NSColorSystemEffect::DeepPressed)
        };
        summary.setTextColor(Some(&color));
        self.toggle(
            142.,
            "Cloud Inference Routing",
            sel!(changeCloud:),
            state.cloud_routing_enabled,
            mutable,
        );
        let footer = 132. + height - 33.;
        if !state.panel.routes.is_empty() {
            self.divider(173.);
            self.providers(state, mutable);
        }
        if !state.panel.routes.is_empty() || state.cloud_has_active_session {
            self.spending(state, mutable, footer - 45.);
        }
        self.divider(footer);
        let count = state.panel.routed_apps;
        let apps = if enabled && count > 99 {
            format!("{count} apps")
        } else if enabled {
            format!(
                "{count} {} on cloud",
                if count == 1 { "app" } else { "apps" }
            )
        } else {
            "No cloud apps".into()
        };
        self.label([22., footer + 9., 101., 17.], &apps, 10., false);
        self.action(
            [124., footer + 6., 105., 21.],
            "Connect Agents…",
            ConnectCodingAgents,
        );
        let (settings, help) = if state.panel.routes.is_empty() {
            (OpenSettings, "Cloak settings")
        } else {
            (OpenProviderSettings, "Provider settings")
        };
        let button = self.action([233., footer + 6., 66., 21.], "Settings…", settings);
        button.setAccessibilityLabel(Some(&NSString::from_str(help)));
        button.setToolTip(Some(&NSString::from_str(help)));
    }

    fn providers(&self, state: &TrayMenuState, mutable: bool) {
        let select = NSPopUpButton::new(self.owner.mtm());
        select.setAccessibilityLabel(Some(&NSString::from_str("Cloud provider")));
        select.setControlSize(NSControlSize::Small);
        select.setFont(Some(&NSFont::systemFontOfSize_weight(11., 0.25)));
        select.setAutoenablesItems(false);
        if !state.panel.routes.iter().any(|r| r.selected) {
            select.setTag(-1);
            select.addItemWithTitle(&NSString::from_str("Choose provider"));
            if let Some(item) = select.lastItem() {
                item.setTag(-1);
                item.setEnabled(false);
            }
        }
        for route in &state.panel.routes {
            select.addItemWithTitle(&NSString::from_str(route.title));
            if let Some(item) = select.lastItem() {
                item.setTag(route.id as isize);
            }
            if route.selected {
                select.setTag(route.id as isize);
                select.selectItemWithTag(route.id as isize);
            }
        }
        select.setEnabled(!state.offline_session && !state.panel.routes.is_empty());
        self.owner.bind(&select, sel!(pickProvider:));
        self.add(&select, [19., 178., 169., 23.]);
        let transport = NSPopUpButton::new(self.owner.mtm());
        transport.setAccessibilityLabel(Some(&NSString::from_str("Cloud connection")));
        transport.setControlSize(NSControlSize::Small);
        transport.setFont(Some(&NSFont::systemFontOfSize_weight(10.5, 0.2)));
        transport.addItemWithTitle(&NSString::from_str("Tor"));
        transport.addItemWithTitle(&NSString::from_str("Direct HTTPS"));
        if let Some(item) = transport.lastItem() {
            item.setToolTip(Some(&NSString::from_str(
                "Shares your IP address with the provider",
            )));
        }
        transport.setTag((!state.cloud_tor_enabled).into());
        transport.selectItemAtIndex(transport.tag());
        transport.setEnabled(mutable && state.cloud_can_toggle_tor);
        self.owner.bind(&transport, sel!(changeTransport:));
        self.add(&transport, [191., 178., 110., 23.]);
        let mut x = 22.;
        for route in &state.panel.routes {
            let Some(method) = route.method else { continue };
            let w = 24. + 6. * method.len() as f64;
            let choice = self.button(
                [x, 203., w, 20.],
                method,
                sel!(pickMethod:),
                route.id as isize,
            );
            choice.setBezelStyle(NSBezelStyle::AccessoryBar);
            choice.setButtonType(NSButtonType::PushOnPushOff);
            choice.setState(route.selected.into());
            if route.selected {
                choice.setBezelColor(Some(&NSColor::systemBlueColor()));
            }
            choice.setEnabled(!state.offline_session);
            x += w + 5.;
        }
    }

    fn spending(&self, state: &TrayMenuState, mutable: bool, y: f64) {
        self.label([22., y + 4., 62., 15.], "Allowance", 10., true);
        let limits = self.action(
            [82., y, 216., 21.],
            &state.cloud_allowance_label,
            CloudAllowance,
        );
        limits.setBezelStyle(NSBezelStyle::Toolbar);
        limits.setAlignment(NSTextAlignment::Left);
        limits.setShowsBorderOnlyWhileMouseInside(true);
        limits.setToolTip(Some(&NSString::from_str("Spending limits")));
        if state.cloud_has_active_session {
            self.action([22., y + 21., 123., 20.], "Stop Session", StopCloudSession);
            return;
        }
        let mut x = 22.;
        for &amount in state.panel.daily_presets {
            let preset = self.button(
                [x, y + 21., 40., 19.],
                &format!("${amount}"),
                sel!(reviewLimit:),
                amount as isize,
            );
            preset.setToolTip(Some(&NSString::from_str("Review daily cap per app")));
            preset.setEnabled(mutable && state.panel.routed_apps > 0);
            x += 43.;
        }
        let custom = self.button([x, y + 21., 65., 19.], "Custom…", sel!(reviewLimit:), -1);
        custom.setEnabled(mutable && state.panel.routed_apps > 0);
    }

    fn row(&self, y: f64, title: &str, name: &str, action: TrayAction) -> Retained<NSButton> {
        let icon = NSImageView::new(self.owner.mtm());
        icon.setImage(symbol(name).as_deref());
        icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        icon.setAccessibilityElement(false);
        self.add(&icon, [20., y + 5., 17., 16.]);
        let row = self.action(
            [12., y, 296., 26.],
            &format!("\u{2003}\u{2003}{title}"),
            action,
        );
        row.setAccessibilityLabel(Some(&NSString::from_str(title)));
        row.setBezelStyle(NSBezelStyle::Toolbar);
        row.setControlSize(NSControlSize::Regular);
        row.setFont(Some(&NSFont::systemFontOfSize_weight(12.5, 0.17)));
        row.setAlignment(NSTextAlignment::Left);
        row.setShowsBorderOnlyWhileMouseInside(true);
        if matches!(action, OpenSettings | Quit) {
            row.setKeyEquivalent(&NSString::from_str(if action == Quit { "q" } else { "," }));
            row.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        }
        row
    }

    fn navigation(&self, state: &TrayMenuState, y: f64) {
        self.divider(y + 9.);
        self.row(y + 17., "Open Chat", "bubble.left", OpenChat);
        self.row(y + 44., "Local", "laptopcomputer", ShowLocal);
        self.row(y + 71., "Work", "briefcase", ShowWork);
        if let Some(balance) = &state.panel.cloud_balance {
            let total = self.label([140., y + 104., 159., 16.], balance, 10.5, true);
            total.setAlignment(NSTextAlignment::Right);
            total.setTextColor(Some(
                &NSColor::systemGreenColor()
                    .colorWithSystemEffect(NSColorSystemEffect::DeepPressed),
            ));
            total.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                "Public wallets {balance}"
            ))));
        }
        let cloud = self.row(y + 98., "Cloud", "cloud", ShowCloud);
        if state.panel.cloud_balance.is_some() {
            cloud.setToolTip(Some(&NSString::from_str("Public wallet balance")));
        }
        self.row(
            y + 125.,
            "Private Funds Wallet",
            "lock.shield",
            ShowPrivateFunds,
        );
        self.row(
            y + 152.,
            "External Apps",
            "cable.connector",
            ConnectCodingAgents,
        );
        self.divider(y + 186.);
        let update = state
            .available_version
            .as_deref()
            .filter(|v| state.update_allowed && !v.is_empty())
            .map_or_else(
                || "Check for Updates…".to_string(),
                |v| format!("Update to {v}…"),
            );
        self.row(y + 194., &update, "arrow.down.circle", CheckUpdates);
        self.label([279., y + 227., 25., 16.], "⌘,", 11., false);
        self.row(y + 221., "Settings…", "gearshape", OpenSettings);
        self.label([279., y + 254., 25., 16.], "⌘Q", 11., false);
        self.row(y + 248., "Quit Cloak", "power", Quit);
    }

    pub(super) fn finish(self, room: f64) -> Retained<NSView> {
        if room >= self.height {
            return self.doc;
        }
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(self.owner.mtm()),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, room)),
        );
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&self.doc));
        self.doc.scrollPoint(NSPoint::new(0., self.height - room));
        Retained::into_super(scroll)
    }
}
