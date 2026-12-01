// Compiled only when DARKBLOOM is defined (see app/build.sh).
#if DARKBLOOM
import AppKit
import CloakControl
import CloakDarkbloom
import CloakSupervisor
import SwiftUI

/// Thin container for Darkbloom Earn: routes between Setup and the
/// isolated connected sections so 2s SSE heartbeats never invalidate
/// unrelated controls or model rows.
struct DarkbloomView: View {
    static func window(_ mode: DarkbloomMode) -> NSWindow {
        let window = ClosingWindow(
            contentRect: NSRect(x: 0, y: 0, width: 520, height: 620),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Darkbloom Earn"
        window.contentViewController = NSHostingController(rootView: DarkbloomView(mode: mode))
        window.setFrameAutosaveName("sh.regents.cloak.window.serving")
        return window
    }

    let mode: DarkbloomMode
    @Bindable var settings: AppSettings = .standard
    var embedded = false
    @State private var confirmingStart = false
    /// Target serving mode waiting on the existing-setup confirmation dialog;
    /// nil when confirming a model switch.
    @State private var pendingMode: DarkbloomMode.ServingMode?
    @State private var cancellingOp: String?
    @State private var removingModel: DarkbloomSnapshot.Model?
    @State private var flashDownload = false
    @State private var flashTask: Task<Void, Never>?

    var body: some View {
        Group {
            if mode.state == .unsupported {
                ContentUnavailableView(
                    "Needs macOS 27", systemImage: "exclamationmark.triangle",
                    description: Text("Darkbloom runs on macOS 27 or later."))
            } else {
                Form {
                    if Places.isDev {
                        Section {
                            Label(
                                "Cloak Dev shares your Mac's live Darkbloom service (~/.darkbloom). Starting, stopping, or switching models here affects the live daemon.",
                                systemImage: "exclamationmark.triangle.fill"
                            )
                            .font(.callout)
                            .foregroundStyle(.orange)
                        }
                    }
                    DarkbloomBrandHeader()
                    if !settings.securityProfile.allowsNetworkServing && !mode.connected {
                        Section {
                            Label(
                                "Darkbloom Earn is disabled with the '\(settings.securityProfile.shortTitle)' security profile. Switch to Cloud allowed in Settings → General to serve inference and earn. (Offline local models run under Local Models.)",
                                systemImage: settings.securityProfile.symbol
                            )
                            .font(.callout)
                            .foregroundStyle(.orange)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    if mode.connected {
                        DarkbloomServingSection(
                            mode: mode,
                            settings: settings,
                            onSelectMode: selectServingMode
                        )
                        if !mode.changes.isEmpty {
                            DarkbloomCurrentSetupSection(changes: mode.changes)
                        }
                        DarkbloomModelsSection(
                            mode: mode,
                            idleMaxRAMGB: settings.servingIdleMaxRAMGB,
                            flashDownload: flashDownload,
                            onRequestSwitch: requestModelSwitch,
                            onRequestCancelDownload: { cancellingOp = $0 }
                        )
                        DarkbloomResourceLimitsSection(settings: settings, mode: mode)
                        DarkbloomMonitorSection(mode: mode, idleMaxRAMGB: settings.servingIdleMaxRAMGB)
                        DarkbloomQoSSection(settings: settings, mode: mode)
                        if let endpoint = mode.snapshot?.endpoint {
                            DarkbloomLocalAPISection(mode: mode, endpoint: endpoint)
                        }
                        DarkbloomDetailsSection(
                            mode: mode,
                            onRequestRemoveModel: { removingModel = $0 }
                        )
                    } else {
                        DarkbloomSetupSection(mode: mode)
                        DarkbloomResourceLimitsSection(settings: settings, mode: mode)
                    }
                    DarkbloomNetworksSection()
                }
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .contentMargins(.top, 8, for: .scrollContent)
            }
        }
        .frame(minWidth: embedded ? nil : 500, minHeight: embedded ? nil : 520)
        .textSelection(.enabled)
        .onAppear {
            if embedded { mode.open() }
        }
        .onDisappear {
            flashTask?.cancel()
            if embedded { mode.close() }
        }
        .confirmationDialog("Change how Darkbloom serves?", isPresented: $confirmingStart) {
            Button(pendingMode == nil ? "Switch Model" : "Apply") {
                if let target = pendingMode {
                    mode.setServingMode(target)
                } else {
                    mode.start()
                }
                pendingMode = nil
            }
        } message: {
            Text(confirmed.map(\.start).joined(separator: " "))
        }
        .confirmationDialog(
            "Cancel the download?",
            isPresented: Binding(get: { cancellingOp != nil }, set: { if !$0 { cancellingOp = nil } }),
            presenting: cancellingOp
        ) { opID in
            Button("Cancel Download", role: .destructive) { mode.cancelDownload(opID) }
            Button("Keep Downloading", role: .cancel) {}
        } message: { _ in
            Text("Darkbloom stops downloading the model.")
        }
        .confirmationDialog(
            "Remove \(removingModel?.displayName ?? "the model")?",
            isPresented: Binding(get: { removingModel != nil }, set: { if !$0 { removingModel = nil } }),
            presenting: removingModel
        ) { target in
            Button("Remove Model", role: .destructive) { mode.removeModel(target.id) }
        } message: { _ in
            Text("Darkbloom deletes it from this Mac. Serving it again means downloading it again.")
        }
    }

    private func pulseDownloadButton() {
        flashTask?.cancel()
        flashTask = Task {
            for _ in 0..<2 {
                flashDownload = true
                try? await Task.sleep(for: .milliseconds(220))
                guard !Task.isCancelled else { return }
                flashDownload = false
                try? await Task.sleep(for: .milliseconds(160))
                guard !Task.isCancelled else { return }
            }
        }
    }

    private func requestModelSwitch() {
        pendingMode = nil
        if mode.changes.isEmpty { mode.start() } else { confirmingStart = true }
    }

    private func selectServingMode(_ target: DarkbloomMode.ServingMode) {
        guard target != mode.servingMode else { return }
        if target != .off, mode.recommended?.downloaded != true {
            mode.setServingMode(target)
            pulseDownloadButton()
            return
        }
        if target == .off {
            mode.setServingMode(.off)
            return
        }
        pendingMode = target
        if mode.isOn, !confirmed.isEmpty { confirmingStart = true } else {
            pendingMode = nil
            mode.setServingMode(target)
        }
    }

    private var confirmed: [DarkbloomMode.Change] {
        pendingMode == nil ? mode.changes : mode.changes.filter { $0 != .network }
    }
}

private struct DarkbloomSetupSection: View {
    let mode: DarkbloomMode

    private static let runtimeBullets = [
        "Runs Darkbloom's installer script from api.darkbloom.dev into ~/.darkbloom, then verifies the installed binary is signed by developer team SLDQ2GJ6TL before Cloak talks to it.",
        "Starts Darkbloom's local control service, but serves nothing until you choose Local Only or Network + Local.",
        "Closing this window cancels an install or update in progress.",
    ]

    private static let connectBullets = [
        "Starts Darkbloom's local control service on this Mac.",
        "Nothing is served until you choose Local Only or Network + Local.",
    ]

    var body: some View {
        Section {
            LabeledContent {
                switch mode.state {
                case .notSetUp:
                    HStack(spacing: 8) {
                        Text("From darkbloom.dev")
                            .foregroundStyle(.secondary)
                        Button("Install") { mode.install() }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                    }
                case .needsUpdate(let version):
                    HStack(spacing: 8) {
                        Label("Update needed (\(version))", systemImage: "exclamationmark.triangle.fill")
                            .symbolRenderingMode(.multicolor)
                            .tip("Darkbloom \(version) is installed; Cloak requires 0.10.16 or later.")
                        Button("Update") { mode.install(updating: true) }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                    }
                case .installing(let step):
                    HStack(spacing: 8) {
                        ProgressView(value: Double(step), total: 5)
                            .frame(width: 110)
                            .accessibilityLabel(mode.installingUpdate ? "Updating" : "Installing")
                            .accessibilityValue("Step \(step) of 5")
                        Text(step == 0 ? "Starting…" : "Step \(step)/5")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                case .notConnected:
                    HStack(spacing: 6) {
                        Text("Not connected")
                            .foregroundStyle(.secondary)
                        InfoButton("About Connect", hint: Self.connectBullets.joined(separator: " ")) {
                            BulletNote(bullets: Self.connectBullets)
                        }
                        Button("Connect") { mode.connect() }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                    }
                case .failed(let failure):
                    HStack(spacing: 2) {
                        DarkbloomFailureBadge(failure: failure)
                        SymbolButton("Try Again", symbol: "arrow.clockwise") { mode.open() }
                            .overhanging()
                    }
                default:
                    DarkbloomWorking(words: "Checking")
                }
            } label: {
                HStack(spacing: 2) {
                    Text("Runtime")
                    InfoButton("About Runtime", hint: Self.runtimeBullets.joined(separator: " ")) {
                        BulletNote("Darkbloom Runtime", bullets: Self.runtimeBullets)
                    }
                }
            }
        } header: {
            Text("Setup")
        }
    }
}

struct DarkbloomWorking: View {
    let words: String

    var body: some View {
        HStack(spacing: 6) {
            ProgressView()
                .controlSize(.small)
            Text(words)
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(words)
    }
}

struct DarkbloomFailureBadge: View {
    let failure: DarkbloomFailure

    var body: some View {
        HStack(spacing: 2) {
            Label(failure.words, systemImage: "exclamationmark.triangle.fill")
                .symbolRenderingMode(.multicolor)
            if let detail = failure.detail {
                InfoButton("About \(failure.words)", note: detail)
            }
        }
    }
}

/// Compute & unified RAM ceilings for Darkbloom Earn while this Mac is in use
/// versus when it is idle. Directly governs Darkbloom's model RAM ceiling,
/// `--me-first` / `--no-me-first` + `--me-first-idle` serving behavior, and
/// live QoS pausing when a loaded model exceeds the active-use RAM cap.
private struct DarkbloomResourceLimitsSection: View {
    @Bindable var settings: AppSettings
    let mode: DarkbloomMode

    private static let inUseComputeOptions: [(percent: Int, title: String)] = [
        (0, "Paused"),
        (25, "25%"),
        (50, "50%"),
        (100, "100%"),
    ]

    private static let idleComputeOptions: [(percent: Int, title: String)] = [
        (25, "25%"),
        (50, "50%"),
        (75, "75%"),
        (100, "100%"),
    ]

    private static let idleMinutesOptions = [2, 5, 10, 15, 30]

    private var totalRAMGB: Int {
        max(8, Int(ProcessInfo.processInfo.physicalMemory / 1_073_741_824))
    }

    private var maxRAMCapGB: Int {
        let hardwareCap = ServingQoS.maxConfigurableRAMGB(totalRAMGB: totalRAMGB)
        if let pinBudget = mode.snapshot?.memory.pinBudgetGb, pinBudget >= 4 {
            let flooredEven = max(4, (Int(pinBudget) / 2) * 2)
            return min(hardwareCap, flooredEven)
        }
        return hardwareCap
    }

    private var effectiveIdleRAMGB: Int {
        let raw = settings.servingIdleMaxRAMGB > 0
            ? settings.servingIdleMaxRAMGB
            : min(maxRAMCapGB, ServingQoS.defaultIdleMaxRAMGB(totalRAMGB: totalRAMGB))
        return max(4, min(maxRAMCapGB, raw))
    }

    private var effectiveInUseRAMGB: Int {
        let raw = settings.servingInUseMaxRAMGB > 0
            ? settings.servingInUseMaxRAMGB
            : ServingQoS.defaultInUseMaxRAMGB(totalRAMGB: totalRAMGB)
        return max(4, min(effectiveIdleRAMGB, raw))
    }

    private var idleRAMBinding: Binding<Double> {
        Binding(
            get: { Double(effectiveIdleRAMGB) },
            set: { newValue in
                let rounded = max(4, min(maxRAMCapGB, Int((newValue / 2.0).rounded()) * 2))
                settings.servingIdleMaxRAMGB = rounded
                if settings.servingInUseMaxRAMGB > rounded {
                    settings.servingInUseMaxRAMGB = rounded
                }
                mode.evaluateQoS()
            }
        )
    }

    private var inUseRAMBinding: Binding<Double> {
        Binding(
            get: { Double(effectiveInUseRAMGB) },
            set: { newValue in
                let upper = max(4, effectiveIdleRAMGB)
                let rounded = max(4, min(upper, Int((newValue / 2.0).rounded()) * 2))
                settings.servingInUseMaxRAMGB = rounded
                mode.evaluateQoS()
            }
        )
    }

    private var activeExceedsSelectedModel: Double? {
        guard settings.servingInUseComputePercent > 0,
            let modelGB = mode.selectedModelMemoryGB,
            modelGB > Double(effectiveInUseRAMGB)
        else { return nil }
        return modelGB
    }

    var body: some View {
        let inUsePaused = settings.servingInUseComputePercent == 0
        let inUseSliderUpper = Double(max(4, effectiveIdleRAMGB))
        let idleSliderUpper = Double(max(8, maxRAMCapGB))

        Section {
            // MARK: While Mac is in use
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Label("While Mac is in use", systemImage: "laptopcomputer")
                        .font(.subheadline.weight(.semibold))
                    Spacer(minLength: 0)
                    if inUsePaused {
                        Text("Network paused")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Text("Up to \(settings.servingInUseComputePercent)% · \(effectiveInUseRAMGB) GB")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                }

                LabeledContent("Max Compute") {
                    Picker("In-Use Compute", selection: $settings.servingInUseComputePercent) {
                        ForEach(Self.inUseComputeOptions, id: \.percent) { opt in
                            Text(opt.title).tag(opt.percent)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .frame(width: 248)
                    .onChange(of: settings.servingInUseComputePercent) { _, newValue in
                        if newValue > 0, settings.servingInUseMaxRAMGB == 0 {
                            settings.servingInUseMaxRAMGB = effectiveInUseRAMGB
                        }
                        mode.evaluateQoS()
                    }
                }

                LabeledContent("Max RAM") {
                    if inUsePaused {
                        Text("0 GB (paused while active)")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    } else {
                        HStack(spacing: 10) {
                            Slider(value: inUseRAMBinding, in: 4...max(4, inUseSliderUpper), step: 2)
                                .frame(width: 170)
                                .disabled(inUseSliderUpper <= 4)
                            Text("\(effectiveInUseRAMGB) / \(totalRAMGB) GB")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .monospacedDigit()
                                .frame(minWidth: 74, alignment: .trailing)
                        }
                    }
                }

                if let modelGB = activeExceedsSelectedModel {
                    Label(
                        "Selected model (\(modelGB.formatted(.number.precision(.fractionLength(1)))) GB) exceeds your \(effectiveInUseRAMGB) GB active RAM cap — Darkbloom will pause while you work and resume when idle.",
                        systemImage: "info.circle"
                    )
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.vertical, 2)

            // MARK: When Mac is idle
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Label("When Mac is idle", systemImage: "moon.zzz")
                        .font(.subheadline.weight(.semibold))
                    Spacer(minLength: 0)
                    Text("Up to \(settings.servingIdleComputePercent)% · \(effectiveIdleRAMGB) GB")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }

                LabeledContent("Idle After") {
                    Picker("Idle After", selection: $settings.servingIdleAfterMinutes) {
                        ForEach(Self.idleMinutesOptions, id: \.self) { mins in
                            Text("\(mins) min").tag(mins)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .frame(width: 110)
                    .onChange(of: settings.servingIdleAfterMinutes) { _, _ in mode.evaluateQoS() }
                }

                LabeledContent("Max Compute") {
                    Picker("Idle Compute", selection: $settings.servingIdleComputePercent) {
                        ForEach(Self.idleComputeOptions, id: \.percent) { opt in
                            Text(opt.title).tag(opt.percent)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .frame(width: 248)
                    .onChange(of: settings.servingIdleComputePercent) { _, _ in mode.evaluateQoS() }
                }

                LabeledContent("Max RAM") {
                    HStack(spacing: 10) {
                        Slider(value: idleRAMBinding, in: 4...idleSliderUpper, step: 2)
                            .frame(width: 170)
                        Text(
                            settings.servingIdleMaxRAMGB == 0
                                ? "Auto (\(effectiveIdleRAMGB) GB)"
                                : "\(effectiveIdleRAMGB) / \(totalRAMGB) GB"
                        )
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                        .frame(minWidth: 88, alignment: .trailing)
                    }
                }
            }
            .padding(.vertical, 2)

            if mode.resourcePolicyNeedsApply {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .foregroundStyle(.tint)
                    Text("Serving limits changed — apply to update the running Darkbloom service.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button("Apply") { mode.start() }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                }
                .padding(.vertical, 2)
            }
        } header: {
            HStack(spacing: 6) {
                Text("Compute & RAM Limits")
                Spacer(minLength: 0)
                if settings.servingIdleMaxRAMGB > 0 || settings.servingInUseComputePercent > 0 || settings.servingIdleComputePercent < 100 || settings.servingIdleAfterMinutes != 2 {
                    Button("Reset") {
                        settings.servingInUseComputePercent = 0
                        settings.servingInUseMaxRAMGB = 0
                        settings.servingIdleComputePercent = 100
                        settings.servingIdleMaxRAMGB = 0
                        settings.servingIdleAfterMinutes = 2
                        mode.evaluateQoS()
                    }
                    .buttonStyle(.borderless)
                    .font(.caption)
                }
            }
        } footer: {
            Text("Idle Max RAM filters which models above can run on your \(totalRAMGB) GB Mac. While in use, Cloak pauses network serving by default and automatically resumes after your idle delay.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }
}

/// Smart Mac QoS guardrails (battery, thermal pressure, quiet hours) for network serving.
private struct DarkbloomQoSSection: View {
    @Bindable var settings: AppSettings
    let mode: DarkbloomMode

    var body: some View {
        Section {
            Toggle("Pause on battery or Low Power Mode", isOn: $settings.servingPauseOnBattery)
                .onChange(of: settings.servingPauseOnBattery) { _, _ in mode.evaluateQoS() }
            Toggle("Pause if Mac runs hot", isOn: $settings.servingPauseOnHighThermal)
                .onChange(of: settings.servingPauseOnHighThermal) { _, _ in mode.evaluateQoS() }
            Toggle("Quiet hours schedule", isOn: $settings.servingQuietHoursEnabled)
                .onChange(of: settings.servingQuietHoursEnabled) { _, _ in mode.evaluateQoS() }
            if settings.servingQuietHoursEnabled {
                LabeledContent("Pause window") {
                    HStack(spacing: 6) {
                        Picker("Start", selection: $settings.servingQuietStartHour) {
                            ForEach(0..<24, id: \.self) { hour in
                                Text(Self.formatHour(hour)).tag(hour)
                            }
                        }
                        .labelsHidden()
                        .frame(width: 88)
                        .onChange(of: settings.servingQuietStartHour) { _, _ in mode.evaluateQoS() }
                        Text("to")
                            .foregroundStyle(.secondary)
                        Picker("End", selection: $settings.servingQuietEndHour) {
                            ForEach(0..<24, id: \.self) { hour in
                                Text(Self.formatHour(hour)).tag(hour)
                            }
                        }
                        .labelsHidden()
                        .frame(width: 88)
                        .onChange(of: settings.servingQuietEndHour) { _, _ in mode.evaluateQoS() }
                    }
                }
            }
        } header: {
            Text("Mac Guardrails")
        } footer: {
            Text("Event-driven OS guardrails stay active even when Settings is closed — pausing network serving automatically on battery, Low Power Mode, thermal pressure, or quiet hours, and resuming once clear.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private static func formatHour(_ hour: Int) -> String {
        let normalized = ((hour % 24) + 24) % 24
        let suffix = normalized >= 12 ? "PM" : "AM"
        let display = normalized % 12 == 0 ? 12 : normalized % 12
        return "\(display):00 \(suffix)"
    }
}

/// Pluggable Serving Network catalog preparing Cloak for multi-network serving selection.
private struct DarkbloomNetworksSection: View {
    var body: some View {
        Section {
            ForEach(ServingNetworkDescriptor.catalog) { network in
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(network.name)
                            .fontWeight(.medium)
                        Text(network.status.rawValue)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(network.status == .active ? .green : .secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(
                                Capsule().fill(
                                    network.status == .active ? Color.green.opacity(0.14) : Color.primary.opacity(0.07))
                            )
                        Spacer(minLength: 0)
                        Text(network.settlement)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Text(network.summary)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 2)
            }
        } header: {
            Text("Serving Networks")
        }
    }
}
#endif
