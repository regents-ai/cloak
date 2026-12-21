import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct GeneralPane: View {
    static let updatesAnchor = "cloak-installed-version"
    @Bindable var settings: AppSettings
    let prompt: QuickPrompt
    let supervisor: Supervisor
    let download: ModelDownload
    let updates: Updates
    let payer: Payer
    let openFirewall: () -> Void
    @State private var login = LoginItem.stage
    @State private var blockedVoiceDownload: (() -> Void)?

    private static func coverStateLabel(_ state: CoverTraffic.SessionState) -> String {
        switch state {
        case .off: "Off"
        case .active: "Active"
        case .pausedCapReached: "Paused (cap reached)"
        case .pausedTorDown: "Paused (Tor off)"
        case .stoppedSessionEnded: "Stopped"
        }
    }

    @ViewBuilder
    private var paranoidPrerequisitesStrip: some View {
        let hasChatModel = AppDelegate.current?.downloads.contains { !$0.rewords && $0.state == .installed } ?? false
        let localReady = settings.externalLocalSelection != nil
            || (AppDelegate.current?.madeChat.map { $0.llamaBlock == nil } ?? hasChatModel)
        let torReady = supervisor.phase == .running && supervisor.torSocket != nil
        let torPreparing = supervisor.phase.state == .preparing
        let coverState = supervisor.coverSessionState
        let coverActive = coverState == .active
        let zkapiReady = torReady && payer.state == .ready

        VStack(alignment: .leading, spacing: 6) {
            Text("Automatic prerequisite checks").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            paranoidCheckRow(
                title: "Local AI model",
                ready: localReady,
                statusText: localReady ? "Ready" : "Setup needed",
                actionTitle: localReady ? nil : "Choose Local Model…"
            ) {
                AppDelegate.current?.openLocalModels()
            }
            if !settings.offlineSessionEnforced {
                paranoidCheckRow(
                    title: "Tor",
                    ready: torReady,
                    statusText: torReady ? "Connected" : (torPreparing ? "Connecting…" : "Stopped"),
                    actionTitle: (torReady || torPreparing) ? nil : "Start Tor"
                ) {
                    supervisor.send(.start)
                }
                paranoidCheckRow(
                    title: "Cover traffic",
                    ready: coverActive,
                    statusText: coverActive ? "Active" : (torReady ? Self.coverStateLabel(coverState) : "Waiting for Tor"),
                    actionTitle: (torReady && !coverActive) ? "Restart Cover" : nil
                ) {
                    supervisor.restartProtectedCoverSession()
                }
                paranoidCheckRow(
                    title: "zkAPI / Anon route",
                    ready: zkapiReady,
                    statusText: zkapiReady ? "Ready" : (payer.state == .ready ? "Waiting for Tor" : "Setup needed"),
                    actionTitle: payer.state == .ready ? nil : "Set Up zkAPI…"
                ) {
                    AppDelegate.current?.showPrivateCloudSettings(.zkapi)
                }
            }
            Text("Cloak never downloads models automatically. Turning Paranoid Mode off restores your previous Connections, Tor, Cover Traffic, and Prompt Rewriting settings.")
                .font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .padding(10)
        .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 8))
    }

    private func paranoidCheckRow(title: String, ready: Bool, statusText: String, actionTitle: String?, action: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Image(systemName: ready ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                .font(.caption).foregroundStyle(ready ? .green : .orange).accessibilityHidden(true)
            Text(title).font(.caption.weight(.medium))
            Spacer(minLength: 4)
            Text(statusText).font(.caption).foregroundStyle(ready ? Color.secondary : Color.orange)
            if let actionTitle {
                Button(actionTitle, action: action).controlSize(.mini)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private static func phaseTone(_ state: CloakControl.State) -> Tone {
        switch state { case .running: .ready; case .preparing, .stopping: .working; case .ready, .paused: .off; case .needsAttention: .blocked }
    }

    var body: some View {
        let effectiveProfile = settings.effectiveSecurityProfile, firewall = settings.firewallLevel
        Form {
            if let govReason = supervisor.memoryGovernorUnavailableReason {
                Section {
                    InlineNoticeBanner(
                        govReason,
                        title: "Memory Coordinator Unavailable",
                        tone: .blocked
                    )
                }
            }
            UpdatesSection(updates: updates, profile: effectiveProfile)
            OptionalRuntimePacksSection(supervisor: supervisor, settings: settings)
            Section("Connections") {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Connections", selection: $settings.securityProfile) { ForEach(SecurityProfile.allCases) { Text($0.title).tag($0) } }
                        .pickerStyle(.segmented).labelsHidden().arrivalPulse(.settingsConnections, cornerRadius: 7)
                        .disabled(settings.paranoidModeEnabled || settings.offlineSessionEnforced)
                    if settings.offlineSessionEnforced {
                        HStack(spacing: 8) {
                            Label(
                                "Strict Offline Session is active — all cloud providers, wallets, and downloads are paused.",
                                systemImage: "airplane.circle"
                            )
                            .font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 4)
                            Button("End Offline Session") { settings.offlineSessionEnforced = false }
                                .controlSize(.small).fixedSize()
                        }
                    } else if settings.paranoidModeEnabled {
                        Label("Locked to Anon only (Tor) while Paranoid Mode is on.", systemImage: "lock.fill")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    HStack(alignment: .firstTextBaseline, spacing: 2) {
                        Text(effectiveProfile.summary)
                            .font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        InfoButton("About \(effectiveProfile.title)") {
                            VStack(alignment: .leading, spacing: 0) {
                                BulletNote("Allowed", bullets: effectiveProfile.allowedItems)
                                BulletNote("Blocked", bullets: effectiveProfile.blockedItems)
                            }
                        }
                    }
                    Divider()
                    Row(
                        "Paranoid Mode",
                        note: "One-click high-security posture. Locks Anon only (Tor), Cover Traffic, and mandatory Prompt Rewriting on. Keeps your files on this Mac and sends only one reviewed abstract question when needed."
                    ) {
                        Switch("Paranoid Mode", isOn: $settings.paranoidModeEnabled)
                    }
                    if settings.paranoidModeEnabled {
                        paranoidPrerequisitesStrip
                    }
                }.padding(.vertical, 2)
            }

            Section {
                LabeledContent("Tor") {
                    if !effectiveProfile.allowsAnyCloud { StatusPill("Off", .off) } else {
                        HStack(spacing: 10) {
                            let torLabel = (supervisor.phase == .paused || supervisor.phase == .ready) ? "Stopped" : supervisor.phase.title
                            StatusPill(torLabel, Self.phaseTone(supervisor.status.state))
                            switch supervisor.phase {
                            case .running, .preparing: Button("Stop Tor") { supervisor.send(.pause) }.controlSize(.small)
                            case .paused, .ready: Button("Start Tor") { supervisor.send(.start) }.controlSize(.small)
                            case .stopping, .needsAttention: EmptyView()
                            }
                        }
                    }
                }
                if supervisor.phase.state == .preparing { StartupProgressView(supervisor: supervisor).padding(.vertical, 2) }
                if effectiveProfile.allowsAnyCloud, let reason = supervisor.status.reason {
                    let fix = Fix(for: reason, download: download)
                    if fix == .download(underWay: true) {
                        ModelProgress(download: download, showStatus: true)
                    } else {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(reason.title(with: fix))
                                Text(reason.remedy(with: fix)).foregroundStyle(.secondary)
                            }
                            .accessibilityElement(children: .combine)
                            Spacer(minLength: 0)
                            if case .needsAttention = supervisor.phase {
                                switch fix {
                                case .start?: Button(Fix.start.title) { supervisor.send(.start) }
                                case .repair?:
                                    HStack(spacing: 6) {
                                        Button(Fix.showModel.title, action: Fix.showModel)
                                        Button(Fix.repair.title) { download.repair() }.buttonStyle(.cloakProminent)
                                    }
                                case .showModel?: Button(Fix.showModel.title, action: Fix.showModel)
                                case .download?, nil: EmptyView()
                                }
                            }
                        }
                    }
                }
            } footer: {
                Text(
                    effectiveProfile.allowsAnyCloud
                        ? "Tor routes cloud traffic; the local rewriter runs alongside Tor when rewriting is on."
                        : "Turn on Anon only or All modes above to use Tor."
                )
            }

            Section("Firewall") {
                VStack(alignment: .leading, spacing: 10) {
                    FirewallPresetBar(settings: settings, summaryFont: .callout, customTint: .secondary)
                    if let preset = firewall.preset {
                        VStack(alignment: .leading, spacing: 4) { ForEach(preset.bullets, id: \.self) { Label($0, systemImage: "checkmark.shield.fill").font(.caption).foregroundStyle(.primary).symbolRenderingMode(.hierarchical).tint(.green) } }
                    }
                    HStack { Text("Your local files and notes never leave this Mac.").font(.caption).foregroundStyle(.secondary); Spacer(); Button("Firewall Rules…", action: openFirewall).controlSize(.small).fixedSize() }
                }.padding(.vertical, 2)
            }

            Section("Client Info") {
                LabeledContent("Label") { TextField("Device label", text: $settings.deviceLabel, prompt: Text(Host.current().localizedName ?? "Cloak on Mac")).labelsHidden().textFieldStyle(.roundedBorder).frame(maxWidth: 260) }
                Row("Remote Control", note: effectiveProfile.allowsCloudIntegrations ? "Allow paired Companion phones and external links to run actions in Cloak." : "Always disabled under \(effectiveProfile.title) (requires All modes).") {
                    Switch("Remote Control", isOn: $settings.remoteControlEnabled).disabled(!effectiveProfile.allowsCloudIntegrations)
                }
            }
            RegentsAccountSection(profile: effectiveProfile)
            walletBackupHealthSection
            Section("Launch & History") {
                Row(
                    "Beginner Mode",
                    note: "Open the quickstart gallery for Local Models, Private Cloud, Nanocode, Agents, P2P, and SkyCloak."
                ) {
                    Button("Start Beginner Mode") {
                        AppDelegate.current?.showBeginnerMode()
                    }
                    .controlSize(.small)
                }
                LabeledContent("Show app icon") {
                    Picker("Show app icon", selection: $settings.appIconVisibility) {
                        ForEach(AppIconVisibility.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().pickerStyle(.menu).fixedSize()
                }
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
                    if let resumeVoice = blockedVoiceDownload, !download.isUnderWay {
                        InlineDownloadModeBar(
                            settings: settings,
                            targetLabel: download.model.label,
                            onContinue: {
                                blockedVoiceDownload = nil
                                resumeVoice()
                            },
                            onDismiss: { blockedVoiceDownload = nil }
                        )
                    }
                    Row(download.model.label, note: "Download this English voice from Hugging Face, then choose to use it for English replies offline.") {
                        if download.state == .installed {
                            HStack {
                                Switch("Use downloaded voice", isOn: $settings.localUseDownloadedVoice)
                                Button("Download Again") {
                                    if settings.effectiveSecurityProfile.allowsDirectModelDownloads {
                                        blockedVoiceDownload = nil
                                        download.repair()
                                    } else {
                                        blockedVoiceDownload = { download.repair() }
                                    }
                                }.controlSize(.small)
                            }
                        }
                        else if download.isUnderWay { HStack(spacing: 6) { Button("Pause") { download.pause() }.controlSize(.small); Button("Cancel") { download.cancel() }.controlSize(.small) } }
                        else {
                            Button("\(download.hasPartials ? "Continue Download" : "Download") (\(DownloadSection.text(download.total)))") {
                                if settings.effectiveSecurityProfile.allowsDirectModelDownloads {
                                    blockedVoiceDownload = nil
                                    download.start()
                                } else {
                                    blockedVoiceDownload = { download.start() }
                                }
                            }.controlSize(.small).disabled(download.blocked != nil)
                        }
                    }
                    if download.isUnderWay { ModelProgress(download: download).font(.caption) }
                    else if download.state != .installed, let note = download.blocked.map(DownloadSection.text) ?? DownloadSection.note(download) { Text(note).font(.caption).foregroundStyle(.secondary) }
                    if download.state != .installed, let url = download.model.files.first?.url ?? download.model.repositoryURL { DownloadSourceLink(url: url) }
                }
            }
        }
        .task { login = await LoginItem.fresh(); supervisor.runtimePacks.refreshAsync() }
        .onReturn { Task { login = await LoginItem.fresh() } }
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
                    Text("Venice, Boundless, Surplus, Arc, OpenGradient, Taskmarket, POIDH, Arkhai, IMD · exported via encrypted .cloakvault v1.").font(.caption).foregroundStyle(.secondary)
                }
            }
            LabeledContent {
                HStack(spacing: 8) {
                    StatusPill(evmShielded.0, evmShielded.1)
                    Button("Open…") { AppDelegate.current?.showShieldedWallet(rail: .privacyPools) }.controlSize(.small)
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
                    Button("Open…") { AppDelegate.current?.showShieldedWallet(rail: .zcash) }.controlSize(.small)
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

private struct UpdatesSection: View {
    let updates: Updates; let profile: SecurityProfile
    @State private var checks: Bool
    init(updates: Updates, profile: SecurityProfile) {
        self.updates = updates; self.profile = profile
        _checks = State(initialValue: updates.checksAutomatically)
    }

    var body: some View {
        let disabledReason = updates.updatesAvailabilityReason, avail = updates.availability
        let channel = AppSettings.standard.updateChannel
        Section {
            TimelineView(.periodic(from: .now, by: 15)) { ctx in
                HStack(spacing: 12) {
                    ZStack(alignment: .bottomTrailing) {
                        Image(nsImage: NSApp.applicationIconImage).resizable().interpolation(.high).frame(width: 38, height: 38).clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                        statusBadge(avail.status).offset(x: 3, y: 3)
                    }.accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(statusTitle(avail.status)).font(.callout.weight(.semibold))
                        Text(SparkleAppcast.versionSummaryLine(
                            installed: updates.currentVersion,
                            isBetaChannel: channel == .beta,
                            latestStable: avail.latestStableVersion,
                            isCheckingStable: avail.isCheckingStableVersion,
                            stableCheckFailed: avail.stableCheckFailed
                        ))
                        .font(.caption.weight(.medium))
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        if let subtitle = statusSubtitle(avail.status, lastCheckedAt: avail.lastCheckedAt, now: ctx.date) {
                            Text(subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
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
                    case .error:
                        Button("Try Again") { updates.checkInline() }
                            .controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()).fixedSize()
                            .disabled(disabledReason != nil)
                            .tip(disabledReason ?? "Retry checking for signed Cloak updates.")
                    default:
                        Button("Check for Updates") { updates.checkInline() }
                            .controlSize(.small).buttonStyle(.bordered).clipShape(Capsule()).fixedSize()
                            .disabled(disabledReason != nil)
                            .tip(disabledReason ?? "Check for signed Cloak updates.")
                    }
                }.padding(.vertical, 3)
            }
            .id(GeneralPane.updatesAnchor)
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
        .onAppear { updates.refreshLatestStableIfNeeded() }
        .onChange(of: profile) { _, _ in checks = updates.checksAutomatically }
        .onChange(of: AppSettings.standard.offlineSessionEnforced) { _, _ in checks = updates.checksAutomatically }
        .onReturn { checks = updates.checksAutomatically; updates.refreshLatestStableIfNeeded() }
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
        case .error: "Update check failed"; case .idle: "Cloak Updates"
        }
    }
    private func statusSubtitle(_ status: UpdateAvailability.Status, lastCheckedAt: Date?, now: Date) -> String? {
        switch status {
        case .switching: return "Waiting for the previous update to finish before checking again."
        case .checking: return nil
        case .available(_, let channel): return "\(channel.title) update ready"
        case .paused(let p): return p == "Offline session" ? "End Strict Offline Session to check over HTTPS." : "Switch Connections to All modes to check over HTTPS."
        case .devBuild: return "Release Cloak.app updates independently."
        case .error(let msg): return msg
        case .upToDate, .idle:
            guard let lastCheckedAt else { return nil }
            let elapsed = max(0, Int(now.timeIntervalSince(lastCheckedAt)))
            if elapsed < 10 { return "Last checked now" }
            if elapsed < 60 { return "Last checked \(elapsed) seconds ago" }
            let mins = elapsed / 60; if mins < 60 { return "Last checked \(mins) \(mins == 1 ? "minute" : "minutes") ago" }
            let hrs = mins / 60; return hrs < 24 ? "Last checked \(hrs) \(hrs == 1 ? "hour" : "hours") ago" : "Last checked \(lastCheckedAt.formatted(date: .abbreviated, time: .shortened))"
        }
    }
}
