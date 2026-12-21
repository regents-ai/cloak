import CloakChat
import CloakControl
import CloakDoor
import SwiftUI

struct ActiveGuaranteesView: View {
    let chat: Chat
    @State private var showing = false; @State private var inspectedID: String?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast

    private struct Item: Identifiable, Equatable {
        let id, symbol, title, state: String; var tone = Tone.ready; let detail: String
    }

    var body: some View {
        TimelineView(.everyMinute) { ctx in
            let items = activeItems(at: ctx.date), overall = summary(at: ctx.date)
            HStack {
                Button { showing.toggle() } label: { StatusPill(overall.text, overall.tone, symbol: overall.tone == .attention ? "exclamationmark.shield.fill" : "checkmark.shield.fill").contentShape(Capsule()) }
                    .buttonStyle(.plain).hover(Capsule()).tip("Guarantees").accessibilityLabel("Guarantees: \(overall.text)")
                    .popover(isPresented: $showing, arrowEdge: .trailing) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Guarantees").font(.headline).padding(.horizontal, 6).padding(.bottom, 6)
                            ForEach(items) { item in
                                GuaranteeRow(symbol: item.symbol, title: item.title, state: item.state, tone: item.tone, detail: item.detail, highContrast: contrast == .increased,
                                             isPresented: Binding(get: { inspectedID == item.id }, set: { inspectedID = $0 ? item.id : nil }))
                            }
                        }.padding(12).frame(width: 280, alignment: .leading).animation(reduceMotion ? nil : Motion.settle, value: items.map(\.id))
                    }
                Spacer(minLength: 0)
            }.padding(10).animation(reduceMotion ? nil : Motion.quick, value: overall.text)
        }
    }

    private func summary(at now: Date) -> (text: String, tone: Tone) {
        let conv = chat.selected, mode = conv.map(chat.kind(of:)) ?? chat.kind, agent = conv.map(chat.isAgent) ?? false, s = chat.settings
        let usesTor = mode == .token ? (agent || chat.tokenUsesTor(for: conv)) : (mode == .v || (mode == .near && s.nearTor))
        if mode == .llama { let p = ChatGuaranteePosture.local(externalServerName: s.externalLocalSelection?.serverName, externalHost: s.externalLocalSelection?.baseURL.host()); return (p.summaryText, p.isExternal ? .attention : .ready) }
        if mode == .near { return nearProofFresh(at: now) ? ("Hardware checked", .ready) : ("Hardware check", .ready) }
        if usesTor { return chat.supervisor.phase == .running ? ("Tor active", .ready) : ("Tor paused", .off) }
        return s.doorBlockSecrets || s.doorMaskEntities ? ("Firewall on", .ready) : ("Firewall off", .off)
    }

    private func nearProofFresh(at now: Date) -> Bool {
        guard let proof = chat.nearMode.proof else { return false }
        let age = now.timeIntervalSince(proof.passedAt)
        return chat.settings.proofFreshness == .everyMessage ? age < 300 : age < Double(chat.settings.proofFreshness.rawValue)
    }

    private func activeItems(at now: Date) -> [Item] {
        let conv = chat.selected, mode = conv.map(chat.kind(of:)) ?? chat.kind, agent = conv.map(chat.isAgent) ?? false, s = chat.settings
        let running = chat.supervisor.phase == .running
        let usesTor = mode == .token ? (agent || chat.tokenUsesTor(for: conv)) : (mode == .v || (mode == .near && s.nearTor))
        let effectiveProfile = s.effectiveSecurityProfile
        var items: [Item] = []

        if s.offlineSessionEnforced {
            items.append(Item(
                id: "offline-session",
                symbol: "airplane.circle",
                title: "Session",
                state: "Strict Offline",
                detail: "Strict Offline Session is active. Cloud inference, wallets, and downloads stay off until you end it."
            ))
        } else if effectiveProfile != .privateCloud {
            items.append(Item(
                id: "security-profile",
                symbol: effectiveProfile.symbol,
                title: "Profile",
                state: effectiveProfile.title,
                detail: effectiveProfile.summary
            ))
        }
        if let project = s.activeProjectProfile {
            let scope = project.summaryParts.isEmpty ? "Active workspace profile." : project.summaryParts.joined(separator: " · ")
            items.append(Item(id: "project-profile", symbol: "folder.badge.gearshape", title: "Project", state: "Active",
                              detail: "\(project.name): \(scope). Local folders stay isolated to this project and its private words are active in Connected Apps."))
        }
        if mode == .llama {
            let p = ChatGuaranteePosture.local(externalServerName: s.externalLocalSelection?.serverName, externalHost: s.externalLocalSelection?.baseURL.host())
            items.append(Item(id: p.isExternal ? "external-local-server" : "local-offline", symbol: p.isExternal ? "server.rack" : "laptopcomputer", title: p.rowTitle, state: p.rowState, tone: p.isExternal ? .attention : .ready, detail: p.rowDetail))
            let sources = conv?.isContextIsolated == true ? [] : s.activeLocalContextSummary
            if !sources.isEmpty {
                items.append(Item(id: "local-context", symbol: "person.crop.rectangle.stack", title: "Context", state: "On", detail: "Local reads \(sources.joined(separator: ", ")) on this Mac."))
            }
        }
        let skipsBaseRewrite = mode == .token && !agent && chat.usesBoundlessBase(conv) && !chat.requiresLocalRewrite(for: mode)
        if !skipsBaseRewrite && (mode == .token || mode == .v)
            && (agent || (!s.neverReword && (mode != .token || usesTor || chat.canRewordLocally)))
        {
            items.append(Item(id: "local-rewrite", symbol: "pencil.line", title: "Rewrite", state: s.review && !agent ? "Review first" : "On",
                              detail: "Your prompt is rewritten on this Mac before leaving to strip writing style and identifying details."))
        }
        if mode != .llama && (s.doorBlockSecrets || s.doorMaskEntities) {
            let neuralReady = s.doorMaskEntities && s.doorNeuralPII && NeuralPIIManager.shared.isLoaded
            let detail: String = if neuralReady {
                s.doorBlockSecrets ? "Blocks messages with secrets. Masks emails, private words and personal details before sending, then restores them." : "Emails, private words and personal details are masked on this Mac before sending, then restored in answers."
            } else if s.doorMaskEntities {
                s.doorBlockSecrets ? "Blocks messages with secrets. Masks emails, IPs, paths, wallets and private words before sending, then restores them." : "Emails, IPs, paths, wallets and private words are masked on this Mac before sending, then restored in answers."
            } else { "Checks cloud messages on this Mac and blocks sending when it finds API keys, private keys or other credentials." }
            items.append(Item(id: "privacy-shield", symbol: "shield.lefthalf.filled", title: "Firewall", state: "On", detail: detail))
        }
        if mode != .llama {
            if running && usesTor {
                items.append(Item(
                    id: "tor-active",
                    symbol: torSymbol,
                    title: "Tor",
                    state: "Active",
                    detail: "Traffic leaves through an isolated 3-hop Tor circuit, hiding this Mac's IP address."
                ))
                if s.cover {
                    items.append(Item(
                        id: "cover-active",
                        symbol: "waveform.path.ecg",
                        title: "Cover traffic",
                        state: "Active",
                        detail: "Background cover requests run over Tor to hide when real prompts are sent."
                    ))
                }
            } else if usesTor {
                items.append(Item(
                    id: "tor-stopped",
                    symbol: torSymbol,
                    title: "Tor",
                    state: "Stopped",
                    tone: .off,
                    detail: "Tor is turned on for this route and starts before sending."
                ))
            } else {
                items.append(Item(
                    id: "direct-https",
                    symbol: "globe",
                    title: "Network",
                    state: "Direct HTTPS",
                    tone: .attention,
                    detail: "Connected directly over HTTPS without Tor. The provider can see your IP address."
                ))
            }
        }
        if mode == .v {
            items.append(Item(id: "zkapi", symbol: "ticket", title: "Payment keys", state: "One-time", detail: "Each request pays with a new one-time key, unlinkable to your deposit. Prompt text, history and timing can still link turns."))
        }
        if mode == .token {
            let activePay = agent
                ? (chat.usesVeniceForAgent(in: conv) ? PayProvider.venice : (s.boundlessRail == .key ? .boundlessKey : .boundless))
                : chat.activePayProvider(for: conv)
            switch activePay {
            case .venice, .surplus, .boundless, .openGradientVerified:
                let acct = ChatGuaranteePosture.tokenAccount(
                    isVenice: activePay == .venice,
                    venicePays: conv?.venice?.pays ?? s.venicePays,
                    isSurplus: activePay == .surplus,
                    surplusPays: conv?.surplus?.pays ?? s.surplusPays
                )
                items.append(Item(
                    id: acct.usesProviderAccount ? "provider-account-key" : "no-account-wallet",
                    symbol: acct.usesProviderAccount ? "key.fill" : "creditcard",
                    title: "Account",
                    state: acct.state,
                    tone: acct.usesProviderAccount ? .attention : .ready,
                    detail: acct.detail
                ))
            default:
                let name = activePay.shortTitle
                items.append(Item(
                    id: "provider-account-key",
                    symbol: "key.fill",
                    title: "Account",
                    state: "\(name) key",
                    tone: .attention,
                    detail: "Prompts are billed to your \(name) API key account and can be linked to that account."
                ))
            }
        }
        if mode == .near {
            if nearProofFresh(at: now) {
                items.append(Item(id: "near-tee", symbol: "checkmark.shield", title: "Hardware", state: "Checked",
                                  detail: s.proofFreshness == .everyMessage ? "Last enclave check passed; Cloak re-verifies Intel TDX and NVIDIA GPU attestation before every message." : "Intel TDX and NVIDIA GPU enclave attestation passed and is fresh."))
            } else {
                items.append(Item(id: "near-tee-pending", symbol: "cpu", title: "Hardware", state: "On send", detail: "Cloak verifies Intel TDX and NVIDIA GPU attestation and seals your prompt inside the enclave before sending."))
            }
        }
        if agent {
            items.append(Item(id: "local-agent-box", symbol: "hammer", title: "Agent box", state: "Sealed", detail: "Runs multi-step tasks inside an isolated Linux micro-VM on this Mac with network routed through Tor."))
        }
        let isEphemeral = conv.map { chat.unsaved.contains($0.id) } ?? !s.savedChats
        items.append(isEphemeral
            ? Item(id: "no-disk-save", symbol: "eye.slash", title: "Storage", state: "Memory only", detail: "This chat never touches disk and is gone when Cloak quits.")
            : Item(id: "encrypted-disk", symbol: "lock.doc", title: "Storage", state: "Encrypted", detail: "Saved chats are encrypted with a 256-bit key kept in this Mac's Keychain."))
        if chat.voice.isListening || chat.voice.speakingTurn != nil {
            items.append(Item(id: "local-voice", symbol: "waveform", title: "Voice", state: "Offline", detail: "Dictation and read-aloud run offline on this Mac with Apple's speech engine. Zero audio leaves this Mac."))
        }
        items.append(Item(id: "zero-telemetry", symbol: "hand.raised.slash", title: "Telemetry", state: "None", detail: "Cloak sends zero analytics, zero crash reports, and needs no Regents account."))
        return items
    }
}

private struct GuaranteeRow: View {
    let symbol, title, state: String; let tone: Tone; let detail: String; let highContrast: Bool
    @Binding var isPresented: Bool; @State private var hovering = false
    @ScaledMetric(relativeTo: .callout) private var symbolWidth: CGFloat = 16

    var body: some View {
        Button { isPresented.toggle() } label: {
            HStack(spacing: 8) {
                Image(systemName: symbol).font(.callout).foregroundStyle(tone == .attention ? Color.orange : (tone == .off ? Color.secondary : Color.green)).frame(width: symbolWidth).accessibilityHidden(true)
                Text(title).font(.callout).foregroundStyle(highContrast ? Color.primary : Color.primary.opacity(0.88)).lineLimit(1).minimumScaleFactor(0.8)
                Spacer(minLength: 8); StatusPill(state, tone)
            }
            .padding(.horizontal, 6).padding(.vertical, 4)
            .background(hovering || isPresented ? Color.primary.opacity(0.06) : .clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain).onHover { hovering = $0 }.tip(detail)
        .popover(isPresented: $isPresented, arrowEdge: .trailing) {
            VStack(alignment: .leading, spacing: 4) {
                Label(title, systemImage: symbol).font(.callout.weight(.semibold)).foregroundStyle(.primary)
                Text(detail).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }.padding(12).frame(width: 260, alignment: .leading)
        }
        .accessibilityLabel("\(title): \(state)").accessibilityHint(detail)
    }
}
