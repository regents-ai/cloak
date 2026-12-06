import AppKit
import CloakChat
import CloakControl
import SwiftUI

/// One task: as written and, once the door has reworded it, as reworded,
/// side by side, the words marked as in a message; the steps the agent took;
/// its answer. While it runs, its newest steps, how long it has run, and
/// Stop. One that ended without an answer says why and, as the newest, can
/// run again; in V, one stopped for want of a deposit says so, with
/// Wallet; one that couldn't reach Cloak has the way to Agents, which says
/// why and carries the fix. The newest without an answer has the lights.
struct TaskCard: View {
    let chat: Chat
    let conversation: UUID
    let mode: Chat.Kind
    let turn: Turn
    let run: Agent.Run?
    let newest: Bool
    let showAgents: () -> Void
    @State private var showingSteps = false
    /// The steps chevron's column, which grows with the count beside it.
    @ScaledMetric(relativeTo: .caption) private var chevronWidth: CGFloat = 12
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let steps = turn.steps ?? []
        Card {
            HStack(alignment: .top, spacing: 12) {
                if let reworded = turn.reworded {
                    let diff = WordDiffCache.diff(original: turn.original, reworded: reworded)
                    Pane(title: "Original", count: diff.removed.count, mark: .removed) {
                        TextBox(text: .constant(turn.original), label: "Original", editable: false, marks: diff.removed, mark: .removed)
                    }
                    Pane(title: "Rewritten", count: diff.added.count, mark: .added) {
                        TextBox(text: .constant(reworded), label: "Rewritten", editable: false, marks: diff.added, mark: .added)
                    }
                } else {
                    Pane(title: "Original", count: nil, mark: .removed) {
                        TextBox(text: .constant(turn.original), label: "Original", editable: false)
                    }
                    if run != nil {
                        Pane(title: "Rewritten", count: nil, mark: .added) {
                            HStack(spacing: 8) {
                                ProgressView()
                                    .controlSize(.small)
                                StatusPill("Rewriting", .working)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 4)
                            .accessibilityElement(children: .combine)
                        }
                    }
                }
            }
            if !steps.isEmpty {
                if run != nil {
                    // The newest few, the newest last.
                    Pane(title: "Steps", count: nil, mark: .added) {
                        StepList(steps: steps.suffix(5))
                    }
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        Button {
                            withAnimation(reduceMotion ? nil : Motion.settle) { showingSteps.toggle() }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "chevron.right")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .rotationEffect(.degrees(showingSteps ? 90 : 0))
                                    .frame(width: chevronWidth)
                                    .accessibilityHidden(true)
                                Text("^[\(steps.count) step](inflect: true)")
                                    .font(.subheadline.weight(.semibold))
                                Spacer(minLength: 0)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                        .accessibilityValue(showingSteps ? "Expanded" : "Collapsed")
                        if showingSteps {
                            StepList(steps: steps[...])
                                .paneBox()
                        }
                    }
                }
            }
            if let answer = turn.answer, !Chat.isBlank(answer) {
                Pane(title: "Answer", count: nil, mark: .added) {
                    AnswerText(text: answer)
                } accessory: {
                    VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer)
                }
            }
            if run == nil, turn.answer == nil {
                if let end = chat.agent.ends[turn.id] {
                    EndRow(title: end.title, words: end.words)
                    if end == .unreachable {
                        HStack(spacing: 12) {
                            Text("Connected Apps says why.")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                            Button("Connected Apps…", action: showAgents)
                        }
                    }
                    if mode == .v, case .failed = end, chat.payer.state == .none {
                        HStack(spacing: 12) {
                            Text("Deposit to run.")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                            Button("Funds…") { chat.showingWallet = true }
                        }
                    }
                } else {
                    StatusPill("Not finished", .off)
                }
            }
            if newest, turn.answer == nil {
                // The door sends nothing of a task that it has not reworded.
                Lights(reworded: true, routed: chat.supervisor.phase == .running, linkable: mode == .token)
            }
            if let run {
                HStack(spacing: 8) {
                    Busy(title: "Working", started: run.started)
                    Spacer()
                    Button("Stop") { chat.agent.stop(conversation) }
                }
                .accessibilityElement(children: .contain)
            } else if newest, turn.answer == nil {
                HStack(spacing: 12) {
                    Spacer()
                    let block = chat.runBlock(in: mode)
                    if let block {
                        Text(block)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    if chat.walletBlocks(in: mode) {
                        Button("Funds…") { chat.showingWallet = true }
                    }
                    SymbolButton("Run Again", symbol: "arrow.clockwise") { chat.runAgain(turn, in: conversation) }
                        .disabled(block != nil)
                }
            }
        }
    }
}

/// One Local message: as written, then the answer of the model on
/// this Mac. While the model answers, how long it has worked, and Stop. One
/// without an answer says why and, as the newest, can be asked again,
/// unless the chat has grown too long for the model.
struct LlamaCard: View {
    let chat: Chat
    let conversation: UUID
    let turn: Turn
    let answering: Chat.Answering?
    let newest: Bool

    var body: some View {
        Card {
            if turn.handoffAssistantOnly != true {
                Pane(title: "Message", count: nil, mark: .removed) {
                    VStack(alignment: .leading, spacing: 8) {
                        if let attachments = turn.attachments, !attachments.isEmpty {
                            let hasText = chat.hasLocalAttachments(for: turn.id)
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(attachments) { item in
                                        SentAttachmentChip(
                                            file: item,
                                            loaded: chat.localAttachment(id: item.id, in: turn.id),
                                            hasText: hasText,
                                            modelSupportsImages: chat.localModelSupportsImages)
                                    }
                                }
                            }
                        }
                        TextBox(text: .constant(turn.original), label: "Message", editable: false)
                    }
                }
            }
            if let answer = turn.answer {
                Pane(title: "Answer", count: nil, mark: .added) {
                    AnswerText(text: answer)
                } accessory: {
                    HStack(spacing: 6) {
                        if chat.settings.securityProfile.allowsAnyCloud {
                            Button {
                                chat.beginCloudContinuation(from: conversation, turn: turn)
                            } label: {
                                Label("Try a cloud model…", systemImage: "cloud")
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(Color.primary.opacity(0.06), in: Capsule())
                            }
                            .buttonStyle(.plain)
                            .tip("Open a linked cloud chat (NEAR \(Near.encryptionLabel) or another allowed provider) and review the exact outgoing request before sending. Local files and memory stay on this Mac.")
                        }
                        VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer)
                    }
                }
            } else if let answering {
                if !answering.partial.isEmpty {
                    Pane(title: "Answer", count: nil, mark: .added) {
                        AnswerText(text: answering.partial)
                    }
                }
                HStack(spacing: 8) {
                    LocalBusy(answering: answering, runtimePacks: chat.supervisor.runtimePacks)
                    Spacer()
                    Button("Stop") { chat.stopAnswer(in: conversation) }
                }
                .accessibilityElement(children: .contain)
            } else {
                let stop = chat.answerStops[turn.id]
                EndRow(title: stop?.title ?? "Not answered", words: stop?.words)
                if newest, stop != .tooLong {
                    HStack(spacing: 12) {
                        Spacer()
                        if let block = chat.llamaBlock {
                            Text(block.words)
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        SymbolButton("Ask Again", symbol: "arrow.clockwise") { chat.ask(turn.id, in: conversation) }
                            .disabled(chat.llamaBlock != nil)
                    }
                }
            }
        }
    }

    static func attachmentSymbol(for kind: String) -> String {
        switch kind {
        case LocalAttachment.Kind.image.rawValue: "photo"
        case LocalAttachment.Kind.audio.rawValue: "waveform"
        case LocalAttachment.Kind.video.rawValue: "film"
        case LocalAttachment.Kind.pdf.rawValue, LocalAttachment.Kind.document.rawValue: "doc.richtext"
        default: "doc.text"
        }
    }
}

/// Interactive attachment chip on a sent Local turn; clicking opens the extracted text/tables/transcript
/// or photo preview while still in memory.
private struct SentAttachmentChip: View {
    let file: AttachedFile
    let loaded: LocalAttachment?
    let hasText: Bool
    let modelSupportsImages: Bool
    @State private var inspecting = false

    var body: some View {
        Button {
            if loaded != nil { inspecting = true }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: LlamaCard.attachmentSymbol(for: file.kind))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(file.name)
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let detail = file.detail ?? loaded?.detailBadge {
                    Text("· \(detail)")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                if file.truncated {
                    Text("· excerpt")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                if !hasText {
                    Text("· Reattach to use")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.orange)
                }
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 4)
            .background(.quaternary.opacity(0.65), in: Capsule())
        }
        .buttonStyle(.plain)
        .popover(isPresented: $inspecting, arrowEdge: .bottom) {
            if let loaded {
                LocalAttachmentPreviewPopover(attachment: loaded, modelSupportsImages: modelSupportsImages)
            }
        }
        .help(
            loaded != nil
                ? "Click to inspect extracted text, tables, transcript, or photo for \(file.name)."
                : "Extracted file text is cleared when Cloak quits for privacy. Reattach this file if you want follow-up turns to reference it.")
    }
}

/// Inspectable popover for a local attachment (transcript, PDF pages/tables, OCR, or photo)
/// so users can verify extracted numbers, tables, or timestamps before or after sending.
struct LocalAttachmentPreviewPopover: View {
    let attachment: LocalAttachment
    let modelSupportsImages: Bool
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: LlamaCard.attachmentSymbol(for: attachment.kind.rawValue))
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(attachment.name)
                        .font(.subheadline.weight(.semibold))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let badge = attachment.detailBadge {
                        Text(badge + (attachment.truncated ? " · truncated" : ""))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 8)
                if attachment.hasExtractedText {
                    Button {
                        Clipboard.copy(attachment.text)
                        copied = true
                    } label: {
                        Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
                            .font(.caption)
                    }
                    .controlSize(.small)
                }
            }

            if let data = attachment.imageData, let nsImage = NSImage(data: data) {
                Image(nsImage: nsImage)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: 420, maxHeight: 180)
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .accessibilityLabel("Photo")
            }

            if attachment.hasImagePayload && !modelSupportsImages {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "eye.slash")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text(
                        attachment.hasExtractedText
                            ? "This model reads text only, so Cloak sends the text below, not the picture. Choose a photo model in Local Models."
                            : "No text found, and this model reads text only. Choose a photo model in Local Models to ask about photos."
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                .padding(8)
                .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
            }

            if attachment.hasExtractedText {
                ScrollView {
                    Text(attachment.text)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 260)
                .padding(8)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color(nsColor: .separatorColor), lineWidth: 0.75))
            }
        }
        .padding(14)
        .frame(width: 460)
    }
}

/// A task's steps, one a line: the tool, then the command or the file.
private struct StepList: View {
    let steps: ArraySlice<Step>

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(steps.indices, id: \.self) { index in
                let step = steps[index]
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(step.label)
                        .fontWeight(.medium)
                    if let detail = step.detail {
                        Text(detail)
                            .font(.callout.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .accessibilityElement(children: .combine)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 2)
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Steps")
    }
}

/// Why a task, or a Local message, ended without an answer.
private struct EndRow: View {
    let title: String
    let words: String?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .fontWeight(.medium)
                if let words {
                    Text(words)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
        .padding(12)
        .background(.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
    }
}

struct Card<Content: View>: View {
    /// An accent edge over the separator's, fading in and out as a hover
    /// does (`Hover.swift`).
    var highlighted = false
    @ViewBuilder let content: Content
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            content
        }
        .padding(16)
        .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay {
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(.separator)
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Color.accentColor)
                .opacity(highlighted ? 1 : 0)
                .animation(reduceMotion ? nil : .hover, value: highlighted)
        }
    }
}

/// A titled text, with how many words are marked and how they look, and
/// at the end of its title's line any mark of its own.
struct Pane<Content: View, Accessory: View>: View {
    let title: String
    let count: Int?
    let mark: TextBox.Mark
    @ViewBuilder let content: Content
    @ViewBuilder let accessory: Accessory

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                Spacer()
                if let count {
                    Text(mark == .removed ? "\(count) removed" : "\(count) added")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(Color(nsColor: mark.tint).opacity(0.15), in: Capsule())
                }
                accessory
            }
            content
                .paneBox()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension Pane where Accessory == EmptyView {
    init(title: String, count: Int?, mark: TextBox.Mark, @ViewBuilder content: () -> Content) {
        self.init(title: title, count: count, mark: mark, content: content, accessory: { EmptyView() })
    }
}

extension View {
    /// The box a pane's text sits in.
    fileprivate func paneBox() -> some View {
        padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator.opacity(0.6)))
    }
}
