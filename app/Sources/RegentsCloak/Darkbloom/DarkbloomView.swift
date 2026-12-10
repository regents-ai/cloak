#if DARKBLOOM
import AppKit
import CloakChat
import CloakControl
import CloakDarkbloom
import CloakSupervisor
import SwiftUI

struct DarkbloomView: View {
    static func window(_ mode: DarkbloomMode) -> NSWindow {
        let window = ClosingWindow(contentRect: NSRect(x: 0, y: 0, width: CloakWindowMinSize.darkbloomDefaultWidth, height: CloakWindowMinSize.darkbloomDefaultHeight), styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Darkbloom Earn"
        let content = NSHostingController(rootView: DarkbloomView(mode: mode))
        content.sizingOptions = []
        window.contentViewController = content
        window.enforceMinimumContentSize(NSSize(width: CloakWindowMinSize.darkbloomWidth, height: CloakWindowMinSize.darkbloomHeight))
        window.setContentSize(NSSize(width: CloakWindowMinSize.darkbloomDefaultWidth, height: CloakWindowMinSize.darkbloomDefaultHeight))
        window.setFrameAutosaveName("sh.regents.cloak.window.serving")
        return window
    }

    let mode: DarkbloomMode
    @Bindable var settings: AppSettings = .standard
    var embedded = false
    var isVisible = true
    @State private var confirmingStart = false
    @State private var pendingMode: DarkbloomMode.ServingMode?
    @State private var cancellingOp: String?
    @State private var removingModel: DarkbloomSnapshot.Model?
    @State private var flashDownload = false
    @State private var flashTask: Task<Void, Never>?

    var body: some View {
        Group {
            if mode.state == .unsupported {
                ContentUnavailableView("Needs macOS 27", systemImage: "exclamationmark.triangle",
                    description: Text("Darkbloom runs on macOS 27 or later. Update in System Settings → General → Software Update."))
            } else {
                Form {
                    if Places.isDev {
                        Section {
                            Label("Cloak Dev shares your Mac's live Darkbloom service. Starting, stopping or switching models here changes it.", systemImage: "exclamationmark.triangle.fill")
                                .font(.callout).foregroundStyle(.orange)
                        }
                    }
                    DarkbloomBrandHeader()
                    if !settings.securityProfile.allowsNetworkServing && !mode.connected {
                        Section {
                            Label("\(settings.securityProfile.title) turns off Darkbloom Earn. Choose \(SecurityProfile.privateCloud.title) in Settings → General to earn.", systemImage: settings.securityProfile.symbol)
                                .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    if mode.connected {
                        DarkbloomServingSection(mode: mode, settings: settings, onSelectMode: selectServingMode)
                        if !mode.changes.isEmpty { DarkbloomCurrentSetupSection(changes: mode.changes) }
                        DarkbloomModelsSection(mode: mode, idleMaxRAMGB: settings.servingIdleMaxRAMGB, flashDownload: flashDownload,
                                               onRequestSwitch: requestModelSwitch, onRequestCancelDownload: { cancellingOp = $0 })
                        DarkbloomResourceLimitsSection(settings: settings, mode: mode)
                        DarkbloomMonitorSection(mode: mode, idleMaxRAMGB: settings.servingIdleMaxRAMGB)
                        DarkbloomQoSSection(settings: settings, mode: mode)
                        if let endpoint = mode.snapshot?.endpoint { DarkbloomLocalAPISection(mode: mode, endpoint: endpoint) }
                        DarkbloomDetailsSection(mode: mode, onRequestRemoveModel: { removingModel = $0 })
                    } else {
                        DarkbloomSetupSection(mode: mode)
                        DarkbloomResourceLimitsSection(settings: settings, mode: mode)
                    }
                    DarkbloomNetworksSection()
                }
                .formStyle(.grouped).scrollContentBackground(.hidden).contentMargins(.top, 8, for: .scrollContent)
            }
        }
        .frame(minWidth: embedded ? nil : 500, minHeight: embedded ? nil : 520)
        .textSelection(.enabled)
        .onChange(of: isVisible, initial: true) { _, visible in
            guard embedded else { return }
            if visible { mode.open() } else { flashTask?.cancel(); mode.close() }
        }
        .onDisappear { flashTask?.cancel(); if embedded { mode.close() } }
        .confirmationDialog("Change Serving", isPresented: $confirmingStart) {
            Button(pendingMode == nil ? "Switch Model" : "Apply") {
                if let target = pendingMode { mode.setServingMode(target) } else { mode.start() }
                pendingMode = nil
            }
        } message: { Text(confirmed.map(\.start).joined(separator: " ")) }
        .confirmationDialog("Cancel Download", isPresented: Binding(get: { cancellingOp != nil }, set: { if !$0 { cancellingOp = nil } }), presenting: cancellingOp) { opID in
            Button("Cancel Download", role: .destructive) { mode.cancelDownload(opID) }
            Button("Keep Downloading", role: .cancel) {}
        } message: { _ in Text("Darkbloom stops downloading the model.") }
        .confirmationDialog("Remove \(removingModel?.displayName ?? "Model")", isPresented: Binding(get: { removingModel != nil }, set: { if !$0 { removingModel = nil } }), presenting: removingModel) { target in
            Button("Remove Model", role: .destructive) { mode.removeModel(target.id) }
        } message: { _ in Text("Darkbloom deletes it from this Mac. Serving it again means downloading it again.") }
    }

    private func pulseDownloadButton() {
        flashTask?.cancel()
        flashTask = Task {
            for _ in 0..<2 {
                flashDownload = true; try? await Task.sleep(for: .milliseconds(220)); guard !Task.isCancelled else { return }
                flashDownload = false; try? await Task.sleep(for: .milliseconds(160)); guard !Task.isCancelled else { return }
            }
        }
    }

    private func requestModelSwitch() {
        pendingMode = nil
        if mode.changes.isEmpty { mode.start() } else { confirmingStart = true }
    }

    private func selectServingMode(_ target: DarkbloomMode.ServingMode) {
        guard target != mode.servingMode else { return }
        if target != .off, mode.recommended?.downloaded != true { mode.setServingMode(target); pulseDownloadButton(); return }
        if target == .off { mode.setServingMode(.off); return }
        pendingMode = target
        if mode.isOn, !confirmed.isEmpty { confirmingStart = true } else { pendingMode = nil; mode.setServingMode(target) }
    }

    private var confirmed: [DarkbloomMode.Change] { pendingMode == nil ? mode.changes : mode.changes.filter { $0 != .network } }
}

private struct DarkbloomSetupSection: View {
    let mode: DarkbloomMode
    private static let runtimeBullets = [
        "Runs Darkbloom's installer script from api.darkbloom.dev into ~/.darkbloom, then verifies the installed binary is signed by developer team SLDQ2GJ6TL before Cloak talks to it.",
        "Starts Darkbloom's local control service, but serves nothing until you choose My apps or Earn.",
        "Closing this window cancels an install or update in progress.",
    ]
    private static let connectBullets = [
        "Starts Darkbloom's local control service on this Mac.",
        "Nothing is served until you choose My apps or Earn.",
    ]

    var body: some View {
        Section("Setup") {
            LabeledContent {
                switch mode.state {
                case .notSetUp:
                    HStack(spacing: 8) {
                        Text("From darkbloom.dev").foregroundStyle(.secondary)
                        Button("Install") { mode.install() }.buttonStyle(.cloakProminent).controlSize(.small)
                    }
                case .needsUpdate(let version):
                    HStack(spacing: 8) {
                        StatusPill("Update needed", .attention).tip("Darkbloom \(version) is installed; Cloak requires 0.10.16 or later.")
                        Button("Update") { mode.install(updating: true) }.buttonStyle(.cloakProminent).controlSize(.small)
                    }
                case .installing(let step):
                    HStack(spacing: 8) {
                        ProgressView(value: Double(step), total: 5).frame(width: 110)
                            .accessibilityLabel(mode.installingUpdate ? "Updating" : "Installing").accessibilityValue("Step \(step) of 5")
                        Text(step == 0 ? "Starting…" : "Step \(step)/5").font(.callout).foregroundStyle(.secondary).monospacedDigit()
                    }
                case .notConnected:
                    HStack(spacing: 6) {
                        StatusPill("Not connected", .off)
                        InfoButton("About Connect", hint: Self.connectBullets.joined(separator: " ")) { BulletNote(bullets: Self.connectBullets) }
                        Button("Connect") { mode.connect() }.buttonStyle(.cloakProminent).controlSize(.small)
                    }
                case .failed(let failure):
                    HStack(spacing: 2) {
                        DarkbloomFailureBadge(failure: failure)
                        SymbolButton("Try Again", symbol: "arrow.clockwise") { mode.open() }.overhanging()
                    }
                default: StatusPill("Checking", .working)
                }
            } label: {
                HStack(spacing: 2) {
                    Text("Runtime")
                    InfoButton("About Runtime", hint: Self.runtimeBullets.joined(separator: " ")) { BulletNote("Darkbloom Runtime", bullets: Self.runtimeBullets) }
                }
            }
        }
    }
}

struct DarkbloomFailureBadge: View {
    let failure: DarkbloomFailure
    var body: some View {
        HStack(spacing: 2) {
            StatusPill(failure.words, .blocked)
            if let detail = failure.detail { InfoButton("About \(failure.words)", note: detail) }
        }
    }
}

private struct DarkbloomResourceLimitsSection: View {
    @Bindable var settings: AppSettings
    let mode: DarkbloomMode

    private static let inUseComputeOptions = [(0, "Paused"), (25, "25%"), (50, "50%"), (100, "100%")]
    private static let inUseBinaryOptions = [(0, "Paused"), (100, "Serve")]
    private static let idleComputeOptions = [(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")]
    private static let idleMinutesOptions = [2, 5, 10, 15, 30]
    private var inUseBinaryBinding: Binding<Int> {
        Binding(get: { settings.servingInUseComputePercent > 0 ? 100 : 0 }, set: {
            settings.servingInUseComputePercent = $0
            if $0 > 0, settings.servingInUseMaxRAMGB == 0 { settings.servingInUseMaxRAMGB = effectiveInUseRAMGB }
            mode.evaluateQoS()
        })
    }

    private var totalRAMGB: Int { max(8, Int(ProcessInfo.processInfo.physicalMemory / 1_073_741_824)) }
    private var maxRAMCapGB: Int {
        let hw = ServingQoS.maxConfigurableRAMGB(totalRAMGB: totalRAMGB)
        if let pin = mode.snapshot?.memory.pinBudgetGb, pin >= 4 { return min(hw, max(4, (Int(pin) / 2) * 2)) }
        return hw
    }
    private var effectiveIdleRAMGB: Int {
        let raw = settings.servingIdleMaxRAMGB > 0 ? settings.servingIdleMaxRAMGB : min(maxRAMCapGB, ServingQoS.defaultIdleMaxRAMGB(totalRAMGB: totalRAMGB))
        return max(4, min(maxRAMCapGB, raw))
    }
    private var effectiveInUseRAMGB: Int {
        let raw = settings.servingInUseMaxRAMGB > 0 ? settings.servingInUseMaxRAMGB : ServingQoS.defaultInUseMaxRAMGB(totalRAMGB: totalRAMGB)
        return max(4, min(effectiveIdleRAMGB, raw))
    }
    private var idleRAMBinding: Binding<Double> {
        Binding(get: { Double(effectiveIdleRAMGB) }, set: {
            let rounded = max(4, min(maxRAMCapGB, Int(($0 / 2.0).rounded()) * 2))
            settings.servingIdleMaxRAMGB = rounded
            if settings.servingInUseMaxRAMGB > rounded { settings.servingInUseMaxRAMGB = rounded }
            mode.evaluateQoS()
        })
    }
    private var inUseRAMBinding: Binding<Double> {
        Binding(get: { Double(effectiveInUseRAMGB) }, set: {
            settings.servingInUseMaxRAMGB = max(4, min(max(4, effectiveIdleRAMGB), Int(($0 / 2.0).rounded()) * 2))
            mode.evaluateQoS()
        })
    }
    private var activeExceedsSelectedModel: Double? {
        guard settings.servingInUseComputePercent > 0, let gb = mode.selectedModelMemoryGB, gb > Double(effectiveInUseRAMGB) else { return nil }
        return gb
    }

    var body: some View {
        let inUsePaused = settings.servingInUseComputePercent == 0
        let inUseUpper = Double(max(4, effectiveIdleRAMGB)), idleUpper = Double(max(8, maxRAMCapGB))

        Section {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Label("In Use", systemImage: "laptopcomputer").font(.subheadline.weight(.semibold))
                    Spacer(minLength: 0)
                    if inUsePaused { StatusPill("Network paused", .off) }
                    else { Text(mode.supportsComputeCap ? "Up to \(settings.servingInUseComputePercent)% · \(effectiveInUseRAMGB) GB" : "Active · \(effectiveInUseRAMGB) GB RAM").font(.caption).foregroundStyle(.secondary).monospacedDigit() }
                }
                LabeledContent(mode.supportsComputeCap ? "Max Compute" : "While Active") {
                    if mode.supportsComputeCap {
                        Picker("In-Use Compute", selection: $settings.servingInUseComputePercent) { ForEach(Self.inUseComputeOptions, id: \.0) { Text($0.1).tag($0.0) } }
                            .pickerStyle(.segmented).labelsHidden().frame(width: 248)
                            .onChange(of: settings.servingInUseComputePercent) { _, v in if v > 0, settings.servingInUseMaxRAMGB == 0 { settings.servingInUseMaxRAMGB = effectiveInUseRAMGB }; mode.evaluateQoS() }
                    } else {
                        Picker("In-Use Serving", selection: inUseBinaryBinding) { ForEach(Self.inUseBinaryOptions, id: \.0) { Text($0.1).tag($0.0) } }
                            .pickerStyle(.segmented).labelsHidden().frame(width: 170)
                    }
                }
                LabeledContent("Max RAM") {
                    if inUsePaused { Text("0 GB, paused in use").font(.callout).foregroundStyle(.secondary).monospacedDigit() }
                    else {
                        HStack(spacing: 10) {
                            Slider(value: inUseRAMBinding, in: 4...max(4, inUseUpper), step: 2).frame(width: 170).disabled(inUseUpper <= 4)
                                .accessibilityLabel("Max RAM").accessibilityValue("\(effectiveInUseRAMGB) GB")
                            Text("\(effectiveInUseRAMGB) / \(totalRAMGB) GB").font(.callout).foregroundStyle(.secondary).monospacedDigit().frame(minWidth: 74, alignment: .trailing)
                        }
                    }
                }
                if let modelGB = activeExceedsSelectedModel {
                    Label("The selected model needs \(modelGB.formatted(.number.precision(.fractionLength(1)))) GB, over your \(effectiveInUseRAMGB) GB limit in use, so Darkbloom pauses while you work and resumes when idle.", systemImage: "info.circle")
                        .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.vertical, 2)

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Label("Idle", systemImage: "moon.zzz").font(.subheadline.weight(.semibold))
                    Spacer(minLength: 0)
                    Text(mode.supportsComputeCap ? "Up to \(settings.servingIdleComputePercent)% · \(effectiveIdleRAMGB) GB" : "Up to \(effectiveIdleRAMGB) GB RAM").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
                SettingsMenuRow("Idle After", value: "\(settings.servingIdleAfterMinutes) min", selection: $settings.servingIdleAfterMinutes) {
                    ForEach(Self.idleMinutesOptions, id: \.self) { Text("\($0) min").tag($0) }
                }.onChange(of: settings.servingIdleAfterMinutes) { _, _ in mode.evaluateQoS() }
                if mode.supportsComputeCap {
                    LabeledContent("Max Compute") {
                        Picker("Idle Compute", selection: $settings.servingIdleComputePercent) {
                            ForEach(Self.idleComputeOptions, id: \.0) { Text($0.1).tag($0.0) }
                        }.pickerStyle(.segmented).labelsHidden().frame(width: 248)
                            .onChange(of: settings.servingIdleComputePercent) { _, _ in mode.evaluateQoS() }
                    }
                }
                LabeledContent("Max RAM") {
                    HStack(spacing: 10) {
                        Slider(value: idleRAMBinding, in: 4...idleUpper, step: 2).frame(width: 170)
                            .accessibilityLabel("Max RAM").accessibilityValue("\(effectiveIdleRAMGB) GB")
                        Text(settings.servingIdleMaxRAMGB == 0 ? "Auto (\(effectiveIdleRAMGB) GB)" : "\(effectiveIdleRAMGB) / \(totalRAMGB) GB")
                            .font(.callout).foregroundStyle(.secondary).monospacedDigit().frame(minWidth: 88, alignment: .trailing)
                    }
                }
            }.padding(.vertical, 2)

            if mode.resourcePolicyNeedsApply {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.2.circlepath").foregroundStyle(.tint).accessibilityHidden(true)
                    Text("Limits changed. Apply them to Darkbloom.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button("Apply") { mode.start() }.buttonStyle(.cloakProminent).controlSize(.small)
                }.padding(.vertical, 2)
            }
        } header: {
            HStack(spacing: 6) {
                Text("Limits"); Spacer(minLength: 0)
                if settings.servingIdleMaxRAMGB > 0 || settings.servingInUseComputePercent > 0 || (mode.supportsComputeCap && settings.servingIdleComputePercent < 100) || settings.servingIdleAfterMinutes != 2 {
                    Button("Reset") {
                        settings.servingInUseComputePercent = 0; settings.servingInUseMaxRAMGB = 0
                        settings.servingIdleComputePercent = 100; settings.servingIdleMaxRAMGB = 0; settings.servingIdleAfterMinutes = 2
                        mode.evaluateQoS()
                    }.buttonStyle(.borderless).font(.caption)
                }
            }
        } footer: {
            Text(mode.supportsComputeCap ? "Idle Max RAM sets which models can run on your \(totalRAMGB) GB Mac. By default, serving pauses while you use the Mac." : "Idle Max RAM sets which models can run on your \(totalRAMGB) GB Mac. Darkbloom enforces RAM caps and in-use pausing (not fractional GPU % limits).").font(.caption).foregroundStyle(.secondary)
        }
    }
}

private struct DarkbloomQoSSection: View {
    @Bindable var settings: AppSettings
    let mode: DarkbloomMode

    var body: some View {
        Section {
            Toggle("On Battery", isOn: $settings.servingPauseOnBattery).onChange(of: settings.servingPauseOnBattery) { _, _ in mode.evaluateQoS() }
            Toggle("Running Hot", isOn: $settings.servingPauseOnHighThermal).onChange(of: settings.servingPauseOnHighThermal) { _, _ in mode.evaluateQoS() }
            Toggle("Quiet Hours", isOn: $settings.servingQuietHoursEnabled).onChange(of: settings.servingQuietHoursEnabled) { _, _ in mode.evaluateQoS() }
            if settings.servingQuietHoursEnabled {
                LabeledContent("Hours") {
                    HStack(spacing: 6) {
                        hourPicker("Start", selection: $settings.servingQuietStartHour)
                        Text("to").foregroundStyle(.secondary)
                        hourPicker("End", selection: $settings.servingQuietEndHour)
                    }
                }
            }
        } header: { Text("Auto-Pause") } footer: {
            Text("Pauses network serving on battery or Low Power Mode, when the Mac runs hot, or in quiet hours while Cloak is running. Quitting Cloak stops network serving whenever any Auto-Pause rule is on.").font(.caption).foregroundStyle(.secondary)
        }
    }

    private func hourPicker(_ label: String, selection: Binding<Int>) -> some View {
        Picker(label, selection: selection) {
            ForEach(0..<24, id: \.self) { h in Text("\(h % 12 == 0 ? 12 : h % 12):00 \(h >= 12 ? "PM" : "AM")").tag(h) }
        }.labelsHidden().frame(width: 88).onChange(of: selection.wrappedValue) { _, _ in mode.evaluateQoS() }
    }
}

private struct DarkbloomNetworksSection: View {
    @State private var showSendToPrivate = false
    var body: some View {
        Section("Networks") {
            ForEach(ServingNetworkDescriptor.catalog) { network in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(network.name).fontWeight(.medium)
                        StatusPill(network.status.rawValue, network.status == .active ? .ready : .off)
                        Spacer(minLength: 0)
                        Text(network.settlement).font(.caption).foregroundStyle(.secondary)
                        Button { showSendToPrivate = true } label: { Label("Deposit into Private Funds", systemImage: "lock.shield") }
                            .controlSize(.mini).disabled(network.status != .active)
                            .tip(network.status == .active ? "2-step deposit of \(network.name) earnings into Cloak Private Funds (Step 1: public staging transfer → Step 2: shield into pool over Tor)." : "Available once \(network.name) launches.")
                    }
                    Text(network.summary).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }.padding(.vertical, 2)
            }
        }
        .sheet(isPresented: $showSendToPrivate) { SendToPrivateWalletSheet(initialSourceKind: .darkbloom) }
    }
}
#endif
