import CloakChat
import CloakControl
import SwiftUI

/// The conversation's messages, in the order they were sent, with windowed tail rendering.
struct Turns: View {
    private static let initialTailTurns = 8
    private static let loadEarlierBatch = 16

    let chat: Chat
    let conversation: Conversation
    let showAgents: () -> Void
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    var showPhonePairing: () -> Void = {}
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var visibleTailCount = Turns.initialTailTurns
    @State private var windowedConversationID: UUID?
    @State private var showingCompactedSummary = false
    @State private var comparing = false

    private var localAnswer: String? {
        guard let source = conversation.continuedFromLocalID, let turn = conversation.continuedFromTurnID else { return nil }
        return chat.conversations.first { $0.id == source }?.turns.first { $0.id == turn }?.answer
    }

    var body: some View {
        let rewording = chat.rewording?.conversation == conversation.id ? chat.rewording : nil
        let agent = chat.isAgent(conversation), mode = chat.kind(of: conversation), run = chat.agent.runs[conversation.id]
        let effectiveTail = windowedConversationID == conversation.id ? visibleTailCount : Self.initialTailTurns
        let hiddenCount = max(0, conversation.turns.count - effectiveTail)
        let displayedTurns = hiddenCount > 0 ? Array(conversation.turns.suffix(effectiveTail)) : conversation.turns
        let isEmpty = conversation.turns.isEmpty && rewording == nil
        let compact = chat.settings.paneDensity == .compact

        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: compact ? 8 : 16) {
                    if hiddenCount > 0 {
                        HStack {
                            Spacer()
                            Button { windowedConversationID = conversation.id; visibleTailCount = effectiveTail + Self.loadEarlierBatch } label: {
                                Label("Show earlier messages (\(hiddenCount))", systemImage: "arrow.up.circle").font(.caption.weight(.medium))
                            }.buttonStyle(.cloakPush).controlSize(.small)
                            Spacer()
                        }.padding(.bottom, 4)
                    }
                    let compactionData: (summary: String, count: Int)? = {
                        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                        if BreakUIStore.shared.isActive, mode == .llama { return BreakUIStore.shared.compaction }
                        #endif
                        guard let s = conversation.compactedSummary, !s.isEmpty, mode == .llama else { return nil }
                        return (s, conversation.compactedTurnCount ?? 0)
                    }()
                    if let compactionData {
                        let summary = compactionData.summary
                        HStack(spacing: 8) {
                            Image(systemName: "arrow.triangle.2.circlepath.circle.fill").font(.caption).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 1) {
                                Text("Compacted \(compactionData.count.formatted()) earlier \(compactionData.count == 1 ? "turn" : "turns") (lossless rolling window)").font(.caption.weight(.medium))
                                Text("Older messages stay intact below; the local model sees the rolling checkpoint + recent turns.").font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 8)
                            Button("Inspect") { showingCompactedSummary.toggle() }.buttonStyle(.link).font(.caption).fixedSize()
                                .popover(isPresented: $showingCompactedSummary, arrowEdge: .bottom) {
                                    ScrollView {
                                        Text(summary).font(.caption).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(12)
                                    }.frame(width: 360, height: 220)
                                }
                            Button("Restore Full") { chat.clearLocalCompaction(conversation.id) }.buttonStyle(.link).font(.caption).fixedSize()
                        }
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 1))
                    }
                    if let sourceID = conversation.continuedFromLocalID {
                        HStack(spacing: 8) {
                            Image(systemName: "arrow.triangle.branch").font(.caption).foregroundStyle(Color.accentColor).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 1) {
                                Text("Continued from local chat “\(conversation.continuedFromTitle ?? "Local chat")”").font(.caption.weight(.medium))
                                Text("Files, memory and earlier messages stayed on this Mac.").font(.caption2).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 8)
                            if chat.conversations.contains(where: { $0.id == sourceID }) {
                                Button("Open Local Chat") { chat.selection = sourceID }.buttonStyle(.link).font(.caption)
                            }
                        }.padding(.horizontal, 12).padding(.vertical, 8)
                            .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.accentColor.opacity(0.22), lineWidth: 1))
                    }
                    if isEmpty {
                        EmptyChat(chat: chat, conversation: conversation, mode: mode, agent: agent, showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings, showPhonePairing: showPhonePairing)
                            .id("chat-top")
                    }
                    ForEach(displayedTurns) { turn in
                        if agent {
                            let running = run?.turn.id == turn.id ? run : nil
                            TaskCard(chat: chat, conversation: conversation.id, mode: mode, turn: running?.turn ?? turn, run: running, newest: turn.id == conversation.turns.last?.id, showAgents: showAgents)
                        } else if mode == .llama {
                            LlamaCard(chat: chat, conversation: conversation.id, turn: turn, answering: chat.answering[conversation.id].flatMap { $0.turn == turn.id ? $0 : nil }, newest: turn.id == conversation.turns.last?.id)
                        } else {
                            TurnCard(chat: chat, conversation: conversation.id, turn: turn, mode: mode, open: chat.isOpen(turn, in: conversation), rewording: rewording.flatMap { $0.turn == turn.id ? $0 : nil }, showNearSettings: showNearSettings)
                            if turn.id == conversation.turns.first?.id, turn.answer?.isEmpty == false, localAnswer?.isEmpty == false {
                                Button { comparing = true } label: {
                                    Label("Compare answers", systemImage: "rectangle.split.2x1")
                                }.buttonStyle(.cloakPush)
                            }
                        }
                        if chat.quickBarOffer?.turn == turn.id { QuickBarCard(chat: chat).transition(.opacity) }
                    }
                    if let waiting = chat.waitingQuestion, waiting.conversation == conversation.id {
                        WaitingQuestionCard(chat: chat, text: waiting.text).transition(.opacity)
                    }
                    if let rewording, rewording.turn == nil { PendingCard(chat: chat, rewording: rewording) }
                    Color.clear.frame(height: 0).id("chat-bottom")
                }
                .padding(compact ? 10 : 16).frame(maxWidth: .infinity, alignment: .leading)
                .animation(reduceMotion ? nil : Motion.settle, value: chat.waitingQuestion?.conversation)
                .animation(reduceMotion ? nil : Motion.settle, value: chat.quickBarOffer?.turn)
            }
            .defaultScrollAnchor(isEmpty ? .top : .bottom, for: .initialOffset)
            .defaultScrollAnchor(isEmpty ? .top : .bottom, for: .sizeChanges)
            .onChange(of: conversation.id) { _, newID in
                comparing = false
                windowedConversationID = newID; visibleTailCount = Self.initialTailTurns
                proxy.scrollTo(conversation.turns.isEmpty ? "chat-top" : "chat-bottom", anchor: conversation.turns.isEmpty ? .top : .bottom)
            }
            .onChange(of: conversation.turns.count) { _, count in
                if count > 0 { proxy.scrollTo("chat-bottom", anchor: .bottom) }
            }
        }
        .sheet(isPresented: $comparing) {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text("Compare answers").font(.title2.weight(.semibold))
                    Spacer()
                    Button("Done") { comparing = false }.keyboardShortcut(.cancelAction)
                }
                if let localAnswer, let cloud = conversation.turns.first?.answer {
                    HStack(alignment: .top, spacing: 18) {
                        comparisonColumn("On this Mac", answer: localAnswer)
                        Divider()
                        comparisonColumn(conversation.baseDraftModel.map { BoundlessMode.modelTitle($0) } ?? "Cloud", answer: cloud)
                    }
                    ChatCosts(chat: chat, conversation: conversation)
                } else {
                    Text("One of the answers is no longer available.").foregroundStyle(.secondary)
                }
            }
            .padding(22).frame(width: 740, height: 480)
        }
    }

    private func comparisonColumn(_ name: String, answer: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: name).font(.headline).lineLimit(2)
            ScrollView {
                Text(verbatim: answer).textSelection(.enabled).lineSpacing(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct TurnCard: View {
    let chat: Chat
    let conversation: UUID
    let turn: Turn
    let mode: Chat.Kind
    let open: Bool
    let rewording: Chat.Rewording?
    let showNearSettings: () -> Void
    @State private var hovering = false
    @State private var showingRequestStatus = false

    private var sentReceipt: SentCloudReceipt? { chat.sentCloudReceipts[turn.id] }
    private var boundlessReceipt: BoundlessReceipt? {
        guard let network = turn.boundlessNetwork else { return nil }
        return chat.basePayments?.journal?.entries.first { $0.turnID == turn.id && $0.rail.rawValue == network }
    }
    private var isStarting: Bool { chat.autoStarting?.conversation == conversation }
    private var isSending: Bool { chat.sending[turn.id] != nil }
    private var isPreparingRequest: Bool { isSending || isStarting || rewording != nil }
    private var mayHaveBeenSent: Bool {
        chat.sendStops[turn.id]?.reason.mayHaveGone
            ?? (sentReceipt != nil || turn.interruptedAnswer != nil || turn.cloudUsage != nil)
    }

    private var requestEye: some View {
        let label = (sentReceipt != nil || turn.answer != nil || mayHaveBeenSent) ? "What Cloak sent" : (isPreparingRequest ? "Request details" : "Review cloud request")
        return SymbolButton(label, symbol: "eye") {
            if let sentReceipt { chat.inspectingSentReceipt = sentReceipt }
            else if isPreparingRequest || turn.answer != nil || mayHaveBeenSent { showingRequestStatus = true }
            else { chat.openCloudReview(for: turn.id, in: conversation) }
        }.popover(isPresented: $showingRequestStatus) {
            VStack(alignment: .leading, spacing: 8) {
                if let sentReceipt {
                    Button("What Cloak sent") { showingRequestStatus = false; chat.inspectingSentReceipt = sentReceipt }
                } else {
                    Text(isPreparingRequest ? "Cloak is preparing the request. Details appear when it starts sending." : "Cloak no longer has the request details for this message.")
                }
            }.padding(12).frame(width: 255, alignment: .leading)
        }
    }

    var body: some View {
        let near = mode == .near, sending = chat.sending[turn.id], sendStop = chat.sendStops[turn.id]
        let shrunk = !open && turn.answer == nil && sending == nil && rewording == nil
        let notSent = rewording == nil && shrunk && sending == nil
        let opens = shrunk && chat.rewording?.conversation != conversation

        Card(highlighted: hovering && opens) {
            if let reworded = turn.reworded {
                let diff = WordDiffCache.diff(original: turn.original, reworded: reworded)
                HStack(alignment: .top, spacing: 12) {
                    Pane(title: "Original", count: diff.removed.count, mark: .removed) {
                        TextBox(text: .constant(turn.original), label: "Original", editable: false, marks: diff.removed, mark: .removed)
                    }
                    Pane(title: "Rewritten", count: diff.added.count, mark: .added) {
                        TextBox(
                            text: open ? Binding(get: { reworded }, set: { chat.edit(turn.id, in: conversation, to: $0) }) : .constant(reworded),
                            label: "Rewritten", editable: open && sending == nil && rewording == nil, marks: diff.added, mark: .added)
                    }
                }
            } else {
                TextBox(text: .constant(turn.original), label: "Message", editable: false)
            }

            if let answer = turn.answer {
                Pane(title: "Answer", count: nil, mark: .added) {
                    if near {
                        NearReplyVerification(
                            signature: turn.nearSignature ?? sentReceipt?.nearSignature,
                            proof: turn.nearProof ?? sentReceipt?.nearProof,
                            answer: answer
                        ) { AnswerText(text: answer) }
                    } else { AnswerText(text: answer) }
                } accessory: { answerAccessory(answer: answer) }
            } else if near, let nearText = chat.nearMode.partial[turn.id]?.text, !nearText.isEmpty {
                Pane(title: "Answer", count: nil, mark: .added) {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 5) {
                            Image(systemName: "lock.open.trianglebadge.exclamationmark")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            Text("Streaming · \(Near.encryptionLabel) · Unverified until complete")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                        .tip(
                            "Decrypted live from NEAR's attested enclave. "
                                + "Ed25519 signature verification runs once the full reply finishes."
                        )
                        AnswerText(text: nearText)
                    }
                }
            } else if let text = chat.boundlessPartial[turn.id] ?? chat.veniceMode.partial[turn.id]?.text
                ?? chat.surplusMode.partial[turn.id]?.text, !text.isEmpty
            {
                Pane(title: "Answer", count: nil, mark: .added) { AnswerText(text: text) }
            } else if let partial = turn.interruptedAnswer {
                Pane(title: "Interrupted answer", count: nil, mark: .added) { AnswerText(text: partial) }
            }

            if let sendStop, !sendStop.dismissed { sendStopBanner(sendStop) }
            if let stop = chat.stops[conversation], stop.turn == turn.id {
                Notice(symbol: "exclamationmark.circle.fill", tint: .orange, title: stop.title, detail: stop.detail) { chat.stops[conversation] = nil }
            }

            if let rewording {
                HStack(spacing: 12) { requestEye; Progress(chat: chat, started: rewording.started) }
            } else if sending != nil, let payment = chat.basePayments?.chatPayment, payment.entry.turnID == turn.id {
                paymentReview(payment)
            } else if open || sending != nil {
                if open && !near {
                    let conv = chat.conversations.first { $0.id == conversation }
                    let usesTor = mode == .token ? chat.tokenUsesTor(for: conv) : true
                    Lights(reworded: turn.reworded.map { !Chat.isBlank($0) } ?? false,
                           routed: usesTor && chat.supervisor.phase == .running,
                           linkable: mode == .token, direct: mode == .token && !usesTor)
                }
                HStack(spacing: 12) {
                    if open && !near && sending == nil && !isStarting {
                        SymbolButton("Rewrite", symbol: "pencil.line") { chat.reword(turn, in: conversation) }.disabled(!chat.canReword)
                    }
                    requestEye
                    if let sending {
                        let waitingSig = near && chat.settings.nearRequireSignature && chat.nearMode.partial[turn.id] != nil
                        let phase = turn.boundlessNetwork == nil ? nil : chat.basePayments?.status
                        Busy(
                            title: phase ?? (waitingSig ? "Verifying Ed25519 signature before display" : "Sending"),
                            started: sending.started)
                        if turn.boundlessNetwork != nil {
                            Button("Stop") { chat.sendTasks[turn.id]?.cancel() }.controlSize(.small)
                        } else if chat.veniceMode.partial[turn.id] != nil {
                            Button("Stop") { chat.veniceMode.stop(turn.id) }.controlSize(.small)
                        }
                        else if chat.nearMode.partial[turn.id] != nil { Button("Stop") { chat.nearMode.stop(turn.id) }.controlSize(.small) }
                    } else if let autoStart = chat.autoStarting, isStarting {
                        Busy(title: "Starting Cloak", started: autoStart.started)
                    } else if open {
                        Spacer(); sendControls(near: near, stopped: sendStop)
                    }
                }
            } else if turn.answer == nil {
                HStack { if mayHaveBeenSent || sentReceipt != nil { requestEye }; NotSent(mayHaveGone: false) }.hidden()
            }
        }
        .overlay(alignment: .bottomLeading) {
            if shrunk {
                Button { chat.opened = turn.id } label: { Color.clear.contentShape(.rect(cornerRadius: 12)) }
                    .buttonStyle(.plain).accessibilityLabel("Open").tip("Open").disabled(!opens)
            }
            if notSent {
                HStack { if mayHaveBeenSent || sentReceipt != nil { requestEye }; NotSent(mayHaveGone: mayHaveBeenSent) }.padding(16)
            }
        }
        .onHover { hovering = $0 }
    }

    private func paymentReview(_ payment: BoundlessMode.ChatPayment) -> some View {
        let entry = payment.entry, rail = entry.rail
        let deadline = Date(timeIntervalSince1970: TimeInterval(entry.validBefore))
        return VStack(alignment: .leading, spacing: 10) {
            BoundlessPaymentHeader(preview: payment.preview)
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 10, leadingMinWidth: 180, trailingWrap: .trailing) {
                HStack(spacing: 6) {
                    VStack(alignment: .leading, spacing: 3) {
                        BoundlessModelMenu(model: entry.model) { payment.respond(.edit($0)) }
                        HStack(spacing: 5) {
                            BrandLogoView(asset: .base, size: 11)
                            Text(rail == .base ? "Base" : "Base Sepolia · Test")
                            Image(systemName: "clock").accessibilityLabel("Expires in")
                            Text(timerInterval: Date.now...max(Date.now, deadline), countsDown: true)
                                .monospacedDigit().fixedSize()
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                    Button("Edit", systemImage: "pencil") { payment.respond(.edit(nil)) }
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .help("Edit prompt or switch model before paying")
                    InfoButton("Payment details") {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Boundless · \(rail.label)").font(.headline)
                            Text("\(rail.host) · \(payment.tor ? "Tor" : "Direct HTTPS")")
                            CopyableAddressRow("From", value: entry.payer, wrap: true)
                            CopyableAddressRow("To", value: entry.payee, wrap: true)
                            Text(BoundlessReceipt.estimateNote)
                            Text("Limit \(rail.money(payment.limit))")
                        }.font(.callout).textSelection(.enabled).padding(14).frame(width: 350)
                    }
                }
            } trailing: {
                VStack(alignment: .trailing, spacing: 5) {
                    HStack(spacing: 8) {
                        Button("Cancel") { payment.response.finish() }.fixedSize().help("Cancel without paying")
                        Button { payment.respond(.pay) } label: {
                            ViewThatFits(in: .horizontal) {
                                Text("Pay \(rail.money(entry.amount)) upfront")
                                Text("Pay \(rail.money(entry.amount))")
                            }
                        }.buttonStyle(.cloakProminent).accessibilityHint("Pay Boundless once on \(rail.label)")
                    }
                    Text(payment.estimate).font(.caption).monospacedDigit().multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true).help(BoundlessReceipt.estimateNote)
                }
            }
        }.id(entry.id).padding(12).background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))
    }

    @ViewBuilder private func answerAccessory(answer: String) -> some View {
        TMFlowLayout(spacing: 6) {
            if let receipt = sentReceipt {
                let hasReplacements = receipt.replacementCount > 0
                Button { chat.inspectingSentReceipt = receipt } label: {
                    Label(hasReplacements ? CloudRequestInspector.replacementPillLabel(count: receipt.replacementCount) : "What Cloak sent", systemImage: "eye")
                        .font(.caption2.weight(.medium)).foregroundStyle(hasReplacements ? Color.green : .secondary)
                        .padding(.horizontal, 7).padding(.vertical, 2)
                        .background(hasReplacements ? Color.green.opacity(0.12) : Color.primary.opacity(0.06), in: Capsule())
                }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).tip(hasReplacements ? "Inspect what Cloak sent to \(receipt.destination), included context, and local alias map." : "Inspect destination, outgoing text, included context, and spending for this request.")
                if receipt.restoredPlaceholderCount > 0 {
                    StatusPill("Names restored", .ready, symbol: "arrow.uturn.backward.circle")
                        .tip("Cloak restored \(receipt.restoredPlaceholderCount) recognized \(receipt.restoredPlaceholderCount == 1 ? "placeholder" : "placeholders") locally in this reply.")
                }
            } else {
                requestEye
                if let masked = chat.shieldedCounts[turn.id], masked > 0 {
                    StatusPill(CloudRequestInspector.replacementSummary(count: masked), .ready, symbol: "checkmark.shield")
                        .tip("Cloak replaced \(masked) \(masked == 1 ? "detail" : "details") before sending and restored recognized placeholders on this Mac.")
                }
            }
            if let degraded = chat.degradedPrivacyTurns[turn.id] { StatusPill("Degraded", .attention, symbol: "exclamationmark.shield").tip(degraded) }
            if let sr = turn.surplusReceipt ?? sentReceipt?.surplusReceipt {
                let family = sr.providerFamily ?? sr.servedBy ?? "Surplus"
                StatusPill("\(family)\(sr.savingsPercent.map { $0 > 0 ? " · -\($0)%" : "" } ?? "")", .ready, symbol: "chart.line.downtrend.xyaxis")
                    .tip("Served via Surplus Intelligence (\(family)). Marketplace-checked model integrity; not cryptographically attested by Cloak.")
            }
            VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer)
            if let updated = boundlessReceipt, updated.dispatched, let payments = chat.basePayments {
                BoundlessPaymentButton(entry: updated, payments: payments)
            } else if let usage = turn.cloudUsage ?? sentReceipt?.usage { CloudUsageMark(usage: usage) }
            if let tokens = turn.tokens { TokenMark(tokens: tokens) }
        }
    }

    private func stopNotice(
        _ text: String,
        title: String,
        tone: Tone = .attention,
        symbol: String? = nil,
        dismiss: @escaping () -> Void,
        action: (title: String, run: () -> Void)? = nil
    ) -> some View {
        InlineNoticeBanner(text: text, title: title, tone: tone, symbol: symbol) {
            HStack(spacing: 6) {
                if let action { Button(action.title, action: action.run).controlSize(.small) }
                Button("Dismiss", action: dismiss).controlSize(.small)
            }
        }
    }

    private func sendStopBanner(_ sendStop: Chat.SendStop) -> some View {
        let dismiss: () -> Void = { chat.sendStops[turn.id]?.dismissed = true }
        return Group {
            switch sendStop.reason {
            case .tempo(let stop): StopRow(stop: stop, viaTor: chat.settings.tokenTor, showWallet: { chat.showingWallet = true }, dismiss: dismiss)
            case .venice(let stop): VeniceStopRow(stop: stop, showFunds: { chat.showingWallet = true }, dismiss: dismiss)
            case .surplus(let stop):
                let showFunds = [.noFunds, .badKey, .exceedsTurnSpendCap, .zdrUnavailable, .privacyLevelUnavailable].contains(stop.kind)
                stopNotice(stop.message, title: stop.title, dismiss: dismiss, action: showFunds ? ("Funds…", { chat.showingWallet = true }) : nil)
            case .zkapi(let stop): PayStopRow(stop: stop, showWallet: { chat.showingWallet = true }, dismiss: dismiss)
            case .near(let stop):
                let row = NearStopRow(stop: stop, viaTor: chat.settings.nearTor, showSettings: showNearSettings, dismiss: dismiss)
                if let failure = stop.signatureFailure { NearReplyVerification(rejected: failure) { row } } else { row }
            case .phala(let stop):
                stopNotice(PhalaMode.words(for: stop, viaTor: chat.settings.tokenTor), title: "Phala", dismiss: dismiss,
                           action: ("Configure…", { AppDelegate.current?.showPrivateCloudSettings(.phala) }))
            case .boundlessCancelled:
                stopNotice(sendStop.reason.detail, title: "Boundless · Request Cancelled", tone: .off, dismiss: dismiss)
            case .compat(_, let message, _) where turn.boundlessNetwork != nil:
                stopNotice(message, title: "Boundless", dismiss: dismiss)
            case .compat(let provider, let message, _):
                stopNotice(message, title: "\(provider) · Request Failed", dismiss: dismiss, action: ("Configure…", {
                    let tab = PayProvider.allCases.first { $0.shortTitle == provider }?.cloudTab ?? .wallets
                    AppDelegate.current?.showPrivateCloudSettings(tab)
                }))
            case .secretBlocked(let detail):
                stopNotice(detail, title: "Firewall · Blocked", tone: .blocked, symbol: "exclamationmark.shield.fill", dismiss: dismiss)
            case .neuralPIIBlocked(let detail):
                stopNotice(detail, title: "Firewall · Unavailable", symbol: "exclamationmark.shield.fill", dismiss: dismiss,
                           action: ("Send Anyway", { chat.send(turn.id, in: conversation, allowDegradedNeural: true) }))
            }
        }.padding(12).background(.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
    }

    @ViewBuilder private func sendControls(near: Bool, stopped: Chat.SendStop?) -> some View {
        let source = chat.conversations.first { $0.id == conversation }
        let block = near ? chat.nearMode.sendBlock : chat.sendBlock(turn, in: mode, for: source)
        let originalBlock = turn.reworded == nil ? nil : chat.originalBlock(in: mode, for: source)
        if let words = originalBlock ?? block { Text(words).font(.callout).foregroundStyle(.secondary) }
        if near, chat.nearMode.hasKey == false { Button("Settings…", action: showNearSettings) }
        else if !near { ChatPaymentAction(chat: chat, mode: mode, source: source) }
        if let receipt = boundlessReceipt, receipt.dispatched, let payments = chat.basePayments {
            BoundlessPaymentButton(entry: receipt, payments: payments)
        } else if turn.boundlessNetwork != nil {
            Button("Review", systemImage: boundlessReceipt == nil ? "eye" : "arrow.clockwise") {
                chat.openCloudReview(for: turn.id, in: conversation)
            }
                .controlSize(.small).disabled(block != nil)
                .tip("Review the request and get a fresh quote. Payment requires separate approval.")
        } else if mayHaveBeenSent || stopped != nil {
            Button(mayHaveBeenSent ? "Send Again" : "Retry") { chat.send(turn.id, in: conversation) }
                .controlSize(.small).disabled(block != nil)
                .tip(mayHaveBeenSent ? "The last request may already have reached the provider. Sending again can incur another charge." : "Retry this request.")
        } else {
            HStack(spacing: 0) {
                Button("Send", systemImage: "arrow.up") { chat.send(turn.id, in: conversation) }
                    .buttonStyle(RoundButtonStyle(diameter: 20)).tip("Send").disabled(block != nil)
                if turn.reworded != nil && !chat.settings.securityProfile.enforcesPromptRewriting {
                    SendOptions(settings: chat.settings, blocked: originalBlock != nil) { chat.sendOriginal(turn.id, in: conversation) }
                }
            }
        }
    }
}

private struct NotSent: View {
    let mayHaveGone: Bool
    var body: some View {
        let words = mayHaveGone ? "May have been sent" : "Not sent"
        Image(systemName: mayHaveGone ? "questionmark.circle.dashed" : "circle.dashed")
            .font(.callout).foregroundStyle(.secondary).tip(words).accessibilityLabel(words)
    }
}

private struct SendOptions: View {
    let settings: AppSettings; let blocked: Bool; let sendOriginal: () -> Void
    var body: some View {
        Menu {
            Button("Send Original Text", action: sendOriginal).disabled(blocked)
            NeverReword(settings: settings)
        } label: {
            Label("Send Options", systemImage: "chevron.down").labelStyle(.iconOnly)
                .font(.caption.weight(.semibold)).foregroundStyle(.secondary).frame(width: 28, height: 28).contentShape(.rect)
        }.menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize().hover(Circle()).tip("Send Options")
    }
}

private struct PendingCard: View {
    let chat: Chat; let rewording: Chat.Rewording
    var body: some View {
        Card {
            TextBox(text: .constant(rewording.original), label: "Message", editable: false)
            Progress(chat: chat, started: rewording.started)
        }
    }
}

private struct Progress: View {
    let chat: Chat; let started: Date
    var body: some View {
        HStack(spacing: 8) {
            CrownThinkingStrip(mode: .rewriting, rate: 0.65, progress: 0.5, label: "Rewriting prompt locally…", started: started)
            Spacer()
            Button("Cancel", action: chat.cancel).keyboardShortcut(.cancelAction)
        }.accessibilityElement(children: .contain)
    }
}

private struct CloudUsageMark: View {
    let usage: CloudUsageReceipt
    var body: some View {
        Text(usage.shortBadgeText).font(.caption2.monospacedDigit())
            .foregroundStyle(usage.status == .unresolved ? .orange : .secondary)
            .padding(.horizontal, 6).padding(.vertical, 2).background(Color.primary.opacity(0.05), in: Capsule())
            .tip(usage.note).accessibilityLabel("Usage").accessibilityValue(usage.note)
    }
}

@MainActor
enum WordDiffCache {
    private struct Key: Hashable { let original, reworded: String }
    private static var store: [Key: WordDiff] = [:]
    static func diff(original: String, reworded: String) -> WordDiff {
        let key = Key(original: original, reworded: reworded)
        if let hit = store[key] { return hit }
        let computed = WordDiff(original: original, reworded: reworded)
        if store.count >= 256 { store.removeAll(keepingCapacity: true) }
        store[key] = computed
        return computed
    }
}

private struct TokenMark: View {
    let tokens: Tokens
    var body: some View {
        let words = String(AttributedString(localized: "^[\(tokens.input) token](inflect: true) in, \(tokens.output) out").characters)
        Image(systemName: "number.circle").imageScale(.small).foregroundStyle(.secondary)
            .tip(words).accessibilityLabel("Tokens").accessibilityValue(words)
    }
}
