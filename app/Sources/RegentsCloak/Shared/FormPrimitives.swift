import AppKit
import SwiftUI
import UniformTypeIdentifiers

enum AdaptiveWrapStyle {
    case leading
    case trailing
    case flow
}

/// Horizontal split row that gracefully stacks when the proposed width is tight.
struct AdaptiveSplitRow<Leading: View, Trailing: View>: View {
    var alignment: VerticalAlignment = .center
    var spacing: CGFloat = 8
    var verticalSpacing: CGFloat = 6
    var minSpacer: CGFloat? = 8
    var leadingMinWidth: CGFloat? = nil
    var trailingWrap: AdaptiveWrapStyle = .leading
    var stackedAlignment: HorizontalAlignment = .leading
    var stackedTrailingPad: CGFloat = 0
    @ViewBuilder var leading: () -> Leading
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: alignment, spacing: spacing) {
                if let leadingMinWidth {
                    leading().frame(minWidth: leadingMinWidth, alignment: .leading)
                } else {
                    leading()
                }
                if let minSpacer {
                    Spacer(minLength: minSpacer)
                }
                trailing()
            }
            VStack(alignment: stackedAlignment, spacing: verticalSpacing) {
                leading()
                switch trailingWrap {
                case .leading:
                    trailing().padding(.leading, stackedTrailingPad)
                case .trailing:
                    if stackedAlignment == .trailing {
                        trailing()
                    } else {
                        HStack(spacing: spacing) {
                            Spacer(minLength: 0)
                            trailing()
                        }
                    }
                case .flow:
                    TMFlowLayout(spacing: spacing) {
                        trailing()
                    }
                }
            }
            .frame(
                maxWidth: stackedAlignment == .trailing ? nil : .infinity,
                alignment: stackedAlignment == .trailing ? .trailing : .leading
            )
        }
    }
}

/// Segmented picker that automatically falls back to a menu picker on narrow widths.
struct AdaptiveSegmentedPicker<SelectionValue: Hashable, Content: View>: View {
    let title: String
    @Binding var selection: SelectionValue
    var labelsHidden = true
    var fixedSegmented = true
    @ViewBuilder var content: () -> Content

    @ViewBuilder private var picker: some View {
        if labelsHidden {
            Picker(title, selection: $selection, content: content).labelsHidden()
        } else {
            Picker(title, selection: $selection, content: content)
        }
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            picker.pickerStyle(.segmented).fixedSize(horizontal: fixedSegmented, vertical: fixedSegmented)
            picker.pickerStyle(.menu)
        }
    }
}

/// Grouped-form switch row with a title, optional inline accessory (e.g. `InfoButton`), and caption subtitle.
struct SubtitledLabeledToggle<TitleAccessory: View>: View {
    let title: String
    var toggleLabel: String? = nil
    let subtitle: String
    @Binding var isOn: Bool
    var disabled = false
    @ViewBuilder var titleAccessory: () -> TitleAccessory

    init(_ title: String, toggleLabel: String? = nil, subtitle: String, isOn: Binding<Bool>, disabled: Bool = false, @ViewBuilder titleAccessory: @escaping () -> TitleAccessory) {
        self.title = title
        self.toggleLabel = toggleLabel
        self.subtitle = subtitle
        self._isOn = isOn
        self.disabled = disabled
        self.titleAccessory = titleAccessory
    }

    var body: some View {
        LabeledContent {
            Toggle(toggleLabel ?? title, isOn: $isOn)
                .toggleStyle(.switch)
                .labelsHidden()
                .disabled(disabled)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 2) {
                    Text(title)
                    titleAccessory()
                }
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

extension SubtitledLabeledToggle where TitleAccessory == EmptyView {
    init(_ title: String, toggleLabel: String? = nil, subtitle: String, isOn: Binding<Bool>, disabled: Bool = false) {
        self.init(title, toggleLabel: toggleLabel, subtitle: subtitle, isOn: isOn, disabled: disabled) { EmptyView() }
    }
}

/// Multi-line wrapping caption note for grouped forms and detail sections.
struct CaptionNote: View {
    let text: String
    var font: Font = .caption
    var color: Color = .secondary

    init(_ text: String, font: Font = .caption, color: Color = .secondary) {
        self.text = text
        self.font = font
        self.color = color
    }

    var body: some View {
        Text(verbatim: text)
            .font(font)
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// Full-width clickable label for `DisclosureGroup` rows in grouped forms.
struct DisclosureLabel: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(verbatim: title)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
    }
}

extension View {
    func cloakSurfaceCard(cornerRadius: CGFloat = 10) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        return background(Color(nsColor: .controlBackgroundColor), in: shape)
            .overlay(shape.strokeBorder(.separator))
    }

    func cloakTextWell(cornerRadius: CGFloat = 8) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        return background(Color(nsColor: .textBackgroundColor), in: shape)
            .overlay(shape.strokeBorder(.separator))
    }

    func cloakDropZone(
        isTargeted: Bool,
        cornerRadius: CGFloat = 12,
        dashWhenIdle: Bool = true
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        let dash: [CGFloat] = (dashWhenIdle || isTargeted) ? [6, 4] : []
        return background(
            isTargeted ? Color.accentColor.opacity(0.08) : Color(nsColor: .controlBackgroundColor),
            in: shape
        )
        .overlay(
            shape.strokeBorder(
                isTargeted ? Color.accentColor : Color.secondary.opacity(0.25),
                style: StrokeStyle(lineWidth: isTargeted ? 2 : 1, dash: dash)
            )
        )
    }
    func cloakExternalBrowserSheet(
        _ url: Binding<URL?>,
        onConfirm: ((URL) -> Void)? = nil
    ) -> some View {
        sheet(item: Binding<ExternalBrowserSheetItem?>(
            get: {
                guard let candidate = url.wrappedValue, isSafeExternalWebURL(candidate) else { return nil }
                return ExternalBrowserSheetItem(url: candidate)
            },
            set: { url.wrappedValue = $0?.url }
        )) { item in
            ExternalBrowserConfirmSheet(
                url: item.url,
                onConfirm: {
                    guard !AppSettings.standard.offlineSessionEnforced,
                          isSafeExternalWebURL(item.url) else { return }
                    if let onConfirm { onConfirm(item.url) } else { NSWorkspace.shared.open(item.url) }
                },
                onClose: { url.wrappedValue = nil }
            )
        }
    }
}

/// Reusable external link button that always enforces Cloak's confirmation & Offline Session sheet.
struct CloakExternalLink<Label: View>: View {
    let url: URL
    @ViewBuilder let label: () -> Label
    @State private var pendingURL: URL?

    var body: some View {
        Button { pendingURL = url } label: { label() }
            .cloakExternalBrowserSheet($pendingURL)
    }
}

extension CloakExternalLink where Label == Text {
    init(_ title: String, url: URL) {
        self.url = url
        self.label = { Text(title) }
    }
}

/// Compact, narrow-window-safe desktop workflow strip connecting an integration to
/// Cloak's local Chat, Connected Apps, MCP agents, and desktop wallets.
struct DesktopWorkflowStrip<Actions: View>: View {
    let title: String
    var summary: String? = nil
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            AdaptiveSplitRow(spacing: 8, verticalSpacing: 4) {
                Text(title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            } trailing: {
                if let summary, !summary.isEmpty {
                    Text(verbatim: summary)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            TMFlowLayout(spacing: 6) {
                actions()
            }
            .controlSize(.small)
        }
        .padding(.vertical, 2)
    }
}

/// Reusable 1-click prompt copy button with transient feedback and safe task cancellation.
struct CopyPromptButton: View {
    let title: String
    var copiedTitle = "Copied"
    var symbol = "doc.on.doc"
    let text: () -> String
    @State private var copied = false
    @State private var resetTask: Task<Void, Never>?

    var body: some View {
        Button {
            Clipboard.copy(text())
            copied = true
            resetTask?.cancel()
            resetTask = Task {
                try? await Task.sleep(for: .seconds(1.8))
                guard !Task.isCancelled else { return }
                copied = false
            }
        } label: {
            Label(copied ? copiedTitle : title, systemImage: copied ? "checkmark" : symbol)
        }
        .fixedSize()
        .onDisappear { resetTask?.cancel() }
    }
}

private func isSafeExternalWebURL(_ url: URL) -> Bool {
    guard let scheme = url.scheme?.lowercased() else { return false }
    return scheme == "https" || scheme == "http"
}

private struct ExternalBrowserSheetItem: Identifiable {
    let url: URL
    var id: String { url.absoluteString }
}
@MainActor
enum FileDropHelper {
    static func handleFileURLs(
        _ providers: [NSItemProvider],
        firstOnly: Bool = false,
        onURLs: @escaping @MainActor ([URL]) -> Void
    ) -> Bool {
        let matching = providers.filter {
            $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
        }
        guard !matching.isEmpty else { return false }
        let targets = firstOnly ? [matching[0]] : matching
        Task { @MainActor in
            var urls: [URL] = []
            for provider in targets {
                if let url = await loadFileURL(from: provider) {
                    urls.append(url)
                }
            }
            if !urls.isEmpty {
                onURLs(urls)
            }
        }
        return true
    }

    private static func loadFileURL(from provider: NSItemProvider) async -> URL? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                if let data = item as? Data, let url = URL(dataRepresentation: data, relativeTo: nil) {
                    continuation.resume(returning: url)
                } else if let url = item as? URL {
                    continuation.resume(returning: url)
                } else if let nsURL = item as? NSURL, let url = nsURL as URL? {
                    continuation.resume(returning: url)
                } else {
                    continuation.resume(returning: nil)
                }
            }
        }
    }
}
