#if DARKBLOOM
import AppKit
import CloakChat
import CloakDarkbloom
import SwiftUI

/// Serving mode master control, account linking, live payout balance, settled earnings, and external setup warnings.
struct DarkbloomServingSection: View {
    let mode: DarkbloomMode
    @Bindable var settings: AppSettings = .standard
    let onSelectMode: (DarkbloomMode.ServingMode) -> Void
    @State private var showSendToPrivate = false

    private static let dashboard = URL(string: "https://console.darkbloom.dev/")!
    private static let networkBullets = [
        "Your local requests stay on this Mac and always take priority.",
        "Control whether Darkbloom pauses while you use this Mac or stays within your active RAM & compute caps below.",
        "Requires a one-time browser sign-in — Cloak never sees your password or account key.",
        "Earnings accrue to your linked Darkbloom account and are managed on console.darkbloom.dev.",
    ]

    private var servingModeSubtitle: String {
        switch mode.servingMode {
        case .off: "Darkbloom is stopped. Choose My apps to serve apps on this Mac, or Earn to get paid."
        case .localOnly: "Serving apps on this Mac only. Switch to Earn to get paid."
        case .network: settings.servingInUseComputePercent > 0 ? "Earning on Darkbloom's network within your limits below." : "Earning on Darkbloom's network while your Mac is idle. Your own apps come first."
        }
    }

    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    HStack(spacing: 4) {
                        Text("Serving Mode").font(.headline)
                        InfoButton("About Serving Mode", hint: Self.networkBullets.joined(separator: " ")) { BulletNote("Darkbloom Serving Modes", bullets: Self.networkBullets) }
                    }
                    Spacer(minLength: 8)
                    ServingModeControl(selection: mode.servingMode, canServeNetwork: mode.canAlsoServe && AppSettings.standard.securityProfile.allowsNetworkServing, disabled: mode.state == .stopping, onSelect: onSelectMode)
                }
                Text(servingModeSubtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if !AppSettings.standard.securityProfile.allowsNetworkServing {
                    Label("\(AppSettings.standard.securityProfile.title) turns off Darkbloom Earn. Choose \(SecurityProfile.privateCloud.title) in Settings → General to earn.", systemImage: AppSettings.standard.securityProfile.symbol)
                        .font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }.padding(.vertical, 2)

            LabeledContent("Status") {
                VStack(alignment: .trailing, spacing: 2) {
                    status
                    if mode.lastChangeFromCLI { Text("Changed outside Cloak").font(.caption2).foregroundStyle(.secondary) }
                }
            }

            if mode.localBurstYielded {
                BannerBox(symbol: "bolt.shield.fill", tint: .teal, detail: mode.lastHandoffNote ?? "Paused for a model on this Mac. Resumes when idle.")
            } else if let handoffNote = mode.lastHandoffNote {
                BannerBox(symbol: "arrow.triangle.swap", tint: .green, detail: handoffNote)
            }

            LabeledContent {
                Toggle("Instant Handoff", isOn: $settings.darkbloomLocalHandoff).toggleStyle(.switch).labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 2) {
                        Text("Instant Handoff")
                        InfoButton("Instant Handoff", note: "Routes Connected Apps to Darkbloom's --me-first endpoint for sub-second handoff with no duplicate RAM. Darkbloom yields if a heavy separate model runs on this Mac.")
                    }
                    Text("Sends Connected Apps requests straight to Darkbloom's model, without loading it twice.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }

            if case .pause(let reason) = mode.qosDecision { BannerBox(symbol: "shield.lefthalf.filled", tint: .orange, detail: reason.summary) }

            if mode.needsModelNotice {
                BannerBox(symbol: "arrow.down.circle.fill", tint: .orange, detail: "Download a model below first to start serving.") {
                    if let target = mode.recommended {
                        Button("Download \(target.displayName)") { mode.downloadModel(target.id) }.buttonStyle(.cloakProminent).controlSize(.small)
                    }
                }
            }

            if let snapshot = mode.snapshot {
                if let link = mode.linking {
                    LabeledContent("Sign-in Code") { Text(link.code).font(.title3.monospaced()).textSelection(.enabled) }
                    HStack { Spacer(); Button("Continue in Browser") { mode.continueInBrowser() }.buttonStyle(.cloakProminent).controlSize(.small) }
                }
                LabeledContent("Earning As") {
                    if let identity = snapshot.account?.identity {
                        VStack(alignment: .trailing, spacing: 1) {
                            Label(identity, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                            if let provider = snapshot.providerName, provider != identity { Text("Provider: \(provider)").font(.caption2.monospaced()).foregroundStyle(.secondary) }
                        }
                    } else if snapshot.linked {
                        VStack(alignment: .trailing, spacing: 1) {
                            Label(snapshot.providerName ?? "Linked", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                            Text("Linked · email shows in the Darkbloom console").font(.caption2).foregroundStyle(.secondary)
                        }
                    } else if snapshot.operations.contains(where: { $0.state == "running" && ($0.action == "link" || $0.action == "account-signin") }) {
                        StatusPill("Signing in", .working)
                    } else { StatusPill("Not linked", .off) }
                }
                if mode.alsoServe, snapshot.linked { LabeledContent("Network") { networkStatus(snapshot) } }
            }

            if let earnings = mode.cloudEarnings, earnings.linked {
                if let balance = earnings.balanceMicroUsd {
                    LabeledContent("Payout Balance") {
                        VStack(alignment: .trailing, spacing: 2) {
                            HStack(spacing: 8) {
                                Text(DarkbloomCloudEarnings.formatMicroUSD(balance)).font(.callout.weight(.semibold)).foregroundStyle(.green).monospacedDigit()
                                if mode.refreshingEarnings { ProgressView().controlSize(.mini) }
                                else {
                                    SymbolButton("Refresh Earnings", symbol: "arrow.clockwise") { mode.refreshEarnings(force: true) }
                                        .overhanging()
                                        .tip(mode.earningsUpdatedAt.map { "Updated \($0.formatted(date: .omitted, time: .standard)). Click to refresh." } ?? "Refresh live payout balance.")
                                }
                            }
                            if let caption = ServingQoS.earnToSpendCaption(microUSD: balance) { Text(caption).font(.caption2).foregroundStyle(.secondary) }
                        }
                    }
                }
                if let lifetime = earnings.lifetimeMicroUsd {
                    LabeledContent("Settled Earnings") {
                        VStack(alignment: .trailing, spacing: 1) {
                            let jobs = earnings.settledRecords.map { " · \($0.formatted()) jobs" } ?? ""
                            Text("\(DarkbloomCloudEarnings.formatMicroUSD(lifetime)) lifetime\(jobs)").font(.callout).monospacedDigit()
                            if let week = earnings.weekMicroUsd { Text("\(DarkbloomCloudEarnings.formatMicroUSD(week)) last 7d").font(.caption2).foregroundStyle(.secondary).monospacedDigit() }
                            if (earnings.balanceMicroUsd ?? 0) == 0, let caption = ServingQoS.earnToSpendCaption(microUSD: lifetime) { Text(caption).font(.caption2).foregroundStyle(.secondary) }
                        }
                    }
                }
            } else if let err = mode.cloudEarningsError, mode.snapshot?.linked == true {
                LabeledContent("Account Earnings") {
                    HStack(spacing: 8) {
                        Text(err).font(.caption).foregroundStyle(.orange).lineLimit(1)
                        Button("Sign In") { mode.signInAccount() }.controlSize(.small)
                    }
                }
            }

            LabeledContent {
                HStack(spacing: 8) {
                    if mode.snapshot?.linked == true, mode.snapshot?.account?.signedIn == false, mode.linking == nil {
                        Button("Sign In") { mode.signInAccount() }.controlSize(.small).tip("Sign into your Darkbloom dashboard account to keep email and earnings synced.")
                    }
                    Button { showSendToPrivate = true } label: { Label("Deposit into Private Funds", systemImage: "lock.shield") }.buttonStyle(.cloakProminent).controlSize(.small)
                    Button { NSWorkspace.shared.open(Self.dashboard) } label: { Label("Dashboard & Payouts", systemImage: "arrow.up.right.square") }.controlSize(.small)
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Earnings & Payouts")
                    Text("Accrue to your linked console.darkbloom.dev account — 2-step deposit into Cloak Private Funds (Step 1: withdraw to fresh 0x staging address → Step 2: shield into PPv2 or RAILGUN over Tor).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .sheet(isPresented: $showSendToPrivate) { SendToPrivateWalletSheet(initialSourceKind: .darkbloom) }
    }

    @ViewBuilder private var status: some View {
        switch mode.state {
        case .serving: StatusPill(mode.setup.job?.mode == .onlyMe || mode.setup.job?.mode == nil ? "Serving" : "Earning", .ready)
        case .loading: StatusPill("Loading", .working)
        case .stopping: StatusPill("Stopping", .working)
        case .stopped: StatusPill("Stopped", .off)
        case .noModel: StatusPill("No model", .attention)
        case .downloading(let p): StatusPill(p.map { "Downloading \($0.formatted(.percent.precision(.fractionLength(0))))" } ?? "Downloading", .working)
        case .failed(let f): DarkbloomFailureBadge(failure: f)
        case .unsupported, .looking, .notSetUp, .needsUpdate, .installing, .notConnected, .connecting: StatusPill("Connecting", .working)
        }
    }

    @ViewBuilder private func networkStatus(_ snapshot: DarkbloomSnapshot) -> some View {
        if snapshot.state != "running" || mode.setup.job?.mode == .onlyMe { StatusPill("Off", .off) }
        else if snapshot.providerStatus == "untrusted" { StatusPill("Not verified", .attention).tip("Darkbloom hasn't verified this Mac yet.") }
        else if snapshot.providerStatus == "offline" { StatusPill("Connecting", .working) }
        else if let s = snapshot.providerStatus, !s.isEmpty, s != "online", s != "trusted" {
            StatusPill(s.replacingOccurrences(of: "_", with: " ").capitalized, .attention).tip("Darkbloom reports \"\(s)\". Run Checks under Troubleshooting if serving stays held.")
        } else if snapshot.models.contains(where: { $0.registration == "routable" }) { StatusPill("Serving", .ready) }
        else { StatusPill("Joining", .working) }
    }
}

struct DarkbloomCurrentSetupSection: View {
    let changes: [DarkbloomMode.Change]
    var body: some View {
        Section {
            ForEach(changes, id: \.self) { Label($0.words, systemImage: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor) }
        } header: {
            SectionHeader("Current Setup", infoNote: "How Darkbloom serves on this Mac now, set outside Cloak. Cloak changes nothing until you switch Serving Mode below, which serves the model with your requests kept on this Mac and its address open to this Mac only.")
        }
    }
}

private struct ServingModeControl: View {
    let selection: DarkbloomMode.ServingMode; let canServeNetwork: Bool; let disabled: Bool; let onSelect: (DarkbloomMode.ServingMode) -> Void
    @Namespace private var thumbSpace
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var activeFill: Color { switch selection { case .off: .primary.opacity(0.16); case .localOnly: .green.opacity(0.18); case .network: .green.opacity(0.86) } }
    private var activeStroke: Color { switch selection { case .off: .primary.opacity(0.20); case .localOnly: .green.opacity(0.32); case .network: .green } }
    private var containerStroke: Color { switch selection { case .off: .primary.opacity(0.12); case .localOnly: .green.opacity(0.22); case .network: .green.opacity(0.40) } }

    private func labelColor(option: DarkbloomMode.ServingMode, isSelected: Bool, optDisabled: Bool) -> Color {
        if optDisabled { return Color.secondary.opacity(0.45) }
        if !isSelected { return Color.secondary }
        if option == .network { return Color.white }
        return Color.primary.opacity(option == .off ? 0.82 : 0.90)
    }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(DarkbloomMode.ServingMode.allCases) { option in
                let isSelected = option == selection, optDisabled = disabled || (option == .network && !canServeNetwork)
                Button { if !optDisabled { onSelect(option) } } label: {
                    HStack(spacing: 5) {
                        if option == .network, isSelected { Circle().fill(Color.white).frame(width: 6, height: 6) }
                        Text(option.label).font(.callout.weight(isSelected ? .semibold : .regular)).lineLimit(1)
                    }
                    .foregroundStyle(labelColor(option: option, isSelected: isSelected, optDisabled: optDisabled))
                    .padding(.horizontal, 10).padding(.vertical, 5)
                    .background {
                        if isSelected {
                            Capsule().fill(activeFill).overlay(Capsule().strokeBorder(activeStroke, lineWidth: 1))
                                .matchedGeometryEffect(id: "servingModeThumb", in: thumbSpace)
                        }
                    }.contentShape(Capsule())
                }.buttonStyle(.plain).disabled(optDisabled).accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(3).background(Color.primary.opacity(0.06), in: Capsule())
        .overlay(Capsule().strokeBorder(containerStroke, lineWidth: 1))
        .animation(reduceMotion ? nil : Motion.quick, value: selection)
    }
}
#endif
