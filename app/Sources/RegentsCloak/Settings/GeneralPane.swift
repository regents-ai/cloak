import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct GeneralPane: View {
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt; let supervisor: Supervisor; let download: ModelDownload; let updates: Updates; let openFirewall: () -> Void
    @State private var login = LoginItem.stage
    @State private var trackedPackUpdateIDs: Set<Manifest.RuntimePackID> = []

    private static func phaseTone(_ state: CloakControl.State) -> Tone {
        switch state { case .running: .ready; case .preparing, .stopping: .working; case .ready, .paused: .off; case .needsAttention: .blocked }
    }

    var body: some View {
        let profile = settings.securityProfile, firewall = settings.firewallLevel
        let customNotes = firewall == .custom ? FirewallLevel.customHighlights(from: settings.firewallSnapshot) : []
        Form {
            UpdatesSection(updates: updates, profile: settings.securityProfile)
            runtimePackUpdatesSection(profile: profile)
            Section("Connections") {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Connections", selection: $settings.securityProfile) { ForEach(SecurityProfile.allCases) { Text($0.title).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().arrivalPulse(.settingsConnections, cornerRadius: 7)
                    HStack(alignment: .firstTextBaseline, spacing: 2) {
                        Text(profile.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        InfoButton("About \(profile.title)") { VStack(alignment: .leading, spacing: 0) { BulletNote("Allowed", bullets: profile.allowedItems); BulletNote("Blocked", bullets: profile.blockedItems) } }
                    }
                }.padding(.vertical, 2)
            }

            Section {
                LabeledContent("Tor") {
                    if !profile.allowsAnyCloud { StatusPill("Off", .off) } else {
                        HStack(spacing: 10) {
                            StatusPill(supervisor.phase == .paused ? "Stopped" : supervisor.phase.title, Self.phaseTone(supervisor.status.state))
                            switch supervisor.phase {
                            case .running, .preparing: Button("Stop Tor") { supervisor.send(.pause) }.controlSize(.small)
                            case .paused, .ready: Button("Start Tor") { supervisor.send(.start) }.controlSize(.small)
                            case .stopping, .needsAttention: EmptyView()
                            }
                        }
                    }
                }
                if supervisor.phase.state == .preparing { StartupProgressView(supervisor: supervisor).padding(.vertical, 2) }
                if profile.allowsAnyCloud, let reason = supervisor.status.reason {
                    let fix = Fix(for: reason, download: download)
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) { Text(reason.title(with: fix)); Text(reason.remedy(with: fix)).foregroundStyle(.secondary) }.accessibilityElement(children: .combine)
                        Spacer(minLength: 0)
                        if case .needsAttention = supervisor.phase {
                            switch fix {
                            case .start?: Button(Fix.start.title) { supervisor.send(.start) }
                            case .repair?: HStack(spacing: 6) { Button(Fix.showModel.title, action: Fix.showModel); Button(Fix.repair.title) { download.repair() }.buttonStyle(.cloakProminent) }
                            case .showModel?: Button(Fix.showModel.title, action: Fix.showModel)
                            case .download?, nil: EmptyView()
                            }
                        }
                    }
                }
            } footer: { Text(profile.allowsAnyCloud ? "Tor and the local rewriter start automatically when you send a Tor chat." : "Turn on Anon only or All modes above to use Tor.") }

            Section("Firewall") {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Picker("Firewall", selection: Binding<FirewallPreset?>(get: { firewall.preset }, set: { if let picked = $0 { settings.applyFirewallPreset(picked) } })) {
                            ForEach(FirewallPreset.allCases) { Text($0.title).tag(Optional($0)) }
                        }.pickerStyle(.segmented).labelsHidden()
                        if firewall == .custom { StatusPill("Custom", .attention); Button("Reset") { settings.applyFirewallPreset(.standard) }.controlSize(.small) }
                    }
                    Text(firewall.summary).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let preset = firewall.preset {
                        VStack(alignment: .leading, spacing: 4) { ForEach(preset.bullets, id: \.self) { Label($0, systemImage: "checkmark.shield.fill").font(.caption).foregroundStyle(.primary).symbolRenderingMode(.hierarchical).tint(.green) } }
                    } else if !customNotes.isEmpty {
                        Label(customNotes.joined(separator: " · "), systemImage: "slider.horizontal.3").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    HStack { Text("Your local files and notes never leave this Mac.").font(.caption).foregroundStyle(.secondary); Spacer(); Button("Firewall Rules…", action: openFirewall).controlSize(.small) }
                }.padding(.vertical, 2)
            }

            Section("Client Info") {
                LabeledContent("Label") { TextField("Device label", text: $settings.deviceLabel, prompt: Text(Host.current().localizedName ?? "Cloak on Mac")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 260) }
                Row("Remote Control", note: settings.securityProfile == .localOnly ? "Always disabled under Local only." : "Allow paired Companion phones and external links to run actions in Cloak.") {
                    Switch("Remote Control", isOn: $settings.remoteControlEnabled).disabled(settings.securityProfile == .localOnly)
                }
            }
            AppIconSection(settings: settings)
            RegentsAccountSection(profile: profile)
            walletBackupHealthSection
            Section("Launch & History") {
                Row("Launch at login", note: "Opens Cloak ready in the menu bar — local models load on demand, and Tor starts only when you pick a Tor route.") {
                    VStack(alignment: .trailing, spacing: 4) {
                        Switch("Launch at login", isOn: Binding(get: { login.isOn }, set: { login = LoginItem.set($0) }))
                        if let words = login.words {
                            HStack(spacing: 2) { Text(words).font(.caption).foregroundStyle(login == .needsApproval ? Color.secondary : Color.red); SymbolButton("Open Login Items", symbol: "arrow.up.forward.app", action: LoginItem.openSettings).overhanging() }
                        }
                    }
                }
                Row("Save chat history", note: "Off: new chats stay in memory only and disappear when Cloak quits.") { Switch("Save chat history", isOn: $settings.savedChats) }
            }
            Section("Voice") {
                Row("Read aloud", note: "Reads new answers aloud on this Mac. Dictation and read-aloud work offline.") { Switch("Read aloud", isOn: $settings.localVoiceAutoSpeak) }
                if let download = LocalVoice.modelDownload {
                    Row(download.model.label, note: "Download this English voice from Hugging Face, then choose to use it for English replies offline.") {
                        if download.state == .installed { HStack { Switch("Use downloaded voice", isOn: $settings.localUseDownloadedVoice); Button("Download Again") { download.repair() }.controlSize(.small) } }
                        else if download.isUnderWay { Button("Pause") { download.pause() }.controlSize(.small) }
                        else { Button("\(download.hasPartials ? "Continue Download" : "Download") (\(DownloadSection.text(download.total)))") { download.start() }.controlSize(.small).disabled(download.blocked != nil) }
                    }
                    if download.isUnderWay { ProgressView(value: Double(download.done), total: Double(max(download.total, 1))) { Text(DownloadSection.status(download.state)) }.font(.caption) }
                    else if download.state != .installed, let note = download.blocked.map(DownloadSection.text) ?? DownloadSection.note(download) { Text(note).font(.caption).foregroundStyle(.secondary) }
                    if download.state != .installed, let url = download.model.files.first?.url ?? download.model.repositoryURL { DownloadSourceLink(url: url) }
                }
            }
        }
        .task { login = await LoginItem.fresh(); supervisor.runtimePacks.refreshAsync() }
        .onReturn { Task { login = await LoginItem.fresh() } }
        .onChange(of: supervisor.manifest.runtimePacks.filter { supervisor.runtimePacks.state(for: $0.id).isBusy }.map(\.id), initial: true) { _, busyIDs in
            trackedPackUpdateIDs.formUnion(busyIDs)
        }
    }

    @ViewBuilder
    private func runtimePackUpdatesSection(profile: SecurityProfile) -> some View {
        let allPacks = supervisor.manifest.runtimePacks
        let stalePacks = allPacks.filter { if case .stalePin = supervisor.runtimePacks.state(for: $0.id) { return true }; return false }
        let activePacks = allPacks.filter { supervisor.runtimePacks.state(for: $0.id).isBusy }
        let failedPacks = allPacks.filter { if case .failed = supervisor.runtimePacks.state(for: $0.id) { return true }; return false }
        let visiblePacks = allPacks.filter { pack in
            switch supervisor.runtimePacks.state(for: pack.id) {
            case .stalePin, .downloading, .extracting, .failed: true
            case .installed, .bundled: trackedPackUpdateIDs.contains(pack.id)
            case .notInstalled: false
            }
        }
        if !visiblePacks.isEmpty {
            Section("Runtime Pack Updates") {
                HStack(alignment: .center, spacing: 10) {
                    if !stalePacks.isEmpty {
                        let totalBytes = stalePacks.reduce(Int64(0)) { $0 + Int64($1.archiveSize) }
                        let sizeText = ByteCountFormatter.string(fromByteCount: totalBytes, countStyle: .file)
                        VStack(alignment: .leading, spacing: 2) {
                            Label("\(stalePacks.count) runtime \(stalePacks.count == 1 ? "pack needs" : "packs need") updating", systemImage: "arrow.triangle.2.circlepath.circle.fill")
                                .font(.callout.weight(.semibold)).foregroundStyle(.orange)
                            Text("Update to match this build’s verified SHA-256 pins. Progress stays visible below.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Button("Update All (\(sizeText))") {
                            for pack in stalePacks { trackedPackUpdateIDs.insert(pack.id); supervisor.runtimePacks.startDownload(pack.id) }
                        }
                        .buttonStyle(.cloakProminent).controlSize(.small).disabled(profile == .localOnly)
                        .tip(profile == .localOnly ? "Switch Connections out of Local only to update runtime packs." : "Download and SHA-256 verify all stale runtime packs.")
                    } else if !activePacks.isEmpty {
                        ProgressView().controlSize(.small)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Updating \(activePacks.count) runtime \(activePacks.count == 1 ? "pack" : "packs")…").font(.callout.weight(.semibold))
                            Text("Downloading and checking SHA-256 pins against this build’s notarized manifest.").font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 8)
                        Button("Cancel All") { for pack in activePacks { supervisor.runtimePacks.cancel(pack.id) } }.controlSize(.small)
                    } else if !failedPacks.isEmpty {
                        Label("\(failedPacks.count) runtime \(failedPacks.count == 1 ? "pack" : "packs") failed to update", systemImage: "exclamationmark.triangle.fill")
                            .font(.callout.weight(.semibold)).foregroundStyle(.orange)
                        Spacer(minLength: 8)
                        Button("Retry Failed") {
                            for pack in failedPacks { trackedPackUpdateIDs.insert(pack.id); supervisor.runtimePacks.startDownload(pack.id) }
                        }.buttonStyle(.cloakProminent).controlSize(.small).disabled(profile == .localOnly)
                    } else {
                        Label("Runtime packs verified & up to date (SHA-256 matched)", systemImage: "checkmark.seal.fill")
                            .font(.callout.weight(.semibold)).foregroundStyle(.green)
                        Spacer(minLength: 8)
                        Button("Dismiss") { trackedPackUpdateIDs.removeAll() }.controlSize(.small)
                    }
                }.padding(.vertical, 2)

                ForEach(visiblePacks) { pack in
                    let st = supervisor.runtimePacks.state(for: pack.id)
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .center, spacing: 8) {
                            Text(pack.title).font(.callout.weight(.medium))
                            runtimePackStatusPill(st)
                            Spacer(minLength: 8)
                            switch st {
                            case .stalePin:
                                Button("Update \(ByteCountFormatter.string(fromByteCount: Int64(pack.archiveSize), countStyle: .file))") {
                                    trackedPackUpdateIDs.insert(pack.id); supervisor.runtimePacks.startDownload(pack.id)
                                }.controlSize(.small).disabled(profile == .localOnly)
                            case .downloading, .extracting:
                                Button("Cancel") { supervisor.runtimePacks.cancel(pack.id) }.controlSize(.small)
                            case .failed:
                                Button("Retry") {
                                    trackedPackUpdateIDs.insert(pack.id); supervisor.runtimePacks.startDownload(pack.id)
                                }.controlSize(.small).disabled(profile == .localOnly)
                            case .installed, .bundled, .notInstalled:
                                EmptyView()
                            }
                        }
                        switch st {
                        case .downloading(let done, let total):
                            if total > 0 {
                                let pct = min(100, Int((Double(done) / Double(total)) * 100.0))
                                HStack(spacing: 8) {
                                    ProgressView(value: Double(done), total: Double(total)).controlSize(.small).accessibilityLabel("Downloading \(pack.title)")
                                    Text("\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file)) (\(pct)%)")
                                        .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                                }
                            } else {
                                HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Connecting and downloading…").font(.caption).foregroundStyle(.secondary) }
                            }
                        case .extracting:
                            HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Verifying SHA-256 and unpacking…").font(.caption).foregroundStyle(.secondary) }
                        case .stalePin:
                            Text("Installed files match an earlier Cloak release. Update to match this build’s verified SHA-256 pin.")
                                .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        case .failed(let message):
                            Text(message).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        case .installed, .bundled:
                            Text("SHA-256 verified and installed.").font(.caption).foregroundStyle(.green)
                        case .notInstalled:
                            EmptyView()
                        }
                        DownloadSourceLink(url: pack.archiveURL)
                    }.padding(.vertical, 2)
                }
            }
        }
    }

    private func runtimePackStatusPill(_ state: RuntimePackManager.PackState) -> StatusPill {
        switch state {
        case .bundled, .installed: StatusPill("Verified", .ready)
        case .stalePin: StatusPill("Update required", .attention)
        case .downloading: StatusPill("Downloading", .working)
        case .extracting: StatusPill("Verifying SHA-256", .working)
        case .failed: StatusPill("Failed", .attention)
        case .notInstalled: StatusPill("Not installed", .off)
        }
    }

    private var walletBackupHealthSection: some View {
        let evmShielded: (String, Tone) = switch ShieldedWallet.shared.phase {
        case .ready: ("Active · 12-word", .attention)
        case .locked: ("Locked · 12-word", .attention)
        case .noWallet: ("Not created", .off)
        default: settings.anonFundsTermsAccepted ? ("Enabled · 12-word", .attention) : ("Not created", .off)
        }
        let zcashActive = ZcashWallet.shared.hasWallet
        return Section {
            LabeledContent {
                HStack(spacing: 8) {
                    StatusPill(settings.walletTermsAccepted ? "Active · .cloakvault" : "Not set up", settings.walletTermsAccepted ? .ready : .off)
                    Button("Back Up…") { AppDelegate.current?.showFunds() }.controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Operating EVM Wallets")
                    Text("Venice, Boundless, Surplus, Arc, Taskmarket · exported via encrypted .cloakvault v1.").font(.caption).foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                HStack(spacing: 8) {
                    StatusPill(evmShielded.0, evmShielded.1)
                    Button("Open…") { AppDelegate.current?.showShieldedWallet() }.controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Private Funds · EVM")
                    Text("Separate 12-word seed — never included in .cloakvault v1 backups.").font(.caption).foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                HStack(spacing: 8) {
                    StatusPill(zcashActive ? "Active · 24-word" : "Not created", zcashActive ? .attention : .off)
                    Button("Open…") { AppDelegate.current?.showShieldedWallet() }.controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Private Funds · Zcash")
                    Text("Isolated 24-word ZIP-32 seed + birthday height — exported via .cloakzcash.").font(.caption).foregroundStyle(.secondary)
                }
            }
        } header: { Text("Wallet Backup Boundaries") } footer: { Text("Cloak keeps keys strictly on this Mac with zero iCloud sync. Back up each active boundary before erasing or replacing your Mac.") }
    }
}

private struct AppIconSection: View {
    @Bindable var settings: AppSettings
    private static let alternates: [CloakAppIconStyle] = [.classic, .stealth, .obsidian]

    var body: some View {
        Section("App Icon") {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 14) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Dynamic").font(.caption).foregroundStyle(.secondary)
                        iconTile(selected: settings.appIconStyle == .dynamic, width: 156) {
                            HStack(spacing: 8) {
                                iconThumb(.dynamic, tintOverlay: nil)
                                iconThumb(.obsidian, tintOverlay: nil)
                                iconThumb(.stealth, tintOverlay: Color.accentColor.opacity(0.22))
                            }
                        } action: { settings.appIconStyle = .dynamic }
                        HStack(spacing: 4) {
                            Text("Cloak").font(.caption.weight(settings.appIconStyle == .dynamic ? .semibold : .regular))
                            Text("— Default").font(.caption).foregroundStyle(.secondary)
                        }.frame(width: 156)
                    }
                    Divider().frame(height: 62).padding(.top, 20)
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Alternates").font(.caption).foregroundStyle(.secondary)
                        HStack(spacing: 10) {
                            ForEach(Self.alternates) { style in
                                VStack(spacing: 5) {
                                    iconTile(selected: settings.appIconStyle == style, width: 72) { iconThumb(style, tintOverlay: nil) } action: { settings.appIconStyle = style }
                                    Text(style.title).font(.caption.weight(settings.appIconStyle == style ? .semibold : .regular))
                                        .foregroundStyle(settings.appIconStyle == style ? .primary : .secondary)
                                }
                            }
                        }
                    }
                }.padding(.vertical, 4)
            }
            LabeledContent("Show app icon") {
                Picker("Show app icon", selection: $settings.appIconVisibility) {
                    ForEach(AppIconVisibility.allCases) { Text($0.title).tag($0) }
                }.labelsHidden().pickerStyle(.menu).fixedSize()
            }
        }
    }

    private func iconTile<Content: View>(selected: Bool, width: CGFloat, @ViewBuilder content: () -> Content, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            ZStack {
                LinearGradient(colors: [Color.accentColor.opacity(0.45), Color.blue.opacity(0.25)], startPoint: .topLeading, endPoint: .bottomTrailing)
                content()
            }
            .frame(width: width, height: 56)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(selected ? Color.accentColor : Color.primary.opacity(0.12), lineWidth: selected ? 2.5 : 0.75))
        }.buttonStyle(.plain)
    }

    private func iconThumb(_ style: CloakAppIconStyle, tintOverlay: Color?) -> some View {
        Image(nsImage: CloakAppIconRenderer.previewImage(for: style)).resizable().interpolation(.high)
            .frame(width: 36, height: 36)
            .overlay(tintOverlay ?? .clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .shadow(color: .black.opacity(0.25), radius: 2, y: 1)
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
                        Text(statusSubtitle(avail.status, lastCheckedAt: avail.lastCheckedAt, now: ctx.date)).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    switch avail.status {
                    case .checking, .switching:
                        ProgressView().controlSize(.small)
                    case .available:
                        HStack(spacing: 6) {
                            Button("Install Update") { updates.installAvailableUpdate() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                            SymbolButton("Check Again", symbol: "arrow.clockwise") { updates.checkInline() }.overhanging()
                        }
                    default:
                        Button("Check Now") { updates.checkInline() }
                            .controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()).fixedSize()
                            .disabled(disabledReason != nil)
                            .tip(disabledReason ?? "Check for signed Cloak updates.")
                    }
                }.padding(.vertical, 3)
            }
            DownloadSourceLink(url: Updates.changelogURL)
            LabeledContent {
                HStack(spacing: 4) {
                    Picker("Update Channel", selection: Binding(get: { AppSettings.standard.updateChannel }, set: updates.selectChannel)) {
                        ForEach(UpdateChannel.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().pickerStyle(.menu).fixedSize().disabled(disabledReason != nil)
                    InfoButton("About Update Channels", note: AppSettings.standard.updateChannel.detail)
                }
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text("Update Channel")
                    Text(AppSettings.standard.updateChannel.summary).font(.caption).foregroundStyle(.secondary)
                }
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
        case .checking, .switching: Circle().fill(Color(nsColor: .windowBackgroundColor)).frame(width: 16, height: 16).overlay(ProgressView().controlSize(.mini).scaleEffect(0.62)).overlay(Circle().strokeBorder(Color.primary.opacity(0.15), lineWidth: 1))
        case .upToDate: Circle().fill(Color.green).frame(width: 16, height: 16).overlay(Image(systemName: "checkmark").font(.system(size: 8.5, weight: .bold)).foregroundStyle(.white))
        case .available: Circle().fill(Color.accentColor).frame(width: 16, height: 16).overlay(Image(systemName: "arrow.down").font(.system(size: 8.5, weight: .bold)).foregroundStyle(.white))
        case .paused, .devBuild: Circle().fill(Color.secondary).frame(width: 16, height: 16).overlay(Image(systemName: "pause.fill").font(.system(size: 7.5, weight: .bold)).foregroundStyle(.white))
        case .error: Circle().fill(Color.orange).frame(width: 16, height: 16).overlay(Image(systemName: "exclamationmark").font(.system(size: 9, weight: .bold)).foregroundStyle(.white))
        case .idle: EmptyView()
        }
    }
    private func statusTitle(_ status: UpdateAvailability.Status) -> String {
        switch status {
        case .switching: "Switching to \(AppSettings.standard.updateChannel.title)…"
        case .checking: "Checking for updates…"; case .upToDate: "Cloak is up to date"; case .available(let v, _): "Cloak \(v) is available"
        case .paused(let p): "Updates paused under \(p)"; case .devBuild: "Updates disabled in Cloak Dev"
        case .error: "Update check failed"; case .idle: "Cloak \(updates.currentVersion)"
        }
    }
    private func statusSubtitle(_ status: UpdateAvailability.Status, lastCheckedAt: Date?, now: Date) -> String {
        switch status {
        case .switching: return "Waiting for the previous update to finish before checking again."
        case .checking: return "Cloak \(updates.currentVersion)"
        case .available(_, let channel): return "Installed: Cloak \(updates.currentVersion) · \(channel.title) updates"
        case .paused: return "Switch Connections to All modes to check over HTTPS."
        case .devBuild: return "Cloak \(updates.currentVersion) · Release Cloak.app updates independently."
        case .error(let msg): return msg
        case .upToDate, .idle:
            guard let lastCheckedAt else { return "Cloak \(updates.currentVersion)" }
            let elapsed = max(0, Int(now.timeIntervalSince(lastCheckedAt)))
            if elapsed < 10 { return "Last checked now" }
            if elapsed < 60 { return "Last checked \(elapsed) seconds ago" }
            let mins = elapsed / 60; if mins < 60 { return "Last checked \(mins) \(mins == 1 ? "minute" : "minutes") ago" }
            let hrs = mins / 60; return hrs < 24 ? "Last checked \(hrs) \(hrs == 1 ? "hour" : "hours") ago" : "Last checked \(lastCheckedAt.formatted(date: .abbreviated, time: .shortened))"
        }
    }
}
