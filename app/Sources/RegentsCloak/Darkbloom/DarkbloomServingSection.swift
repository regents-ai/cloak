#if DARKBLOOM
import AppKit
import CloakChat
import CloakDarkbloom
import SwiftUI

/// Serving mode master control, account linking, live payout balance, settled earnings, and external setup warnings.
struct DarkbloomServingSection: View {
    let mode: DarkbloomMode
    @Bindable var settings: AppSettings = .standard
    var fundingNote: String? = nil
    let onSelectMode: (DarkbloomMode.ServingMode) -> Void
    var onOpenModels: (() -> Void)? = nil
    var onOpenHardware: (() -> Void)? = nil
    var onOpenSettings: (() -> Void)? = nil
    @State private var confirmExternalURL: URL?
    @State private var visibleMachines = 10
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @State private var showSendToPrivate = false
    #endif

    private var networkServingAllowed: Bool {
        settings.securityProfile.allowsNetworkServing && !settings.offlineSessionEnforced
    }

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
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    HStack(spacing: 4) {
                        Text("Serving Mode").font(.headline)
                        InfoButton("About Serving Mode", hint: Self.networkBullets.joined(separator: " ")) { BulletNote("Darkbloom Serving Modes", bullets: Self.networkBullets) }
                    }
                } trailing: {
                    ServingModeControl(selection: mode.servingMode, canServeNetwork: mode.canAlsoServe && networkServingAllowed, disabled: mode.state == .stopping, onSelect: onSelectMode)
                }
                Text(servingModeSubtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if settings.offlineSessionEnforced || !settings.securityProfile.allowsNetworkServing {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                        Label(
                            settings.offlineSessionEnforced
                                ? "Offline Session turns off Darkbloom Earn until turned off in Settings → General."
                                : "\(settings.securityProfile.title) turns off Darkbloom Earn. "
                                    + "Choose \(SecurityProfile.privateCloud.title) in Settings → General to earn.",
                            systemImage: settings.offlineSessionEnforced
                                ? "wifi.slash"
                                : settings.securityProfile.symbol
                        ).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                    } trailing: {
                        if let onOpenSettings { Button("Open Settings", action: onOpenSettings).controlSize(.small).fixedSize() }
                    }
                }
            }.padding(.vertical, 2)

            LabeledContent("Status") {
                VStack(alignment: .trailing, spacing: 2) {
                    status
                    if mode.lastChangeFromCLI { Text("Changed outside Cloak").font(.caption2).foregroundStyle(.secondary) }
                }
            }

            if let activeModel = activeChatModel {
                VStack(alignment: .leading, spacing: 6) {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                        Text("Active Model").font(.callout.weight(.medium))
                    } trailing: {
                        Text(verbatim: activeModel.displayName)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .environment(\.layoutDirection, .leftToRight)
                            .help(activeModel.id)
                    }
                    DesktopWorkflowStrip(
                        title: "Desktop & Local Agents",
                        summary: "Instant Handoff \(settings.darkbloomLocalHandoff ? "on" : "off") · 6 MCP tools"
                    ) {
                        if let endpointURL = mode.localEndpointURL, mode.isOn {
                            Button {
                                settings.darkbloomLocalHandoff = true
                                settings.selectExternalLocal(
                                    DiscoveredLocalModel(
                                        server: .darkbloomLocal,
                                        baseURL: endpointURL,
                                        modelID: activeModel.id
                                    )
                                )
                                AppDelegate.current?.openNewChat(mode: .llama)
                            } label: {
                                Label("Chat with Active Model", systemImage: "bubble.left.and.bubble.right.fill")
                            }
                            .buttonStyle(.cloakProminent)
                            .fixedSize()
                        }
                        Button { AppDelegate.current?.showAgents() } label: {
                            Label("Connected Apps", systemImage: "app.connected.to.app.below.fill")
                        }
                        .fixedSize()
                        CopyPromptButton(title: "Copy MCP Prompt", copiedTitle: "Copied MCP Prompt") {
                            "Use Cloak's local Darkbloom MCP tools (cloak_darkbloom_status, cloak_darkbloom_models, "
                                + "cloak_darkbloom_hardware, cloak_darkbloom_earnings, cloak_darkbloom_switch_model, "
                                + "cloak_darkbloom_autopilot) to inspect this Mac's Apple silicon serving status "
                                + "and propose model or autopilot adjustments within my Cloak security level."
                        }
                        Button { AppDelegate.current?.showLocalWork(tab: .taskmarket) } label: {
                            Label("Taskmarket", systemImage: "briefcase")
                        }
                        .fixedSize()
                        if let onOpenModels {
                            Button("Models", action: onOpenModels).fixedSize()
                        }
                    }
                }
            }

            if mode.isUpdating {
                BannerBox(symbol: "arrow.down.circle.fill", tint: .accentColor, detail: "Updating Darkbloom to the latest verified release. Cloak reconnects automatically when it finishes.")
            } else if networkServingAllowed, let latest = mode.updateAvailableVersion {
                BannerBox(symbol: "arrow.up.circle.fill", tint: .accentColor, detail: "Darkbloom \(latest) is available\(mode.version.map { " (installed: \($0))" } ?? "").") {
                    Button("Update") { mode.updateRuntime() }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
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

            if case .pause(let reason) = mode.qosDecision {
                BannerBox(symbol: "shield.lefthalf.filled", tint: .orange, detail: reason.summary) {
                    if let onOpenHardware { Button("Auto-Pause", action: onOpenHardware).controlSize(.small).fixedSize() }
                }
            }

            if mode.needsModelNotice {
                BannerBox(
                    symbol: "arrow.down.circle.fill",
                    tint: .orange,
                    detail: networkServingAllowed
                        ? "Download a model on the Models tab first to start serving."
                        : "No downloaded model is available on this Mac. Switch to All modes in Settings to download models."
                ) {
                    if networkServingAllowed, let target = mode.recommended {
                        Button("Download Model") { mode.downloadModel(target.id) }
                            .buttonStyle(.cloakProminent)
                            .controlSize(.small)
                            .fixedSize()
                            .help("Download \(target.resolvedDisplayName)")
                    }
                }
            }

            if let snapshot = mode.snapshot {
                if let link = mode.linking {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) { Text("Sign-in Code") } trailing: {
                        Text(verbatim: link.code)
                            .font(.title3.monospaced())
                            .lineLimit(1)
                            .minimumScaleFactor(0.75)
                            .textSelection(.enabled)
                            .environment(\.layoutDirection, .leftToRight)
                            .help(link.code)
                    }
                    TMFlowLayout(spacing: 8) {
                        Button("Cancel") { mode.cancelSignIn() }
                            .controlSize(.small)
                            .fixedSize()
                        Button("Continue in Browser") { mode.continueInBrowser() }
                            .buttonStyle(.cloakProminent)
                            .controlSize(.small)
                            .fixedSize()
                    }.frame(maxWidth: .infinity, alignment: .trailing)
                }
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 4, trailingWrap: .flow) { Text("Earning As") } trailing: {
                    if let identity = snapshot.account?.identity {
                        VStack(alignment: .trailing, spacing: 1) {
                            Label { Text(verbatim: identity).lineLimit(1).truncationMode(.middle).frame(minWidth: 0).environment(\.layoutDirection, .leftToRight).help(identity) } icon: { Image(systemName: "checkmark.circle.fill") }.foregroundStyle(.green)
                            if let provider = snapshot.providerName, provider != identity {
                                Text(verbatim: "Provider: \(provider)").font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).frame(minWidth: 0).environment(\.layoutDirection, .leftToRight).help(provider)
                            }
                        }.frame(minWidth: 0)
                    } else if snapshot.linked {
                        let label = snapshot.providerName ?? "Linked"
                        VStack(alignment: .trailing, spacing: 1) {
                            Label { Text(verbatim: label).lineLimit(1).truncationMode(.middle).frame(minWidth: 0).environment(\.layoutDirection, .leftToRight).help(label) } icon: { Image(systemName: "checkmark.circle.fill") }.foregroundStyle(.green)
                            Text("Linked · email shows in the Darkbloom console").font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }.frame(minWidth: 0)
                    } else if snapshot.operations.contains(where: { $0.state == "running" && ($0.action == "link" || $0.action == "account-signin") }) {
                        CalmStatusLabel("Signing in", .working, truncatable: false)
                    } else {
                        TMFlowLayout(spacing: 6) {
                            CalmStatusLabel("Not linked", .off, truncatable: false)
                            if networkServingAllowed {
                                Button("Link Account") { mode.linkAccount() }
                                    .buttonStyle(.cloakProminent)
                                    .controlSize(.small)
                                    .fixedSize()
                            }
                        }
                    }
                }
                if mode.alsoServe, snapshot.linked { LabeledContent("Network") { networkStatus(snapshot) } }
                if let pairSummary = mode.pairSummary {
                    LabeledContent("Cluster") {
                        Text(verbatim: pairSummary).font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).frame(minWidth: 0).help(pairSummary)
                    }
                }
                if let autopilot = snapshot.autopilot, autopilot.enabled {
                    AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .flow) { Text("Autopilot") } trailing: {
                        TMFlowLayout(spacing: 6) {
                            let phaseClean = autopilot.phase?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                            let label = autopilot.paused ? "Paused" : (phaseClean.isEmpty ? "Active" : phaseClean.replacingOccurrences(of: "_", with: " ").capitalized)
                            CalmStatusLabel(label, autopilot.paused ? .off : .ready, truncatable: label.count > 16)
                                .help(label)
                            if !autopilot.paused || networkServingAllowed {
                                Button(autopilot.paused ? "Resume" : "Pause") { mode.setAutopilotPaused(!autopilot.paused) }
                                    .controlSize(.small).fixedSize()
                            }
                        }
                    }
                }
            }

            if let earnings = mode.cloudEarnings, earnings.linked,
               (earnings.balanceMicroUsd != nil || earnings.weekMicroUsd != nil || earnings.lifetimeMicroUsd != nil || earnings.localDayMicroUsd != nil) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Text("Earnings (USD)").font(.subheadline.weight(.semibold))
                        Spacer(minLength: 0)
                        if mode.refreshingEarnings { ProgressView().controlSize(.mini) }
                        else {
                            SymbolButton("Refresh Earnings", symbol: "arrow.clockwise") { mode.refreshEarnings(force: true) }
                                .overhanging()
                                .tip(mode.earningsUpdatedAt.map { "Updated \($0.formatted(date: .omitted, time: .standard)). Click to refresh." } ?? "Refresh live payout balance.")
                        }
                    }
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 115), spacing: 8)], spacing: 8) {
                        if let balance = earnings.balanceMicroUsd {
                            DarkbloomMetricTile.view("Payout Balance", DarkbloomCloudEarnings.formatMicroUSD(balance), accent: balance > 0)
                        }
                        if let week = earnings.weekMicroUsd {
                            DarkbloomMetricTile.view("Last 7 Days", DarkbloomCloudEarnings.formatMicroUSD(week))
                        }
                        if let lifetime = earnings.lifetimeMicroUsd {
                            let jobs = earnings.settledRecords.flatMap { $0 >= 0 ? "\($0.formatted()) \($0 == 1 ? "job" : "jobs")" : nil }
                            DarkbloomMetricTile.view("Lifetime", DarkbloomCloudEarnings.formatMicroUSD(lifetime), detail: jobs)
                        }
                        if let day = earnings.localDayMicroUsd {
                            DarkbloomMetricTile.view("This Mac (24h)", DarkbloomCloudEarnings.formatMicroUSD(day))
                        }
                    }
                    let captionBasis = (earnings.balanceMicroUsd ?? 0) > 0 ? (earnings.balanceMicroUsd ?? 0) : (earnings.lifetimeMicroUsd ?? 0)
                    if let caption = ServingQoS.earnToSpendCaption(microUSD: captionBasis) {
                        Text(caption).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    } else if let fundingNote {
                        Text(verbatim: fundingNote).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(.vertical, 2)
            } else if networkServingAllowed, let err = mode.cloudEarningsError, mode.snapshot?.linked == true {
                AdaptiveSplitRow(spacing: 8, verticalSpacing: 6) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Account Earnings")
                        Text(verbatim: err).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true).help(err)
                    }.frame(minWidth: 0, alignment: .leading)
                } trailing: {
                    Button("Sign In") { mode.signInAccount() }.controlSize(.small).fixedSize()
                }
            }

            AdaptiveSplitRow(spacing: 8, verticalSpacing: 6, trailingWrap: .flow) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Earnings & Payouts")
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    Text("Accrue to your linked console.darkbloom.dev account — 2-step deposit into Cloak Private Funds (Step 1: withdraw to fresh 0x staging address → Step 2: shield into PPv2 or RAILGUN over Tor).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    #else
                    Text("Accrue to your linked console.darkbloom.dev account and are managed on the Darkbloom dashboard.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    #endif
                    if let fundingNote, mode.cloudEarnings?.balanceMicroUsd == nil {
                        Text(verbatim: fundingNote).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.frame(minWidth: 0, alignment: .leading)
            } trailing: {
                TMFlowLayout(spacing: 8) {
                    if networkServingAllowed, mode.snapshot?.linked == true, mode.snapshot?.account?.signedIn == false, mode.linking == nil {
                        Button("Sign In") { mode.signInAccount() }.controlSize(.small).fixedSize().tip("Sign into your Darkbloom dashboard account to keep email and earnings synced.")
                    }
                    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                    Button { showSendToPrivate = true } label: { Label("Deposit into Private Funds", systemImage: "lock.shield") }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
                    #endif
                    Button { confirmExternalURL = Self.dashboard } label: { HStack(spacing: 4) { Text("Dashboard & Payouts"); Image(systemName: "arrow.up.right").font(.caption2) } }
                        .controlSize(.small).fixedSize().help(Self.dashboard.absoluteString)
                }
            }
        }
        .cloakExternalBrowserSheet($confirmExternalURL)
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        .sheet(isPresented: $showSendToPrivate) { SendToPrivateWalletSheet(initialSourceKind: .darkbloom).applyBreakUILayoutDirection() }
        #endif

        if let machines = mode.cloudEarnings?.machines, !machines.isEmpty {
            fleetSection(machines)
        }
    }

    private var activeChatModel: (id: String, displayName: String)? {
        if let activeID = mode.activeServingModelIDs.first {
            let name = mode.snapshot?.models.first(where: { $0.id == activeID })?.resolvedDisplayName ?? activeID
            return (activeID, name)
        }
        if let rec = mode.recommended { return (rec.id, rec.resolvedDisplayName) }
        return nil
    }

    @ViewBuilder
    private func fleetSection(_ machines: [DarkbloomSnapshot.Machine]) -> some View {
        Section {
            ForEach(Array(machines.prefix(visibleMachines).enumerated()), id: \.offset) { _, mac in
                fleetRow(mac)
            }
            PagedListFooter(total: machines.count, visible: $visibleMachines, step: 10, noun: "Macs")
        } header: {
            HStack(spacing: 6) {
                Text("My Darkbloom Fleet")
                MetricPill(machines.count.formatted())
            }
        }
    }

    private func fleetRow(_ mac: DarkbloomSnapshot.Machine) -> some View {
        let name = mac.name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let displayName = name.isEmpty ? "Unnamed Mac" : name
        let statusRaw = mac.status?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let dotColor: Color = (statusRaw == "online" || statusRaw == "serving" || statusRaw == "trusted") ? .green : (statusRaw == "untrusted" ? .orange : .secondary)
        let loadedModels = (mac.models ?? []).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let subParts = [
            mac.chip?.trimmingCharacters(in: .whitespacesAndNewlines),
            loadedModels.isEmpty ? nil : "\(loadedModels.count) \(loadedModels.count == 1 ? "model" : "models")",
            statusRaw.isEmpty ? nil : statusRaw.replacingOccurrences(of: "_", with: " ").capitalized,
        ].compactMap { s in s.flatMap { $0.isEmpty ? nil : $0 } }.joined(separator: " · ")
        let hourly = (mac.hourlyTokens ?? []).suffix(24).map { max(0, $0 ?? 0) }
        let peakHour = max(1, hourly.max() ?? 1)
        let totalHourlyTokens = hourly.reduce(UInt64(0)) { acc, v in
            let (s, ov) = acc.addingReportingOverflow(UInt64(max(0, v)))
            return ov ? .max : s
        }
        return VStack(alignment: .leading, spacing: 5) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                HStack(spacing: 7) {
                    Circle().fill(dotColor).frame(width: 7, height: 7).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: displayName).font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle)
                            .frame(minWidth: 0, alignment: .leading).environment(\.layoutDirection, .leftToRight).help(displayName)
                        if !subParts.isEmpty {
                            Text(verbatim: subParts).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                        }
                    }.frame(minWidth: 0, alignment: .leading)
                }
            } trailing: {
                VStack(alignment: .trailing, spacing: 1) {
                    if let earned = mac.dayMicroUsd {
                        Text("\(DarkbloomCloudEarnings.formatMicroUSD(earned)) / 24h")
                            .font(.callout.weight(.medium)).foregroundStyle(earned > 0 ? .green : .secondary).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
                    } else if let life = mac.lifetimeMicroUsd {
                        Text("\(DarkbloomCloudEarnings.formatMicroUSD(life)) lifetime")
                            .font(.callout.weight(.medium)).foregroundStyle(life > 0 ? .green : .secondary).monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
                    }
                    let reqText = mac.requests24h.flatMap { $0 > 0 ? "\($0.formatted()) \($0 == 1 ? "req" : "reqs")" : nil }
                    let tokText = totalHourlyTokens > 0 ? "\(DarkbloomMetricTile.compactTokens(totalHourlyTokens)) tok" : nil
                    let stat = [reqText, tokText].compactMap(\.self).joined(separator: " · ")
                    if !stat.isEmpty {
                        Text(verbatim: stat).font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(1)
                    }
                }
            }
            if !hourly.isEmpty {
                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(Array(hourly.enumerated()), id: \.offset) { _, tokens in
                        let ratio = min(max(Double(tokens) / Double(peakHour), 0), 1)
                        RoundedRectangle(cornerRadius: 1, style: .continuous)
                            .fill(tokens > 0 ? Color.accentColor.opacity(0.28 + 0.68 * ratio) : Color.primary.opacity(0.08))
                            .frame(maxWidth: .infinity, minHeight: 2, maxHeight: max(2, 14 * ratio))
                    }
                }
                .frame(height: 14, alignment: .bottom)
                .accessibilityHidden(true)
            }
        }.padding(.vertical, 2)
    }

    @ViewBuilder private var status: some View {
        switch mode.state {
        case .serving:
            let earning = mode.alsoServe || mode.isAutopilotEarning || mode.setup.job?.mode == .both || mode.setup.job?.mode == .network
            CalmStatusLabel(earning ? "Earning" : "Serving", .ready)
        case .loading: CalmStatusLabel("Loading", .working)
        case .stopping: CalmStatusLabel("Stopping", .working)
        case .stopped: CalmStatusLabel("Stopped", .off)
        case .noModel: CalmStatusLabel("No model", .attention)
        case .downloading(let p):
            let pct = p.flatMap { $0.isFinite ? min(max($0, 0), 1).formatted(.percent.precision(.fractionLength(0))) : nil }
            CalmStatusLabel(pct.map { "Downloading \($0)" } ?? "Downloading", .working)
        case .failed(let f): DarkbloomFailureBadge(failure: f, onDismiss: { mode.dismissFailure() })
        case .unsupported, .looking, .notSetUp, .needsUpdate, .notConnected, .connecting: CalmStatusLabel("Connecting", .working)
        }
    }

    @ViewBuilder private func networkStatus(_ snapshot: DarkbloomSnapshot) -> some View {
        let note = snapshot.readiness?.trimmingCharacters(in: .whitespacesAndNewlines)
        if snapshot.state != "running" || mode.setup.job?.mode == .onlyMe { CalmStatusLabel("Off", .off) }
        else if snapshot.providerStatus == "untrusted" {
            CalmStatusLabel("Not verified", .attention).tip(note.flatMap { $0.isEmpty ? nil : $0 } ?? "Darkbloom hasn't verified this Mac yet.")
        }
        else if snapshot.providerStatus == "offline" { CalmStatusLabel("Connecting", .working) }
        else if let s = snapshot.providerStatus?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty, s != "online", s != "trusted" {
            let formattedStatus = s.replacingOccurrences(of: "_", with: " ").capitalized
            CalmStatusLabel(formattedStatus, .attention, truncatable: formattedStatus.count > 16)
                .tip(note.flatMap { $0.isEmpty ? nil : $0 } ?? "Darkbloom reports \"\(s)\". Run Checks under Troubleshooting if serving stays held.")
        } else if snapshot.models.contains(where: { $0.registration == "routable" }) { CalmStatusLabel("Serving", .ready) }
        else if let ap = snapshot.autopilot, ap.enabled { CalmStatusLabel(ap.paused ? "Autopilot paused" : "Autopilot", ap.paused ? .off : .ready) }
        else { CalmStatusLabel("Joining", .working) }
    }
}

enum DarkbloomMetricTile {
    @MainActor
    static func view(_ label: String, _ value: String, detail: String? = nil, accent: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            Text(verbatim: value)
                .font(.callout.weight(.semibold))
                .foregroundStyle(accent ? .green : .primary)
                .monospacedDigit().lineLimit(1).minimumScaleFactor(0.8)
            if let detail, !detail.isEmpty {
                Text(verbatim: detail).font(.caption2).foregroundStyle(.secondary).monospacedDigit().lineLimit(1)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
    }

    static func compactTokens(_ count: UInt64) -> String {
        if count >= 1_000_000_000 { return "\((Double(count) / 1_000_000_000).formatted(.number.precision(.fractionLength(1))))B" }
        if count >= 1_000_000 { return "\((Double(count) / 1_000_000).formatted(.number.precision(.fractionLength(1))))M" }
        if count >= 1_000 { return "\((Double(count) / 1_000).formatted(.number.precision(.fractionLength(1))))K" }
        return count.formatted()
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
                        Text(option.label).font(.callout.weight(isSelected ? .semibold : .regular)).lineLimit(1).fixedSize()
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
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Serving Mode")
    }
}
#endif
