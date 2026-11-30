import CloakChat
import CloakSupervisor
import SwiftUI

/// Streamlined 2-step First-60-Seconds onboarding tour shown once on first launch
/// and replayable anytime from the menu bar ("Take a Tour…") or Settings → General → Status.
/// Inspects this Mac's hardware, installed coding agents, and running localhost model servers
/// so users start immediately with either Private Offline Chat or Protected Coding Agents.
struct TourView: View {
    let chat: Chat
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    let showAdvancedSettings: () -> Void
    let showConnectedApps: () -> Void
    let showServingSettings: (() -> Void)?
    @Environment(\.dismiss) private var dismiss
    @State private var step: Int
    @State private var detectedTools: [DetectedCodingTool] = []
    @State private var detectedServers: [String] = []

    init(
        chat: Chat,
        initialStep: Int = 0,
        showNearSettings: @escaping () -> Void,
        showLlamaSettings: @escaping () -> Void,
        showAdvancedSettings: @escaping () -> Void,
        showConnectedApps: @escaping () -> Void,
        showServingSettings: (() -> Void)? = nil
    ) {
        self.chat = chat
        self.showNearSettings = showNearSettings
        self.showLlamaSettings = showLlamaSettings
        self.showAdvancedSettings = showAdvancedSettings
        self.showConnectedApps = showConnectedApps
        self.showServingSettings = showServingSettings
        _step = State(initialValue: min(max(initialStep, 0), 1))
    }

    private let totalSteps = 2
    private static let agentDocsURL = URL(string: "https://regents.sh/cloak#agent")!
    private static let walletGuideURL = URL(string: "https://regents.sh/docs/cloak/wallets")!

    private var localFits: Bool {
        chat.recommendedLocalDownload.fits
    }

    private var detectedSummary: String? {
        var names = detectedTools.map(\.name)
        for server in detectedServers where !names.contains(server) {
            names.append(server)
        }
        guard !names.isEmpty else { return nil }
        return names.prefix(5).joined(separator: " · ")
    }

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if step == 0 {
                    startStep
                } else {
                    boundariesStep
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .padding(24)

            Divider()

            HStack {
                Button("Skip") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Spacer()
                HStack(spacing: 2) {
                    ForEach(0..<totalSteps, id: \.self) { index in
                        Button {
                            step = index
                        } label: {
                            Circle()
                                .fill(index == step ? Color.accentColor : Color.secondary.opacity(0.32))
                                .frame(width: 7, height: 7)
                                .frame(width: 20, height: 20)
                                .contentShape(.circle)
                        }
                        .buttonStyle(.plain)
                        .hover(Circle())
                        .accessibilityLabel("Step \(index + 1) of \(totalSteps)")
                    }
                }
                Spacer()
                if step > 0 {
                    Button("Back") { step -= 1 }
                }
                if step < totalSteps - 1 {
                    Button("Next") { step += 1 }
                        .buttonStyle(.glassProminent)
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("Start Using Cloak") { dismiss() }
                        .buttonStyle(.glassProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
        }
        .frame(width: 630, height: 575)
        .task {
            let tools = await Task.detached(priority: .utility) {
                LocalToolDetector.detectInstalled()
            }.value
            detectedTools = tools
            let servers = await LocalServerDiscovery.discover(timeout: 0.6)
            var uniqueServers: [String] = []
            for model in servers {
                let label = model.server.rawValue
                if !uniqueServers.contains(label) {
                    uniqueServers.append(label)
                }
            }
            detectedServers = uniqueServers
        }
    }

    // MARK: Step 1 — First 60 Seconds (Two Primary Choices + Compact Profile Strip)

    private var startStep: some View {
        let hardware = MacHardwareProfile.current
        let download = chat.recommendedLocalDownload
        let size = DownloadSection.text(download.total)
        let installed = download.state == .installed
        let profile = chat.settings.securityProfile

        return VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text("Welcome to Cloak")
                        .font(.title2.weight(.semibold))
                    Spacer(minLength: 8)
                    Text(hardware.summaryBadge)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color.primary.opacity(0.06), in: Capsule())
                }
                Text("Private AI for your Mac. Pick how you want to start — you can switch or combine modes anytime.")
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                if let detectedSummary {
                    HStack(spacing: 6) {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.caption)
                            .foregroundStyle(.green)
                        Text("Detected on this Mac: \(detectedSummary)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    .padding(.top, 2)
                }
            }

            VStack(spacing: 10) {
                // Primary Choice 1: Start Private Offline Chat
                PrimaryChoiceCard(
                    symbol: "laptopcomputer",
                    tint: .green,
                    title: "Start Private Offline Chat",
                    badge: installed ? "Ready · Offline" : download.isUnderWay ? "Downloading" : "Free · Offline",
                    detail: localChatDetail(download: download, size: size, installed: installed, memoryGiB: hardware.memoryGiB),
                    actionTitle: installed ? "Open Local Chat" : download.isUnderWay ? "View Progress" : (localFits ? "Download (\(size))" : "Local Models…"),
                    prominent: true
                ) {
                    chat.selectMode(.llama)
                    if localFits {
                        if !installed && !download.isUnderWay {
                            chat.downloadRecommendedLocalModel()
                        }
                        dismiss()
                    } else {
                        dismiss()
                        showLlamaSettings()
                    }
                }

                // Primary Choice 2: Protect My Coding Agents
                PrimaryChoiceCard(
                    symbol: "cable.connector",
                    tint: .accentColor,
                    title: "Protect My Coding Agents",
                    badge: "127.0.0.1:8742 · PII Redaction",
                    detail: codingAgentsDetail,
                    actionTitle: "Connect Apps…",
                    prominent: false
                ) {
                    dismiss()
                    showConnectedApps()
                }
            }

            // Compact Security Profile + Optional Cloud & Darkbloom Earn Strip
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: profile.symbol)
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(profile == .localOnly ? .green : (profile == .anonCloud ? .purple : .accentColor))
                    Text("Security Profile")
                        .font(.callout.weight(.semibold))
                    Spacer(minLength: 8)
                    Picker(
                        "Security Profile",
                        selection: Binding(
                            get: { chat.settings.securityProfile },
                            set: { chat.settings.securityProfile = $0 }
                        )
                    ) {
                        ForEach(SecurityProfile.allCases) { option in
                            Text(option.shortTitle).tag(option)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }

                Divider()

                SecondaryOptionRow(
                    symbol: "cloud",
                    title: "Private Cloud",
                    badge: profile.allowsAnyCloud
                        ? (profile == .anonCloud ? "zkAPI Only" : "4 Providers")
                        : "Cloud Disabled",
                    badgeTint: profile.allowsAnyCloud ? .accentColor : .secondary,
                    detail: profile.allowsAnyCloud
                        ? "Boundless, NEAR AI, Venice, and zkAPI — zero-account or hardware TEE cloud AI."
                        : "Disabled with the '\(profile.shortTitle)' security profile. Switch to zkAPI only or Cloud allowed.",
                    actionTitle: "Set Up…",
                    disabled: !profile.allowsAnyCloud
                ) {
                    dismiss()
                    showNearSettings()
                }

                if let showServingSettings {
                    SecondaryOptionRow(
                        symbol: "server.rack",
                        title: "Darkbloom Earn",
                        badge: profile.allowsNetworkServing ? "Darkbloom" : "Cloud Allowed Only",
                        badgeTint: profile.allowsNetworkServing ? .purple : .secondary,
                        detail: profile.allowsNetworkServing
                            ? "Serve inference from your machine and earn with in-use and idle compute/RAM caps."
                            : "Disabled with the '\(profile.shortTitle)' security profile. Offline models work under Local Chat above.",
                        actionTitle: "Settings…",
                        disabled: !profile.allowsNetworkServing
                    ) {
                        dismiss()
                        showServingSettings()
                    }
                }
            }
            .padding(12)
            .background(Color.accentColor.opacity(0.06), in: ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true))
            .overlay(ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true).stroke(Color.accentColor.opacity(0.20), lineWidth: 1))
        }
    }

    private func localChatDetail(download: ModelDownload, size: String, installed: Bool, memoryGiB: Int) -> String {
        if installed {
            return "\(download.model.label) is ready for instant offline chat — or reuse Ollama, LM Studio, mlx-serve, Splash & Darkbloom Local on 127.0.0.1."
        }
        if download.isUnderWay {
            return "Downloading \(download.model.label) (\(DownloadSection.text(download.done)) of \(size))…"
        }
        if localFits {
            let codingHint = memoryGiB >= 64 ? " Qwen 3.8 Flash Next (best local coding model) also fits this Mac." : ""
            return "Download \(download.model.label) (\(size)) once for fast offline chat with no account or crypto.\(codingHint)"
        }
        return "Reuse a running local server on 127.0.0.1, or switch Security Profile below to enable Private Cloud."
    }

    private var codingAgentsDetail: String {
        if !detectedTools.isEmpty {
            let names = detectedTools.prefix(4).map(\.name).joined(separator: ", ")
            return "Route \(names) and other tools through Cloak with pre-send secret blocking, PII redaction, and spend caps across local ($0) or cloud models."
        }
        return "Route Claude Code, OpenCode, Goose, and Grok Build through Cloak with secret blocking, PII redaction, and daily spend caps."
    }

    // MARK: Step 2 — Built-In Privacy Boundaries

    private var boundariesStep: some View {
        let profile = chat.settings.securityProfile

        return VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Built-In Privacy Boundaries")
                    .font(.title2.weight(.semibold))
                Text("Each protection layer has a clear, enforced boundary — nothing leaks silently.")
                    .foregroundStyle(.secondary)
            }

            VStack(spacing: 10) {
                BoundaryTourRow(
                    symbol: "lock.laptopcomputer",
                    tint: .green,
                    title: "Local stays on your Mac",
                    detail: "Built-in models (Qwen 3.5 4B, Inkling 2 Mini, Qwen 3.8 27B, Qwen 3.8 Flash Next), approved project folders, photos, offline Local Voice, and memory stay strictly offline.",
                    actionTitle: "Local Models…"
                ) {
                    dismiss()
                    showLlamaSettings()
                }

                BoundaryTourRow(
                    symbol: "checkmark.shield",
                    tint: .accentColor,
                    title: "Private Cloud & Privacy Shield",
                    detail: "Secret Tripwire blocks leaked API keys, PII aliases mask private terms, and you can review exact cloud prompts before sending across Boundless, NEAR AI, Venice, and zkAPI.",
                    actionTitle: "Funds…",
                    disabled: !profile.allowsAnyCloud
                ) {
                    dismiss()
                    DispatchQueue.main.async {
                        chat.showingWallet = true
                    }
                }

                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: Chat.Kind.agentSymbol)
                        .font(.title3)
                        .foregroundStyle(.purple)
                        .frame(width: 26)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Quick Prompt & Sealed Agent Box")
                            .font(.headline)
                        Text("Summon Cloak from any app with your global shortcut, or run coding tasks inside a NIC-less Linux microVM routed over Tor.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    HStack(spacing: 6) {
                        Button("Shortcut…") {
                            dismiss()
                            showAdvancedSettings()
                        }
                        .controlSize(.small)
                        Link(destination: Self.agentDocsURL) {
                            HStack(spacing: 3) {
                                Text("Docs")
                                Image(systemName: "arrow.up.right")
                                    .font(.caption2)
                            }
                        }
                        .controlSize(.small)
                    }
                }
                .padding(12)
                .background(Color(nsColor: .controlBackgroundColor), in: ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true))
                .overlay(ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true).stroke(Color(nsColor: .separatorColor), lineWidth: 1))
            }

            Spacer(minLength: 0)

            HStack(spacing: 6) {
                Text("Cloak is beta software — keep cloud wallet balances small ($5–$20) and back up keys with .cloakvault.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Link(destination: Self.walletGuideURL) {
                    HStack(spacing: 3) {
                        Text("Wallet guide")
                        Image(systemName: "arrow.up.right")
                            .font(.caption2)
                    }
                    .font(.caption)
                }
            }
        }
    }
}

private struct PrimaryChoiceCard: View {
    let symbol: String
    let tint: Color
    let title: String
    let badge: String
    let detail: String
    let actionTitle: String
    let prominent: Bool
    let action: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: symbol)
                .font(.title2)
                .foregroundStyle(tint)
                .frame(width: 30)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(title)
                        .font(.headline)
                    Text(badge)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(tint)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(tint.opacity(0.14), in: Capsule())
                        .fixedSize()
                }
                Text(detail)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            if prominent {
                Button(actionTitle, action: action)
                    .buttonStyle(.borderedProminent)
                    .controlSize(.regular)
            } else {
                Button(actionTitle, action: action)
                    .controlSize(.regular)
            }
        }
        .padding(14)
        .background(Color(nsColor: .controlBackgroundColor), in: ConcentricRectangle(corners: .concentric(minimum: .fixed(12)), isUniform: true))
        .overlay(ConcentricRectangle(corners: .concentric(minimum: .fixed(12)), isUniform: true).stroke(Color(nsColor: .separatorColor), lineWidth: 1))
    }
}

private struct SecondaryOptionRow: View {
    let symbol: String
    let title: String
    let badge: String
    let badgeTint: Color
    let detail: String
    let actionTitle: String
    var disabled = false
    let action: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: symbol)
                .font(.callout)
                .foregroundStyle(disabled ? AnyShapeStyle(.secondary) : AnyShapeStyle(.tint))
                .frame(width: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(title)
                        .font(.callout.weight(.semibold))
                    Text(badge)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(badgeTint)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(badgeTint.opacity(0.14), in: Capsule())
                        .fixedSize()
                }
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(actionTitle, action: action)
                .controlSize(.small)
                .disabled(disabled)
        }
        .opacity(disabled ? 0.62 : 1)
    }
}

private struct BoundaryTourRow: View {
    let symbol: String
    let tint: Color
    let title: String
    let detail: String
    let actionTitle: String
    var disabled = false
    let action: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(disabled ? AnyShapeStyle(.secondary) : AnyShapeStyle(tint))
                .frame(width: 26)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.headline)
                Text(detail)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(actionTitle, action: action)
                .controlSize(.small)
                .disabled(disabled)
        }
        .padding(12)
        .opacity(disabled ? 0.62 : 1)
        .background(Color(nsColor: .controlBackgroundColor), in: ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true))
        .overlay(ConcentricRectangle(corners: .concentric(minimum: .fixed(10)), isUniform: true).stroke(Color(nsColor: .separatorColor), lineWidth: 1))
    }
}
