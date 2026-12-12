import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

// The publisher reports individual files (or just a revision). Neither supplies
// the complete, pinned replacement that a model install requires.
struct PublisherChange: Sendable {
    private var files: [String: UInt64] = [:]

    static func group(_ reports: [ModelUpdateInfo]) throws -> [String: Self] {
        let catalog: [CatalogModelPick] = try CloakFFI.invoke("models.load_catalog")
        var changes: [String: Self] = [:]
        for report in reports where report.updateAvailable {
            let name = catalog.first { $0.id == report.modelId }?.manifestName ?? report.modelId
            changes[name, default: Self()].files[report.filePath] = report.deltaBytes
        }
        return changes
    }

    var summary: String {
        let sizes = files.filter { $0.key != "revision" }.values
        guard !sizes.isEmpty else { return "The publisher changed the repository revision." }
        let bytes = sizes.reduce(0) { $0 + min(Int(clamping: $1), Int.max - $0) }
        let size = bytes > 0 ? " (\(Int64(bytes).formatted(.byteCount(style: .file))))" : ""
        return "The publisher changed \(sizes.count == 1 ? "1 file" : "\(sizes.count) files")\(size)."
    }
}

extension ModelDownload {
    var needsMLXEngine: Bool {
        model.engine == .vmlx && Launch.supervisor.manifest.pack(.vmlx) != nil &&
            !Launch.supervisor.runtimePacks.state(for: .vmlx).isReady
    }
}

struct ModelRow: View {
    let download: ModelDownload
    let chosen: Bool
    let best: Bool
    var selectable = true
    var pinned = false
    var onTogglePin: (() -> Void)? = nil
    var ggufBadges: [String] = []
    var updateInfo: PublisherChange? = nil
    var isNew = false
    var onOpenChat: (() -> Void)? = nil
    let choose: () -> Void
    @State private var removing = false
    @State private var cancelling = false
    @State private var checkingFiles = false
    @State private var checkError: String?

    private var needsRepair: Bool {
        if case .mismatch = download.verification { return true }
        return false
    }

    var body: some View {
        let label = download.model.label
        let record = LocalModelCatalog.builtInRecord(for: download.model.name)
        let status = download.chatStatus(Launch.supervisor, unfiltered: AppSettings.standard.unfilteredLocal)
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 6) {
                if selectable {
                    Button(action: choose) {
                        HStack(alignment: .firstTextBaseline) {
                            Image(systemName: chosen ? "largecircle.fill.circle" : "circle")
                                .foregroundStyle(chosen ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                            Text(label).multilineTextAlignment(.leading)
                        }.contentShape(.rect)
                    }
                    .buttonStyle(.plain).disabled(!download.fits || needsRepair || checkError != nil)
                    .accessibilityAddTraits(chosen ? .isSelected : [])
                } else { Text(label) }
                if let record {
                    InfoButton(record.name, note: "\(record.engine) · \(record.license) · rev \(record.revision.prefix(8))\n\n\(record.evidence)")
                }
                Spacer(minLength: 0)
                if let onTogglePin, selectable {
                    SymbolButton(pinned ? "Unpin model" : "Pin favorite", symbol: pinned ? "pin.fill" : "pin", action: onTogglePin).overhanging()
                }
                if let repoURL = download.model.repositoryURL {
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") { NSWorkspace.shared.open(repoURL) }.overhanging()
                }
            }
            if let subtitle { Text(subtitle).font(.caption).foregroundStyle(.secondary).monospacedDigit() }
            let badges = (record?.capabilities.badges ?? []) + ggufBadges.filter { !(record?.capabilities.badges.contains($0) ?? false) }
            let features = [isNew ? "New" : nil, record?.highlightBadge].compactMap { $0 } + badges
            if !features.isEmpty { Text(features.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary) }
            if !download.fits {
                Text(record.map { "Needs at least \($0.minMacRAMGiB) GB of memory." } ?? "This Mac can’t run the model.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack(spacing: 8) {
                StatusPill(status.text, status.tone).fixedSize()
                if !download.isUnderWay && (download.done == 0 || download.state == .installed) {
                    Text(DownloadSection.text(download.total)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                if download.state == .installed {
                    if checkingFiles {
                        Button("Cancel") { checkingFiles = false }
                    } else if needsRepair {
                        Button("Repair") { download.repair() }.disabled(download.blocked != nil)
                    } else if let onOpenChat, selectable, download.fits {
                        if download.verification != .verified {
                            Button(checkError == nil ? "Verify" : "Retry") { checkingFiles = true }
                                .tip("Check every model file against its SHA-256 hash.")
                        }
                        if checkError == nil {
                            Button("Chat", action: onOpenChat).disabled(chatRequirement != nil)
                                .tip("Select \(label) and open Local Chat.")
                        }
                    }
                } else {
                    if download.isUnderWay {
                        Button("Pause") { download.pause() }
                    } else {
                        Button(download.resumeTitle) { download.start() }.disabled(download.blocked != nil)
                    }
                    if download.isReplacing || download.isUnderWay || download.hasPartials || download.state == .stopped(.paused) {
                        Button("Cancel") { cancelling = true }
                    }
                }
                if !download.rewords, !download.isReplacing, !download.isUnderWay, !download.hasPartials, download.done > 0, !checkingFiles {
                    SymbolButton("Remove \(label)", symbol: "trash") { removing = true }.overhanging()
                }
            }.buttonStyle(.cloakPush).controlSize(.small)
            if let updateInfo, download.state == .installed || download.isReplacing {
                Text("\(updateInfo.summary) This Cloak release uses the version in its catalog.").font(.caption).foregroundStyle(.secondary)
            }
            if download.state == .installed {
                if checkingFiles {
                    HStack { ProgressView().controlSize(.small); Text("Verifying SHA-256…") }.font(.caption)
                } else if needsRepair {
                    Text("The installed files differ from this Cloak release. Repair restores the expected version.").font(.caption)
                    if let problem { Text(problem).font(.caption).foregroundStyle(.secondary) }
                } else if let checkError {
                    Text("Couldn’t read the installed files. \(checkError)").font(.caption)
                } else if download.verification == .verified {
                    HStack {
                        Label("Model files verified", systemImage: "checkmark.seal")
                        Button("Dismiss") { download.dismissVerification() }.buttonStyle(.link)
                    }.font(.caption)
                }
                if !needsRepair, checkError == nil, let chatRequirement {
                    Text(chatRequirement).font(.caption).foregroundStyle(.secondary)
                }
            } else {
                if download.isReplacing {
                    Text(download.isVerifying ? "Verifying SHA-256…" : "Your current files stay in place until verification succeeds.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if download.isReplacing || download.isUnderWay || download.done > 0 || download.hasPartials {
                    ModelProgress(download: download)
                }
                if let problem { Text(problem).font(.caption).foregroundStyle(.secondary) }
            }
            if download.state != .installed || checkingFiles || checkError != nil || download.verification != nil {
                ModelSources(download: download)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .task(id: checkingFiles) {
            guard checkingFiles else { return }
            checkError = nil
            do { _ = try await download.installedFilesMatchPins() }
            catch { if !Task.isCancelled { checkError = error.localizedDescription } }
            if !Task.isCancelled { checkingFiles = false }
        }
        .onChange(of: download.state) { checkingFiles = false; checkError = nil }
        .onDisappear { checkingFiles = false }
        .confirmationDialog(download.isReplacing ? "Cancel replacement of \(label)?" : "Cancel download of \(label)?", isPresented: $cancelling) {
            Button(download.isReplacing ? "Cancel Replacement" : "Cancel Download", role: .destructive) { download.cancel() }
            Button("Keep Files", role: .cancel) {}
        } message: {
            Text(download.isReplacing ? "Cloak discards the replacement and keeps your current files." : "Cloak discards partial files and keeps completed files.")
        }
        .padding(.horizontal, isNew ? 8 : 0).padding(.vertical, isNew ? 5 : 0)
        .background(isNew ? Color.accentColor.opacity(0.05) : .clear, in: RoundedRectangle(cornerRadius: 8))
        .overlay { if isNew { RoundedRectangle(cornerRadius: 8).stroke(Color.accentColor.opacity(0.65), lineWidth: 1) } }
        .alert("Remove \(label)", isPresented: $removing) {
            Button("Remove", role: .destructive) { download.remove() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Its files are deleted from this Mac. You can download it again.") }
    }

    private var chatRequirement: String? {
        if !download.fits || !selectable { return nil }
        if download.needsMLXEngine {
            return "Finish installing the Apple Silicon MLX engine above to chat."
        }
        if AppSettings.standard.unfilteredLocal, let adapter = download.model.unfilteredLora,
           AppDelegate.current?.adapterDownloads[adapter.name]?.state != .installed {
            return "Select this model, then install its adapter or turn off Unfiltered under Behavior."
        }
        return nil
    }

    private var subtitle: String? {
        if !selectable && download.rewords { return "Prompt rewriter" }
        if let record = LocalModelCatalog.builtInRecord(for: download.model.name) {
            return (best ? "Recommended for this Mac · " : "\(record.role.title) · ") + record.resourceSummary
        }
        return best ? "Best for this Mac" : nil
    }

    private var problem: String? {
        guard !download.isUnderWay, download.fits else { return nil }
        if let block = download.blocked { return DownloadSection.text(block) }
        if download.isReplacing, case .stopped(.mismatch(let file)) = download.state {
            return "The replacement for \(file) failed verification. Retry to get a new copy."
        }
        return DownloadSection.note(download)
    }
}
