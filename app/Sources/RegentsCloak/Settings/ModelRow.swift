import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import SwiftUI

struct ModelRow: View {
    let download: ModelDownload
    let chosen: Bool
    let best: Bool
    var selectable = true
    var pinned = false
    var onTogglePin: (() -> Void)? = nil
    var ggufBadges: [String] = []
    var updateInfo: ModelUpdateInfo? = nil
    var isNew = false
    var onOpenChat: (() -> Void)? = nil
    let choose: () -> Void
    @State private var removing = false
    @State private var cancelling = false
    @State private var check = FileCheck.idle
    private enum FileCheck: Equatable { case idle, checking, verified, failed }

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
                    .buttonStyle(.plain).disabled(!download.fits)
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
                    if let onOpenChat, selectable, download.fits {
                        if check == .checking {
                            Button("Cancel") { check = .idle }
                        } else {
                            if check != .verified {
                                Button(check == .failed ? "Retry" : "Verify") { check = .checking }
                                    .tip("Check every model file against its SHA-256 hash.")
                            }
                            if check != .failed {
                                Button("Chat", action: onOpenChat).disabled(chatRequirement != nil)
                                    .tip("Select \(label) and open Local Chat.")
                            }
                        }
                    }
                } else {
                    if download.isUnderWay {
                        Button("Pause") { download.pause() }
                    } else {
                        Button(download.resumeTitle) { download.start() }.disabled(download.blocked != nil)
                    }
                    if download.isUnderWay || download.hasPartials || download.state == .stopped(.paused) {
                        Button("Cancel") { cancelling = true }
                    }
                }
                if !download.rewords, !download.isUnderWay, !download.hasPartials, download.done > 0, check != .checking {
                    SymbolButton("Remove \(label)", symbol: "trash") { removing = true }.overhanging()
                }
            }.buttonStyle(.cloakPush).controlSize(.small)
            if download.state == .installed {
                if let chatRequirement { Text(chatRequirement).font(.caption).foregroundStyle(.secondary) }
                if updateInfo?.updateAvailable == true {
                    Text("A newer version is on Hugging Face. This build uses the version in Cloak’s catalog.").font(.caption).foregroundStyle(.secondary)
                }
                switch check {
                case .idle: EmptyView()
                case .checking:
                    HStack { ProgressView().controlSize(.small); Text("Verifying SHA-256…") }.font(.caption)
                case .verified:
                    HStack {
                        Label("Model files verified", systemImage: "checkmark.seal")
                        Button("Dismiss") { check = .idle }.buttonStyle(.link)
                    }.font(.caption)
                case .failed:
                    Text("The model files couldn’t be verified. Retry or remove the model and download it again.").font(.caption)
                }
            } else {
                if download.isUnderWay || download.done > 0 || download.hasPartials {
                    ModelProgress(download: download)
                }
                if let problem { Text(problem).font(.caption).foregroundStyle(.secondary) }
            }
            if download.state != .installed || check != .idle {
                ModelSources(download: download)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .task(id: check) {
            if check == .checking {
                let matches = try? await download.installedFilesMatchPins()
                if !Task.isCancelled && check == .checking {
                    check = matches == true ? .verified : .failed
                    if check == .failed { download.refresh() }
                }
            }
        }
        .onChange(of: download.state) { check = .idle }
        .onDisappear { check = .idle }
        .confirmationDialog("Cancel download of \(label)?", isPresented: $cancelling) {
            Button("Cancel Download", role: .destructive) { download.cancel() }
            Button("Keep Files", role: .cancel) {}
        } message: { Text("Cloak discards partial files and keeps completed files.") }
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
        if download.model.engine == .vmlx, Launch.supervisor.manifest.pack(.vmlx) != nil,
           !Launch.supervisor.runtimePacks.state(for: .vmlx).isReady {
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
        return DownloadSection.note(download)
    }
}
