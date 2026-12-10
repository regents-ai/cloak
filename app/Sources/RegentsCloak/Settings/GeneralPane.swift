import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct GeneralPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt; let updates: Updates; let openFirewall: () -> Void
    @State private var login = LoginItem.stage

    var body: some View {
        let profile = settings.securityProfile, firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        Form {
            UpdatesSection(updates: updates, profile: settings.securityProfile)
            Section("Connections") {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Connections", selection: $settings.securityProfile) {
                        ForEach(SecurityProfile.allCases) { Text($0.title).tag($0) }
                    }.pickerStyle(.segmented).labelsHidden()
                        .arrivalPulse(.settingsConnections, cornerRadius: 7)
                    HStack(alignment: .firstTextBaseline, spacing: 2) {
                        Text(profile.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        InfoButton("About \(profile.title)") {
                            VStack(alignment: .leading, spacing: 0) {
                                BulletNote("Allowed", bullets: profile.allowedItems)
                                BulletNote("Blocked", bullets: profile.blockedItems)
                            }
                        }
                    }
                }.padding(.vertical, 2)
            }

            Section("Firewall") {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Picker("Firewall", selection: Binding<FirewallPreset?>(get: { firewall.preset }, set: { if let picked = $0 { settings.applyFirewallPreset(picked) } })) {
                            ForEach(FirewallPreset.allCases) { Text($0.title).tag(Optional($0)) }
                        }.pickerStyle(.segmented).labelsHidden()
                        if firewall == .custom {
                            StatusPill("Custom", .attention)
                            Button("Reset") { settings.applyFirewallPreset(.standard) }.controlSize(.small)
                        }
                    }
                    Text(firewall.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let preset = firewall.preset {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(preset.bullets, id: \.self) {
                                Label($0, systemImage: "checkmark.shield.fill").font(.caption).foregroundStyle(.primary).symbolRenderingMode(.hierarchical).tint(.green)
                            }
                        }
                    } else if !customNotes.isEmpty {
                        Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    HStack {
                        Text("Your local files and notes never leave this Mac.").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Firewall Rules…", action: openFirewall).controlSize(.small)
                    }
                }.padding(.vertical, 2)
            }

            RegentsAccountSection(profile: profile)

            Section {
                Row("Launch at login", note: "Opens Cloak ready in the menu bar — local models load on demand, and Tor starts only when you pick a Tor route.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                        if let words = login.words {
                            HStack(spacing: 2) {
                                Text(words).font(.caption).foregroundStyle(login == .needsApproval ? Color.secondary : Color.red)
                                SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings).overhanging()
                            }
                        }
                    }
                }
                Row("Save chat history", note: "Off: new chats stay in memory only and disappear when Cloak quits.") {
                    Switch("Save chat history", isOn: $settings.savedChats)
                }
                Row("Notifications", note: "Tell me when a download or an answer is ready.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Notifications", isOn: Binding(get: { settings.notifyWhenReady }, set: { on in
                            settings.notifyWhenReady = on
                            if on, Notifier.shared.permission == .undecided { Task { await Notifier.shared.ask() } }
                        }))
                        if settings.notifyWhenReady, Notifier.shared.permission == .refused {
                            HStack(spacing: 6) {
                                StatusPill("Off in macOS", .attention)
                                Button("Open System Settings") { Notifier.shared.openSystemSettings() }.controlSize(.small)
                            }
                        }
                    }
                }
                .task { await Notifier.shared.refresh() }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await Notifier.shared.refresh() } }
            }

            Section("Voice") {
                Row("Read aloud", note: "Reads new answers aloud on this Mac. Dictation and read-aloud work offline.") {
                    Switch("Read aloud", isOn: $settings.localVoiceAutoSpeak)
                }
                if let download = LocalVoice.modelDownload {
                    Row(download.model.label, note: "Download this English voice from Hugging Face, then choose to use it for English replies offline.") {
                        if download.state == .installed {
                            HStack {
                                Switch("Use downloaded voice", isOn: $settings.localUseDownloadedVoice)
                                Button("Download Again") { download.repair() }.controlSize(.small)
                            }
                        } else if download.isUnderWay { Button("Pause") { download.pause() }.controlSize(.small) }
                        else {
                            Button("\(download.hasPartials ? "Continue Download" : "Download") (\(DownloadSection.text(download.total)))") { download.start() }
                                .controlSize(.small).disabled(download.blocked != nil)
                        }
                    }
                    if download.isUnderWay {
                        ProgressView(value: Double(download.done), total: Double(max(download.total, 1))) { Text(DownloadSection.status(download.state)) }.font(.caption)
                    } else if download.state != .installed, let note = download.blocked.map(DownloadSection.text) ?? DownloadSection.note(download) {
                        Text(note).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }

            Section("Shortcuts") {
                Row("Quick Bar", note: "Summon Cloak over any app for instant offline answers, voice dictation, and opt-in clipboard actions.") {
                    VStack(alignment: .trailing, spacing: 6) {
                        HStack(spacing: 6) {
                            ShortcutRecorder(shortcut: settings.shortcut, refusal: prompt.refusal, choose: prompt.choose)
                            Button("Open") { prompt.toggle() }.controlSize(.small)
                        }
                        if settings.shortcut == nil {
                            HStack(spacing: 6) {
                                Button("Use ⌥Space") { prompt.choose(.optionSpace) }.controlSize(.mini)
                                Button("Use ⌘⇧K") { prompt.choose(.commandShiftK) }.controlSize(.mini)
                            }
                        }
                    }
                }
                Row("Services", note: "Right-click selected text in any Mac app → Services for Ask Cloak Privately, Scrub Secrets with Cloak (in-place), or Rewrite Privately. Also exposes Apple Shortcuts actions for Scrub Secrets, Switch Security Profile, Quick Bar, and Unload Models.") {
                    Button("Keyboard Shortcuts…") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") { NSWorkspace.shared.open(url) }
                    }.controlSize(.small)
                }
            }
        }
        .task { login = await LoginItem.fresh() }
        .onReturn { Task { login = await LoginItem.fresh() } }
    }
}

private struct UpdatesSection: View {
    let updates: Updates; let profile: SecurityProfile
    @State private var checks: Bool
    init(updates: Updates, profile: SecurityProfile) {
        self.updates = updates; self.profile = profile
        _checks = State(initialValue: updates.checksAutomatically)
    }

    var body: some View {
        let disabledReason = updates.updatesAvailabilityReason, avail = updates.availability
        Section {
            TimelineView(.periodic(from: .now, by: 15)) { ctx in
                HStack(spacing: 12) {
                    ZStack(alignment: .bottomTrailing) {
                        Image(nsImage: NSApp.applicationIconImage).resizable().interpolation(.high).frame(width: 38, height: 38).clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                        statusBadge(avail.status).offset(x: 3, y: 3)
                    }.accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(statusTitle(avail.status)).font(.callout.weight(.semibold))
                        Text(statusSubtitle(avail.status, lastCheckedAt: avail.lastCheckedAt, now: ctx.date)).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                    Spacer(minLength: 8)
                    switch avail.status {
                    case .checking:
                        ProgressView().controlSize(.small)
                    case .available:
                        HStack(spacing: 6) {
                            Button("Install Update") { updates.installAvailableUpdate() }.buttonStyle(.cloakProminent).controlSize(.small)
                            SymbolButton("Check Again", symbol: "arrow.clockwise") { updates.checkInline() }.overhanging()
                        }
                    default:
                        Button("Check Now") { updates.checkInline() }
                            .controlSize(.small).buttonStyle(.bordered).clipShape(Capsule())
                            .disabled(disabledReason != nil)
                            .tip(disabledReason ?? "Check for signed Cloak updates.")
                    }
                }.padding(.vertical, 3)
            }
            Row("Check automatically", note: disabledReason ?? "Checks for signed updates directly from this Mac — never shares chat data.") {
                Switch("Check automatically", isOn: Binding(get: { checks }, set: {
                    updates.checksAutomatically = $0; checks = updates.checksAutomatically
                })).disabled(disabledReason != nil).tip(disabledReason ?? "Automatically check for signed Cloak updates.")
            }
        }
        .onChange(of: profile) { _, _ in checks = updates.checksAutomatically }
        .onReturn { checks = updates.checksAutomatically }
    }

    @ViewBuilder private func statusBadge(_ status: UpdateAvailability.Status) -> some View {
        switch status {
        case .checking:
            Circle().fill(Color(nsColor: .windowBackgroundColor)).frame(width: 16, height: 16)
                .overlay(ProgressView().controlSize(.mini).scaleEffect(0.62))
                .overlay(Circle().strokeBorder(Color.primary.opacity(0.15), lineWidth: 1))
        case .upToDate:
            Circle().fill(Color.green).frame(width: 16, height: 16)
                .overlay(Image(systemName: "checkmark").font(.system(size: 8.5, weight: .bold)).foregroundStyle(.white))
        case .available:
            Circle().fill(Color.accentColor).frame(width: 16, height: 16)
                .overlay(Image(systemName: "arrow.down").font(.system(size: 8.5, weight: .bold)).foregroundStyle(.white))
        case .paused, .devBuild:
            Circle().fill(Color.secondary).frame(width: 16, height: 16)
                .overlay(Image(systemName: "pause.fill").font(.system(size: 7.5, weight: .bold)).foregroundStyle(.white))
        case .error:
            Circle().fill(Color.orange).frame(width: 16, height: 16)
                .overlay(Image(systemName: "exclamationmark").font(.system(size: 9, weight: .bold)).foregroundStyle(.white))
        case .idle: EmptyView()
        }
    }

    private func statusTitle(_ status: UpdateAvailability.Status) -> String {
        switch status {
        case .checking: "Checking for updates…"
        case .upToDate: "Cloak is up to date"
        case .available(let v): "Cloak \(v) is available"
        case .paused(let p): "Updates paused under \(p)"
        case .devBuild: "Updates disabled in Cloak Dev"
        case .error: "Update check failed"
        case .idle: "Cloak \(updates.currentVersion)"
        }
    }

    private func statusSubtitle(_ status: UpdateAvailability.Status, lastCheckedAt: Date?, now: Date) -> String {
        switch status {
        case .checking: return "Cloak \(updates.currentVersion)"
        case .available: return "Installed: Cloak \(updates.currentVersion) · EdDSA & ML-DSA-65 signed"
        case .paused: return "Switch Connections to All modes to check over HTTPS."
        case .devBuild: return "Cloak \(updates.currentVersion) · Release Cloak.app updates independently."
        case .error(let msg): return msg
        case .upToDate, .idle:
            guard let lastCheckedAt else { return "Cloak \(updates.currentVersion)" }
            let elapsed = max(0, Int(now.timeIntervalSince(lastCheckedAt)))
            if elapsed < 10 { return "Last checked now" }
            if elapsed < 60 { return "Last checked \(elapsed) seconds ago" }
            let mins = elapsed / 60
            if mins < 60 { return "Last checked \(mins) \(mins == 1 ? "minute" : "minutes") ago" }
            let hrs = mins / 60
            return hrs < 24 ? "Last checked \(hrs) \(hrs == 1 ? "hour" : "hours") ago" : "Last checked \(lastCheckedAt.formatted(date: .abbreviated, time: .shortened))"
        }
    }
}
