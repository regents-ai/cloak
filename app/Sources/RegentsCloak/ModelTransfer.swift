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
        let label = "\(first.model.label) · \(first.stateWord.text)"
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

    var body: some View {
        let progress = DownloadSection.progress(download)
        VStack(alignment: .leading, spacing: 4) {
            if download.total > 0 {
                ProgressView(value: Double(download.done), total: Double(download.total)).accessibilityHidden(true)
            }
            Text(progress).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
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
