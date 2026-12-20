import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct TaskCard: View {
    let chat: Chat; let conversation: UUID; let mode: Chat.Kind; let turn: Turn; let run: Agent.Run?; let newest: Bool; let showAgents: () -> Void
    @State private var showingSteps = false

    var body: some View {
        let steps = turn.steps ?? []
        Card {
            HStack(alignment: .top, spacing: 12) {
                if let reworded = turn.reworded {
                    let diff = WordDiffCache.diff(original: turn.original, reworded: reworded)
                    Pane(title: "Original", count: diff.tooLargeForDiff ? nil : diff.removed.count, mark: .removed) { TextBox(text: .constant(turn.original), label: "Original", editable: false, marks: diff.removed, mark: .removed) }
                    Pane(title: "Rewritten", count: diff.tooLargeForDiff ? nil : diff.added.count, mark: .added) { TextBox(text: .constant(reworded), label: "Rewritten", editable: false, marks: diff.added, mark: .added) }
                } else {
                    Pane(title: "Original", count: nil, mark: .removed) { TextBox(text: .constant(turn.original), label: "Original", editable: false) }
                    if run != nil {
                        Pane(title: "Rewritten", count: nil, mark: .added) {
                            HStack(spacing: 8) { ProgressView().controlSize(.small); StatusPill("Rewriting", .working) }
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 4).accessibilityElement(children: .combine)
                        }
                    }
                }
            }
            if !steps.isEmpty {
                if run != nil {
                    Pane(title: "Steps", count: nil, mark: .added) { StepList(steps: steps.suffix(5)) }
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        DisclosureHeader(String(localized: "^[\(steps.count) step](inflect: true)"), isExpanded: $showingSteps)
                        if showingSteps { StepList(steps: steps[...]).paneBox() }
                    }
                }
            }
            if let answer = turn.answer, !Chat.isBlank(answer) {
                Pane(title: "Answer", count: nil, mark: .added) { AnswerText(text: answer) } accessory: { VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer) }
            }
            if run == nil, turn.answer == nil {
                if let end = chat.agent.ends[turn.id] {
                    EndRow(title: end.title, words: end.words)
                    if end == .unreachable { HStack(spacing: 12) { Text("Connected Apps says why.").font(.callout).foregroundStyle(.secondary); Button("Connected Apps…", action: showAgents) } }
                    if mode == .v, case .failed = end, chat.payer.state == .none {
                        HStack(spacing: 12) { Text("Deposit to run.").font(.callout).foregroundStyle(.secondary); Button("Funds…") { chat.showingWallet = true } }
                    }
                } else { StatusPill("Not finished", .off) }
            }
            if newest, turn.answer == nil {
                Lights(reworded: turn.reworded.map { !Chat.isBlank($0) } ?? false, routed: chat.supervisor.phase == .running,
                       linkable: mode == .token, direct: mode == .token && !chat.settings.tokenTor)
            }
            if let run {
                HStack(spacing: 8) { Busy(title: "Working", started: run.started); Spacer(); Button("Stop") { chat.agent.stop(conversation) } }.accessibilityElement(children: .contain)
            } else if newest, turn.answer == nil {
                HStack(spacing: 12) {
                    Spacer()
                    let source = chat.conversations.first { $0.id == conversation }
                    let block = chat.runBlock(in: mode, for: source)
                    if let block { Text(block).font(.callout).foregroundStyle(.secondary) }
                    ChatPaymentAction(chat: chat, mode: mode, source: source)
                    SymbolButton("Run Again", symbol: "arrow.clockwise") { chat.runAgain(turn, in: conversation) }.disabled(block != nil)
                }
            }
        }
    }
}

struct ChatPaymentAction: View {
    let chat: Chat
    let mode: Chat.Kind
    let source: Conversation?

    var body: some View {
        let provider = chat.activePayProvider(for: source)
        if mode == .token, provider == .boundless || provider == .boundlessKey,
           chat.boundlessRail(for: source) != chat.settings.boundlessRail {
            Button("Boundless…") {
                AppDelegate.current?.showPrivateCloudSettings(
                    .boundless,
                    returnTo: .init(sphere: .chat, label: "Chat")
                )
            }
        } else if chat.walletBlocks(in: mode, for: source) {
            if mode == .token, provider.isCompat || provider == .phala {
                Button("Configure…") { AppDelegate.current?.showPrivateCloudSettings(provider.cloudTab) }
            } else { Button("Funds…") { chat.showingWallet = true } }
        }
    }
}

struct LlamaCard: View {
    let chat: Chat; let conversation: UUID; let turn: Turn; let answering: Chat.Answering?; let newest: Bool

    var body: some View {
        Card {
            if turn.handoffAssistantOnly != true {
                Pane(title: "Message", count: nil, mark: .removed) {
                    VStack(alignment: .leading, spacing: 8) {
                        if let attachments = turn.attachments, !attachments.isEmpty {
                            let hasText = chat.hasLocalAttachments(for: turn.id)
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(attachments) { SentAttachmentChip(file: $0, loaded: chat.localAttachment(id: $0.id, in: turn.id), hasText: hasText, modelSupportsImages: chat.localModelSupportsImages) }
                                }
                            }
                        }
                        TextBox(text: .constant(turn.original), label: "Message", editable: false)
                    }
                }
            }
            let effectiveAnswering: Chat.Answering? = {
                #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
                if newest, BreakUIStore.shared.isActive, let p = BreakUIStore.shared.streamingThinkPartial {
                    return Chat.Answering(turn: turn.id, started: .now, stage: .answering, didColdStart: false, partial: p, task: Task {})
                }
                #endif
                return answering
            }()
            if effectiveAnswering == nil, let answer = turn.answer {
                Pane(title: "Answer", count: nil, mark: .added) { AnswerText(text: answer) } accessory: {
                    HStack(spacing: 6) {
                        Button { chat.branchLocalConversation(from: conversation, through: turn.id) } label: {
                            ViewThatFits(in: .horizontal) {
                                Label("Branch", systemImage: "arrow.triangle.branch").fixedSize()
                                Image(systemName: "arrow.triangle.branch")
                            }
                            .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                            .padding(.horizontal, 7).padding(.vertical, 2).background(Color.primary.opacity(0.06), in: Capsule())
                        }.buttonStyle(.plain)
                            .accessibilityLabel("Branch local chat")
                            .tip("Start a local chat with the conversation up to this answer.")
                        if chat.settings.effectiveSecurityProfile.allowsAnyCloud {
                            Button { chat.beginCloudContinuation(from: conversation, turn: turn) } label: {
                                ViewThatFits(in: .horizontal) {
                                    Label("Ask a stronger model…", systemImage: "cloud").fixedSize()
                                    Label("Ask in Cloud…", systemImage: "cloud").fixedSize()
                                    Image(systemName: "cloud")
                                }
                                .font(.caption2.weight(.medium)).foregroundStyle(.tint)
                                .padding(.horizontal, 7).padding(.vertical, 2).background(Color.accentColor.opacity(0.08), in: Capsule())
                            }.buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08))
                                .accessibilityLabel("Ask a stronger model")
                                .tip("Review what goes to the cloud, then compare both answers. Local files and memory stay on this Mac.")
                        }
                        VoiceSpeakButton(voice: chat.voice, turnID: turn.id, text: answer)
                    }
                }
            } else if let answering = effectiveAnswering {
                if !answering.partial.isEmpty { Pane(title: "Answer", count: nil, mark: .added) { AnswerText(text: answering.partial) } }
                let inThink = (answering.partial.contains("<think>") && !answering.partial.contains("</think>"))
                    || (answering.partial.contains("<|thought|>") && !answering.partial.contains("<|/thought|>"))
                HStack(spacing: 8) {
                    LocalBusy(answering: answering, runtimePacks: chat.supervisor.runtimePacks)
                    Spacer(minLength: 4)
                    if inThink {
                        ViewThatFits(in: .horizontal) {
                            Button { chat.cutThinkingInLocalAnswer(in: conversation) } label: { Label("Skip Thinking", systemImage: "forward.end.fill").font(.caption.weight(.medium)).lineLimit(1) }.controlSize(.small).fixedSize()
                            Button { chat.cutThinkingInLocalAnswer(in: conversation) } label: { Label("Skip", systemImage: "forward.end.fill").font(.caption.weight(.medium)).lineLimit(1) }.controlSize(.small).fixedSize()
                        }.tip("Close the active thinking block and generate the final answer immediately.")
                    }
                    Button("Stop") { chat.stopAnswer(in: conversation) }.fixedSize()
                }.accessibilityElement(children: .contain)
            } else {
                let stop = chat.answerStops[turn.id]
                EndRow(title: stop?.title ?? "Not answered", words: stop?.words)
                if newest, stop != .tooLong {
                    HStack(spacing: 12) {
                        Spacer()
                        if let block = chat.llamaBlock { Text(block.words).font(.callout).foregroundStyle(.secondary) }
                        SymbolButton("Ask Again", symbol: "arrow.clockwise") { chat.ask(turn.id, in: conversation) }.disabled(chat.llamaBlock != nil)
                    }
                }
            }
        }
    }

    static func attachmentSymbol(for kind: String) -> String {
        switch kind {
        case LocalAttachment.Kind.image.rawValue: "photo"; case LocalAttachment.Kind.audio.rawValue: "waveform"
        case LocalAttachment.Kind.video.rawValue: "film"; case LocalAttachment.Kind.pdf.rawValue, LocalAttachment.Kind.document.rawValue: "doc.richtext"
        default: "doc.text"
        }
    }
}

private struct SentAttachmentChip: View {
    let file: AttachedFile; let loaded: LocalAttachment?; let hasText, modelSupportsImages: Bool
    @State private var inspecting = false

    var body: some View {
        Button { if loaded != nil { inspecting = true } } label: {
            HStack(spacing: 5) {
                Image(systemName: LlamaCard.attachmentSymbol(for: file.kind)).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                Text(file.name).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle)
                if let detail = file.detail ?? loaded?.detailBadge { Text("· \(detail)").font(.caption2).foregroundStyle(.secondary) }
                if file.truncated { Text("· excerpt").font(.caption2).foregroundStyle(.secondary) }
                if !hasText { Text("· Reattach to use").font(.caption2.weight(.medium)).foregroundStyle(.orange) }
            }.padding(.horizontal, 9).padding(.vertical, 4).background(.quaternary.opacity(0.65), in: Capsule())
        }
        .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08))
        .disabled(loaded == nil)
        .popover(isPresented: $inspecting, arrowEdge: .bottom) { if let loaded { LocalAttachmentPreviewPopover(attachment: loaded, modelSupportsImages: modelSupportsImages) } }
        .help(loaded != nil ? "Click to inspect extracted text, tables, transcript, or photo for \(file.name)." : "Extracted file text is cleared when Cloak quits for privacy. Reattach this file if you want follow-up turns to reference it.")
    }
}

struct LocalAttachmentPreviewPopover: View {
    let attachment: LocalAttachment; let modelSupportsImages: Bool
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: LlamaCard.attachmentSymbol(for: attachment.kind.rawValue)).foregroundStyle(.secondary).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(attachment.name).font(.subheadline.weight(.semibold)).lineLimit(1).truncationMode(.middle)
                    if let badge = attachment.detailBadge { Text(badge + (attachment.truncated ? " · truncated" : "")).font(.caption).foregroundStyle(.secondary) }
                }
                Spacer(minLength: 8)
                if attachment.hasExtractedText {
                    Button {
                        Clipboard.copy(attachment.text); copied = true
                        Task { try? await Task.sleep(for: .seconds(1.5)); copied = false }
                    } label: { Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc").font(.caption) }.controlSize(.small)
                }
            }
            if let data = attachment.imageData, let nsImage = NSImage(data: data) {
                Image(nsImage: nsImage).resizable().scaledToFit().frame(maxWidth: 420, maxHeight: 180).clipShape(RoundedRectangle(cornerRadius: 8)).accessibilityLabel("Photo")
            }
            if attachment.hasImagePayload && !modelSupportsImages {
                InlineNoticeBanner(attachment.hasExtractedText ? "This model reads text only, so Cloak sends the text below, not the picture. Choose a photo model in Local Models." : "No text found, and this model reads text only. Choose a photo model in Local Models to ask about photos.", tone: .attention, symbol: "eye.slash")
            }
            if attachment.hasExtractedText {
                ScrollView { Text(attachment.text).font(.caption.monospaced()).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: 260).padding(8).background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color(nsColor: .separatorColor), lineWidth: 0.75))
            }
        }.padding(14).frame(width: 460)
    }
}

private struct StepList: View {
    let steps: ArraySlice<Step>
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(steps.indices, id: \.self) { i in
                let step = steps[i]
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(step.label).fontWeight(.medium)
                    if let detail = step.detail { Text(detail).font(.callout.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }
                }.accessibilityElement(children: .combine)
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 2).padding(.vertical, 6).accessibilityElement(children: .contain).accessibilityLabel("Steps")
    }
}

private struct EndRow: View {
    let title: String; let words: String?
    var body: some View {
        InlineNoticeBanner(words ?? title, title: words != nil ? title : nil, tone: .attention, symbol: "exclamationmark.circle.fill")
            .accessibilityElement(children: .combine)
    }
}

struct Card<Content: View>: View {
    var highlighted = false; @ViewBuilder let content: Content
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        VStack(alignment: .leading, spacing: 12) { content }
            .padding(16).background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
            .overlay {
                RoundedRectangle(cornerRadius: 12).strokeBorder(.separator)
                RoundedRectangle(cornerRadius: 12).strokeBorder(Color.accentColor).opacity(highlighted ? 1 : 0).animation(reduceMotion ? nil : .hover, value: highlighted)
            }
    }
}

struct Pane<Content: View, Accessory: View>: View {
    let title: String; let count: Int?; let mark: TextBox.Mark
    @ViewBuilder let content: Content; @ViewBuilder let accessory: Accessory
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(title).font(.subheadline.weight(.semibold)); Spacer()
                if let count { MetricPill(mark == .removed ? "\(count.formatted()) removed" : "\(count.formatted()) added", tint: Color(nsColor: mark.tint), fillOpacity: 0.15) }
                accessory
            }
            content.paneBox()
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension Pane where Accessory == EmptyView {
    init(title: String, count: Int?, mark: TextBox.Mark, @ViewBuilder content: () -> Content) {
        self.init(title: title, count: count, mark: mark, content: content, accessory: { EmptyView() })
    }
}

extension View {
    fileprivate func paneBox() -> some View {
        padding(.horizontal, 6).padding(.vertical, 2)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator.opacity(0.6)))
    }
}
