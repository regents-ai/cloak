import CloakAntseed
import CloakChat
import CloakControl
import SwiftUI

/// The Antseed tab in Work: setup, wallet, Colony · Network · Use · Serve · ANTS, and every press's result.
struct AntseedView: View {
    enum Tab: String, CaseIterable, Identifiable { case colony = "Colony", market = "Network", use = "Use", serve = "Serve", ants = "ANTS"; var id: Self { self } }
    private struct LoadKey: Equatable { var tab: Tab?; var wallet: AntseedMode.Wallet }

    struct Navigation {
        var tab = Tab.colony
        var network = AntseedMarketSection.Browser()
        var selection: AntseedMarket.Offering.Key?
    }

    let mode: AntseedMode; let settings: AppSettings
    @Binding var navigation: Navigation
    @State private var confirming: AntseedConfirm?
    @State private var refreshID = UUID()

    private var allowed: Bool { settings.securityProfile.allowsCloudIntegrations }
    private var ready: Bool { if case .ready = mode.setup { true } else { false } }

    private var chatModelID: String? {
        guard let saved = settings.externalLocalSelection else { return nil }
        return AntseedLocalModel(server: saved.serverName, baseURL: saved.baseURL.absoluteString, model: saved.modelID).id
    }

    var body: some View {
        let tab = navigation.tab
        let browsing = allowed && (tab == .market || (tab == .use && navigation.selection != nil))
        Form {
            AntseedHeader()
            if Places.isDev {
                Section {
                    Label("Cloak Dev uses this Mac's real Antseed wallet and settings. Payments, staking and serving here are real.", systemImage: "exclamationmark.triangle.fill")
                        .font(.callout).foregroundStyle(.orange)
                }
            }
            if !allowed {
                Section {
                    HStack(spacing: 8) {
                        Label("\(settings.securityProfile.title) keeps Cloak off Antseed. Choose \(SecurityProfile.privateCloud.title) in Settings → General → Connections to use it.", systemImage: settings.securityProfile.symbol)
                            .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("Open Settings") { AppDelegate.current?.showSettings(on: .general) }.controlSize(.small)
                    }
                }
            }
            if allowed {
                Section {
                    let views = Picker("View", selection: $navigation.tab) {
                        ForEach(Tab.allCases) { Text($0.rawValue).tag($0) }
                    }.accessibilityIdentifier("antseed.tabs")
                    ViewThatFits(in: .horizontal) {
                        views.pickerStyle(.segmented).labelsHidden()
                        views.pickerStyle(.menu)
                    }
                    if tab != .colony && tab != .market && ready {
                        LabeledContent("Wallet") { AntseedWalletValue(mode: mode) }
                    }
                }
            }
            if !allowed || !ready {
                let roles = AntseedMode.Role.allCases.filter { mode.owns($0) }
                if !roles.isEmpty {
                    Section("Started by Cloak") {
                        ForEach(roles, id: \.self) { role in
                            let state = mode.state(of: role)
                            LabeledContent(role.rawValue.capitalized) {
                                HStack {
                                    StatusPill(state)
                                    Button("Stop", role: .destructive) { Task { await mode.stop(role) } }
                                        .disabled(state == .stopping)
                                }
                            }
                        }
                    }
                }
            }
            if (allowed && tab == .colony) || (!allowed && mode.colony.active) {
                AntseedColonySection(mode: mode, chatModelID: chatModelID, openModels: {
                    AppDelegate.current?.openLocalModels(returnTo: .init(sphere: .localWork, label: "Antseed"))
                }, openChat: {
                    if chatModelID == mode.colony.session?.model.id { AppDelegate.current?.openNewChat(mode: .llama) }
                })
            } else if allowed && tab == .market {
                AntseedMarketSection(mode: mode, choose: { offer in
                    navigation.selection = offer
                    refreshID = UUID()
                    navigation.tab = .use
                }, browser: $navigation.network, refresh: { refreshID = UUID() })
            } else if allowed && tab == .use {
                AntseedUseSection(mode: mode, selection: $navigation.selection, back: { navigation.tab = .market }) { confirming = $0 }
            } else if allowed && !ready {
                AntseedSetupSection(mode: mode)
            } else if allowed && tab == .serve {
                AntseedServeSection(mode: mode) { confirming = $0 }
            } else if allowed && tab == .ants {
                AntseedAntsSection(mode: mode) { confirming = $0 }
            }
            if !mode.activity.isEmpty { AntseedActivitySection(entries: mode.activity) }
        }
        .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
        .textSelection(.enabled)
        .onAppear { mode.open() }
        .onDisappear { confirming = nil; mode.close() }
        .onChange(of: tab) { confirming = nil }
        .onChange(of: mode.wallet) { confirming = nil }
        .onChange(of: mode.positions) { if tab == .ants { confirming = nil } }
        .onChange(of: mode.pools) { if tab == .ants { confirming = nil } }
        .onChange(of: mode.ants?.wallet) { if tab == .ants { confirming = nil } }
        .onChange(of: mode.setup) { confirming = nil }
        .onChange(of: settings.securityProfile) { confirming = nil }
        .task(id: allowed && tab == .colony) {
            if allowed && tab == .colony { await mode.colony.checkInstallation() }
        }
        .task(id: browsing ? refreshID : nil) {
            if browsing { await mode.refreshMarket() }
        }
        .task(id: LoadKey(tab: ready && allowed ? tab : nil, wallet: mode.wallet)) {
            switch ready && allowed ? tab : nil {
            case .use: await mode.refreshBalance()
            case .ants: await mode.refreshAnts()
            case .market, .colony, .serve, nil: break
            }
        }
        .confirmationDialog(confirming?.title ?? "", isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }), presenting: confirming) { item in
            Button(item.button, role: item.destructive ? .destructive : nil) { Task { await mode.press(item.action, title: item.done, reason: item.reason) } }
        } message: { Text($0.message) }
    }
}

/// One value-moving press, waiting for the person's yes. Touch ID or the Mac password follows inside `press`.
struct AntseedConfirm: Identifiable {
    let id = UUID(); let title, message, button: String; let action: AntseedAction; let reason: String; var destructive = false
    /// The Activity title: the dialog's question as a statement ("Claim rewards?" → "Claim rewards").
    var done: String { title.hasSuffix("?") ? String(title.dropLast()) : title }
}

enum AntseedFormat {
    static func usd(_ value: Double) -> String { value.formatted(.currency(code: "USD").precision(.fractionLength(2...6))) }
    static func price(_ input: Double, _ output: Double) -> String { "\(usd(input)) / \(usd(output)) per 1M tokens" }
    static func token(_ base: String?, _ symbol: String) -> String { base.map { "\(Antseed.units($0, decimals: 18, places: 18)) \(symbol)" } ?? "—" }
}

private struct AntseedHeader: View {
    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                let title = Label("Antseed", systemImage: "leaf.fill")
                    .font(.title2.weight(.semibold)).tint(.green)
                let links = HStack(spacing: 6) {
                    ExternalPillLink(title: "antseed.com", url: Antseed.site, tip: "Open antseed.com") { EmptyView() }
                    ExternalPillLink(title: "GitHub", url: Antseed.sourcePage, tip: "Open Antseed on GitHub") { EmptyView() }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { title; Spacer(); links }
                    VStack(alignment: .leading, spacing: 8) { title; links }
                }
                Text("Share a model with a Colony pool or use the peer marketplace.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(.vertical, 2)
        }
    }
}

struct AntseedSetupSection: View {
    let mode: AntseedMode
    var body: some View {
        Section("Setup") {
            switch mode.setup {
            case .missing:
                status(StatusPill("Not installed", .off))
                Text("Antseed is a separate install. It needs Node.js 20 or newer. Run this in Terminal, then check again.").font(.callout)
                install(Antseed.installCommand)
            case .outdated(let version):
                status(StatusPill("Update needed", .attention))
                Text("Version \(version) is installed. Cloak needs \(Antseed.oldest.map(String.init).joined(separator: ".")) or newer. Run this in Terminal, then check again.").font(.callout)
                install(Antseed.updateCommand)
            case .unreadable(let failure):
                status(StatusPill("Can't start", .blocked))
                if let detail = failure.detail { Text(detail).font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                Text("Reinstall Antseed in Terminal, then check again.").font(.callout)
                install(Antseed.installCommand)
            case .checking, .ready:
                LabeledContent("Antseed") { ProgressView().controlSize(.small).accessibilityLabel("Checking") }
            }
        }
    }

    private func status(_ pill: StatusPill) -> some View {
        LabeledContent("Antseed") { HStack(spacing: 8) { pill; Button("Check Again") { Task { await mode.recheck() } }.controlSize(.small) } }
    }

    @ViewBuilder private func install(_ command: String) -> some View {
        Copyable(text: command)
        VStack(alignment: .leading, spacing: 4) { DownloadSourceLink(url: Antseed.packagePage); DownloadSourceLink(url: Antseed.sourcePage) }
    }
}

private struct AntseedWalletValue: View {
    let mode: AntseedMode
    var body: some View {
        switch mode.wallet {
        case .ready(let address):
            HStack(spacing: 4) { Text(ShieldedWalletAddress.short(address)).monospaced().tip(address).accessibilityLabel(address); CopyButton("Copy Address", text: address) }
        case .missing: note(Text("No wallet yet"), "Antseed makes one when you first press Start.")
        case .locked: note(StatusPill("Locked", .attention), "This wallet has a passphrase or belongs to Antseed Desktop. Cloak can't sign with it. Use Antseed Desktop or Terminal to pay with it.")
        case .unknown:
            if mode.readingWallet { ProgressView().controlSize(.small).accessibilityLabel("Reading wallet") }
            else { AntseedFailureRow(failure: AntseedFailure("Couldn’t read wallet")) { Task { await mode.recheck() } } }
        }
    }

    private func note(_ head: some View, _ words: String) -> some View {
        VStack(alignment: .trailing, spacing: 2) { head; Text(words).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true) }
    }
}

private struct AntseedActivitySection: View {
    let entries: [AntseedMode.Entry]
    var body: some View {
        Section("Activity") {
            ForEach(entries) { entry in
                VStack(alignment: .leading, spacing: 4) {
                    if case .ready(let owner) = entry.owner { Text(ShieldedWalletAddress.short(owner)).font(.caption).tip(owner) }
                    if entry.lines.isEmpty { label(entry) } else {
                        DisclosureGroup {
                            Text(entry.lines.joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        } label: { label(entry) }
                    }
                    ForEach(entry.transactions, id: \.self) { DownloadSourceLink(url: $0) }
                }
            }
        }
    }

    private func label(_ entry: AntseedMode.Entry) -> some View {
        HStack(spacing: 8) {
            Text(entry.title).fontWeight(.medium)
            Text(entry.startedAt, style: .time).font(.caption).foregroundStyle(.secondary)
            Spacer(minLength: 8)
            StatusPill(entry.state)
        }
    }
}

extension StatusPill {
    init(_ state: AntseedMode.Entry.State) {
        switch state { case .running: self.init("Working", .working); case .succeeded: self.init("Done", .ready); case .failed: self.init("Failed", .blocked) }
    }

    init(_ run: AntseedMode.Run) {
        switch run {
        case .off: self.init("Off", .off); case .starting: self.init("Starting", .working); case .on: self.init("On", .ready)
        case .stopping: self.init("Stopping", .working); case .outside: self.init("Running elsewhere", .ready); case .failed: self.init("Failed", .blocked)
        }
    }
}

/// The newest matching press, shown beside the button that started it.
struct AntseedPressPill: View {
    let mode: AntseedMode; let matches: (AntseedAction) -> Bool
    var body: some View { if let entry = mode.activity.first(where: { $0.owner == mode.wallet && matches($0.action) }) { StatusPill(entry.state) } }
}

struct AntseedProcessRow: View {
    let mode: AntseedMode
    let role: AntseedMode.Role
    var canStart = true
    let start: () -> Void

    var body: some View {
        let state = mode.state(of: role)
        let verb = role == .dashboard ? "Open" : "Start"
        LabeledContent(role == .dashboard ? "Dashboard" : "Antseed") {
            TMFlowLayout(spacing: 8) {
                if role == .seller && state == .on && mode.sellerStatus?.health?.running != true {
                    StatusPill("Process only", .attention)
                } else { StatusPill(state) }
                if role == .seller && mode.servingActive && mode.sellerPaymentsOff { StatusPill("Payments off", .off) }
                switch state {
                case .off: Button(verb, action: start).buttonStyle(.cloakProminent).disabled(!canStart)
                case .starting, .on: Button("Stop") { Task { await mode.stop(role) } }
                case .stopping, .outside, .failed: EmptyView()
                }
            }.controlSize(.small)
        }
        if case .failed(let failure) = state {
            if mode.owns(role) {
                AntseedFailureRow(failure: failure, action: "Retry Stop") { Task { await mode.stop(role) } }
            } else { AntseedFailureRow(failure: failure, action: verb + " Again", retry: start).disabled(!canStart) }
        }
    }
}

struct AntseedFailureRow: View {
    let failure: AntseedFailure; var action = "Try Again"; let retry: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            let button = Button(action, action: retry).controlSize(.small)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { StatusPill(failure.words, .blocked); Spacer(minLength: 8); button }
                HStack(spacing: 8) { Text(failure.words).fixedSize(horizontal: false, vertical: true); button }
            }
            if let detail = failure.detail { Text(detail).font(.caption.monospaced()).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
    }
}

struct AntseedLog: View {
    let lines: [String]
    @State private var open = false
    var body: some View {
        if !lines.isEmpty {
            DisclosureHeader(title: "Log", isExpanded: $open, secondaryTitle: true) { CopyButton("Copy Log", text: lines.joined(separator: "\n")) }
            if open {
                ScrollView { Text(lines.joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: 180).padding(8).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        }
    }
}

struct AntseedBullets: View {
    let lines: [String]
    init(_ lines: [String]) { self.lines = lines }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(lines, id: \.self) { line in HStack(alignment: .firstTextBaseline, spacing: 6) { Text("•"); Text(line).fixedSize(horizontal: false, vertical: true) } }
        }.font(.caption).foregroundStyle(.secondary)
    }
}
