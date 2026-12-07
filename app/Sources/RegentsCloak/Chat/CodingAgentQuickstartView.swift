import CloakChat
import CloakDoor
import SwiftUI

/// Subtle, non-blocking Chat-bar shield icon inviting the user to run the
/// 3-step Coding-Agent Protection Quickstart when they choose.
///
/// - While incomplete (`!completed`): renders a compact `shield.lefthalf.filled`
///   glyph with an ambient accent halo and a gentle periodic metallic sheen
///   sweep. When macOS Reduce Motion is enabled, renders a calm static accent
///   halo with zero motion.
/// - Once completed (`completed == true`): turns shimmer completely off and
///   settles into a quiet `checkmark.shield` toolbar icon that remains
///   clickable anytime to review or re-run checks.
struct CodingAgentQuickstartButton: View {
    let completed: Bool
    let action: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let badge = CodingAgentQuickstart.BadgeState(completed: completed, reduceMotion: reduceMotion)
        Button(action: action) {
            ZStack {
                if badge.animatesShimmer {
                    TimelineView(.animation(minimumInterval: 1.0 / 30.0)) { context in
                        let cycle = 3.4
                        let phase = context.date.timeIntervalSinceReferenceDate
                            .truncatingRemainder(dividingBy: cycle)
                        let sweepWindow = 1.35
                        let sweepProgress: CGFloat? = phase < sweepWindow ? CGFloat(phase / sweepWindow) : nil
                        let wave = 0.5 + 0.5 * sin(phase * (.pi * 2.0 / cycle))
                        let baseHalo = colorScheme == .dark ? 0.18 : 0.12
                        let haloOpacity = baseHalo + (0.10 * wave)
                        activeShield(symbol: badge.symbolName, sweepProgress: sweepProgress, haloOpacity: haloOpacity)
                    }
                } else if badge.showsAccentHalo {
                    activeShield(
                        symbol: badge.symbolName,
                        sweepProgress: nil,
                        haloOpacity: colorScheme == .dark ? 0.22 : 0.15
                    )
                } else {
                    Image(systemName: badge.symbolName)
                        .imageScale(.medium)
                        .foregroundStyle(.secondary)
                }
            }
            .frame(width: 26, height: 24)
            .contentShape(Circle())
        }
        .tip(badge.tooltip)
        .accessibilityLabel("Coding-Agent Protection Quickstart")
        .accessibilityValue(badge.accessibilityValue)
        .animation(reduceMotion ? nil : Motion.settle, value: completed)
    }

    private func activeShield(symbol: String, sweepProgress: CGFloat?, haloOpacity: Double) -> some View {
        ZStack {
            Circle()
                .fill(Color.accentColor.opacity(haloOpacity))
                .frame(width: 22, height: 22)
                .blur(radius: 4)
                .allowsHitTesting(false)

            Image(systemName: symbol)
                .imageScale(.medium)
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(Color.accentColor)
                .overlay {
                    if let sweepProgress {
                        let offset = -20 + (40 * sweepProgress)
                        LinearGradient(
                            stops: [
                                .init(color: .clear, location: 0.0),
                                .init(color: .white.opacity(colorScheme == .dark ? 0.85 : 0.72), location: 0.48),
                                .init(color: Color.accentColor.opacity(0.65), location: 0.62),
                                .init(color: .clear, location: 1.0),
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                        .frame(width: 14, height: 24)
                        .rotationEffect(.degrees(22))
                        .offset(x: offset)
                        .mask {
                            Image(systemName: symbol)
                                .imageScale(.medium)
                        }
                        .allowsHitTesting(false)
                    }
                }
        }
    }
}

/// Compact 3-step Coding-Agent Protection Quickstart sheet opened on demand
/// from the Chat toolbar (never forced on first launch).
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
    @State private var copiedID: String?
    @State private var copyResetTask: Task<Void, Never>?

    private var doorPort: UInt16 { settings.doorPort }
    private var doorBaseURL: String { "http://127.0.0.1:\(doorPort)" }
    private var doorOpenAIBaseURL: String { "http://127.0.0.1:\(doorPort)/v1" }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            stepBar
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    switch step {
                    case .connect:
                        connectStep
                    case .verifySecret:
                        verifySecretStep
                    case .inspectOutbound:
                        inspectOutboundStep
                    }
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            footer
        }
        .frame(width: 580, height: 550)
        .onExitCommand { dismiss() }
        .task {
            await scanInstalledCLIs()
        }
        .onChange(of: step) { _, newStep in
            if (newStep == .verifySecret || newStep == .inspectOutbound), demoReport == nil {
                demoReport = SecretFirewallDemo.run()
            }
        }
        .onDisappear {
            copyResetTask?.cancel()
        }
    }

    // MARK: - Header & Step Bar

    private var header: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: settings.completedCodingAgentQuickstart ? "checkmark.shield.fill" : "shield.lefthalf.filled")
                .font(.title2)
                .foregroundStyle(settings.completedCodingAgentQuickstart ? Color.green : Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 8) {
                    Text("Coding-Agent Protection Quickstart")
                        .font(.headline)
                    if settings.completedCodingAgentQuickstart {
                        StatusPill("Completed", .ready)
                    } else {
                        StatusPill("Step \(step.stepNumber) of 3", .working)
                    }
                }
                Text("Route Claude Code, Codex, OpenCode, Goose, or Grok through CloakDoor (127.0.0.1:\(doorPort)) — no cloud account or VM required.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    private var stepBar: some View {
        HStack(spacing: 8) {
            ForEach(CodingAgentQuickstart.Step.allCases) { item in
                let active = item == step
                let prior = item.rawValue < step.rawValue
                Button {
                    withAnimation(reduceMotion ? nil : Motion.quick) {
                        step = item
                    }
                } label: {
                    HStack(spacing: 6) {
                        Text("\(item.stepNumber)")
                            .font(.caption2.weight(.bold).monospacedDigit())
                            .frame(width: 18, height: 18)
                            .background(
                                active
                                    ? Color.accentColor
                                    : (prior ? Color.green.opacity(0.22) : Color.primary.opacity(0.08)),
                                in: Circle()
                            )
                            .foregroundStyle(active ? Color.white : (prior ? Color.green : Color.secondary))
                        Text(item.shortTitle)
                            .font(.caption.weight(active ? .semibold : .medium))
                            .foregroundStyle(active ? .primary : .secondary)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity)
                    .background(
                        active ? Color.accentColor.opacity(0.10) : Color.clear,
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(active ? Color.accentColor.opacity(0.35) : Color.clear, lineWidth: 1)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 10)
    }

    // MARK: - Step 1: Connect Coding Agent

    private var connectStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeading(
                number: 1,
                title: "Connect Your Coding Agent (127.0.0.1:\(doorPort))",
                subtitle: "Point your coding CLI at CloakDoor's localhost gateway so every outbound request goes through secret blocking and PII masking."
            )

            sectionCard(title: "Detected Coding CLIs on PATH", symbol: "terminal") {
                if scanningTools {
                    HStack(spacing: 8) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Scanning PATH for claude, codex, opencode, goose, and grok…")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } else if detectedTools.isEmpty {
                    Text("No featured coding CLIs found on PATH yet (checked claude, codex, opencode, goose, grok). You can still copy an env snippet below or connect any app in Connected Apps.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(detectedTools) { tool in
                            let wired = wiredToolIDs.contains(tool.id)
                            HStack(spacing: 8) {
                                Image(systemName: "terminal")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(tool.name)
                                        .font(.callout.weight(.medium))
                                    Text(tool.path)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                                Spacer(minLength: 4)
                                StatusPill(wired ? "Connected" : "Detected", wired ? .ready : .off)
                            }
                        }
                    }
                }

                Divider()
                HStack(spacing: 8) {
                    Text("Create a scoped key or 1-click connect with automatic config backup.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button {
                        dismiss()
                        showConnectedApps()
                    } label: {
                        Label("Open Connected Apps", systemImage: "arrow.up.right.square")
                    }
                    .controlSize(.small)
                }
            }

            snippetCard(
                id: "claude-env",
                title: "Claude Code (Anthropic Messages API)",
                buttonTitle: "Copy Env Snippet",
                code: CodingAgentQuickstart.claudeCodeEnvSnippet(port: doorPort)
            )

            snippetCard(
                id: "openai-env",
                title: "OpenAI-Compatible CLIs (Codex, OpenCode, Goose, Grok)",
                buttonTitle: "Copy Env Snippet",
                code: CodingAgentQuickstart.openAICompatibleEnvSnippet(port: doorPort)
            )
        }
    }

    // MARK: - Step 2: Verify Secret Interception

    private var verifySecretStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            stepHeading(
                number: 2,
                title: "Verify Secret Interception",
                subtitle: "Run Cloak's real in-memory Firewall check with synthetic Stripe and AWS keys, then optionally test your live localhost gateway."
            )

            sectionCard(title: "In-App Synthetic Secret Check (Zero Network)", symbol: "shield.lefthalf.filled") {
                HStack(spacing: 8) {
                    if let report = demoReport {
                        StatusPill(
                            report.secretBlocked && report.bytesSentOnSecretAttempt == 0
                                ? "Blocked · 0 bytes sent"
                                : "Check failed",
                            report.secretBlocked && report.bytesSentOnSecretAttempt == 0 ? .ready : .blocked
                        )
                        if let code = report.secretErrorCode {
                            Text(code)
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        StatusPill("Ready", .off)
                    }
                    Spacer()
                    Button(demoReport == nil ? "Run Check" : "Run Again") {
                        demoReport = SecretFirewallDemo.run()
                    }
                    .controlSize(.small)
                }

                if let report = demoReport {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Text("Detected:")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                            Text(report.detectedSecretKinds.joined(separator: ", "))
                                .font(.caption.weight(.medium))
                        }
                        Text(report.secretBlockMessage)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
                }
            }

            snippetCard(
                id: "secret-curl",
                title: "Try Live Local Interception (Synthetic Canaries Only)",
                buttonTitle: "Copy curl Command",
                code: CodingAgentQuickstart.syntheticSecretCurlCommand(port: doorPort),
                caption: "Sends synthetic Stripe and AWS keys in a simulated tool_result to 127.0.0.1:\(doorPort)/v1/messages. CloakDoor refuses locally (secret_blocked, 0 bytes sent upstream)."
            )
        }
    }

    // MARK: - Step 3: Inspect What Was Sent Onward

    private var inspectOutboundStep: some View {
        let report = demoReport ?? SecretFirewallDemo.run()
        return VStack(alignment: .leading, spacing: 14) {
            stepHeading(
                number: 3,
                title: "Inspect What Was Sent Onward",
                subtitle: "Sensitive emails, local paths, private IPs, and private terms are replaced with reversible aliases before leaving your Mac."
            )

            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Text("Masked Outbound")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        StatusPill("\(report.maskedEntityCount) masked", .ready)
                    }
                    Text(report.maskedOutboundPrompt)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
                    Text("Raw contact, path, and private project terms never appear on the wire.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.separator))

                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Text("Restored Locally")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        StatusPill("\(report.restoredPlaceholderCount) restored", .ready)
                    }
                    Text(report.restoredLocalReply)
                        .font(.caption)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
                    Text("Restored only in human-facing replies on this Mac; tool-call arguments stay masked.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.separator))
            }

            sectionCard(title: "Inspect Live Traffic & Receipts", symbol: "waveform.path.ecg") {
                Text("Open Live Traffic to see blocked secrets, masked entity counts, and immutable \"What Cloak sent\" receipts for every connected agent.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button {
                        dismiss()
                        showLiveTraffic()
                    } label: {
                        Label("Open Live Traffic", systemImage: "waveform.path.ecg")
                    }
                    .controlSize(.small)

                    Button {
                        dismiss()
                        showConnectedApps()
                    } label: {
                        Label("Connected Apps", systemImage: "app.connected.to.app.below.fill")
                    }
                    .controlSize(.small)
                }
            }
        }
    }

    // MARK: - Footer

    private var footer: some View {
        HStack(spacing: 10) {
            if let previous = step.previous {
                Button("Back") {
                    withAnimation(reduceMotion ? nil : Motion.quick) {
                        step = previous
                    }
                }
            } else {
                Button("Not Now") {
                    dismiss()
                }
            }

            Spacer()

            if let next = step.next {
                Button("Next") {
                    withAnimation(reduceMotion ? nil : Motion.quick) {
                        step = next
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            } else {
                Button(settings.completedCodingAgentQuickstart ? "Done" : "Mark Complete") {
                    settings.completedCodingAgentQuickstart = true
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
    }

    // MARK: - Shared Helpers

    private func stepHeading(number: Int, title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("STEP \(number)")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(Color.accentColor)
            Text(title)
                .font(.title3.weight(.semibold))
            Text(subtitle)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func sectionCard<Content: View>(
        title: String,
        symbol: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            content()
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.separator))
    }

    private func snippetCard(
        id: String,
        title: String,
        buttonTitle: String,
        code: String,
        caption: String? = nil
    ) -> some View {
        let isCopied = copiedID == id
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    copySnippet(code, id: id)
                } label: {
                    Label(isCopied ? "Copied" : buttonTitle, systemImage: isCopied ? "checkmark" : "doc.on.doc")
                }
                .controlSize(.small)
            }
            Text(code)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator))
            if let caption {
                Text(caption)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.separator))
    }

    private func copySnippet(_ text: String, id: String) {
        Clipboard.copy(text)
        copiedID = id
        copyResetTask?.cancel()
        copyResetTask = Task {
            try? await Task.sleep(for: .seconds(1.8))
            guard !Task.isCancelled else { return }
            if copiedID == id { copiedID = nil }
        }
    }

    private func scanInstalledCLIs() async {
        scanningTools = true
        let baseURL = doorBaseURL
        let openAIBaseURL = doorOpenAIBaseURL
        let (found, wired) = await Task.detached(priority: .utility) {
            let tools = CodingAgentQuickstart.detectFeaturedTools()
            var wiredIDs: Set<String> = []
            for tool in tools where AgentAutoWirer.isWired(
                toolID: tool.id,
                baseURL: baseURL,
                openAIBaseURL: openAIBaseURL
            ) {
                wiredIDs.insert(tool.id)
            }
            return (tools, wiredIDs)
        }.value
        detectedTools = found
        wiredToolIDs = wired
        scanningTools = false
    }
}
