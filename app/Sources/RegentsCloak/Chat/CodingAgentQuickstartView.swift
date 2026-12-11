import CloakChat
import CloakDoor
import SwiftUI

/// Calm static Chat-bar shield icon opening the 3-step Coding-Agent Protection Quickstart.
struct CodingAgentQuickstartButton: View {
    let completed: Bool
    let action: () -> Void

    var body: some View {
        let badge = CodingAgentQuickstart.BadgeState(completed: completed, reduceMotion: true)
        Button(action: action) {
            Image(systemName: badge.symbolName)
                .imageScale(.medium)
                .foregroundStyle(completed ? AnyShapeStyle(.secondary) : AnyShapeStyle(Color.accentColor))
                .frame(width: 26, height: 26)
        }
        .buttonStyle(.tactile(Circle(), pressScale: 0.93))
        .tip(badge.tooltip)
        .accessibilityLabel("Coding-Agent Protection Quickstart")
        .accessibilityValue(badge.accessibilityValue)
    }
}

/// 3-step Coding-Agent Protection Quickstart sheet opened on demand from the Chat toolbar.
struct CodingAgentQuickstartSheet: View {
    @Bindable var settings: AppSettings
    let showConnectedApps: () -> Void
    let showLiveTraffic: () -> Void

    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @State private var step: CodingAgentQuickstart.Step = .connect
    @State private var detectedTools: [DetectedCodingTool] = []
    @State private var wiredToolIDs: Set<String> = []
    @State private var scanningTools = true
    @State private var demoReport: SecretFirewallDemoReport?
    @State private var demoRunCount = 0
    @State private var runningDemo = false
    @State private var demoTask: Task<Void, Never>?
    @ScaledMetric(relativeTo: .caption2) private var stepBadgeSize: CGFloat = 18

    private var doorPort: UInt16 { settings.doorPort }
    private var doorBaseURL: String { "http://127.0.0.1:\(doorPort)" }
    private var doorOpenAIBaseURL: String { "http://127.0.0.1:\(doorPort)/v1" }

    var body: some View {
        ActionSheetChrome(
            title: "Coding-Agent Protection Quickstart",
            subtitle: "Route Claude Code, Antigravity, ChatGPT, OpenCode, Goose, or Grok through Cloak (127.0.0.1:\(doorPort)) — no cloud account or VM required.",
            symbol: settings.completedCodingAgentQuickstart ? "checkmark.shield.fill" : "shield.lefthalf.filled",
            symbolTint: settings.completedCodingAgentQuickstart ? .green : .accentColor,
            width: 580,
            height: 550,
            onDismissRequest: { dismiss() }
        ) {
            StatusPill(
                settings.completedCodingAgentQuickstart ? "Completed" : "Step \(step.stepNumber) of 3",
                settings.completedCodingAgentQuickstart ? .ready : .working
            ).fixedSize()
        } content: {
            stepBar
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    switch step {
                    case .connect: connectStep
                    case .verifySecret: verifySecretStep
                    case .inspectOutbound: inspectOutboundStep
                    }
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        } footer: {
            if let previous = step.previous {
                Button("Back") { withAnimation(reduceMotion ? nil : Motion.quick) { step = previous } }.fixedSize()
            } else {
                Button("Not Now") { dismiss() }.fixedSize()
            }
            Spacer(minLength: 4)
            if let next = step.next {
                Button("Next") { withAnimation(reduceMotion ? nil : Motion.quick) { step = next } }
                    .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
            } else {
                Button(settings.completedCodingAgentQuickstart ? "Done" : "Mark Complete") {
                    settings.completedCodingAgentQuickstart = true
                    dismiss()
                }
                .buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction).fixedSize()
            }
        }
        .onExitCommand { dismiss() }
        .onDisappear { demoTask?.cancel() }
        .task { await scanInstalledCLIs() }
        .onChange(of: step) { _, newStep in
            if (newStep == .verifySecret || newStep == .inspectOutbound), demoReport == nil {
                runDemoCheck()
            }
        }
    }

    private var stepBar: some View {
        HStack(spacing: 8) {
            ForEach(CodingAgentQuickstart.Step.allCases) { item in
                let active = item == step, prior = item.rawValue < step.rawValue
                Button { withAnimation(reduceMotion ? nil : Motion.quick) { step = item } } label: {
                    HStack(spacing: 6) {
                        Text("\(item.stepNumber)")
                            .font(.caption2.weight(.bold).monospacedDigit())
                            .frame(width: stepBadgeSize, height: stepBadgeSize)
                            .background(active ? Color.accentColor : (prior ? Color.green.opacity(0.22) : Color.primary.opacity(0.08)), in: Circle())
                            .foregroundStyle(active ? Color.white : (prior ? Color.green : Color.secondary))
                        Text(item.shortTitle).font(.caption.weight(active ? .semibold : .medium)).foregroundStyle(active ? .primary : .secondary).lineLimit(1).minimumScaleFactor(0.85)
                    }
                    .padding(.horizontal, 10).padding(.vertical, 6).frame(maxWidth: .infinity)
                    .background(active ? Color.accentColor.opacity(0.10) : Color.clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain).accessibilityAddTraits(active ? .isSelected : [])
            }
        }
        .padding(.horizontal, 18).padding(.vertical, 10)
    }

    private var connectStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeading(1, "Connect Your Coding Agent (127.0.0.1:\(doorPort))", "Point your coding CLI at Cloak's localhost gateway so every outbound request goes through secret blocking and PII masking.")
            SectionGroup("Detected Coding CLIs on PATH", symbol: "terminal") {
                if scanningTools {
                    HStack(spacing: 8) { ProgressView().controlSize(.small); Text("Scanning PATH for claude, codex, opencode, goose, and grok…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                } else if detectedTools.isEmpty {
                    Text("No featured coding CLIs found on PATH yet. Copy an env snippet below or connect any app in Connected Apps.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    VStack(spacing: 6) {
                        ForEach(detectedTools) { tool in
                            let wired = wiredToolIDs.contains(tool.id)
                            HStack(spacing: 8) {
                                Image(systemName: "terminal").font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(tool.name).font(.callout.weight(.medium))
                                    Text(tool.path).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(tool.path)
                                }
                                Spacer(minLength: 4)
                                StatusPill(wired ? "Connected" : "Detected", wired ? .ready : .off).fixedSize()
                            }
                        }
                    }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Text("Create a scoped key or connect with automatic config backup.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Button { dismiss(); showConnectedApps() } label: { Label("Open Connected Apps", systemImage: "arrow.up.right.square") }.controlSize(.small).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Create a scoped key or connect with automatic config backup.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Button { dismiss(); showConnectedApps() } label: { Label("Open Connected Apps", systemImage: "arrow.up.right.square") }.controlSize(.small).fixedSize()
                    }
                }
            }
            Divider()
            CodeSnippetBox(title: "Claude Code (Anthropic Messages API)", code: CodingAgentQuickstart.claudeCodeEnvSnippet(port: doorPort), buttonTitle: "Copy Env Snippet")
            CodeSnippetBox(title: "OpenAI-Compatible CLIs (ChatGPT, Antigravity, OpenCode, Goose, Grok)", code: CodingAgentQuickstart.openAICompatibleEnvSnippet(port: doorPort), buttonTitle: "Copy Env Snippet")
        }
    }

    private var verifySecretStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeading(2, "Verify Secret Interception", "Run Cloak's in-memory Firewall check with test Stripe and AWS keys, then optionally test your live localhost gateway.")
            SectionGroup(title: "In-App Firewall Check", symbol: "shield.lefthalf.filled") {
                HStack(spacing: 8) {
                    if let report = demoReport, demoRunCount > 0 {
                        Text("Run #\(demoRunCount.formatted()) · \(report.ranAt.formatted(date: .omitted, time: .standard))")
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Button { runDemoCheck() } label: {
                        HStack(spacing: 4) {
                            if runningDemo { ProgressView().controlSize(.mini) }
                            Text(runningDemo ? "Testing…" : (demoReport == nil ? "Run Check" : "Run Again"))
                        }
                    }
                    .controlSize(.small).disabled(runningDemo).fixedSize()
                    .tip("Tests your live Firewall Rules locally with synthetic Stripe & AWS keys (0 bytes sent).")
                }
            } content: {
                if let report = demoReport {
                    let blocked = report.secretBlocked && report.bytesSentOnSecretAttempt == 0
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            StatusPill(blocked ? "Blocked · 0 bytes sent" : "Not blocked", blocked ? .ready : .blocked).fixedSize()
                            if let code = report.secretErrorCode { Text(code).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1) }
                            if !report.policyBlockSecrets {
                                Spacer(minLength: 4)
                                Button("Enable in Firewall Rules…") { dismiss(); AppDelegate.current?.showFirewallRules() }.controlSize(.mini).fixedSize()
                            }
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            TMFlowLayout(spacing: 6) {
                                StatusPill(blocked ? "Blocked · 0 bytes sent" : "Not blocked", blocked ? .ready : .blocked)
                                if let code = report.secretErrorCode { Text(code).font(.caption.monospaced()).foregroundStyle(.secondary) }
                            }
                            if !report.policyBlockSecrets {
                                Button("Enable in Firewall Rules…") { dismiss(); AppDelegate.current?.showFirewallRules() }.controlSize(.mini).fixedSize()
                            }
                        }
                    }
                    KeyValueRow("Detected", value: report.detectedSecretKinds.isEmpty ? "None" : report.detectedSecretKinds.joined(separator: ", "))
                    Text(report.secretBlockMessage).font(.caption).foregroundStyle(report.secretBlocked ? Color.secondary : .orange).fixedSize(horizontal: false, vertical: true)
                } else {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Running in-app firewall check…").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            Divider()
            CodeSnippetBox(
                title: "Try Live Local Interception",
                code: CodingAgentQuickstart.syntheticSecretCurlCommand(port: doorPort),
                buttonTitle: "Copy curl Command",
                caption: "Sends test Stripe and AWS keys in a simulated tool_result to 127.0.0.1:\(doorPort)/v1/messages. Cloak refuses locally (secret_blocked, 0 bytes sent upstream)."
            )
        }
    }

    private var inspectOutboundStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeading(3, "Inspect What Was Sent Onward", "Sensitive emails, local paths, private IPs, and private terms are replaced with reversible aliases before leaving your Mac.")
            if let report = demoReport {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: 14) {
                        outboundPreviewCard(title: "Masked Outbound", badge: "\(report.maskedEntityCount.formatted()) masked", active: report.maskedEntityCount > 0, body: report.maskedOutboundPrompt, monospaced: true, caption: "Raw contact, path, and private project terms never appear on the wire.")
                            .frame(minWidth: 225, maxWidth: .infinity, alignment: .leading)
                        outboundPreviewCard(title: "Restored on this Mac", badge: "\(report.restoredPlaceholderCount.formatted()) restored", active: report.restoredPlaceholderCount > 0, body: report.restoredLocalReply, monospaced: false, caption: "Restored only in replies you read; tool-call arguments stay masked.")
                            .frame(minWidth: 225, maxWidth: .infinity, alignment: .leading)
                    }
                    VStack(alignment: .leading, spacing: 12) {
                        outboundPreviewCard(title: "Masked Outbound", badge: "\(report.maskedEntityCount.formatted()) masked", active: report.maskedEntityCount > 0, body: report.maskedOutboundPrompt, monospaced: true, caption: "Raw contact, path, and private project terms never appear on the wire.")
                        outboundPreviewCard(title: "Restored on this Mac", badge: "\(report.restoredPlaceholderCount.formatted()) restored", active: report.restoredPlaceholderCount > 0, body: report.restoredLocalReply, monospaced: false, caption: "Restored only in replies you read; tool-call arguments stay masked.")
                    }
                }
            } else {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Running local masking preview…").font(.caption).foregroundStyle(.secondary)
                }
            }
            Divider()
            SectionGroup("Inspect Live Traffic & Receipts", symbol: "waveform.path.ecg") {
                Text("Open Live Traffic to see blocked secrets, masked entity counts, and immutable receipts for every connected agent.")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        Button { dismiss(); showLiveTraffic() } label: { Label("Open Live Traffic", systemImage: "waveform.path.ecg") }.controlSize(.small).fixedSize()
                        Button { dismiss(); showConnectedApps() } label: { Label("Connected Apps", systemImage: "app.connected.to.app.below.fill") }.controlSize(.small).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        Button { dismiss(); showLiveTraffic() } label: { Label("Open Live Traffic", systemImage: "waveform.path.ecg") }.controlSize(.small).fixedSize()
                        Button { dismiss(); showConnectedApps() } label: { Label("Connected Apps", systemImage: "app.connected.to.app.below.fill") }.controlSize(.small).fixedSize()
                    }
                }
            }
        }
    }

    private func outboundPreviewCard(title: String, badge: String, active: Bool, body: String, monospaced: Bool, caption: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(title).font(.caption.weight(.semibold)).lineLimit(1)
                Spacer(minLength: 4)
                StatusPill(badge, active ? .ready : .off).fixedSize()
            }
            Text(body).font(monospaced ? .caption.monospaced() : .caption).foregroundStyle(monospaced ? Color.secondary : Color.primary)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            Text(caption).font(.caption2).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func stepHeading(_ number: Int, _ title: String, _ subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("STEP \(number)").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor)
            Text(title).font(.title3.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
            Text(subtitle).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func runDemoCheck() {
        guard !runningDemo else { return }
        runningDemo = true
        let policy = settings.doorPrivacyPolicy
        demoTask?.cancel()
        demoTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(140))
            guard !Task.isCancelled else { runningDemo = false; return }
            demoReport = SecretFirewallDemo.run(input: nil, policy: policy)
            demoRunCount += 1
            runningDemo = false
        }
    }

    private func scanInstalledCLIs() async {
        scanningTools = true
        let baseURL = doorBaseURL, openAIBaseURL = doorOpenAIBaseURL
        let (found, wired) = await Task.detached(priority: .utility) {
            let tools = CodingAgentQuickstart.detectFeaturedTools()
            let wiredIDs = Set(tools.filter { AgentAutoWirer.isWired(toolID: $0.id, baseURL: baseURL, openAIBaseURL: openAIBaseURL) }.map(\.id))
            return (tools, wiredIDs)
        }.value
        detectedTools = found; wiredToolIDs = wired; scanningTools = false
    }
}
