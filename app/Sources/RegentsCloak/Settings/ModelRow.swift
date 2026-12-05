import AppKit
import CloakChat
import CloakControl
import CloakSupervisor
import SwiftUI

/// One model in Local: its radio mark, which chooses it, its name,
/// "Best for this Mac" under the name of the last one that fits, why its
/// download stopped, its state word, its download size, and its download's
/// symbols: Download or Continue; while under way, what it waits for when it
/// isn't fetching (the network, or its next try), its progress and Pause;
/// and Remove.
struct ModelRow: View {
    let download: ModelDownload
    let chosen: Bool
    let best: Bool
    var selectable = true
    let choose: () -> Void
    @State private var removing = false

    var body: some View {
        let label = download.model.label
        let size = DownloadSection.text(download.total)
        let unfit = "Needs more memory than this Mac has."
        LabeledContent {
            HStack(spacing: 2) {
                if let state {
                    StatusPill(state.text, state.tone)
                        .padding(.trailing, 4)
                }
                Text(size)
                    .monospacedDigit()
                    .foregroundStyle(download.fits ? .secondary : .tertiary)
                    .padding(.trailing, 4)
                if let repoURL = download.model.repositoryURL {
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") {
                        NSWorkspace.shared.open(repoURL)
                    }
                    .overhanging()
                }
                if download.isUnderWay {
                    let status = DownloadSection.status(download.state)
                    let progress = "\(status), \(DownloadSection.text(download.done)) of \(size)"
                    if let waiting {
                        Image(systemName: waiting)
                            .foregroundStyle(.secondary)
                            .tip(status)
                            .accessibilityHidden(true)
                    }
                    ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                        .progressViewStyle(.circular)
                        .controlSize(.small)
                        .frame(width: 28, height: 28)
                        .overhanging()
                        .tip(progress)
                        .accessibilityLabel("Download")
                        .accessibilityValue(progress)
                    SymbolButton("Pause", symbol: "pause.circle") { download.pause() }
                        .overhanging()
                } else if download.state != .installed {
                    SymbolButton(download.done > 0 ? "Continue" : "Download", symbol: "arrow.down.circle") { download.start() }
                        .disabled(download.blocked != nil)
                        .overhanging()
                }
                if !download.rewords, download.isUnderWay || download.done > 0 {
                    SymbolButton("Remove", symbol: "trash") { removing = true }
                        .overhanging()
                }
            }
        } label: {
            if selectable {
                Button(action: choose) {
                    HStack(spacing: 8) {
                        Image(systemName: chosen ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(chosen ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                            .accessibilityHidden(true)
                        rowText(label)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .disabled(!download.fits)
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .accessibilityHint(download.fits ? "" : unfit)
            } else {
                rowText(label)
            }
        }
        .tip(download.fits ? "" : unfit)
        .alert("Remove \(label)", isPresented: $removing) {
            Button("Remove", role: .destructive) { download.remove() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Its files are deleted from this Mac. You can download it again.")
        }
    }

    private func rowText(_ label: String) -> some View {
        let record = LocalModelCatalog.builtInRecord(for: download.model.name)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(label)
                if let highlight = record?.highlightBadge {
                    Label(highlight, systemImage: "star.fill")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tint)
                        .lineLimit(1)
                        .fixedSize()
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1.5)
                        .background(.tint.opacity(0.14), in: Capsule())
                }
                if let record {
                    InfoButton(
                        record.name,
                        note: "\(record.engine) · \(record.license) · rev \(record.revision.prefix(8))\n\n\(record.evidence)"
                    )
                }
            }
            if let subtitle {
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
            if let record, !record.capabilities.badges.isEmpty || !download.fits {
                HStack(spacing: 4) {
                    if !download.fits {
                        StatusPill("Needs \(record.minMacRAMGiB) GB", .off)
                    }
                    ForEach(record.capabilities.badges, id: \.self) { pill in
                        Text(pill)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .fixedSize()
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1.5)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                    }
                }
                .padding(.top, 1)
            }
            if let problem {
                Text(problem)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var subtitle: String? {
        if !selectable && download.rewords {
            return "Prompt rewriter"
        }
        if let record = LocalModelCatalog.builtInRecord(for: download.model.name) {
            let prefix = best ? "Recommended for this Mac · " : "\(record.role.title) · "
            return prefix + record.resourceSummary
        }
        return best ? "Best for this Mac" : nil
    }

    /// Active or Ready once installed, the download's own word while under
    /// way or stopped, and Not downloaded before it starts. A model too big
    /// for this Mac shows only what it needs.
    private var state: (text: String, tone: Tone)? {
        if download.state == .installed { return (chosen ? "Active" : "Ready", .ready) }
        if download.isUnderWay || download.done > 0 || DownloadSection.tone(download.state) == .blocked {
            return (DownloadSection.status(download.state), DownloadSection.tone(download.state))
        }
        return download.fits ? ("Not downloaded", .off) : nil
    }

    /// The symbol for a download under way that isn't fetching: one waiting
    /// for the network, or one waiting for its next try after a failed one.
    private var waiting: String? {
        switch download.state {
        case .waitingForNetwork: "wifi.slash"
        case .retrying: "exclamationmark.arrow.circlepath"
        case .downloading, .installed, .stopped: nil
        }
    }

    /// Why the download stopped, or why it can't start for want of space.
    private var problem: String? {
        guard !download.isUnderWay else { return nil }
        if let block = download.blocked, case .disk = block { return DownloadSection.text(block) }
        return DownloadSection.note(download)
    }
}
