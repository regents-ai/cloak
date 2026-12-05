import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Whether the message is reworded and routed through Tor: a symbol each,
/// green when it is, orange when not, with the state in words as its help
/// and for VoiceOver. Routed has Tor's symbol, as the Tor switch does. In
/// Private Cloud a third, always orange, says one wallet pays for every
/// chat.
struct Lights: View {
    let reworded: Bool
    let routed: Bool
    let linkable: Bool

    var body: some View {
        HStack(spacing: 4) {
            Light(symbol: "textformat", good: reworded, words: reworded ? "Rewritten" : "Not rewritten")
            Light(symbol: torSymbol, good: routed, words: routed ? "Routed through Tor" : "Not routed: Cloak isn't running")
            if linkable {
                Light(symbol: "link", good: false, words: "The provider can link your chats, because one wallet pays for all of them.")
            }
        }
    }
}

private struct Light: View {
    let symbol: String
    let good: Bool
    let words: String

    var body: some View {
        Image(systemName: symbol)
            .foregroundStyle(good ? .green : .orange)
            .frame(width: 24, height: 24)
            .contentShape(.rect)
            .tip(words)
            .accessibilityLabel(words)
    }
}

/// A spinner and how long it has been since `started`, what is under way
/// named in its help and for VoiceOver: Sending or Working.
struct Busy: View {
    let title: String
    let started: Date

    var body: some View {
        HStack(spacing: 8) {
            ProgressView()
                .controlSize(.small)
                .accessibilityLabel(title)
            Text(timerInterval: started...Date.distantFuture, countsDown: false)
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
        .tip(title)
    }
}

/// Live local-model progress row: clearly shows cold model startup
/// ("Starting local model…") while loading weights into Apple Silicon memory,
/// then cycles through varied answering phrases (like Claude Code) while the
/// model reasons, and switches to "Writing reply…" once tokens begin streaming.
struct LocalBusy: View {
    let answering: Chat.Answering
    let runtimePacks: RuntimePackManager
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var phrases: [String] = Self.answeringPhrases
    @State private var phraseIndex = 0

    private static let answeringPhrases: [String] = [
        "Answering query…",
        "Thinking it through…",
        "Pondering…",
        "Connecting the dots…",
        "Reasoning locally…",
        "Working through the details…",
        "Mulling it over…",
        "Synthesizing on-device…",
        "Weighing the angles…",
        "Distilling the answer…",
        "Piecing it together…",
        "Composing a reply…",
        "Untangling the thread…",
        "Crunching on Apple Silicon…",
        "Drafting privately…",
        "Shaping the response…",
        "Refining the thought…",
    ]

    private var activeVmlxState: RuntimePackManager.PackState? {
        guard answering.stage == .startingModel, answering.partial.isEmpty else { return nil }
        let state = runtimePacks.state(for: .vmlx)
        return state.isBusy ? state : nil
    }

    private var statusText: String {
        if !answering.partial.isEmpty {
            return "Writing reply…"
        }
        if let packState = activeVmlxState {
            switch packState {
            case .downloading(let done, let total):
                let doneText = ByteCountFormatter.string(fromByteCount: done, countStyle: .file)
                let totalText = ByteCountFormatter.string(fromByteCount: total, countStyle: .file)
                return "Downloading the engine (\(doneText) of \(totalText))…"
            case .extracting:
                return "Checking the engine…"
            default:
                break
            }
        }
        switch answering.stage {
        case .startingModel:
            return "Starting local model…"
        case .answering:
            return phrases.isEmpty ? "Answering query…" : phrases[phraseIndex % phrases.count]
        }
    }

    private var taskKey: String {
        "\(answering.turn.uuidString)-\(answering.stage)-\(answering.partial.isEmpty)"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 8) {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityHidden(true)
                Text(statusText)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .id(statusText)
                    .transition(reduceMotion ? .identity : .opacity)
                    .animation(reduceMotion ? nil : Motion.settle, value: statusText)
                Text(timerInterval: answering.started...Date.distantFuture, countsDown: false)
                    .font(.callout)
                    .monospacedDigit()
                    .foregroundStyle(.tertiary)
            }
            if case .downloading(let done, let total) = activeVmlxState, total > 0 {
                HStack(spacing: 8) {
                    ProgressView(value: Double(done), total: Double(total))
                        .controlSize(.small)
                        .frame(maxWidth: 220)
                    Button("Cancel") {
                        runtimePacks.cancel(.vmlx)
                    }
                    .buttonStyle(.borderless)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.secondary)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .task(id: taskKey) {
            guard answering.stage == .answering, answering.partial.isEmpty else { return }
            var pool = Self.answeringPhrases.shuffled()
            if answering.didColdStart, let idx = pool.firstIndex(of: "Answering query…") {
                pool.swapAt(0, idx)
            }
            phrases = pool
            phraseIndex = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2.8))
                guard !Task.isCancelled else { return }
                phraseIndex = (phraseIndex + 1) % max(phrases.count, 1)
            }
        }
    }
}

/// Shared dismissable error banner row for Venice and NEAR stop states.
private struct DismissableStopRow: View {
    let title: String
    let words: String
    let sentLine: String
    let actionLabel: String?
    let action: (() -> Void)?
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .fontWeight(.medium)
                Text(words)
                    .foregroundStyle(.secondary)
                Text(sentLine)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if let actionLabel, let action {
                Button(actionLabel, action: action)
            }
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .hover(Circle(), outset: 4)
                .tip("Dismiss")
        }
    }
}

struct VeniceStopRow: View {
    let stop: VeniceStop
    let showFunds: () -> Void
    let dismiss: () -> Void

    var body: some View {
        let needsFunds = [.noBalance, .key, .keychain, .paymentRefused, .spendLimit].contains(stop.kind)
        DismissableStopRow(
            title: stop.kind.title,
            words: stop.kind.words,
            sentLine: stop.sent ? "Your message may have reached Venice." : "Nothing was sent.",
            actionLabel: needsFunds ? "Funds…" : nil,
            action: needsFunds ? showFunds : nil,
            dismiss: dismiss)
    }
}

/// Why a NEAR message stopped, in plain words, and whether it may have
/// reached NEAR. A key NEAR refused comes with the way to replace it.
struct NearStopRow: View {
    let stop: NearStop
    let viaTor: Bool
    let showSettings: () -> Void
    let dismiss: () -> Void

    var body: some View {
        let needsSettings = stop.kind == .status && (stop.code == 401 || stop.code == 403)
        DismissableStopRow(
            title: stop.title(viaTor: viaTor),
            words: stop.words(viaTor: viaTor),
            sentLine: stop.sent ? "Your message may have reached NEAR. Sending again may be charged twice." : "Nothing was sent.",
            actionLabel: needsSettings ? "Settings…" : nil,
            action: needsSettings ? showSettings : nil,
            dismiss: dismiss)
    }
}

/// A Local question sent while its model downloads (`Chat.waitingQuestion`),
/// shown as the person's turn until it is asked. Cancel puts it back in
/// the box.
struct WaitingQuestionCard: View {
    let chat: Chat
    let text: String

    var body: some View {
        Card {
            Pane(title: "Original", count: nil, mark: .removed) {
                TextBox(text: .constant(text), label: "Original", editable: false)
            }
            HStack(spacing: 8) {
                StatusPill("Waiting", .working)
                    .tip("Asked when the download finishes.")
                Spacer(minLength: 0)
                Button("Cancel") { chat.cancelWaitingQuestion() }
            }
        }
    }
}

/// Cloak's state while it is not running, as a pill, and labeled primary
/// CTA (Decision R1b). When `autoStarts` is true (Decision
/// R3b), notes that Cloak will start automatically on Send.
struct Waiting: View {
    let supervisor: Supervisor
    /// The model that rewords', whose files the fix reads.
    let download: ModelDownload
    /// What waits, as the verb ending each sentence: reword, send or run.
    let to: String
    var autoStarts = false
    let showDetails: () -> Void

    var body: some View {
        let phase = supervisor.phase
        let needsRewriter = (phase == .paused || phase == .ready) && download.state != .installed
        let fix = phase.reason.flatMap { Fix(for: $0, download: download) }
        let words = needsRewriter
            ? (download.isUnderWay ? "Downloading the local rewriter model to \(to)." : "Download the local rewriter model to \(to).")
            : text(phase, fix: fix)
        let failed = if case .needsAttention = phase { true } else { false }
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: needsRewriter ? "arrow.down.circle" : phase.symbol)
                    .foregroundStyle(failed ? Color.orange : Color.secondary)
                    .accessibilityHidden(true)
                if needsRewriter {
                    Text("Rewriter")
                        .fontWeight(.medium)
                        .accessibilityHidden(true)
                    StatusPill(download.stateWord.text, download.stateWord.tone)
                        .accessibilityHidden(true)
                } else if failed {
                    Text(words)
                        .accessibilityHidden(true)
                } else {
                    StatusPill(state(phase).text, state(phase).tone)
                        .accessibilityHidden(true)
                    if autoStarts, phase == .paused || phase == .ready {
                        Text("Starts when you send")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                }
                Spacer(minLength: 4)
                if needsRewriter {
                    Button(download.isUnderWay ? "Downloading…" : "Download Model…", action: showDetails)
                        .controlSize(.small)
                        .buttonStyle(.borderedProminent)
                } else {
                    switch phase {
                    case .needsAttention:
                        switch fix {
                        case .start?:
                            Button { supervisor.send(.start) } label: {
                                Label(Fix.start.title, systemImage: "play.fill")
                            }
                            .controlSize(.small)
                        case .download(let underWay)?:
                            Button(Fix.download(underWay: underWay).title, action: showDetails)
                                .controlSize(.small)
                                .buttonStyle(.borderedProminent)
                        case .repair?:
                            Button(Fix.repair.title) { download.repair() }
                                .controlSize(.small)
                                .buttonStyle(.borderedProminent)
                        case .showModel?:
                            Button(Fix.showModel.title, action: Fix.showModel)
                                .controlSize(.small)
                        case nil: EmptyView()
                        }
                    case .paused, .ready:
                        Button { supervisor.send(.start) } label: {
                            Label("Start", systemImage: "play.fill")
                        }
                        .controlSize(.small)
                    case .preparing:
                        let stepIndex = (supervisor.startStep?.rawValue ?? 0) + 1
                        let stepTotal = Supervisor.StartStep.allCases.count
                        Text("Step \(stepIndex) of \(stepTotal)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                        ProgressView()
                            .controlSize(.small)
                            .tip(words)
                    case .stopping, .running:
                        ProgressView()
                            .controlSize(.small)
                            .tip(words)
                    }
                }
            }
            if phase.state == .preparing {
                StartupProgressView(supervisor: supervisor)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, phase.state == .preparing ? 10 : 8)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        // The sentence, read once, then the button.
        .accessibilityElement(children: .contain)
        .accessibilityLabel(words)
    }

    private func state(_ phase: Phase) -> (text: String, tone: Tone) {
        switch phase {
        case .paused, .ready: ("Paused", .off)
        case .preparing: ("Starting", .working)
        case .stopping(.restart): ("Restarting", .working)
        case .stopping: ("Stopping", .working)
        case .running: ("Running", .ready)
        case .needsAttention: ("Needs attention", .attention)
        }
    }

    private func text(_ phase: Phase, fix: Fix?) -> String {
        switch phase {
        case .paused: autoStarts ? "Cloak is paused. Send to auto-start, or press Start." : "Cloak is paused. Start it to \(to)."
        case .ready: autoStarts ? "Cloak isn't running. Send to auto-start, or press Start." : "Cloak isn't running. Start it to \(to)."
        case .preparing: "Cloak is starting."
        case .stopping(.restart): "Cloak is restarting."
        case .stopping: "Cloak is stopping."
        case .needsAttention(let reason):
            switch fix {
            case .start?:
                if reason == .torUnavailable || reason == .torStopped {
                    "\(reason.title(with: fix)) \(reason.remedy)"
                } else {
                    "\(reason.title(with: fix)) Start Cloak again to \(to)."
                }
            case .download?: "\(reason.title) Download it to \(to)."
            case .repair?: "\(reason.title) Repair it to \(to)."
            // No button does it all, so the words say what to do.
            case .showModel?, nil: "\(reason.title) \(reason.remedy)"
            }
        case .running: "Cloak is running."
        }
    }
}

struct Notice: View {
    let symbol: String
    let tint: Color
    let title: String
    let detail: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .fontWeight(.medium)
                Text(detail)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .hover(Circle(), outset: 4)
                .tip("Dismiss")
        }
        .padding(12)
        .background(tint.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(tint.opacity(0.3)))
    }
}
