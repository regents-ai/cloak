import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

// MARK: - Remote Hosts & Multi-Device Pane

struct RemoteHostsPane: View {
    @Bindable var settings: AppSettings
    @State private var addingHost = false
    @State private var confirmExternalURL: URL?; @State private var showingPhonePairing = false
    private static let installGuideURL = URL(string: "https://cloak.regents.sh/download")!

    var body: some View {
        Form {
            Section {
                if settings.remoteHosts.isEmpty {
                    RexEmptyStateCard(
                        symbol: "globe", title: "No Remote Hosts",
                        message: "Add a Cloak, Ollama, or OpenAI-compatible HTTP, HTTPS, or SSH-tunneled host to share models across machines.",
                        actionTitle: "Add Remote Host…"
                    ) { addingHost = true }
                } else {
                    ForEach(settings.remoteHosts) { RemoteHostRow(settings: settings, host: $0) }
                    HStack { Spacer(); Button("Add Remote Host…") { addingHost = true }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()) }
                }
            }
            Section("Install Cloak on Other Devices") {
                HStack(spacing: 0) {
                    VStack(spacing: 10) {
                        Image(nsImage: CloakAppIconRenderer.previewImage(for: settings.appIconStyle)).resizable().interpolation(.high)
                            .frame(width: 44, height: 44).clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        Text("Use on iOS & Android").font(.callout.weight(.semibold))
                        Button("Pair / Install…") { showingPhonePairing = true }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                    }.frame(maxWidth: .infinity).padding(.vertical, 14)
                    Divider().frame(height: 86)
                    VStack(spacing: 10) {
                        HStack(spacing: 14) { Image(systemName: "apple.logo"); Image(systemName: "terminal"); Image(systemName: "square.grid.2x2") }
                            .font(.system(size: 20, weight: .medium)).foregroundStyle(.secondary).frame(height: 44)
                        Text("Set up another machine").font(.callout.weight(.semibold))
                        Button("Installation Guide") { confirmExternalURL = Self.installGuideURL }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                    }.frame(maxWidth: .infinity).padding(.vertical, 14)
                }
            }
        }
        .sheet(isPresented: $addingHost) { AddRemoteHostSheet(existingHosts: settings.remoteHosts) { host in var list = settings.remoteHosts; list.append(host); settings.remoteHosts = list } }
        .sheet(isPresented: $showingPhonePairing) { if let chat = AppDelegate.current?.conversations { PhoneHandoffView(chat: chat).frame(minWidth: 480, minHeight: 440) } }
        .sheet(item: Binding(get: { confirmExternalURL.map { URLItem(url: $0) } }, set: { confirmExternalURL = $0?.url })) { item in
            ExternalBrowserConfirmSheet(url: item.url, onConfirm: { NSWorkspace.shared.open(item.url) }, onClose: { confirmExternalURL = nil })
        }
    }
}

private struct RemoteHostRow: View {
    let settings: AppSettings
    let host: RemoteHost
    @State private var probing = false
    @State private var note: (text: String, color: Color)?

    var body: some View {
        let selected = settings.externalLocalSelection
        let isSelected = selected != nil && selected?.baseURL == host.normalizedURL && selected?.modelID == host.lastModelID
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                RexSquircleIcon(host.kind == .ssh ? "terminal.fill" : "server.rack", host.kind == .ssh ? .green : .purple, size: 26)
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 6) {
                        Text(host.name).font(.callout.weight(.semibold)).lineLimit(1).help(host.name)
                        StatusPill(host.kind.title, .off)
                        if isSelected { StatusPill("Selected", .off) }
                    }
                    Text(host.address).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(host.address)
                }
                Spacer(minLength: 8)
                if probing { ProgressView().controlSize(.small).accessibilityLabel("Checking \(host.name)") }
                if host.kind == .ssh {
                    Button("Copy SSH Command") { copyCommand() }.controlSize(.small).fixedSize()
                } else {
                    Button("Test") {
                        note = nil
                        saveModels(count: nil, firstID: nil)
                        probing = true
                    }.controlSize(.small).disabled(probing)
                }
                if !isSelected, host.kind != .ssh, let url = host.normalizedURL, LocalServerDiscovery.isLoopback(url),
                   let model = host.lastModelID, !model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button("Use") {
                        let kind: DiscoveredLocalModel.ServerKind = switch url.port { case 1234: .lmStudio; case 8000: .splash; case 11234: .mlxServe; case 8080: .tensorFold; default: .ollama }
                        settings.selectExternalLocal(DiscoveredLocalModel(server: kind, baseURL: url, modelID: model))
                    }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                }
                Button(role: .destructive) { settings.remoteHosts = settings.remoteHosts.filter { $0.id != host.id } } label: { Image(systemName: "trash").font(.caption) }.buttonStyle(.borderless).help("Remove host")
            }
            if let note { Text(note.text).font(.caption).foregroundStyle(note.color).textSelection(.enabled) }
            else if let count = host.lastModelCount { Text("\(count) \(count == 1 ? "model" : "models") detected\(host.lastModelID.map { " · \($0)" } ?? "")").font(.caption).foregroundStyle(.secondary) }
        }.padding(.vertical, 2)
        .task(id: probing) { if probing { await probe() } }
        .onDisappear { probing = false }
    }

    private func copyCommand() {
        let cmd = "ssh -N -L 11434:127.0.0.1:11434 \(host.address.replacingOccurrences(of: "ssh://", with: ""))"
        Clipboard.copy(cmd)
        note = ("Command copied. After starting the tunnel, add http://127.0.0.1:11434 for Local Chat.", .secondary)
    }

    private func saveModels(count: Int?, firstID: String?) {
        var hosts = settings.remoteHosts
        if let i = hosts.firstIndex(where: { $0.id == host.id }) {
            hosts[i].lastModelCount = count
            hosts[i].lastModelID = firstID
            hosts[i].lastCheckedAt = count == nil ? nil : .now
            settings.remoteHosts = hosts
        }
    }

    private func probe() async {
        defer { if !Task.isCancelled { probing = false } }
        guard let url = host.normalizedURL else { note = ("Enter a valid HTTP or HTTPS URL.", .orange); return }
        guard LocalServerDiscovery.isLoopback(url) || settings.securityProfile == .privateCloud else {
            note = ("Non-loopback hosts require All modes in Settings → General (or tunnel via 127.0.0.1).", .orange); return
        }
        var req = URLRequest(url: url.appending(path: "v1/models")); req.timeoutInterval = 4
        let session = URLSession(configuration: .ephemeral); defer { session.invalidateAndCancel() }
        do {
            let (data, resp) = try await session.data(for: req)
            try Task.checkCancellation()
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            guard code == 200, let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let arr = json["data"] as? [[String: Any]] else {
                note = ("Host responded with HTTP \(code) (expected OpenAI /v1/models).", .orange); return
            }
            let models = arr.compactMap { $0["id"] as? String }.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            saveModels(count: models.count, firstID: models.first)
        } catch {
            if !Task.isCancelled { note = ("Could not reach host: \(error.localizedDescription)", .orange) }
        }
    }
}

private struct URLItem: Identifiable { let id = UUID(); let url: URL }

private struct AddRemoteHostSheet: View {
    private static let nameLimit = 120
    private static let addressLimit = 512

    let existingHosts: [RemoteHost]
    let onAdd: (RemoteHost) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""; @State private var kind: RemoteHost.Kind = .https; @State private var address = ""

    private func clampedBinding(_ source: Binding<String>, limit: Int) -> Binding<String> {
        Binding(get: { source.wrappedValue }, set: { source.wrappedValue = $0.count > limit ? String($0.prefix(limit)) : $0 })
    }

    private static func normalizedKey(for url: URL) -> String {
        url.absoluteString.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    private var cleanAddr: String { address.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var cleanName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var validationError: String? {
        guard !cleanAddr.isEmpty else { return nil }
        if cleanAddr.contains(where: \.isWhitespace) { return "Address cannot contain spaces." }
        let candidate = RemoteHost(name: cleanName, address: cleanAddr, kind: kind)
        guard let url = candidate.normalizedURL,
              let comps = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let host = comps.host?.trimmingCharacters(in: .whitespacesAndNewlines), !host.isEmpty else {
            return kind == .ssh ? "Enter a valid SSH target (e.g. user@mac-studio.local)." : "Enter a valid \(kind.title) URL or host:port."
        }
        let expectedScheme = kind == .ssh ? "ssh" : kind.rawValue
        if comps.scheme?.lowercased() != expectedScheme {
            return "Address scheme must match \(kind.title) (or omit the scheme)."
        }
        let key = Self.normalizedKey(for: url)
        if existingHosts.contains(where: { $0.normalizedURL.map(Self.normalizedKey(for:)) == key }) {
            return "This host address is already added."
        }
        return nil
    }

    var body: some View {
        ActionSheetChrome(title: "Add Remote Host", subtitle: "Connect to a Mac Studio, Linux GPU box, or SSH-tunneled server.", width: 440, minWidth: 320, minHeight: 220, height: 260, maxHeight: 380) {
            Form {
                TextField("Label", text: clampedBinding($name, limit: Self.nameLimit), prompt: Text("Mac Studio"))
                ViewThatFits(in: .horizontal) {
                    LabeledContent("Protocol") {
                        Picker("Protocol", selection: $kind) { ForEach(RemoteHost.Kind.allCases) { Text($0.title).tag($0) } }
                            .pickerStyle(.segmented).labelsHidden().fixedSize()
                    }
                    Picker("Protocol", selection: $kind) { ForEach(RemoteHost.Kind.allCases) { Text($0.title).tag($0) } }
                        .pickerStyle(.menu)
                }
                LabeledContent("Address") {
                    TextField("Address", text: clampedBinding($address, limit: Self.addressLimit), prompt: Text(kind == .ssh ? "user@mac-studio.local" : (kind == .http ? "http://127.0.0.1:11434" : "https://studio.tailnet.ts.net:11434")))
                        .labelsHidden().font(.callout.monospaced())
                }
                if let err = validationError {
                    Text(err).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden)
        } footer: {
            Spacer(); Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize()
            Button("Add Host") {
                guard !cleanAddr.isEmpty, validationError == nil else { return }
                let finalName = String((cleanName.isEmpty ? cleanAddr : cleanName).prefix(Self.nameLimit))
                onAdd(RemoteHost(name: finalName, address: cleanAddr, kind: kind)); dismiss()
            }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).disabled(cleanAddr.isEmpty || validationError != nil).fixedSize()
        }
        .modalEditingGuard(!cleanName.isEmpty || !cleanAddr.isEmpty || kind != .https)
    }
}

// MARK: - Interface Pane

struct InterfacePane: View {
    @Bindable var settings: AppSettings
    @State private var customizingSidebar = false

    var body: some View {
        Form {
            Section("Appearance") {
                HStack(alignment: .top, spacing: 18) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Color scheme").font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 10) {
                            ForEach(ColorSchemePreference.allCases) { mode in
                                VStack(spacing: 5) {
                                    colorSchemeThumb(mode, selected: settings.colorSchemePreference == mode) { settings.colorSchemePreference = mode }
                                    Text(mode.title).font(.caption.weight(settings.colorSchemePreference == mode ? .semibold : .regular)).foregroundStyle(settings.colorSchemePreference == mode ? .primary : .secondary)
                                }
                            }
                        }
                    }
                    Divider().frame(height: 68).padding(.top, 18)
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Interface style").font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 10) {
                            ForEach(InterfaceStyle.allCases) { style in
                                VStack(spacing: 5) {
                                    interfaceStyleThumb(style, selected: settings.interfaceStyle == style) { settings.interfaceStyle = style }
                                    Text(style.title).font(.caption.weight(settings.interfaceStyle == style ? .semibold : .regular)).foregroundStyle(settings.interfaceStyle == style ? .primary : .secondary)
                                }
                            }
                        }
                    }
                }.padding(.vertical, 4)
                Row("Tint with theme", note: "Applies your active Light or Dark theme accent to controls and subtle surfaces.") { Switch("Tint with theme", isOn: $settings.tintWithTheme) }
            }
            Section("Navigation") {
                LabeledContent("Sidebar behavior") {
                    Picker("Sidebar behavior", selection: $settings.sidebarBehavior) { ForEach(SidebarBehavior.allCases) { Text($0.title).tag($0) } }.labelsHidden().pickerStyle(.menu).fixedSize()
                }
                Button { customizingSidebar = true } label: {
                    HStack {
                        Text("Customize sidebar").foregroundStyle(.primary); Spacer()
                        Text("\(CloakSphere.allCases.filter { settings.isSphereVisible($0) }.count) of \(CloakSphere.allCases.count) visible").font(.caption).foregroundStyle(.secondary)
                        Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
            Section("Panes") {
                LabeledContent("Pane style") {
                    HStack(spacing: 4) {
                        ForEach(PaneDensity.allCases) { density in
                            let on = settings.paneDensity == density
                            Button { settings.paneDensity = density } label: {
                                Label(density.title, systemImage: density.symbol).font(.callout.weight(on ? .semibold : .regular))
                                    .padding(.horizontal, 10).padding(.vertical, 5).background(on ? Color.primary.opacity(0.14) : Color.clear, in: Capsule())
                            }.buttonStyle(.plain)
                        }
                    }.padding(3).background(Color.primary.opacity(0.06), in: Capsule())
                }
            }
        }.sheet(isPresented: $customizingSidebar) { CustomizeSidebarSheet(settings: settings) }
    }

    private func colorSchemeThumb(_ mode: ColorSchemePreference, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            ZStack { LinearGradient(colors: [Color.accentColor.opacity(0.45), Color.blue.opacity(0.25)], startPoint: .topLeading, endPoint: .bottomTrailing); miniWindow(mode).frame(width: 46, height: 34) }
                .frame(width: 68, height: 50).clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(selected ? Color.accentColor : Color.primary.opacity(0.12), lineWidth: selected ? 2.5 : 0.75))
        }.buttonStyle(.plain)
    }

    @ViewBuilder private func miniWindow(_ mode: ColorSchemePreference) -> some View {
        let shape = RoundedRectangle(cornerRadius: 6, style: .continuous)
        ZStack(alignment: .topLeading) {
            switch mode {
            case .light: shape.fill(Color.white); case .dark: shape.fill(Color(white: 0.12))
            case .auto: HStack(spacing: 0) { Rectangle().fill(Color.white); Rectangle().fill(Color(white: 0.12)) }.clipShape(shape)
            }
            HStack(spacing: 2) { Circle().fill(.red).frame(width: 3.5); Circle().fill(.yellow).frame(width: 3.5); Circle().fill(.green).frame(width: 3.5) }.padding(4)
        }.overlay(shape.strokeBorder(Color.primary.opacity(0.2), lineWidth: 0.5))
    }

    private func interfaceStyleThumb(_ style: InterfaceStyle, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            ZStack {
                LinearGradient(colors: [Color.accentColor.opacity(0.45), Color.blue.opacity(0.25)], startPoint: .topLeading, endPoint: .bottomTrailing)
                Circle().fill(style == .classic ? Color(white: 0.08) : Color(white: 0.15).opacity(0.55))
                    .overlay(Circle().strokeBorder(style == .glass ? Color.white.opacity(0.45) : Color.white.opacity(0.1), lineWidth: style == .glass ? 1.2 : 0.5)).frame(width: 34, height: 34)
            }
            .frame(width: 68, height: 50).clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(selected ? Color.accentColor : Color.primary.opacity(0.12), lineWidth: selected ? 2.5 : 0.75))
        }.buttonStyle(.plain)
    }
}

private struct CustomizeSidebarSheet: View {
    @Bindable var settings: AppSettings; @Environment(\.dismiss) private var dismiss
    var body: some View {
        ActionSheetChrome(title: "Customize Sidebar", subtitle: "Hide workspaces you don't use to keep Cloak's left rail uncluttered.", width: 420, minWidth: 300, minHeight: 280, height: 340, maxHeight: 520) {
            Form {
                ForEach(CloakSphere.allCases) { sphere in
                    Toggle(isOn: Binding(get: { settings.isSphereVisible(sphere) }, set: { settings.setSphereVisible(sphere, visible: $0) })) {
                        VStack(alignment: .leading, spacing: 1) {
                            Label(sphere.fullTitle, systemImage: sphere.symbol).fixedSize(horizontal: false, vertical: true)
                            if sphere == .chat {
                                Text("Always shown").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }.toggleStyle(.switch).disabled(sphere == .chat)
                }
            }.formStyle(.grouped).scrollContentBackground(.hidden)
        } footer: {
            Button("Show All") { settings.hiddenSpheres = [] }.controlSize(.small).fixedSize().disabled(settings.hiddenSpheres.isEmpty); Spacer()
            Button("Done") { dismiss() }.buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
        }
        .onExitCommand { dismiss() }
    }
}

// MARK: - Themes Pane

struct ThemesPane: View {
    @Bindable var settings: AppSettings; @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        Form {
            themeSection(title: "Light Mode", active: colorScheme == .light, options: CloakSurfaceTheme.lightOptions, isDark: false, selection: $settings.lightTheme)
            themeSection(title: "Dark Mode", active: colorScheme == .dark, options: CloakSurfaceTheme.darkOptions, isDark: true, selection: $settings.darkTheme)
        }
    }

    @ViewBuilder private func themeSection(title: String, active: Bool, options: [CloakSurfaceTheme], isDark: Bool, selection: Binding<CloakSurfaceTheme>) -> some View {
        Section {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 12) {
                    ForEach(options) { theme in
                        let selected = selection.wrappedValue == theme, bg = theme.canvasColor(for: isDark ? .dark : .light)
                        Button { selection.wrappedValue = theme } label: {
                            VStack(spacing: 6) {
                                VStack(spacing: 7) {
                                    HStack(spacing: 6) {
                                        Text("Aa").font(.system(size: 16, weight: .semibold)).foregroundStyle(isDark ? .white : .black)
                                        Text("~/").font(.system(size: 11, weight: .semibold, design: .monospaced)).foregroundStyle(isDark ? .black : .white)
                                            .padding(.horizontal, 5).padding(.vertical, 2).background((isDark ? Color.white : Color.black).opacity(0.85), in: RoundedRectangle(cornerRadius: 4))
                                        RoundedRectangle(cornerRadius: 3).fill(theme.accentColor).frame(width: 10, height: 18)
                                    }
                                    HStack(spacing: -2) { ForEach(Array(theme.dotPalette.enumerated()), id: \.offset) { _, dot in Circle().fill(dot).frame(width: 11, height: 11) } }
                                }.frame(width: 108, height: 64).background(bg, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(selected ? Color.accentColor : Color.primary.opacity(0.14), lineWidth: selected ? 2.5 : 0.75))
                                Text(theme.title).font(.caption.weight(selected ? .semibold : .regular)).foregroundStyle(selected ? .primary : .secondary)
                            }
                        }.buttonStyle(.plain)
                    }
                }.padding(.vertical, 4)
            }
            Row("Tint controls with active theme", note: "Matches buttons and highlights to your selected \(title.lowercased()) palette.") { Switch("Tint controls", isOn: $settings.tintWithTheme) }
        } header: { HStack(spacing: 6) { Text(title); if active { Text("— Active").foregroundStyle(.secondary) } } }
    }
}

// MARK: - Shortcuts Pane

struct ShortcutsPane: View {
    @Bindable var settings: AppSettings; let prompt: QuickPrompt
    var body: some View {
        Form {
            Section("Global Shortcuts") {
                Row("Quick Bar", note: "Summon Cloak over any app for instant offline answers, voice dictation, and opt-in clipboard actions.") {
                    VStack(alignment: .trailing, spacing: 6) {
                        HStack(spacing: 6) {
                            ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                            Button("Open") { prompt.toggle() }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                        }
                        if settings.shortcut == nil { HStack(spacing: 6) { Button("Use ⌥Space") { prompt.choose(.optionSpace) }.controlSize(.mini); Button("Use ⌘⇧K") { prompt.choose(.commandShiftK) }.controlSize(.mini) } }
                    }
                }
                Row("Radial Command Wheel", note: "Hold or tap anywhere on macOS to flick between privacy postures, clipboard scrub, and quick actions.") {
                    HStack(spacing: 8) { keycap("⌥⇧Space"); Button("Open") { AppDelegate.current?.presentCommandWheel() }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()) }
                }
            }
            Section("App & Chat Shortcuts") {
                shortcutRow("New Private Chat", keys: "⌘N"); shortcutRow("Switch Chat Mode (Local / NEAR / Cloud / Anon)", keys: "⌘1–4")
                shortcutRow("Switch Workspaces (Chat → Work)", keys: "⌘⌥1–6"); shortcutRow("Toggle Chat Sidebar", keys: "⌘⌥S")
                shortcutRow("Pop Out / Dock Conversation", keys: "⌘⇧P"); shortcutRow("Voice Dictation", keys: "⌘⇧D")
                shortcutRow("Back / Forward", keys: "⌘[ / ⌘]"); shortcutRow("Open Settings", keys: "⌘,")
            }
            Section("macOS Integration") {
                Row("Services & Apple Shortcuts", note: "Right-click selected text in any Mac app → Services for Ask Cloak Privately, Scrub Secrets with Cloak, or Rewrite Privately.") {
                    Button("Keyboard Shortcuts…") { if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") { NSWorkspace.shared.open(url) } }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                }
            }
        }
    }
    private func shortcutRow(_ title: String, keys: String) -> some View { LabeledContent(title) { keycap(keys) } }
    private func keycap(_ text: String) -> some View {
        Text(text).font(.caption.monospaced().weight(.medium)).foregroundStyle(.secondary).padding(.horizontal, 8).padding(.vertical, 3)
            .background(Color.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
    }
}

// MARK: - Notifications Pane

struct NotificationsPane: View {
    @Bindable var settings: AppSettings; @State private var testResult: String?
    var body: some View {
        Form {
            if Notifier.shared.permission == .refused {
                Section {
                    InlineNoticeBanner(text: "macOS notifications are turned off for Cloak.", tone: .attention) {
                        Button("Open System Settings") { Notifier.shared.openSystemSettings() }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                    }
                }
            }
            Section("General") {
                Row("Allow Notifications", note: "Master switch for all Cloak macOS banners.") {
                    Switch("Allow Notifications", isOn: Binding(get: { settings.notifyWhenReady }, set: { on in
                        settings.notifyWhenReady = on; if on, Notifier.shared.permission == .undecided { Task { await Notifier.shared.ask() } }
                    }))
                }
                Row("Play notification sound", note: "Use the system alert chime when Cloak delivers a banner.") { Switch("Play notification sound", isOn: $settings.notifySound).disabled(!settings.notifyWhenReady) }
            }
            Section("Categories") {
                Row("Security & Firewall Alerts", note: "Clipboard secret scrubs, firewall tripwires, and deposit expiry reminders.") { Switch("Security & Firewall Alerts", isOn: $settings.notifySecurityAlerts).disabled(!settings.notifyWhenReady) }
                Row("Model Downloads", note: "Notify when a local LLM or offline voice finishes downloading.") { Switch("Model Downloads", isOn: $settings.notifyModelDownloads).disabled(!settings.notifyWhenReady) }
                Row("Background Chat Replies", note: "Notify when an answer arrives while Cloak is in the background.") { Switch("Background Chat Replies", isOn: $settings.notifyChatReplies).disabled(!settings.notifyWhenReady) }
                Row("Work & Taskmarket Updates", note: "Idle compute pauses, job approvals, and Taskmarket status changes.") { Switch("Work & Taskmarket Updates", isOn: $settings.notifyWorkUpdates).disabled(!settings.notifyWhenReady) }
            }
            Section {
                HStack {
                    if let testResult { Text(testResult).font(.caption).foregroundStyle(.secondary) }; Spacer()
                    Button("Send Test Notification") {
                        Task {
                            if Notifier.shared.permission == .undecided { await Notifier.shared.ask() }
                            let err = await Notifier.shared.deliver(id: "sh.regents.cloak.test", title: "Cloak Notifications Active", body: "Alerts are configured on \(settings.effectiveDeviceLabel).", category: .general, bypassCategoryFilter: true)
                            testResult = err ?? "Test notification delivered."
                        }
                    }.controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                }
            }
        }
        .task { await Notifier.shared.refresh() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await Notifier.shared.refresh() } }
    }
}

// MARK: - Developer Pane

struct DeveloperPane: View {
    @Bindable var settings: AppSettings; let supervisor: Supervisor; let door: Door; let openFeedback: () -> Void
    @State private var log: Result<[String], any Error>?; @State private var readingLog = false; @State private var logUpdatedAt: Date?

    var body: some View {
        let commands = supervisor.commands.map(AdvancedPane.line).joined(separator: "\n")
        ScrollViewReader { proxy in
            Form {
                Section("Connected Apps Server") { PortRow(settings: settings, door: door).id("door-port").arrivalPulse(.advancedPort, cornerRadius: 8) }
                Section("Spawned Commands") {
                    if commands.isEmpty { RexEmptyStateCard(symbol: "terminal", title: "No Active Subprocesses", message: "When Tor or a local inference worker starts, its exact launch command appears here.") }
                    else {
                        ScrollView(.horizontal) { Text(commands).font(.system(.caption, design: .monospaced)).textSelection(.enabled).fixedSize().padding(.vertical, 2) }
                        HStack { Spacer(); CopyButton("Copy Commands", side: 28, text: commands) }
                    }
                }
                Section("Session Log") {
                    let lines = switch log { case .success(let l)?: l.isEmpty ? "Nothing logged yet." : l.joined(separator: "\n"); case .failure?: "Cloak couldn't read its log."; case nil: "" }
                    ScrollView { Text(lines).font(.system(.caption, design: .monospaced)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.defaultScrollAnchor(.bottom).frame(height: 180)
                    HStack(spacing: 6) {
                        if let logUpdatedAt, !readingLog { Text("Updated \(logUpdatedAt.formatted(date: .omitted, time: .standard))").font(.caption2.monospacedDigit()).foregroundStyle(.secondary) }
                        Spacer(); if readingLog { ProgressView().controlSize(.mini) }
                        SymbolButton("Refresh Log", symbol: "arrow.clockwise") { Task { await readLog() } }.disabled(readingLog)
                        if case .success(let logged)? = log, !logged.isEmpty { CopyButton("Copy Log", side: 28, text: logged.joined(separator: "\n")) }
                    }
                }
                Section("Diagnostics") {
                    Row("Feedback & Diagnostic Report", note: "Export redacted runtime diagnostics or file an issue.") { Button("Open Feedback…", action: openFeedback).controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()) }
                }
            }
            .onAppear { scrollToPortIfNeeded(proxy: proxy) }
            .onChange(of: ArrivalCueStore.shared.activeToken) { _, _ in scrollToPortIfNeeded(proxy: proxy) }
        }.task { await readLog() }
    }

    private func scrollToPortIfNeeded(proxy: ScrollViewProxy) {
        guard ArrivalCueStore.shared.isFresh(.advancedPort) else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { withAnimation(Motion.settle) { proxy.scrollTo("door-port", anchor: .center) } }
    }
    private func readLog() async { readingLog = true; defer { readingLog = false }; do { log = .success(try await SessionLog.read()); logUpdatedAt = .now } catch { log = .failure(error) } }
}
