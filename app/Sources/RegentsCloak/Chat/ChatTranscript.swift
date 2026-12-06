import CloakChat
import CloakControl
import SwiftUI

/// The conversation's messages, in the order they were sent, each not yet
/// sent where it was added. One unsent message is open at a time, to be
/// edited, reworded again and sent; pressing another opens it instead.
struct Turns: View {
    private static let initialTailTurns = 8
    private static let loadEarlierBatch = 16

    let chat: Chat
    let conversation: Conversation
    let showAgents: () -> Void
    let showNearSettings: () -> Void
    let showLlamaSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var visibleTailCount = Turns.initialTailTurns
    @State private var windowedConversationID: UUID?

    var body: some View {
        let rewording = chat.rewording?.conversation == conversation.id ? chat.rewording : nil
        let agent = chat.isAgent(conversation)
        let mode = chat.kind(of: conversation)
        let run = chat.agent.runs[conversation.id]
        let effectiveTail = windowedConversationID == conversation.id ? visibleTailCount : Self.initialTailTurns
        let totalTurns = conversation.turns.count
        let hiddenCount = max(0, totalTurns - effectiveTail)
        let displayedTurns = hiddenCount > 0 ? Array(conversation.turns.suffix(effectiveTail)) : conversation.turns
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if hiddenCount > 0 {
                        HStack {
                            Spacer()
                            Button {
                                windowedConversationID = conversation.id
                                visibleTailCount = effectiveTail + Self.loadEarlierBatch
                            } label: {
                                Label("Show earlier messages (\(hiddenCount))", systemImage: "arrow.up.circle")
                                    .font(.caption.weight(.medium))
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            Spacer()
                        }
                        .padding(.bottom, 4)
                    }
                    if let sourceID = conversation.continuedFromLocalID {
                        HStack(spacing: 8) {
                            Image(systemName: "arrow.triangle.branch")
                                .font(.caption)
                                .foregroundStyle(Color.accentColor)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 1) {
                                Text("Continued from local chat “\(conversation.continuedFromTitle ?? "Local chat")”")
                                    .font(.caption.weight(.medium))
                                Text("Local files, USER.md, MEMORY.md, approved folders, and earlier local turns were not copied.")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 8)
                            if chat.conversations.contains(where: { $0.id == sourceID }) {
                                Button("Open Local Chat") {
                                    chat.selection = sourceID
                                }
                                .buttonStyle(.link)
                                .font(.caption)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(Color.accentColor.opacity(0.22), lineWidth: 1)
                        )
                    }
                    if conversation.turns.isEmpty, rewording == nil {
                        EmptyChat(
                            chat: chat, conversation: conversation, mode: mode, agent: agent,
                            showNearSettings: showNearSettings, showLlamaSettings: showLlamaSettings)
                    }
                    ForEach(displayedTurns) { turn in
                        if agent {
                            let running = run?.turn.id == turn.id ? run : nil
                            TaskCard(
                                chat: chat, conversation: conversation.id, mode: mode, turn: running?.turn ?? turn, run: running,
                                newest: turn.id == conversation.turns.last?.id, showAgents: showAgents)
                        } else if mode == .llama {
                            LlamaCard(
                                chat: chat, conversation: conversation.id, turn: turn,
                                answering: chat.answering[conversation.id].flatMap { $0.turn == turn.id ? $0 : nil },
                                newest: turn.id == conversation.turns.last?.id)
                        } else {
                            TurnCard(
                                chat: chat, conversation: conversation.id, turn: turn, mode: mode,
                                open: chat.isOpen(turn, in: conversation),
                                rewording: rewording.flatMap { $0.turn == turn.id ? $0 : nil },
                                showNearSettings: showNearSettings)
                        }
                        if chat.quickBarOffer?.turn == turn.id {
                            QuickBarCard(chat: chat)
                                .transition(.opacity)
                        }
                    }
                    if let waiting = chat.waitingQuestion, waiting.conversation == conversation.id {
                        WaitingQuestionCard(chat: chat, text: waiting.text)
                            .transition(.opacity)
                    }
                    if let rewording, rewording.turn == nil {
                        PendingCard(chat: chat, rewording: rewording)
                    }
                    Color.clear
                        .frame(height: 0)
                        .id("chat-bottom")
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .animation(reduceMotion ? nil : Motion.settle, value: chat.waitingQuestion?.conversation)
                .animation(reduceMotion ? nil : Motion.settle, value: chat.quickBarOffer?.turn)
            }
            // Reads from the top; a long chat opens at its newest message.
            // While the end is in view it stays anchored as messages stream or
            // the window changes size, without forcing an extra layout+scrollTo
            // pass per token.
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .defaultScrollAnchor(.bottom, for: .sizeChanges)
            .onChange(of: conversation.id) { _, newID in
                windowedConversationID = newID
                visibleTailCount = Self.initialTailTurns
                proxy.scrollTo("chat-bottom", anchor: .bottom)
            }
            .onChange(of: conversation.turns.count) { _, _ in
                proxy.scrollTo("chat-bottom", anchor: .bottom)
            }
        }
    }

}

/// One message: Original and Reworded side by side, the words taken out
/// marked in one, the words put in marked in the other, then its answer; a
/// message going as written shows its Original alone. The open one has the
/// lights, Reword, which only rewords, and Send: nothing is sent unless
/// Cloak routes it through Tor and, unless its owner chose to send it as
/// written, it is reworded. In Private Cloud a third light says the
/// provider can link the chats. While it has a reworded text, the drop-down
/// beside Send holds Send Original Text, which sends it as written instead,
/// and Never reword. Another unsent one is shrunk, marked so, and opens when
/// pressed anywhere, unless a rewording is under way in its chat. Why its
/// last send stopped, and why its own Reword stopped, stay on it until
/// dismissed or pressed again. A NEAR message is shown as written alone, and
/// the open one has Send, with no lights and no rewording; its answer, when
/// NEAR counted its tokens, has a mark that says how many.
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
    private var isStarting: Bool { chat.autoStarting?.conversation == conversation }
    private var isSending: Bool { chat.sending[turn.id] != nil }
    private var isPreparingRequest: Bool { isSending || isStarting || rewording != nil }
    private var mayHaveBeenSent: Bool { chat.sendStops[turn.id]?.reason.mayHaveGone ?? (sentReceipt != nil) }

    private var requestEye: some View {
        let label = if sentReceipt != nil || turn.answer != nil || mayHaveBeenSent {
            "What Cloak sent"
        } else if isPreparingRequest {
            "Request details"
        } else {
            "Review cloud request"
        }
        return SymbolButton(label, symbol: "eye") {
            if let sentReceipt {
                chat.inspectingSentReceipt = sentReceipt
            } else if isPreparingRequest || turn.answer != nil || mayHaveBeenSent {
                showingRequestStatus = true
            } else {
                chat.openCloudReview(for: turn.id, in: conversation)
            }
        }
        .popover(isPresented: $showingRequestStatus) {
            VStack(alignment: .leading, spacing: 8) {
                if let sentReceipt {
                    Button("What Cloak sent") {
                        showingRequestStatus = false
                        chat.inspectingSentReceipt = sentReceipt
                    }
                } else {
                    Text(isPreparingRequest
                        ? "Cloak is preparing the request. Details appear when it starts sending."
                        : "Cloak no longer has the request details for this message.")
                }
            }
            .padding(12)
            .frame(width: 255, alignment: .leading)
        }
    }

    var body: some View {
        let near = mode == .near
        let sending = chat.sending[turn.id]
        let sendStop = chat.sendStops[turn.id]
        let shrunk = !open && turn.answer == nil && sending == nil && rewording == nil
        let notSent = rewording == nil && shrunk && sending == nil
        // A rewording in this chat keeps its own card open.
        let opens = shrunk && chat.rewording?.conversation != conversation
        // The accent edge says a press opens it.
        Card(highlighted: hovering && opens) {
            if let reworded = turn.reworded {
                let diff = WordDiffCache.diff(original: turn.original, reworded: reworded)
                HStack(alignment: .top, spacing: 12) {
                    Pane(title: "Original", count: diff.removed.count, mark: .removed) {
                        TextBox(text: .constant(turn.original), label: "Original", editable: false, marks: diff.removed, mark: .removed)
                    }
                    Pane(title: "Rewritten", count: diff.added.count, mark: .added) {
                        TextBox(
                            text: open
                                ? Binding(get: { reworded }, set: { chat.edit(turn.id, in: conversation, to: $0) })
                                : .constant(reworded),
                            label: "Rewritten", editable: open && sending == nil && rewording == nil, marks: diff.added,
                            mark: .added)
                    }
                }
            } else {
                let title = near ? "Message" : "Original"
                Pane(title: title, count: nil, mark: .removed) {
                    TextBox(text: .constant(turn.original), label: title, editable: false)
                }
            }
            if let answer = turn.answer {
                Pane(title: "Answer", count: nil, mark: .added) {
                    if near {
                        NearReplyVerification(
                            signature: turn.nearSignature ?? chat.sentCloudReceipts[turn.id]?.nearSignature,
                            answer: answer
                        ) {
                            AnswerText(text: answer)
                        }
                    } else {
                        AnswerText(text: answer)
                    }
                } accessory: {
                    HStack(spacing: 6) {
                        if let receipt = chat.sentCloudReceipts[turn.id] {
                            if receipt.replacementCount > 0 {
                                Button {
                                    chat.inspectingSentReceipt = receipt
                                } label: {
                                    Label(
                                        CloudRequestInspector.replacementPillLabel(count: receipt.replacementCount),
                                        systemImage: "eye"
                                    )
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.green)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(.green.opacity(0.12), in: Capsule())
                                }
                                .buttonStyle(.plain)
                                .tip("Inspect what Cloak sent to \(receipt.destination), included context, and local alias map.")
                            } else {
                                Button {
                                    chat.inspectingSentReceipt = receipt
                                } label: {
                                    Label("What Cloak sent", systemImage: "eye")
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 7)
                                        .padding(.vertical, 2)
                                        .background(Color.primary.opacity(0.06), in: Capsule())
                                }
                                .buttonStyle(.plain)
                                .tip("Inspect destination, outgoing text, included context, and spending for this request.")
                            }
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
                        if let degraded = chat.degradedPrivacyTurns[turn.id] {
                            StatusPill("Degraded", .attention, symbol: "exclamationmark.shield")
                                .tip(degraded)
                        }
                        if let sr = turn.surplusReceipt ?? sentReceipt?.surplusReceipt {
                            let family = sr.providerFamily ?? sr.servedBy ?? "Surplus"
                            let savedSuffix = sr.savingsPercent.map { $0 > 0 ? " · -\($0)%" : "" } ?? ""
                            StatusPill("\(family)\(savedSuffix)", .ready, symbol: "chart.line.downtrend.xyaxis")
                                .tip("Served via Surplus Intelligence (\(family)). Marketplace-checked model integrity; not cryptographically attested by Cloak.")
                        }
                        VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer)
                        if let usage = turn.cloudUsage ?? chat.sentCloudReceipts[turn.id]?.usage {
                            CloudUsageMark(usage: usage)
                        }
                        if let tokens = turn.tokens {
                            TokenMark(tokens: tokens)
                        }
                    }
                }
            } else if let streaming = chat.veniceMode.partial[turn.id], !streaming.text.isEmpty {
                Pane(title: "Answer", count: nil, mark: .added) {
                    AnswerText(text: streaming.text)
                }
            } else if let streaming = chat.surplusMode.partial[turn.id], !streaming.text.isEmpty {
                Pane(title: "Answer", count: nil, mark: .added) {
                    AnswerText(text: streaming.text)
                }
            }
            if let sendStop, !sendStop.dismissed {
                let dismiss: () -> Void = { chat.sendStops[turn.id]?.dismissed = true }
                Group {
                    switch sendStop.reason {
                    case .tempo(let stop):
                        StopRow(stop: stop, viaTor: chat.settings.tokenTor, showWallet: { chat.showingWallet = true }, dismiss: dismiss)
                    case .venice(let stop):
                        VeniceStopRow(stop: stop, showFunds: { chat.showingWallet = true }, dismiss: dismiss)
                    case .surplus(let stop):
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(stop.title)
                                    .font(.callout.weight(.semibold))
                                Text(stop.message)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer()
                            if [.noFunds, .badKey, .exceedsTurnSpendCap, .zdrUnavailable, .privacyLevelUnavailable].contains(stop.kind) {
                                Button("Funds…") { chat.showingWallet = true }
                                    .controlSize(.small)
                            }
                            Button("Dismiss", action: dismiss)
                                .controlSize(.small)
                        }
                        .padding(8)
                        .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                    case .zkapi(let stop):
                        PayStopRow(stop: stop, showWallet: { chat.showingWallet = true }, dismiss: dismiss)
                    case .near(let stop):
                        let row = NearStopRow(
                            stop: stop, viaTor: chat.settings.nearTor, showSettings: showNearSettings, dismiss: dismiss)
                        if let failure = stop.signatureFailure {
                            NearReplyVerification(rejected: failure) { row }
                        } else {
                            row
                        }
                    case .secretBlocked(let detail):
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.shield.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text("Firewall")
                                        .font(.callout.weight(.semibold))
                                    StatusPill("Blocked", .blocked)
                                }
                                Text(detail)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer()
                            Button("Dismiss", action: dismiss)
                                .controlSize(.small)
                        }
                    case .neuralPIIBlocked(let detail):
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.shield.fill")
                                .foregroundStyle(.orange)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text("Firewall")
                                        .font(.callout.weight(.semibold))
                                    StatusPill("Unavailable", .attention)
                                }
                                Text(detail)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer()
                            HStack(spacing: 6) {
                                Button("Send Anyway") {
                                    chat.send(turn.id, in: conversation, allowDegradedNeural: true)
                                }
                                .controlSize(.small)
                                Button("Dismiss", action: dismiss)
                                    .controlSize(.small)
                            }
                        }
                    }
                }
                .padding(12)
                .background(.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
            }
            if let stop = chat.stops[conversation], stop.turn == turn.id {
                Notice(symbol: "exclamationmark.circle.fill", tint: .orange, title: stop.title, detail: stop.detail) {
                    chat.stops[conversation] = nil
                }
            }
            if let rewording {
                HStack(spacing: 12) {
                    requestEye
                    Progress(chat: chat, started: rewording.started)
                }
            } else if open || sending != nil {
                if open && !near {
                    Lights(
                        reworded: turn.reworded.map { !Chat.isBlank($0) } ?? false,
                        routed: mode == .token ? (chat.settings.tokenTor && chat.supervisor.phase == .running) : chat.supervisor.phase == .running,
                        linkable: mode == .token)
                }
                HStack(spacing: 12) {
                    if open && !near && sending == nil && !isStarting {
                        SymbolButton("Rewrite", symbol: "pencil.line") { chat.reword(turn, in: conversation) }
                            .disabled(!chat.canReword)
                    }
                    requestEye
                    if let sending {
                        Busy(title: "Sending", started: sending.started)
                        if chat.veniceMode.partial[turn.id] != nil {
                            Button("Stop") { chat.veniceMode.stop(turn.id) }
                                .controlSize(.small)
                        }
                    } else if let autoStart = chat.autoStarting, isStarting {
                        Busy(title: "Starting Cloak", started: autoStart.started)
                    } else if open {
                        Spacer()
                        sendControls(near: near, stopped: sendStop)
                    }
                }
            } else if turn.answer == nil {
                // Reserve room for the controls drawn above the card-opening hit area.
                HStack {
                    if mayHaveBeenSent || sentReceipt != nil { requestEye }
                    NotSent(mayHaveGone: false)
                }
                .hidden()
            }
        }
        .overlay(alignment: .bottomLeading) {
            // Over the whole card, text boxes included, so a press anywhere
            // opens it. Off while a rewording is under way in this chat,
            // which keeps its own card open.
            if shrunk {
                Button { chat.opened = turn.id } label: {
                    Color.clear
                        .contentShape(.rect(cornerRadius: 12))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Open")
                .tip("Open")
                .disabled(!opens)
            }
            if notSent {
                HStack {
                    if mayHaveBeenSent || sentReceipt != nil { requestEye }
                    NotSent(mayHaveGone: mayHaveBeenSent)
                }
                .padding(16)
            }
        }
        .onHover { hovering = $0 }
    }

    @ViewBuilder
    private func sendControls(near: Bool, stopped: Chat.SendStop?) -> some View {
        let block = near ? chat.nearMode.sendBlock : chat.sendBlock(turn, in: mode)
        let originalBlock = turn.reworded == nil ? nil : chat.originalBlock(in: mode)
        if let words = originalBlock ?? block {
            Text(words)
                .font(.callout)
                .foregroundStyle(.secondary)
        }
        if near, chat.nearMode.hasKey == false {
            Button("Settings…", action: showNearSettings)
        } else if !near, chat.walletBlocks(in: mode) {
            Button("Funds…") { chat.showingWallet = true }
        }
        if mayHaveBeenSent || stopped != nil {
            Button(mayHaveBeenSent ? "Send Again" : "Retry") { chat.send(turn.id, in: conversation) }
                .controlSize(.small)
                .tip(mayHaveBeenSent ? "The last request may already have reached the provider. Sending again can incur another charge." : "Retry this request.")
                .disabled(block != nil)
        } else {
            HStack(spacing: 0) {
                Button("Send", systemImage: "arrow.up") { chat.send(turn.id, in: conversation) }
                    .buttonStyle(RoundButtonStyle(diameter: 20))
                    .tip("Send")
                    .disabled(block != nil)
                if turn.reworded != nil && !chat.settings.securityProfile.enforcesPromptRewriting {
                    SendOptions(settings: chat.settings, blocked: originalBlock != nil) {
                        chat.sendOriginal(turn.id, in: conversation)
                    }
                }
            }
        }
    }
}

/// A shrunk card's mark while it has no answer: a small hollow circle,
/// dashed, as the switches' hollow dot means off; with a question mark in
/// it when its last send stopped after the message may have gone out, as
/// that send's stop says.
private struct NotSent: View {
    let mayHaveGone: Bool

    var body: some View {
        let words = mayHaveGone ? "May have been sent" : "Not sent"
        Image(systemName: mayHaveGone ? "questionmark.circle.dashed" : "circle.dashed")
            .font(.callout)
            .foregroundStyle(.secondary)
            .tip(words)
            .accessibilityLabel(words)
    }
}

/// The drop-down beside a card's Send while it has a reworded text: Send
/// Original Text, off as Send is but for a blank reworded text, which it
/// does not send; and Never reword, the setting itself, which turns Review
/// off as it does in Settings (`AppSettings.neverReword`).
private struct SendOptions: View {
    let settings: AppSettings
    let blocked: Bool
    let sendOriginal: () -> Void

    var body: some View {
        Menu {
            Button("Send Original Text", action: sendOriginal)
                .disabled(blocked)
            NeverReword(settings: settings)
        } label: {
            Label("Send Options", systemImage: "chevron.down")
                .labelStyle(.iconOnly)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 28, height: 28)
                .contentShape(.rect)
        }
        // Plain, so the whole 28 points answer the pointer, not only the
        // chevron.
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .hover(Circle())
        .tip("Send Options")
    }
}

/// A new message while it is being reworded.
private struct PendingCard: View {
    let chat: Chat
    let rewording: Chat.Rewording

    var body: some View {
        Card {
            Pane(title: "Original", count: nil, mark: .removed) {
                TextBox(text: .constant(rewording.original), label: "Original", editable: false)
            }
            Progress(chat: chat, started: rewording.started)
        }
    }
}

private struct Progress: View {
    let chat: Chat
    let started: Date

    var body: some View {
        HStack(spacing: 8) {
            ProgressView()
                .controlSize(.small)
            StatusPill("Rewriting", .working)
            Text(timerInterval: started...Date.distantFuture, countsDown: false)
                .monospacedDigit()
                .foregroundStyle(.secondary)
            Spacer()
            Button("Cancel", action: chat.cancel)
                .keyboardShortcut(.cancelAction)
        }
        .accessibilityElement(children: .contain)
    }
}

private struct CloudUsageMark: View {
    let usage: CloudUsageReceipt

    var body: some View {
        Text(usage.shortBadgeText)
            .font(.caption2.monospacedDigit())
            .foregroundStyle(usage.status == .unresolved ? .orange : .secondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Color.primary.opacity(0.05), in: Capsule())
            .tip(usage.note)
            .accessibilityLabel("Usage")
            .accessibilityValue(usage.note)
    }
}

/// Bounded main-actor cache for `WordDiff` results so scrolling and switching
/// rewritten conversations never recomputes diffs on every SwiftUI body pass.
@MainActor
enum WordDiffCache {
    private struct Key: Hashable {
        let original: String
        let reworded: String
    }

    private static var store: [Key: WordDiff] = [:]

    static func diff(original: String, reworded: String) -> WordDiff {
        let key = Key(original: original, reworded: reworded)
        if let hit = store[key] { return hit }
        let computed = WordDiff(original: original, reworded: reworded)
        if store.count >= 256 {
            store.removeAll(keepingCapacity: true)
        }
        store[key] = computed
        return computed
    }
}

/// What NEAR counted for an answer: a small mark at the end of its title's
/// line, the counts in its help and for VoiceOver, as "1,204 tokens in, 356
/// out", the numbers as this Mac writes them.
private struct TokenMark: View {
    let tokens: Tokens

    var body: some View {
        let words = String(AttributedString(localized: "^[\(tokens.input) token](inflect: true) in, \(tokens.output) out").characters)
        Image(systemName: "number.circle")
            .imageScale(.small)
            .foregroundStyle(.secondary)
            .tip(words)
            .accessibilityLabel("Tokens")
            .accessibilityValue(words)
    }
}
