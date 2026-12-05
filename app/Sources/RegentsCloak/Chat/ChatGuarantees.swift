import CloakControl
import CloakDoor
import SwiftUI

/// The chat's guarantees in two words, at the bottom of Chat's sidebar.
/// Pressed, it lists every guarantee active now for the selected mode,
/// settings and app state, each with its state; pressing one shows its
/// detail.
struct ActiveGuaranteesView: View {
    let chat: Chat
    @State private var showing = false
    @State private var inspectedID: String?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast

    private struct Item: Identifiable, Equatable {
        let id: String
        let symbol: String
        let title: String
        let state: String
        var tone = Tone.ready
        let detail: String
    }

    var body: some View {
        TimelineView(.everyMinute) { context in
            let items = activeItems(at: context.date)
            let overall = summary(at: context.date)
            HStack {
                Button {
                    showing.toggle()
                } label: {
                    StatusPill(overall.text, overall.tone, symbol: "checkmark.shield.fill")
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .hover(Capsule())
                .tip("Guarantees")
                .accessibilityLabel("Guarantees: \(overall.text)")
                .popover(isPresented: $showing, arrowEdge: .trailing) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Guarantees")
                            .font(.headline)
                            .padding(.horizontal, 6)
                            .padding(.bottom, 6)
                        ForEach(items) { item in
                            GuaranteeRow(
                                symbol: item.symbol,
                                title: item.title,
                                state: item.state,
                                tone: item.tone,
                                detail: item.detail,
                                highContrast: contrast == .increased,
                                isPresented: Binding(
                                    get: { inspectedID == item.id },
                                    set: { inspectedID = $0 ? item.id : nil }
                                )
                            )
                        }
                    }
                    .padding(12)
                    .frame(width: 280, alignment: .leading)
                    .animation(reduceMotion ? nil : Motion.settle, value: items.map(\.id))
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 10)
            .animation(reduceMotion ? nil : Motion.quick, value: overall.text)
        }
    }

    /// The two words for the chat's guarantees now: where it runs, else
    /// what checks or carries it.
    private func summary(at now: Date) -> (text: String, tone: Tone) {
        let conversation = chat.selected
        let mode = conversation.map(chat.kind(of:)) ?? chat.kind
        let agent = conversation.map(chat.isAgent) ?? false
        let settings = chat.settings
        let usesTorMode = (mode == .token && (agent || settings.tokenTor)) || mode == .v || (mode == .near && settings.nearTor)
        if mode == .llama { return ("Fully local", .ready) }
        if mode == .near { return nearProofFresh(at: now) ? ("Hardware checked", .ready) : ("Hardware check", .ready) }
        if usesTorMode { return chat.supervisor.phase == .running ? ("Tor active", .ready) : ("Tor paused", .off) }
        return settings.doorBlockSecrets || settings.doorMaskEntities ? ("Firewall on", .ready) : ("Firewall off", .off)
    }

    /// Whether NEAR's last hardware check passed recently enough to count
    /// for the next message.
    private func nearProofFresh(at now: Date) -> Bool {
        guard let proof = chat.nearMode.proof else { return false }
        let age = now.timeIntervalSince(proof.passedAt)
        return chat.settings.proofFreshness == .everyMessage ? age < 300 : age < Double(chat.settings.proofFreshness.rawValue)
    }

    private func activeItems(at now: Date) -> [Item] {
        let conversation = chat.selected
        let mode = conversation.map(chat.kind(of:)) ?? chat.kind
        let agent = conversation.map(chat.isAgent) ?? false
        let settings = chat.settings
        let running = chat.supervisor.phase == .running
        let usesTorMode = (mode == .token && (agent || settings.tokenTor)) || mode == .v || (mode == .near && settings.nearTor)

        var items: [Item] = []

        if settings.securityProfile != .privateCloud {
            items.append(Item(
                id: "security-profile",
                symbol: settings.securityProfile.symbol,
                title: "Profile",
                state: settings.securityProfile.title,
                detail: settings.securityProfile.summary
            ))
        }

        if let project = settings.activeProjectProfile {
            let scope = project.summaryParts.isEmpty ? "Active workspace profile." : project.summaryParts.joined(separator: " · ")
            items.append(Item(
                id: "project-profile",
                symbol: "folder.badge.gearshape",
                title: "Project",
                state: "Active",
                detail: "\(project.name): \(scope). Local folders stay isolated to this project and its private words are active in Connected Apps."
            ))
        }

        if mode == .llama {
            items.append(Item(
                id: "local-offline",
                symbol: "laptopcomputer",
                title: "Network",
                state: "None",
                detail: "Runs on this Mac with zero network calls, zero account, and zero cost."
            ))
            let sources = settings.activeLocalContextSummary
            if !sources.isEmpty {
                items.append(Item(
                    id: "local-context",
                    symbol: "person.crop.rectangle.stack",
                    title: "Context",
                    state: "On",
                    detail: "Local reads \(sources.joined(separator: ", ")) on this Mac. Zero bytes leave it."
                ))
            }
        }

        let localRewriteActive = (mode == .token || mode == .v)
            && (agent || (!settings.neverReword && (mode != .token || settings.tokenTor || chat.canRewordLocally)))
        if localRewriteActive {
            items.append(Item(
                id: "local-rewrite",
                symbol: "pencil.line",
                title: "Rewrite",
                state: settings.review && !agent ? "Review first" : "On",
                detail: "Your prompt is rewritten on this Mac before leaving to strip writing style and identifying details."
            ))
        }

        if mode != .llama && (settings.doorBlockSecrets || settings.doorMaskEntities) {
            let neuralReady = settings.doorMaskEntities && settings.doorNeuralPII && NeuralPIIManager.shared.isLoaded
            let detail: String
            if neuralReady {
                detail = settings.doorBlockSecrets
                    ? "Blocks messages with secrets. Masks emails, private words and personal details before sending, then restores them."
                    : "Emails, private words and personal details are masked on this Mac before sending, then restored in answers."
            } else if settings.doorMaskEntities {
                detail = settings.doorBlockSecrets
                    ? "Blocks messages with secrets. Masks emails, IPs, paths, wallets and private words before sending, then restores them."
                    : "Emails, IPs, paths, wallets and private words are masked on this Mac before sending, then restored in answers."
            } else {
                detail = "Checks cloud messages on this Mac and blocks sending when it finds API keys, private keys or other credentials."
            }
            items.append(Item(
                id: "privacy-shield",
                symbol: "shield.lefthalf.filled",
                title: "Firewall",
                state: "On",
                detail: detail
            ))
        }

        if running && usesTorMode {
            items.append(Item(
                id: "tor-active",
                symbol: torSymbol,
                title: "Tor",
                state: "Active",
                detail: "Traffic leaves through an isolated 3-hop Tor circuit, hiding this Mac's IP address."
            ))
        }

        if running && settings.cover && usesTorMode {
            items.append(Item(
                id: "cover-active",
                symbol: "waveform.path.ecg",
                title: "Cover traffic",
                state: "Active",
                detail: "Background cover requests run over Tor to hide when real prompts are sent."
            ))
        }

        if mode == .v {
            items.append(Item(
                id: "zkapi",
                symbol: "ticket",
                title: "Payment keys",
                state: "One-time",
                detail: "Each request pays with a new one-time key, unlinkable to your deposit. Prompt text, history and timing can still link turns."
            ))
        }

        let venicePays = conversation?.venice?.pays ?? settings.venicePays
        if mode == .token, (agent || !chat.usesVenice(for: conversation) || venicePays == .wallet) {
            items.append(Item(
                id: "no-account-wallet",
                symbol: "creditcard",
                title: "Account",
                state: "None",
                detail: "Paid per prompt from a dedicated wallet on this Mac, with no provider account or credit card."
            ))
        }

        if mode == .near {
            if nearProofFresh(at: now) {
                items.append(Item(
                    id: "near-tee",
                    symbol: "checkmark.shield",
                    title: "Hardware",
                    state: "Checked",
                    detail: settings.proofFreshness == .everyMessage
                        ? "Last enclave check passed; Cloak re-verifies Intel TDX and NVIDIA GPU attestation before every message."
                        : "Intel TDX and NVIDIA GPU enclave attestation passed and is fresh."
                ))
            } else {
                items.append(Item(
                    id: "near-tee-pending",
                    symbol: "cpu",
                    title: "Hardware",
                    state: "On send",
                    detail: "Cloak verifies Intel TDX and NVIDIA GPU attestation and seals your prompt inside the enclave before sending."
                ))
            }
        }

        if agent {
            items.append(Item(
                id: "local-agent-box",
                symbol: "hammer",
                title: "Agent box",
                state: "Sealed",
                detail: "Runs multi-step tasks inside an isolated Linux micro-VM on this Mac with network routed through Tor."
            ))
        }

        let isEphemeral = conversation.map { chat.unsaved.contains($0.id) } ?? !settings.savedChats
        if !isEphemeral {
            items.append(Item(
                id: "encrypted-disk",
                symbol: "lock.doc",
                title: "Storage",
                state: "Encrypted",
                detail: "Saved chats are encrypted with a 256-bit key kept in this Mac's Keychain."
            ))
        } else {
            items.append(Item(
                id: "no-disk-save",
                symbol: "eye.slash",
                title: "Storage",
                state: "Memory only",
                detail: "This chat never touches disk and is gone when Cloak quits."
            ))
        }

        if chat.voice.isListening || chat.voice.speakingTurn != nil {
            items.append(Item(
                id: "local-voice",
                symbol: "waveform",
                title: "Voice",
                state: "Offline",
                detail: "Dictation and read-aloud run offline on this Mac with Apple's speech engine. Zero audio leaves this Mac."
            ))
        }

        items.append(Item(
            id: "zero-telemetry",
            symbol: "hand.raised.slash",
            title: "Telemetry",
            state: "None",
            detail: "Cloak sends zero analytics, zero crash reports, and needs no Regents account."
        ))

        return items
    }
}

/// One guarantee in the guarantees list: its name and state. Pressed, a
/// popover gives its detail.
private struct GuaranteeRow: View {
    let symbol: String
    let title: String
    let state: String
    let tone: Tone
    let detail: String
    let highContrast: Bool
    @Binding var isPresented: Bool
    @State private var hovering = false
    /// The symbol's column, which grows with the name beside it.
    @ScaledMetric(relativeTo: .callout) private var symbolWidth: CGFloat = 16

    var body: some View {
        Button {
            isPresented.toggle()
        } label: {
            HStack(spacing: 8) {
                Image(systemName: symbol)
                    .font(.callout)
                    .foregroundStyle(.green)
                    .frame(width: symbolWidth, alignment: .center)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.callout)
                    .foregroundStyle(highContrast ? Color.primary : Color.primary.opacity(0.88))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Spacer(minLength: 8)
                StatusPill(state, tone)
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 4)
            .background(
                hovering || isPresented ? Color.primary.opacity(0.06) : Color.clear,
                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
            )
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .tip(detail)
        .popover(isPresented: $isPresented, arrowEdge: .trailing) {
            VStack(alignment: .leading, spacing: 4) {
                Label(title, systemImage: symbol)
                    .font(.callout.weight(.semibold))
                    .foregroundStyle(.primary)
                Text(detail)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(12)
            .frame(width: 260, alignment: .leading)
        }
        .accessibilityLabel("\(title): \(state)")
        .accessibilityHint(detail)
    }
}
