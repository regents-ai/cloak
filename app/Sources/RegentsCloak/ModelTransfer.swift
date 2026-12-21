import CloakSupervisor
import SwiftUI

/// One route to the full list, even when several transfers are in different phases.
@MainActor
struct ModelTransfer {
    let first: ModelDownload
    let title: String

    init?(downloads: [ModelDownload], finished: Set<String>) {
        let active = downloads.filter(\.isUnderWay)
        let stopped = downloads.filter { !$0.isUnderWay && $0.hasTransfer }
        let installed = downloads.filter { $0.state == .installed && finished.contains($0.model.name) }
        let items = active + stopped + installed
        guard let first = items.first else { return nil }
        self.first = first
        let label = first.preparationLabel == nil ? "\(first.model.label) · \(first.stateWord.text)" : first.model.label
        title = items.count == 1 ? label : "\(items.count.formatted()) models · \(active.count.formatted()) active · \(label)"
    }
}

struct ModelTransferRow: View {
    let transfer: ModelTransfer
    let open: () -> Void

    var body: some View {
        let item = transfer.first
        VStack(alignment: .leading, spacing: 4) {
            Button(action: open) {
                HStack {
                    Text(transfer.title).font(.callout.weight(.medium)).multilineTextAlignment(.leading)
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
                }.contentShape(.rect)
            }
            .buttonStyle(.plain).accessibilityHint("Show all downloads in Local Models")
            if item.state != .installed {
                ModelProgress(download: item)
                if let url = item.sourceURL { DownloadSourceLink(url: url) }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct ModelProgress: View {
    let download: ModelDownload
    var showStatus = false

    var body: some View {
        if let label = download.preparationLabel {
            HStack(spacing: 7) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("\(label)…").foregroundStyle(.secondary)
            }
        } else {
            VStack(alignment: .leading, spacing: 4) {
                if download.total > 0 {
                    ProgressView(value: Double(download.done), total: Double(download.total)).accessibilityHidden(true)
                }
                HStack {
                    if showStatus {
                        CalmStatusLabel(download.stateWord.text, download.stateWord.tone)
                        Spacer(minLength: 4)
                    }
                    Text(DownloadSection.progress(download)).monospacedDigit()
                }.font(showStatus ? .callout : .caption).foregroundStyle(.secondary)
            }
        }
    }
}

struct ModelActivity: View {
    let download: ModelDownload
    let showDetails: () -> Void
    var body: some View {
        let statusText = download.state == .downloading && download.preparationLabel == nil
            ? "Downloading model… · \(download.model.label)"
            : "\(download.stateWord.text) · \(download.model.label)"
        HStack(spacing: 8) {
            if download.state == .downloading {
                ProgressView().controlSize(.small).accessibilityHidden(true)
            }
            Text(statusText)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            if download.preparationLabel == nil, download.total > 0 {
                Text((Double(download.done) / Double(download.total)).formatted(.percent.precision(.fractionLength(0))))
                    .monospacedDigit()
            }
            Button("Show model details", systemImage: "info.circle", action: showDetails)
                .labelStyle(.iconOnly).buttonStyle(.borderless).help("Show model details")
        }
        .font(.callout).foregroundStyle(.secondary)
    }
}

struct ModelSources: View {
    let download: ModelDownload

    var body: some View {
        if let source = download.sourceURL {
            DownloadSourceLink(url: source)
            let others = download.model.files.filter { $0.url != source }
            if !others.isEmpty {
                DisclosureGroup("More source files") {
                    ForEach(others, id: \.path) { file in DownloadSourceLink(url: file.url) }
                }.font(.caption)
            }
        }
    }
}
