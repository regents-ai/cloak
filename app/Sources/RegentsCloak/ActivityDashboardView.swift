import CloakChat
import CloakDoor
import SwiftUI

struct ActivityDashboardView: View {
    let door: Door; let settings: AppSettings; let openPermissions: @MainActor () -> Void; let openConnectedApps: @MainActor () -> Void
    private enum Filter: String, CaseIterable, Identifiable { case all = "All", contextAPI = "Context API", firewallCloud = "Firewall", blocked = "Blocked", spend = "Spend"; var id: Self { self } }
    @State private var filter: Filter = .all; @State private var showingFirewallTest = false; @State private var handledFirewallTestToken: UInt64 = 0
    @State private var inspectingReceipt: SentCloudReceipt?; @State private var cachedSummary: ActivityDashboardSummary?
    private struct SummaryKey: Equatable { let appCount, reqCount, auditCount, grantCount: Int; let lastReqID, lastAuditID: UUID?; let spendSnapshot: SpendSnapshot; let route: Door.MacRoute }
    private var summaryKey: SummaryKey {
        SummaryKey(appCount: door.apps.count, reqCount: door.requests.count, auditCount: door.permissionCenter.auditLog.count, grantCount: door.permissionCenter.activeGrants.count, lastReqID: door.requests.last?.id, lastAuditID: door.permissionCenter.auditLog.last?.id, spendSnapshot: door.spendSnapshot, route: settings.doorPayment.macRoute)
    }
    private var summary: ActivityDashboardSummary { cachedSummary ?? buildSummary() }
    private func buildSummary() -> ActivityDashboardSummary {
        ActivityDashboardSummary.build(apps: door.apps, requests: door.requests, auditEvents: door.permissionCenter.auditLog, activeGrants: door.permissionCenter.activeGrants, spendSnapshot: door.spendSnapshot, defaultRoute: settings.doorPayment.macRoute)
    }
    private var filteredTimeline: [ActivityTimelineEvent] {
        switch filter {
        case .all: summary.timeline; case .contextAPI: summary.timeline.filter { $0.category == .contextAPI }
        case .firewallCloud: summary.timeline.filter { $0.category == .firewallCloud }; case .blocked: summary.timeline.filter { $0.category == .blocked }; case .spend: summary.timeline.filter { $0.category == .spend }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                headerRow
                MetricHairlineStrip(items: [
                    MetricStripItem("Requests", value: "\(summary.totalRequests)", detail: "\(summary.localRequests) local · \(summary.cloudRequests) cloud"),
                    MetricStripItem("Firewall", value: "\(summary.totalEntitiesMasked) masked", detail: "\(summary.totalSecretsBlocked) blocked · \(summary.totalPlaceholdersRestored) restored"),
                    MetricStripItem("Context API", value: "\(summary.contextAllowedCount) allowed", detail: "\(summary.contextDeniedCount) denied · \(summary.activeGrantCount) active grants"),
                    MetricStripItem("Spend", value: ArcUSDC(microUnits: summary.spendTodayMicroUSD).formattedUSD, detail: "Today · \(ArcUSDC(microUnits: summary.spendMonthMicroUSD).formattedUSD) this month"),
                ])
                if let corruption = summary.ledgerCorruption {
                    InlineNoticeBanner(text: corruption.reason, title: "Spend ledger quarantined (spending paused)", tone: .blocked) { Button("Open Connected Apps", action: openConnectedApps).controlSize(.small) }
                }
                perAppSection; timelineSection
            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
        }
        .task { await door.load(); await door.refreshSpendSnapshot(); cachedSummary = buildSummary() }
        .onChange(of: summaryKey) { _, _ in cachedSummary = buildSummary() }
        .onAppear { openFirewallTestIfRequested() }.onChange(of: ArrivalCueStore.shared.firewallTestToken) { _, _ in openFirewallTestIfRequested() }
        .sheet(item: $inspectingReceipt) { SentCloudReceiptSheet(receipt: $0) { inspectingReceipt = nil } }
        .sheet(isPresented: $showingFirewallTest) { FirewallTestSheet(settings: settings, onOpenFirewallSettings: { showingFirewallTest = false; AppDelegate.current?.showFirewallRules() }, onClose: { showingFirewallTest = false }) }
    }
    private func openFirewallTestIfRequested() {
        let store = ArrivalCueStore.shared; guard store.hasFreshFirewallTestRequest(since: handledFirewallTestToken) else { return }
        handledFirewallTestToken = store.firewallTestToken; showingFirewallTest = true
    }
    private var headerRow: some View {
        HStack(alignment: .center, spacing: 10) {
            HStack(spacing: 8) {
                Text("Activity").font(.title.weight(.semibold))
                if !settings.doorBlockSecrets { StatusPill("Firewall off", .attention) }
                else if summary.ledgerCorruption != nil { StatusPill("Spending paused", .blocked) }
                else if summary.totalSecretsBlocked > 0 { StatusPill("\(summary.totalSecretsBlocked) blocked", .attention, symbol: "shield.checkmark.fill") }
            }
            Spacer()
            Button("Test firewall…") { showingFirewallTest = true }.buttonStyle(.cloakProminent).arrivalPulse(.activityTimeline, cornerRadius: 7)
                .tip("Run an interactive local test of secret blocking and PII masking with zero network traffic.")
            Button("Permissions", action: openPermissions)
        }
    }
    private var perAppSection: some View {
        SectionGroup(title: "Connected Agents") { Button("Manage Apps…", action: openConnectedApps).controlSize(.small) } content: {
            if summary.appSummaries.isEmpty {
                Text("No connected agents yet. Connect Claude Code, Antigravity, ChatGPT, OpenCode, Goose, or Hermes to track usage, permissions, and disclosures here.").font(.caption).foregroundStyle(.secondary)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(summary.appSummaries.enumerated()), id: \.element.id) { idx, app in
                        if idx > 0 { Divider() }
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(app.appName).font(.callout.weight(.semibold))
                                    if app.isPaused { StatusPill("Paused", .attention) } else { Text(app.routeLabel).font(.caption).foregroundStyle(.secondary) }
                                    if app.activeGrantCount > 0 { Text("· \(app.activeGrantCount) \(app.activeGrantCount == 1 ? "grant" : "grants")").font(.caption).foregroundStyle(.secondary) }
                                }
                                Text("\(app.totalRequests) requests (\(app.localRequests) local, \(app.cloudRequests) cloud) · \(app.entitiesMasked) masked · \(app.secretsBlocked) blocked · Context API: \(app.contextAllowed) ok / \(app.contextDenied) denied").font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer()
                            VStack(alignment: .trailing, spacing: 2) { Text(ArcUSDC(microUnits: app.spentTodayMicroUSD).formattedUSD).font(.callout.monospacedDigit().weight(.medium)); Text("today").font(.caption2).foregroundStyle(.tertiary) }
                        }.padding(.vertical, 8)
                    }
                }
            }
        }
    }
    private var timelineSection: some View {
        SectionGroup(title: "Timeline") {
            Picker("Timeline filter", selection: $filter) { ForEach(Filter.allCases) { Text($0.rawValue).tag($0) } }.pickerStyle(.segmented).labelsHidden().controlSize(.small).fixedSize(horizontal: true, vertical: false)
        } content: {
            if filteredTimeline.isEmpty {
                Text("No events recorded for this filter yet. Outbound requests stay in memory only, and Context API audit entries never store raw prompt or file text.").font(.caption).foregroundStyle(.secondary)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(filteredTimeline.prefix(60).enumerated()), id: \.element.id) { idx, event in
                        if idx > 0 { Divider() }
                        HStack(alignment: .top, spacing: 8) {
                            StatusPill(event.badgeLabel, pillTone(for: event.badgeTone))
                            VStack(alignment: .leading, spacing: 2) { Text("\(event.appName) · \(event.title)").font(.caption.weight(.semibold)); Text(event.detail).font(.caption2).foregroundStyle(.secondary) }
                            Spacer()
                            if event.hasReceipt, let reqID = event.requestID {
                                let liveReceipt = door.requests.first(where: { $0.id == reqID })?.sentReceipt
                                Button("Receipt") { if let liveReceipt { inspectingReceipt = liveReceipt } }.controlSize(.mini).disabled(liveReceipt == nil)
                                    .tip(liveReceipt == nil ? "This receipt is no longer in memory." : "Inspect exact outbound request and proof.")
                            }
                            Text(event.timestamp.formatted(date: .omitted, time: .shortened)).font(.caption2.monospacedDigit()).foregroundStyle(.tertiary)
                        }.padding(.vertical, 7)
                    }
                }
            }
        }
    }
    private func pillTone(for tone: ActivityTimelineEvent.StatusTone) -> Tone { switch tone { case .ready: .ready; case .attention: .attention; case .blocked: .blocked; case .neutral: .off } }
}

struct FirewallTestSheet: View {
    let settings: AppSettings; let onOpenFirewallSettings: () -> Void; let onClose: () -> Void
    @State private var inputText = SecretFirewallDemo.SamplePreset.stripeAndAWS.text; @State private var useActivePolicy = true
    @State private var report: SecretFirewallDemoReport?; @State private var runCount = 0; @State private var running = false; @State private var flashResult = false
    @State private var showFullOutbound = false; @State private var showFullRestored = false; @State private var testTask: Task<Void, Never>?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var isEmptyInput: Bool { inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        ActionSheetChrome(title: "Firewall Test", subtitle: "Runs locally in memory on this Mac — 0 bytes ever leave the network.", symbol: "shield.lefthalf.filled", symbolTint: .accentColor, width: 560, minHeight: 400, height: 540, maxHeight: 640, onDismissRequest: onClose) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            StatusPill(settings.firewallLevel.title, .off).fixedSize()
                            StatusPill(settings.doorBlockSecrets ? "Block secrets: On" : "Block secrets: Off", settings.doorBlockSecrets ? .ready : .blocked).fixedSize()
                            StatusPill(settings.doorMaskEntities ? "Mask details: On" : "Mask details: Off", settings.doorMaskEntities ? .ready : .attention).fixedSize()
                            Spacer(minLength: 4)
                            Button("Firewall Settings…", action: onOpenFirewallSettings).controlSize(.small).fixedSize().tip("Change secret blocking, masking, and private words in Settings → Connected Apps.")
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            TMFlowLayout(spacing: 6) {
                                StatusPill(settings.firewallLevel.title, .off)
                                StatusPill(settings.doorBlockSecrets ? "Block secrets: On" : "Block secrets: Off", settings.doorBlockSecrets ? .ready : .blocked)
                                StatusPill(settings.doorMaskEntities ? "Mask details: On" : "Mask details: Off", settings.doorMaskEntities ? .ready : .attention)
                            }
                            Button("Firewall Settings…", action: onOpenFirewallSettings).controlSize(.small).fixedSize().tip("Change secret blocking, masking, and private words in Settings → Connected Apps.")
                        }
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 6) {
                                Text("Test payload").font(.caption.weight(.semibold)).foregroundStyle(.secondary).fixedSize(); Spacer(minLength: 4)
                                ForEach(SecretFirewallDemo.SamplePreset.allCases) { p in Button(p.rawValue) { inputText = p.text; runTest() }.buttonStyle(.cloakPush).controlSize(.mini).fixedSize() }
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                Text("Test payload").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                TMFlowLayout(spacing: 6) {
                                    ForEach(SecretFirewallDemo.SamplePreset.allCases) { p in Button(p.rawValue) { inputText = p.text; runTest() }.buttonStyle(.cloakPush).controlSize(.mini) }
                                }
                            }
                        }
                        TextEditor(text: Binding(get: { inputText }, set: { text in
                            if text != inputText { inputText = text; clearPreview() }
                        })).font(.caption.monospaced()).frame(minHeight: 58, maxHeight: 84).padding(6)
                            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
                        Toggle(isOn: $useActivePolicy) {
                            Text("Test against my live Firewall Rules (uncheck to preview default strict rules)").font(.caption).fixedSize(horizontal: false, vertical: true)
                        }.toggleStyle(.checkbox).onChange(of: useActivePolicy) { _, _ in if !isEmptyInput { runTest() } }
                    }
                    Divider()
                    if isEmptyInput {
                        InlineNoticeBanner("Enter text or pick a sample preset above to test.", tone: .off, symbol: "text.cursor")
                    } else if let report {
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(alignment: .top, spacing: 8) {
                                let blockPill: (String, Tone) = report.secretBlocked ? ("Blocked · 0 B sent", .ready) : (report.detectedSecretKinds.isEmpty ? ("No secret found", .off) : ("Not blocked", .blocked))
                                StatusPill(blockPill.0, blockPill.1).fixedSize()
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Secret check").font(.callout.weight(.medium))
                                    Text(report.detectedSecretKinds.isEmpty ? report.secretBlockMessage : "Detected: \(report.detectedSecretKinds.joined(separator: ", ")) — \(report.secretBlockMessage)")
                                        .font(.caption).foregroundStyle(report.secretBlocked || report.detectedSecretKinds.isEmpty ? Color.secondary : .orange).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            Divider()
                            HStack(alignment: .top, spacing: 8) {
                                StatusPill("\(report.maskedEntityCount.formatted()) masked", report.maskedEntityCount > 0 ? .ready : .off).fixedSize()
                                VStack(alignment: .leading, spacing: 4) {
                                    Text("Masking & restore").font(.callout.weight(.medium))
                                    clampedOutput(prefix: "Outbound: ", text: report.maskedOutboundPrompt, monospaced: true, expanded: $showFullOutbound)
                                    clampedOutput(prefix: "Restored: ", text: report.restoredLocalReply, monospaced: false, expanded: $showFullRestored)
                                }
                            }
                        }.padding(10).background(Color.accentColor.opacity(flashResult ? 0.12 : 0.0), in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.accentColor.opacity(flashResult ? 0.55 : 0.0), lineWidth: 1))
                    } else if running {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("Running local firewall check…").font(.caption).foregroundStyle(.secondary)
                        }.padding(10)
                    } else {
                        Text("Run the test to check your edits.").font(.caption).foregroundStyle(.secondary)
                    }
                }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            Button { runTest() } label: { HStack(spacing: 5) { if running { ProgressView().controlSize(.mini) }; Text(running ? "Testing…" : (runCount == 0 ? "Run Test" : "Run Again")) } }
                .disabled(running || isEmptyInput).fixedSize()
                .tip(isEmptyInput ? "Enter text or pick a sample preset above." : "Re-runs Cloak's local secret detector and PII masker on the text above. Edit the text or toggle rules above to compare results.")
            if let report, runCount > 0, !isEmptyInput {
                Text("Run #\(runCount.formatted()) · \(report.ranAt.formatted(date: .omitted, time: .standard)) · \(report.durationMs.formatted()) ms")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
            }
            Spacer(minLength: 4)
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
        }.onAppear { if report == nil && !isEmptyInput { runTest() } }.onDisappear { clearPreview() }.onExitCommand(perform: onClose)
    }

    @ViewBuilder
    private func clampedOutput(prefix: String, text: String, monospaced: Bool, expanded: Binding<Bool>) -> some View {
        let isLong = text.count > 480 || text.prefix(480).filter({ $0 == "\n" }).count >= 6
        VStack(alignment: .leading, spacing: 2) {
            Text(prefix + text)
                .font(monospaced ? .caption.monospaced() : .caption)
                .foregroundStyle(monospaced ? Color.secondary : Color.primary)
                .lineLimit(isLong && !expanded.wrappedValue ? 6 : nil)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            if isLong {
                Button(expanded.wrappedValue ? "Show less" : "Show full text") { expanded.wrappedValue.toggle() }
                    .buttonStyle(.link).font(.caption2).fixedSize()
            }
        }
    }

    private func clearPreview() {
        testTask?.cancel()
        running = false; report = nil; flashResult = false
    }

    private func runTest() {
        clearPreview()
        guard !isEmptyInput else { return }
        running = true; showFullOutbound = false; showFullRestored = false
        let text = inputText, policy: PrivacyShieldPolicy? = useActivePolicy ? settings.doorPrivacyPolicy : nil
        testTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled else { return }
            report = SecretFirewallDemo.run(input: text, policy: policy); runCount += 1; running = false
            withAnimation(reduceMotion ? nil : Motion.quick) { flashResult = true }
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.4)) { flashResult = false }
        }
    }
}
