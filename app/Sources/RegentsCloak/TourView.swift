import CloakChat
import CloakDoor
import CloakSupervisor
import SwiftUI

/// The Welcome sheet over Chat: shown once on first launch, and again from the
/// menu bar, Settings → Status, or ⌘/. Both "Get started" and "Connect apps"
/// guide the user through a short 3-step tour before entering Chat or Connected Apps.
struct TourView: View {
    private enum Track: Equatable {
        case getStarted, connectApps

        var eyebrow: String { self == .getStarted ? "GET STARTED" : "CONNECT APPS" }
        var finishTitle: String { self == .getStarted ? "Start Chatting" : "Open Connected Apps" }
    }

    let chat: Chat
    let showConnectedApps: () -> Void
    var showPhonePairing: () -> Void = {}

    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var track: Track?
    @State private var step = 0
    @State private var detectedTools: [DetectedCodingTool] = []

    private let totalSteps = 3

    var body: some View {
        Group {
            if let track {
                guidedTour(track)
            } else {
                landingView
            }
        }
        .frame(width: track == nil ? 420 : 500)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: track)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: step)
        .onExitCommand { dismiss() }
        .onReceive(NotificationCenter.default.publisher(for: .cloakDismissActiveSheet)) { _ in dismiss() }
        .task {
            let found = await Task.detached(priority: .utility) { CodingAgentQuickstart.detectFeaturedTools() }.value
            detectedTools = found
        }
    }

    private var landingView: some View {
        VStack(spacing: 22) {
            HStack(alignment: .top) {
                Spacer(minLength: 24)
                VStack(spacing: 6) {
                    Text("Welcome")
                        .font(.title.weight(.semibold))
                    Text("Private AI that runs on this Mac.")
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                closeButton
            }

            VStack(spacing: 10) {
                Button {
                    track = .getStarted
                    step = 0
                } label: {
                    Text("Get started")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.cloakProminent)
                .keyboardShortcut(.defaultAction)
                .accessibilityIdentifier("cloak.tour.getStarted")

                Button {
                    track = .connectApps
                    step = 0
                } label: {
                    Text("Connect apps")
                        .frame(maxWidth: .infinity)
                }
                .accessibilityIdentifier("cloak.tour.connectApps")

                Button {
                    dismiss()
                    showPhonePairing()
                } label: {
                    Label("Pair iPhone & Web (Optional)", systemImage: "laptopcomputer.and.iphone")
                        .frame(maxWidth: .infinity)
                }
                .accessibilityIdentifier("cloak.tour.pairPhone")
            }
            .controlSize(.extraLarge)

            Text(caption ?? "Pick a quick 3-step tour — takes under 30 seconds.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(28)
    }

    private func guidedTour(_ activeTrack: Track) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("\(activeTrack.eyebrow) · \(step + 1) OF \(totalSteps)")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                        .accessibilityIdentifier("cloak.tour.stepLabel")
                    Text(stepHeader(activeTrack, step).title)
                        .font(.title3.weight(.semibold))
                    Text(stepHeader(activeTrack, step).subtitle)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                closeButton
            }
            .padding(.horizontal, 24)
            .padding(.top, 22)
            .padding(.bottom, 16)

            Divider()

            VStack(alignment: .leading, spacing: 10) {
                switch (activeTrack, step) {
                case (.getStarted, 0): getStartedStep1
                case (.getStarted, 1): getStartedStep2
                case (.getStarted, _): getStartedStep3
                case (.connectApps, 0): connectAppsStep1
                case (.connectApps, 1): connectAppsStep2
                case (.connectApps, _): connectAppsStep3
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 18)
            .frame(minHeight: 248, alignment: .topLeading)

            Divider()

            HStack {
                Button("Back") {
                    if step > 0 { step -= 1 } else { track = nil }
                }
                .accessibilityIdentifier("cloak.tour.back")

                Spacer()

                HStack(spacing: 6) {
                    ForEach(0..<totalSteps, id: \.self) { idx in
                        Button { step = idx } label: {
                            Circle()
                                .fill(idx == step ? Color.accentColor : Color.primary.opacity(0.22))
                                .frame(width: idx == step ? 8 : 6, height: idx == step ? 8 : 6)
                                .frame(width: 16, height: 16)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Step \(idx + 1) of \(totalSteps)")
                    }
                }

                Spacer()

                if step < totalSteps - 1 {
                    Button("Next") { step += 1 }
                        .buttonStyle(.cloakProminent)
                        .keyboardShortcut(.defaultAction)
                        .accessibilityIdentifier("cloak.tour.next")
                } else {
                    Button(activeTrack.finishTitle) { finish(activeTrack) }
                        .buttonStyle(.cloakProminent)
                        .keyboardShortcut(.defaultAction)
                        .accessibilityIdentifier("cloak.tour.finish")
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 14)
        }
    }

    private var closeButton: some View {
        Button { dismiss() } label: {
            Image(systemName: "xmark")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 24, height: 24)
                .background(Color.primary.opacity(0.08), in: Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Close")
        .accessibilityIdentifier("cloak.tour.close")
        .keyboardShortcut(.cancelAction)
    }

    private func stepHeader(_ activeTrack: Track, _ index: Int) -> (title: String, subtitle: String) {
        switch (activeTrack, index) {
        case (.getStarted, 0):
            ("Offline Local AI", "Open-weight models run right on this Mac at $0 — no account or internet required.")
        case (.getStarted, 1):
            ("Cloud AI & Security Posture", "Choose when Cloak is allowed to reach Private Cloud or API-key providers.")
        case (.getStarted, _):
            ("Quick Access, Funds & Work", "Everything else in Cloak stays one click or shortcut away.")
        case (.connectApps, 0):
            ("Local Firewall Proxy", "Point your coding agents at Cloak on localhost — zero cloud middleman.")
        case (.connectApps, 1):
            ("Secrets, PII & Spend Caps", "Three local guardrails inspect every agent request before anything leaves this Mac.")
        case (.connectApps, _):
            ("Connect & Inspect Live Traffic", "Wire up your tools in Connected Apps and verify the firewall in seconds.")
        }
    }

    @ViewBuilder
    private var getStartedStep1: some View {
        let modelStatus: (String, Tone) = {
            if !chat.firstLocalDownload.fits { return ("Cloud fallback", .attention) }
            if let needed = chat.neededLocalDownload, needed.state != .installed {
                return ("\(DownloadSection.text(needed.total)) starter", .off)
            }
            return ("Ready offline", .ready)
        }()
        let modelDetail: String = {
            if !chat.firstLocalDownload.fits {
                return chat.isModeAllowed(.near)
                    ? "This Mac can't fit a local model, so finishing starts Chat with \(Chat.Kind.near.name)."
                    : "This Mac can't fit a local model."
            }
            if let needed = chat.neededLocalDownload, needed.state != .installed {
                return "Finishing downloads the \(DownloadSection.text(needed.total)) starter model in the background. You can start typing right away."
            }
            return "Your local model is already installed and ready for private offline chat."
        }()
        TourItemRow(symbol: "laptopcomputer", tint: .green, title: "Built-in Local Models", badge: modelStatus, detail: modelDetail)
        TourItemRow(symbol: "doc.text.magnifyingglass", tint: .accentColor, title: "Local Library & Voice", detail: "Search local folders and PDFs or record offline voice notes inside Local.")
        TourItemRow(symbol: "lock.shield", tint: .secondary, title: "Zero Unintended Traffic", detail: "Your files and prompts stay on this Mac unless you choose a cloud model.")
    }

    @ViewBuilder
    private var getStartedStep2: some View {
        let profileBinding = Binding<SecurityProfile>(
            get: { chat.settings.securityProfile },
            set: { chat.settings.securityProfile = $0 }
        )
        VStack(alignment: .leading, spacing: 8) {
            Text("Allowed connections").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            Picker("Allowed connections", selection: profileBinding) {
                ForEach(SecurityProfile.allCases) { profile in
                    Text(profile.title).tag(profile)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            Text(chat.settings.securityProfile.summary)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(12)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 10, style: .continuous))

        TourItemRow(symbol: "cloud", tint: .accentColor, title: "Private Cloud & zkAPI", detail: "Use hardware-attested TEE (NEAR AI), unlinkable ZK proofs over Tor (Anon Inference), or zero-retention providers.")
        TourItemRow(symbol: "shield.lefthalf.filled", tint: .orange, title: "Pre-Send Privacy Shield", detail: "Cloak blocks leaked secrets and masks sensitive PII locally before any cloud prompt is sent.")
    }

    @ViewBuilder
    private var getStartedStep3: some View {
        TourItemRow(symbol: "circle.grid.cross", tint: .accentColor, title: "Menu Bar & Command Wheel", detail: "Ask Cloak from the top bar anytime, or press ⌥⇧Space anywhere for the radial menu.")
        TourItemRow(symbol: "briefcase", tint: .green, title: "Private Funds & Work", detail: "Hold shielded EVM or Zcash balances in Private, and earn while idle in Work (Darkbloom & Taskmarket).")
        TourItemRow(symbol: "cable.connector", tint: .secondary, title: "Shield Coding Agents Later", detail: "Open Apps anytime to route Claude Code, Codex, OpenCode, or Cursor through Cloak's firewall.")
    }

    @ViewBuilder
    private var connectAppsStep1: some View {
        let port = chat.settings.doorPort
        let toolList = detectedTools.prefix(4).map(\.name).joined(separator: " · ")
        TourItemRow(
            symbol: "network.badge.shield.half.filled", tint: .accentColor,
            title: "Loopback Endpoint",
            badge: ("127.0.0.1:\(port)", .ready),
            detail: "Your coding agents talk only to Cloak on this Mac (http://127.0.0.1:\(port)/v1). Cloak enforces policy before forwarding."
        )
        TourItemRow(
            symbol: "terminal", tint: .green,
            title: detectedTools.isEmpty ? "Works With Your Coding Tools" : "Detected on This Mac",
            detail: detectedTools.isEmpty
                ? "Supports Claude Code, Codex, OpenCode, Cursor, Goose, Grok Build, and any OpenAI/Anthropic-compatible CLI."
                : "\(toolList) — plus any OpenAI or Anthropic-compatible agent."
        )
        TourItemRow(symbol: "laptopcomputer", tint: .secondary, title: "Local ($0) or Cloud Routing", detail: "Route connected apps to your local models for free, or forward to Private Cloud with Tor & firewall rules.")
    }

    @ViewBuilder
    private var connectAppsStep2: some View {
        TourItemRow(symbol: "exclamationmark.shield", tint: .orange, title: "Private Data Mask", detail: "Rewrites personal details into placeholders before cloud upload (and rehydrates them locally in replies), while catching API keys and .env secrets pre-send. Easy to toggle off anytime.")
        TourItemRow(symbol: "eye.slash", tint: .accentColor, title: "PII Redaction & Instant Pause", detail: "Masks sensitive details locally. Pause Cloak Door from the menu bar or Connected Apps anytime to freeze all agent traffic immediately.")
        TourItemRow(symbol: "dollarsign.circle", tint: .green, title: "Daily Spend Caps", detail: "Set a hard local USD spend limit per day so autonomous agents can never run up an unexpected bill.")
    }

    @ViewBuilder
    private var connectAppsStep3: some View {
        TourItemRow(symbol: "bolt.horizontal.circle", tint: .accentColor, title: "1. Wire Up Your Tool", detail: "Pick your agent inside Connected Apps for one-click setup or copy the single-line environment snippet.")
        TourItemRow(symbol: "checkmark.shield", tint: .green, title: "2. Run the Synthetic Secret Check", detail: "Trigger the built-in fake-key test to confirm Cloak blocks secrets locally before your first real run.")
        TourItemRow(symbol: "waveform.path.ecg", tint: .secondary, title: "3. Watch Live Traffic & Receipts", detail: "Inspect every request, blocked secret, redacted field, and spend receipt live in the Activity tab.")
    }

    private var caption: String? {
        guard chat.firstLocalDownload.fits else {
            return chat.isModeAllowed(.near)
                ? "This Mac can't run a local model, so Cloak starts with \(Chat.Kind.near.name)."
                : "This Mac can't run a local model."
        }
        guard let needed = chat.neededLocalDownload, needed.state != .installed else { return nil }
        return "Get started includes a \(DownloadSection.text(needed.total)) offline starter model."
    }

    private func finish(_ activeTrack: Track) {
        switch activeTrack {
        case .getStarted:
            if chat.firstLocalDownload.fits {
                chat.selectMode(.llama)
                chat.downloadNeededLocalModel()
            } else {
                chat.selectMode(.near)
            }
            dismiss()
        case .connectApps:
            dismiss()
            showConnectedApps()
        }
    }
}

private struct TourItemRow: View {
    let symbol: String
    var tint: Color = .secondary
    let title: String
    var badge: (String, Tone)? = nil
    let detail: String

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: symbol)
                .font(.body.weight(.semibold))
                .foregroundStyle(tint)
                .frame(width: 28, height: 28)
                .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(title).font(.callout.weight(.semibold))
                    if let badge { StatusPill(badge.0, badge.1) }
                }
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}
