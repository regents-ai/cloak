import AppKit
import CloakChat
import CloakControl
import SwiftUI

struct OfflineDataPane: View {
    @Bindable var settings: AppSettings
    @Bindable var manager: OfflineDataManager
    private static let pmcRegistryURL = URL(string: "https://registry.opendata.aws/ncbi-pmc/")!
    private static let pmcSyncCommand = "aws s3 ls s3://pmc-oa-opendata/ --no-sign-request"

    var body: some View {
        Form {
            ForEach(OfflineDataset.all) { OfflineDatasetSection(dataset: $0, settings: settings, manager: manager) }
            Section {
                ActionRow(title: "PubMed Central Open Access", subtitle: "About 8 million peer-reviewed medical articles. Copy the command to download them in Terminal.") {
                    CopyButton("Copy Command", side: 26, text: Self.pmcSyncCommand)
                    Button { NSWorkspace.shared.open(Self.pmcRegistryURL) } label: { Label("Open", systemImage: "arrow.up.right.square") }.controlSize(.small)
                }
            } footer: {
                Text("Downloads come straight from each public host, not through Tor, with no account. Kept on this Mac, out of Time Machine.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .onAppear { manager.refreshFromDiskAsync() }
        .onReturn { manager.refreshFromDiskAsync() }
    }
}

private struct OfflineDatasetSection: View {
    let dataset: OfflineDataset; @Bindable var settings: AppSettings; @Bindable var manager: OfflineDataManager
    @State private var confirmingRemove = false

    private var selected: Int { manager.selectedLevel[dataset.id] ?? dataset.minLevel }
    private var downloaded: Int { manager.downloadedLevel[dataset.id] ?? 0 }
    private var hasAnyDownloaded: Bool { downloaded > 0 || !(manager.installedFiles[dataset.id]?.isEmpty ?? true) }
    private var active: OfflineDataManager.ProgressState? { manager.activeDownloads[dataset.id] }
    private var folderPath: String { manager.folder(for: dataset.id).standardizedFileURL.path }
    private var isApprovedForLocalMode: Bool { settings.localApprovedFolders.contains(folderPath) }

    var body: some View {
        let tier = dataset.tier(for: selected)
        let missingCount = manager.missingFiles(for: dataset, upTo: selected).count
        let missingBytes = manager.missingBytes(for: dataset, upTo: selected)
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(dataset.name).font(.body.weight(.medium))
                            if downloaded > 0 {
                                StatusPill("Saved", .ready)
                                Text("\(dataset.tier(for: downloaded).label) · \(OfflineDataset.formatBytes(dataset.totalBytes(upTo: downloaded)))").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                            }
                        }
                        Text(dataset.subtitle).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        DownloadSourceLink(url: dataset.sourceURL)
                    }
                    Spacer(minLength: 8)
                    Button { NSWorkspace.shared.open(dataset.websiteURL) } label: { Label(dataset.sourceLabel, systemImage: "arrow.up.right.square") }.controlSize(.small)
                }
                if dataset.hasScaleSlider {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("Scale: \(tier.label)").font(.caption.weight(.semibold)); Spacer()
                            Text("Total \(OfflineDataset.formatBytes(dataset.totalBytes(upTo: selected)))").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                        Slider(value: Binding(get: { Double(selected) }, set: { manager.setSelectedLevel(Int($0.rounded()), for: dataset) }), in: Double(dataset.minLevel)...Double(dataset.maxLevel), step: 1)
                            .labelsHidden().disabled(active != nil)
                        HStack {
                            Text("Min (\(OfflineDataset.formatBytes(dataset.totalBytes(upTo: dataset.minLevel))))"); Spacer()
                            Text(tier.summary).lineLimit(1).truncationMode(.tail); Spacer()
                            Text("Max (\(OfflineDataset.formatBytes(dataset.totalBytes(upTo: dataset.maxLevel))))")
                        }.font(.caption2).foregroundStyle(.secondary)
                    }
                }
                if let active {
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: active.fraction).accessibilityLabel("Download")
                        HStack {
                            Text("Downloading \(active.currentFileName) (\(active.completedFiles + 1)/\(active.totalFiles))…").lineLimit(1).truncationMode(.middle); Spacer()
                            Text("\(OfflineDataset.formatBytes(active.completedBytes)) / \(OfflineDataset.formatBytes(active.totalBytes))").monospacedDigit()
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                }
                if let error = manager.errors[dataset.id] { Label(error, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(.orange) }
                HStack(spacing: 8) {
                    if active != nil { Button("Cancel") { manager.cancel(dataset.id) }.controlSize(.small) }
                    else if missingCount > 0 {
                        let sizeText = OfflineDataset.formatBytes(missingBytes)
                        Button { manager.download(dataset, upTo: selected) } label: { Label(downloaded > 0 ? "Download More (+\(sizeText))" : "Download (\(sizeText))", systemImage: "arrow.down.circle.fill") }
                            .buttonStyle(.cloakProminent).controlSize(.small)
                    } else if downloaded > 0 {
                        StatusPill(dataset.hasScaleSlider && selected < downloaded ? "Included" : "Downloaded", .ready)
                    }
                    if hasAnyDownloaded {
                        Button("Open Folder") { manager.revealFolder(for: dataset.id) }.controlSize(.small)
                        if dataset.searchableInLocalMode {
                            Button(isApprovedForLocalMode ? "Remove from Local" : "Use in Local") {
                                if isApprovedForLocalMode { settings.localApprovedFolders.removeAll { $0 == folderPath } }
                                else { settings.localApprovedFolders.append(folderPath) }
                            }.controlSize(.small)
                        }
                        Spacer(minLength: 0)
                        Button(role: .destructive) { confirmingRemove = true } label: { Label("Delete \(dataset.name)", systemImage: "trash").labelStyle(.iconOnly).foregroundStyle(.red) }
                            .buttonStyle(.borderless).controlSize(.small).tip("Delete downloaded \(dataset.name) files from this Mac.")
                    }
                }
            }.padding(.vertical, 4)
        }
        .confirmationDialog("Delete \(dataset.name) files", isPresented: $confirmingRemove) {
            Button("Delete Files", role: .destructive) { settings.localApprovedFolders.removeAll { $0 == folderPath }; manager.remove(dataset) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Deletes downloaded \(dataset.name) files from this Mac. You can download them again anytime.") }
    }
}
