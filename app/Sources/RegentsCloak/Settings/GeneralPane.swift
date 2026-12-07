import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct GeneralPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt
    let updates: Updates
    let openFirewall: () -> Void
    @State private var login = LoginItem.stage

    var body: some View {
        let profile = settings.securityProfile
        let firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        Form {
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Connections", selection: $settings.securityProfile) {
                        ForEach(SecurityProfile.allCases) { option in
                            Text(option.title).tag(option)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    HStack(alignment: .firstTextBaseline, spacing: 2) {
                        Text(profile.summary)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        InfoButton("About \(profile.title)") {
                            VStack(alignment: .leading, spacing: 0) {
                                BulletNote("Allowed", bullets: profile.allowedItems)
                                BulletNote("Blocked", bullets: profile.blockedItems)
                            }
                        }
                    }
                }
                .padding(.vertical, 2)
            } header: {
                Text("Connections")
            }

            Section {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Picker(
                            "Firewall",
                            selection: Binding<FirewallPreset?>(
                                get: { firewall.preset },
                                set: { picked in
                                    if let picked {
                                        settings.applyFirewallPreset(picked)
                                    }
                                }
                            )
                        ) {
                            ForEach(FirewallPreset.allCases) { preset in
                                Text(preset.title).tag(Optional(preset))
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        if firewall == .custom {
                            StatusPill("Custom", .attention)
                            Button("Reset") {
                                settings.applyFirewallPreset(.standard)
                            }
                            .controlSize(.small)
                        }
                    }
                    Text(firewall.summary)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if let preset = firewall.preset {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(preset.bullets, id: \.self) { item in
                                Label(item, systemImage: "checkmark.shield.fill")
                                    .font(.caption)
                                    .foregroundStyle(.primary)
                                    .symbolRenderingMode(.hierarchical)
                                    .tint(.green)
                            }
                        }
                    } else if !customNotes.isEmpty {
                        Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    HStack {
                        Text("Your local files and notes never leave this Mac.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Firewall Rules…", action: openFirewall)
                            .controlSize(.small)
                    }
                }
                .padding(.vertical, 2)
            } header: {
                Text("Firewall")
            }

            RegentsAccountSection(profile: profile)

            Section {
                Row("Launch at login", note: "Opens Cloak ready in the menu bar — local models load on demand, and Tor starts only when you pick a Tor route.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                        if let words = login.words {
                            HStack(spacing: 2) {
                                Text(words)
                                    .font(.caption)
                                    .foregroundStyle(login == .needsApproval ? Color.secondary : Color.red)
                                SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings)
                                    .overhanging()
                            }
                        }
                    }
                }
                Row("Save chat history", note: "Off: new chats stay in memory only and disappear when Cloak quits.") {
                    Switch("Save chat history", isOn: $settings.savedChats)
                }
                Row("Notifications", note: "Tell me when a download or an answer is ready.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Notifications", isOn: Binding(
                            get: { settings.notifyWhenReady },
                            set: { on in
                                settings.notifyWhenReady = on
                                if on, Notifier.shared.permission == .undecided {
                                    Task { await Notifier.shared.ask() }
                                }
                            }))
                        if settings.notifyWhenReady, Notifier.shared.permission == .refused {
                            HStack(spacing: 6) {
                                StatusPill("Off in macOS", .attention)
                                Button("Open System Settings") { Notifier.shared.openSystemSettings() }
                                    .controlSize(.small)
                            }
                        }
                    }
                }
                // macOS's answer can change in System Settings while Cloak waits behind it.
                .task { await Notifier.shared.refresh() }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    Task { await Notifier.shared.refresh() }
                }
            }
            Section("Voice") {
                Row(
                    "Read aloud",
                    note: "Reads new answers aloud on this Mac. Dictation and read-aloud work offline."
                ) {
                    Switch("Read aloud", isOn: $settings.localVoiceAutoSpeak)
                }
                if let download = LocalVoice.modelDownload {
                    Row(
                        download.model.label,
                        note: "Download this English voice from Hugging Face, then choose to use it for English replies offline."
                    ) {
                        if download.state == .installed {
                            HStack {
                                Switch("Use downloaded voice", isOn: $settings.localUseDownloadedVoice)
                                Button("Download Again") { download.repair() }
                                    .controlSize(.small)
                            }
                        } else if download.isUnderWay {
                            Button("Pause") { download.pause() }
                                .controlSize(.small)
                        } else {
                            let title = download.hasPartials ? "Continue Download" : "Download"
                            Button("\(title) (\(DownloadSection.text(download.total)))") { download.start() }
                                .controlSize(.small)
                                .disabled(download.blocked != nil)
                        }
                    }
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1))) {
                            Text(DownloadSection.status(download.state))
                        }
                        .font(.caption)
                    } else if download.state != .installed,
                              let note = download.blocked.map(DownloadSection.text) ?? DownloadSection.note(download) {
                        Text(note).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            Section("Shortcuts") {
                Row(
                    "Quick Bar",
                    note: "Summon Cloak over any app for instant offline answers, voice dictation, and opt-in clipboard actions."
                ) {
                    VStack(alignment: .trailing, spacing: 6) {
                        HStack(spacing: 6) {
                            ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                            Button("Open") { prompt.toggle() }
                                .controlSize(.small)
                        }
                        if settings.shortcut == nil {
                            HStack(spacing: 6) {
                                Button("Use ⌥Space") { prompt.choose(.optionSpace) }
                                    .controlSize(.mini)
                                Button("Use ⌘⇧K") { prompt.choose(.commandShiftK) }
                                    .controlSize(.mini)
                            }
                        }
                    }
                }
                Row(
                    "Services",
                    note: "Right-click selected text in any Mac app → Services for Ask Cloak Privately, Scrub Secrets with Cloak (in-place), or Rewrite Privately. Also exposes Apple Shortcuts actions for Scrub Secrets, Switch Security Profile, Quick Bar, and Unload Models."
                ) {
                    Button("Keyboard Shortcuts…") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .controlSize(.small)
                }
            }
            UpdatesSection(updates: updates)
        }
        // The login item can change in System Settings while the window is
        // away, so it is read again as the pane shows and each time the
        // window comes back, and the words of a refused change go.
        .task { login = await LoginItem.fresh() }
        .onReturn { Task { login = await LoginItem.fresh() } }
    }
}

/// Whether Sparkle checks for updates by itself: its own setting, which it
/// keeps, shown here and changed here.
private struct UpdatesSection: View {
    let updates: Updates
    @State private var checks: Bool

    init(updates: Updates) {
        self.updates = updates
        _checks = State(initialValue: updates.checksAutomatically)
    }

    var body: some View {
        Section("Updates") {
            Row("Check automatically", note: "Checks the update server directly from this Mac — never shares chat data.") {
                Switch("Check automatically", isOn: Binding(get: { checks }, set: { updates.checksAutomatically = $0; checks = $0 }))
            }
        }
        // Sparkle's own question about checking can be answered while the
        // window is away, so the setting is read again when it comes back.
        .onReturn { checks = updates.checksAutomatically }
    }
}
