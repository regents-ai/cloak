import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// Clickable draft attachment pill in the Local composer: click to inspect
/// extracted tables, pages, transcripts, or photo previews before sending.
struct DraftAttachmentChip: View {
    let item: LocalAttachment
    let modelSupportsImages: Bool
    let onRemove: () -> Void
    @State private var inspecting = false
    /// The remove mark, which grows with the file's name.
    @ScaledMetric(relativeTo: .caption) private var removeSize: CGFloat = 9

    var body: some View {
        HStack(spacing: 5) {
            Button {
                inspecting = true
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: LlamaCard.attachmentSymbol(for: item.kind.rawValue))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    Text(item.name)
                        .font(.caption.weight(.medium))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let badge = item.detailBadge {
                        Text("· \(badge)")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    if item.truncated {
                        Text("· excerpt")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .buttonStyle(.plain)
            .tip("Inspect extracted text, tables, transcript, or photo for \(item.name)")
            .popover(isPresented: $inspecting, arrowEdge: .top) {
                LocalAttachmentPreviewPopover(attachment: item, modelSupportsImages: modelSupportsImages)
            }
            Button(action: onRemove) {
                Label("Remove", systemImage: "xmark")
                    .labelStyle(.iconOnly)
                    .font(.system(size: removeSize, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .tip("Remove \(item.name)")
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(.quaternary.opacity(0.65), in: Capsule())
    }
}

/// Compact offline-only controls in the Local composer bar: attach local
/// files (PDFs/tables, photos, audio/video transcripts, Markdown, text, code),
/// choose thinking depth, or configure Local Access.
struct LocalComposeControls: View {
    let activeCount: Int
    let supportsReasoningEffort: Bool
    @Binding var effort: LocalReasoningEffort
    let onAttachFiles: () -> Void
    let onOpenLocalAccess: () -> Void
    /// The Local Access dot, which grows with its caption.
    @ScaledMetric(relativeTo: .caption) private var dotSize: CGFloat = 6

    private var effortSymbol: String {
        switch effort {
        case .fast: "bolt"
        case .balanced: "gauge.with.dots.needle.50percent"
        case .deep: "brain"
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            if supportsReasoningEffort {
                Menu {
                    Section("Response effort") {
                        ForEach(LocalReasoningEffort.allCases) { option in
                            Button {
                                effort = option
                            } label: {
                                HStack {
                                    Text(option.title)
                                    if option == effort {
                                        Image(systemName: "checkmark")
                                    }
                                }
                            }
                        }
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: effortSymbol)
                            .font(.caption.weight(.medium))
                            .accessibilityHidden(true)
                        Text(effort.title)
                            .font(.caption.weight(.medium))
                    }
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 9)
                    .frame(minHeight: 26)
                    .contentShape(.capsule)
                }
                .menuStyle(.button)
                .buttonStyle(.plain)
                .menuIndicator(.hidden)
                .hover(Capsule())
                .glassEffect(.regular.interactive(), in: .capsule)
                .tip("Response effort: \(effort.detail)")
            }

            Button(action: onAttachFiles) {
                HStack(spacing: 4) {
                    Image(systemName: "paperclip")
                        .font(.caption.weight(.medium))
                        .accessibilityHidden(true)
                    Text("Attach")
                        .font(.caption.weight(.medium))
                }
                .foregroundStyle(.secondary)
                .padding(.horizontal, 9)
                .frame(minHeight: 26)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .hover(Capsule())
            .glassEffect(.regular.interactive(), in: .capsule)
            .tip("Attach local PDFs, documents, photos, audio/video files, Markdown, text, or code — or drag & drop them into the message box.")

            Button(action: onOpenLocalAccess) {
                HStack(spacing: 5) {
                    if activeCount > 0 {
                        Image(systemName: "circle.fill")
                            .font(.system(size: dotSize, weight: .bold))
                            .foregroundStyle(.green)
                            .accessibilityHidden(true)
                    }
                    Image(systemName: "person.crop.rectangle.stack")
                        .font(.caption.weight(.medium))
                        .accessibilityHidden(true)
                    Text(activeCount > 0 ? "Local Access (\(activeCount))" : "Local Access")
                        .font(.caption.weight(.medium))
                }
                .foregroundStyle(activeCount > 0 ? .primary : .secondary)
                .padding(.horizontal, 9)
                .frame(minHeight: 26)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .hover(Capsule())
            .glassEffect(.regular.interactive(), in: .capsule)
            .tip("Configure offline-only Mac info, Hermes memory, approved folders, and macOS Calendar, Reminders & Contacts.")
        }
    }
}

/// Interactive Agent (hammer) toggle pill with a non-transient explanatory hover
/// popover (including a clickable learn-more link) so clicking anywhere on the
/// pill toggles Agent immediately even while the tooltip is open or opening.
struct AgentPill: View {
    @Binding var isOn: Bool
    @State private var showingInfo = false
    @State private var hoveringPill = false
    @State private var hoveringPopover = false
    @State private var hoverTask: Task<Void, Never>?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The on dot, which grows with the Agent name beside it.
    @ScaledMetric(relativeTo: .caption) private var dotSize: CGFloat = 7

    private static let docsURL = URL(string: "https://regents.sh/cloak#agent")!

    var body: some View {
        HStack(spacing: 2) {
            Button {
                isOn.toggle()
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: isOn ? "circle.fill" : "circle")
                        .font(.system(size: dotSize, weight: .bold))
                        .foregroundStyle(isOn ? Color.green : Color.secondary)
                        .contentTransition(.symbolEffect(.replace))
                    Image(systemName: Chat.Kind.agentSymbol)
                        .foregroundStyle(HierarchicalShapeStyle.primary)
                    Text(Chat.Kind.agentName)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(HierarchicalShapeStyle.primary)
                }
                .padding(.horizontal, 10)
                .frame(minHeight: 28)
                .hover(Capsule())
                .glassEffect(.regular.interactive(), in: .capsule)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .textSelection(.disabled)
            .contentShape(.capsule)
            .animation(reduceMotion ? nil : Motion.quick, value: isOn)
            .onHover { inside in
                hoveringPill = inside
                schedulePopover()
            }

            Button {
                hoverTask?.cancel()
                showingInfo.toggle()
            } label: {
                Image(systemName: "info.circle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(width: 24, height: 24)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("About Local Agent Box")
            .help("About Local Agent Box")
        }
        .hoverPopover(isPresented: $showingInfo, arrowEdge: .top) {
            VStack(alignment: .leading, spacing: 0) {
                BulletNote(
                    "Local Agent Box",
                    bullets: [
                        "Runs multi-step tasks inside an isolated Linux VM on this Mac.",
                        "Shell and coding tools never touch your macOS files directly.",
                        "Prompts are rewritten locally and routed over Tor.",
                        "Paid with Anon Inference, or Boundless/Tempo USDC.e in Private Cloud.",
                    ])
                Divider()
                HStack(spacing: 12) {
                    Link(destination: Self.docsURL) {
                        HStack(spacing: 3) {
                            Text("Learn more")
                            Image(systemName: "arrow.up.right")
                                .font(.caption2)
                        }
                    }
                    Spacer()
                }
                .font(.callout)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
            }
            .frame(width: 310)
            .onHover { inside in
                hoveringPopover = inside
                schedulePopover()
            }
        }
        .onDisappear { hoverTask?.cancel() }
        .accessibilityRepresentation {
            Toggle(Chat.Kind.agentName, isOn: $isOn)
                .toggleStyle(.switch)
                .accessibilityHint(Chat.Kind.agentAbout)
        }
    }

    private func schedulePopover() {
        hoverTask?.cancel()
        if hoveringPill || hoveringPopover {
            guard !showingInfo, NSApp.isActive else { return }
            hoverTask = Task {
                guard (try? await Task.sleep(for: .milliseconds(450))) != nil else { return }
                guard NSApp.isActive, hoveringPill || hoveringPopover else { return }
                showingInfo = true
            }
        } else if showingInfo {
            hoverTask = Task {
                guard (try? await Task.sleep(for: .milliseconds(250))) != nil else { return }
                if !hoveringPill, !hoveringPopover {
                    showingInfo = false
                }
            }
        }
    }
}

/// In a chat that would reword, while another chat's rewording runs: that,
/// and Cancel, which cancels it there. One model on this Mac rewords one
/// message at a time.
struct RewordingElsewhere: View {
    let cancel: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "pencil.line")
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text("Another chat is rewriting a prompt.")
            Spacer()
            Button("Cancel", action: cancel)
                .tip("Cancel the other chat's prompt rewrite")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
        .accessibilityElement(children: .contain)
    }
}

/// Why a Local chat can't ask (`Chat.LlamaBlock`), and the way on:
/// for the model that rewords, its download in Details; for any other, the
/// Local settings, to download it or choose another. A Mac that can't
/// run the model that rewords can run none, so that stop has no button.
struct LlamaStop: View {
    let block: Chat.LlamaBlock
    let showDetails: () -> Void
    let showLlamaSettings: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text(block.words)
            Spacer()
            switch block {
            case .missing(let download):
                Button(
                    download.isUnderWay ? "Downloading Model…" : "Download Model…",
                    action: download.rewords ? showDetails : showLlamaSettings)
            case .mac(let download) where download.rewords:
                EmptyView()
            case .unknown, .mac:
                Button("Choose Model…", action: showLlamaSettings)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
    }

    private var symbol: String {
        switch block {
        case .missing: "arrow.down.circle"
        case .unknown, .mac: "laptopcomputer"
        }
    }
}
