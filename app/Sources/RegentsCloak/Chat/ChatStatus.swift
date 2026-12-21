import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

struct Lights: View {
    let reworded, routed, linkable: Bool
    var direct = false
    var body: some View {
        HStack(spacing: 2) {
            status("textformat", good: reworded, title: reworded ? "Rewritten" : "Original wording",
                   note: reworded ? "Cloak rewrote this message. Compare both versions above."
                                  : "Cloak hasn’t rewritten this message. You can review the text before sending.")
            if direct {
                status("network", good: false, title: "Direct HTTPS",
                       note: "This connection uses HTTPS directly. The provider can see your IP address.")
            } else {
                status(torSymbol, good: routed, title: routed ? "Tor is running" : "Tor is off",
                       note: routed ? "Tor is running. It hides your IP address from the provider."
                                    : "Tor isn’t running. Requests that require Tor must wait for it to connect.")
            }
            if linkable {
                status("link", good: false, title: "Chats can be linked",
                       note: "The provider can link requests that use the same wallet or account, even over Tor.")
            }
        }
    }

    private func status(_ symbol: String, good: Bool, title: String, note: String) -> some View {
        InfoButton(title, hint: note) {
            Image(systemName: symbol).foregroundStyle(good ? .green : .orange)
        } note: {
            NoteText(text: note)
        }
    }
}

struct Busy: View {
    let title: String; let started: Date
    var body: some View {
        CrownThinkingStrip(mode: .cloud, rate: 0.65, progress: 0.6, label: title, started: started).tip(title)
    }
}

struct LocalBusy: View {
    let answering: Chat.Answering; let runtimePacks: RuntimePackManager
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var phrases = Self.answeringPhrases; @State private var phraseIndex = 0

    private static let answeringPhrases = [
        "Answering query…", "Thinking it through…", "Pondering…", "Connecting the dots…", "Reasoning locally…",
        "Working through the details…", "Mulling it over…", "Synthesizing on-device…", "Weighing the angles…",
        "Distilling the answer…", "Piecing it together…", "Composing a reply…", "Untangling the thread…",
        "Crunching on Apple Silicon…", "Drafting privately…", "Shaping the response…", "Refining the thought…",
    ]

    private var activeVmlxState: RuntimePackManager.PackState? {
        guard answering.stage == .startingModel, answering.partial.isEmpty else { return nil }
        let state = runtimePacks.state(for: .vmlx)
        return state.isBusy ? state : nil
    }

    private var statusText: String {
        if !answering.partial.isEmpty { return "Writing reply…" }
        if let packState = activeVmlxState {
            switch packState {
            case .downloading(let done, let total):
                return "Downloading the engine (\(ByteCountFormatter.string(fromByteCount: done, countStyle: .file)) of \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file)))…"
            case .extracting: return "Checking the engine…"
            default: break
            }
        }
        return answering.stage == .startingModel ? "Starting local model…" : (phrases.isEmpty ? "Answering query…" : phrases[phraseIndex % phrases.count])
    }

    private var statusTransitionKey: String {
        if answering.partial.isEmpty, case .downloading = activeVmlxState { return "vmlx-downloading" }
        return statusText
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            CrownThinkingStrip(
                mode: .local,
                rate: answering.partial.isEmpty ? 0.35 : 0.85,
                progress: answering.stage == .startingModel ? 0.2 : (answering.partial.isEmpty ? 0.55 : 1.0),
                label: statusText,
                started: answering.started
            )
            .id(statusTransitionKey)
            .transition(reduceMotion ? .identity : .opacity)
            .animation(reduceMotion ? nil : Motion.settle, value: statusTransitionKey)
            if case .downloading(let done, let total) = activeVmlxState, total > 0 {
                HStack(spacing: 8) {
                    ProgressView(value: Double(done), total: Double(total)).controlSize(.small).frame(maxWidth: 220)
                    Button("Cancel") { runtimePacks.cancel(.vmlx) }.buttonStyle(.borderless).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                }
                if let pack = runtimePacks.manifest.pack(.vmlx) { DownloadSourceLink(url: pack.archiveURL) }
            }
        }
        .accessibilityElement(children: .combine)
        .task(id: "\(answering.turn.uuidString)-\(answering.stage)-\(answering.partial.isEmpty)") {
            guard answering.stage == .answering, answering.partial.isEmpty else { return }
            var pool = Self.answeringPhrases.shuffled()
            if answering.didColdStart, let idx = pool.firstIndex(of: "Answering query…") { pool.swapAt(0, idx) }
            phrases = pool; phraseIndex = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2.8))
                guard !Task.isCancelled else { return }
                phraseIndex = (phraseIndex + 1) % max(phrases.count, 1)
            }
        }
    }
}

private struct DismissableStopRow: View {
    let title, words, sentLine: String; let actionLabel: String?; let action: (() -> Void)?; let dismiss: () -> Void
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).fontWeight(.medium)
                Text(words).foregroundStyle(.secondary)
                Text(sentLine).foregroundStyle(.secondary)
            }
            Spacer()
            if let actionLabel, let action { Button(actionLabel, action: action) }
            Button("Dismiss", systemImage: "xmark", action: dismiss).labelStyle(.iconOnly).buttonStyle(.borderless).hover(Circle(), outset: 4).tip("Dismiss")
        }
    }
}

struct VeniceStopRow: View {
    let stop: VeniceStop; let showFunds, dismiss: () -> Void
    var body: some View {
        let needsFunds = [.noBalance, .key, .keychain, .paymentRefused, .spendLimit].contains(stop.kind)
        DismissableStopRow(title: stop.kind.title, words: stop.kind.words, sentLine: stop.sent ? "Your message may have reached Venice." : "Nothing was sent.",
                           actionLabel: needsFunds ? "Funds…" : nil, action: needsFunds ? showFunds : nil, dismiss: dismiss)
    }
}

struct NearStopRow: View {
    let stop: NearStop; let viaTor: Bool; let showSettings, dismiss: () -> Void
    var body: some View {
        let needsSettings = stop.kind == .status && (stop.code == 401 || stop.code == 403)
        DismissableStopRow(title: stop.title(viaTor: viaTor), words: stop.words(viaTor: viaTor),
                           sentLine: stop.sent ? "Your message may have reached NEAR. Sending again may be charged twice." : "Nothing was sent.",
                           actionLabel: needsSettings ? "Settings…" : nil, action: needsSettings ? showSettings : nil, dismiss: dismiss)
    }
}

struct WaitingQuestionCard: View {
    let chat: Chat; let text: String
    var body: some View {
        Card {
            Pane(title: "Original", count: nil, mark: .removed) { TextBox(text: .constant(text), label: "Original", editable: false) }
            if let download = chat.waitingQuestion?.download {
                let status = download.stateWord
                HStack(alignment: .firstTextBaseline) {
                    Text("Waiting for \(download.model.label)").font(.callout.weight(.medium))
                    Spacer(minLength: 0)
                    CalmStatusLabel(status.text, status.tone, truncatable: false)
                }
                ModelProgress(download: download)
                ModelSources(download: download)
                if !download.isUnderWay, let block = download.blocked {
                    Text(DownloadSection.text(block)).font(.caption)
                }
                HStack(spacing: 8) {
                    Spacer(minLength: 0)
                    if download.isUnderWay { Button("Pause") { download.pause() } }
                    else if download.state == .stopped(.paused) {
                        Button("Resume") { download.start() }.disabled(download.blocked != nil)
                    }
                    Button("Cancel Question") { chat.cancelWaitingQuestion() }
                        .tip("Return the question to your draft without stopping the download.")
                }
            }
        }
    }
}

struct Waiting: View {
    let supervisor: Supervisor; let download: ModelDownload; let to: String; var autoStarts = false; let showDetails: () -> Void

    var body: some View {
        let phase = supervisor.phase, needsRewriter = (phase == .paused || phase == .ready) && download.state != .installed
        let fix = phase.reason.flatMap { Fix(for: $0, download: download) }
        if download.isUnderWay && (needsRewriter || fix == .download(underWay: true)) {
            ModelActivity(download: download, showDetails: showDetails)
                .padding(.horizontal, 12).padding(.vertical, 8)
                .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        } else {
            summary(phase, fix: fix, needsRewriter: needsRewriter)
        }
    }

    private func summary(_ phase: Phase, fix: Fix?, needsRewriter: Bool) -> some View {
        let size = download.total > 0 ? DownloadSection.text(download.total) : nil
        let modelDesc = size.map { "\(download.model.label) (\($0))" } ?? download.model.label
        let words = needsRewriter ? "Local rewriter · \(modelDesc)" : text(phase, fix: fix)
        let failed = if case .needsAttention = phase { true } else { false }
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: needsRewriter ? "arrow.down.circle" : phase.symbol).foregroundStyle(failed ? Color.orange : Color.secondary).accessibilityHidden(true)
                if needsRewriter {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 4) {
                            Text("Rewriter").fontWeight(.medium).accessibilityHidden(true)
                            CalmStatusLabel(download.stateWord.text, download.stateWord.tone, sep: true).accessibilityHidden(true)
                            LocalRewriterHelpButton(download: download)
                        }
                        let rewriterDetail = size.map {
                            "\(download.model.label) · \($0) · runs alongside Tor"
                        } ?? "\(download.model.label) · runs alongside Tor"
                        Text(rewriterDetail)
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit().accessibilityHidden(true)
                    }
                } else if failed {
                    Text(words).accessibilityHidden(true)
                } else {
                    CalmStatusLabel(state(phase).text, state(phase).tone).accessibilityHidden(true)
                    if autoStarts, phase == .paused || phase == .ready {
                        Text("Starts when you send").font(.callout).foregroundStyle(.secondary).accessibilityHidden(true)
                    }
                }
                Spacer(minLength: 4)
                if needsRewriter {
                    Button("Download Model…", action: showDetails).controlSize(.small).buttonStyle(.cloakProminent)
                } else {
                    switch phase {
                    case .needsAttention:
                        switch fix {
                        case .start?: Button { supervisor.send(.start) } label: { Label(Fix.start.title, systemImage: "play.fill") }.controlSize(.small)
                        case .download(let u)?: Button(Fix.download(underWay: u).title, action: showDetails).controlSize(.small).buttonStyle(.cloakProminent)
                        case .repair?: Button(Fix.repair.title) { download.repair() }.controlSize(.small).buttonStyle(.cloakProminent)
                        case .showModel?: Button(Fix.showModel.title, action: Fix.showModel).controlSize(.small)
                        case nil: EmptyView()
                        }
                    case .paused, .ready: Button { supervisor.send(.start) } label: { Label("Start", systemImage: "play.fill") }.controlSize(.small)
                    case .preparing:
                        Text("Step \((supervisor.startStep?.rawValue ?? 0) + 1) of \(Supervisor.StartStep.allCases.count)").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        ProgressView().controlSize(.small).tip(words)
                    case .stopping, .running: ProgressView().controlSize(.small).tip(words)
                    }
                }
            }
            if phase.state == .preparing { StartupProgressView(supervisor: supervisor) }
        }
        .padding(.horizontal, 12).padding(.vertical, phase.state == .preparing ? 10 : 8)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        .accessibilityElement(children: .contain).accessibilityLabel(words)
    }

    private func state(_ phase: Phase) -> (text: String, tone: Tone) {
        switch phase {
        case .paused, .ready: ("Paused", .off); case .preparing: ("Starting", .working)
        case .stopping(.restart): ("Restarting", .working); case .stopping: ("Stopping", .working)
        case .running: ("Running", .ready); case .needsAttention: ("Needs attention", .attention)
        }
    }

    private func text(_ phase: Phase, fix: Fix?) -> String {
        switch phase {
        case .paused: autoStarts ? "Cloak is paused. Send to auto-start, or press Start." : "Cloak is paused. Start it to \(to)."
        case .ready: autoStarts ? "Cloak isn't running. Send to auto-start, or press Start." : "Cloak isn't running. Start it to \(to)."
        case .preparing: "Cloak is starting."; case .stopping(.restart): "Cloak is restarting."; case .stopping: "Cloak is stopping."; case .running: "Cloak is running."
        case .needsAttention(let reason):
            switch fix {
            case .start?: (reason == .torUnavailable || reason == .torStopped) ? "\(reason.title(with: fix)) \(reason.remedy)" : "\(reason.title(with: fix)) Start Cloak again to \(to)."
            case .download?: "Local rewriter missing."
            case .repair?: "Check the local rewriter."
            case .showModel?, nil: "\(reason.title) \(reason.remedy)"
            }
        }
    }
}

struct Notice: View {
    let symbol: String; let tint: Color; let title, detail: String; let dismiss: () -> Void
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).foregroundStyle(tint).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) { Text(title).fontWeight(.medium); Text(detail).foregroundStyle(.secondary) }
            Spacer()
            Button("Dismiss", systemImage: "xmark", action: dismiss).labelStyle(.iconOnly).buttonStyle(.borderless).hover(Circle(), outset: 4).tip("Dismiss")
        }.padding(12).background(tint.opacity(0.1), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(tint.opacity(0.3)))
    }
}
