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

    private func startModelDownload() {
        download.start()
        if download.model.engine == .vmlx,
           Launch.supervisor.manifest.pack(.vmlx) != nil,
           !Launch.supervisor.runtimePacks.state(for: .vmlx).isReady,
           AppSettings.standard.securityProfile != .localOnly {
            Launch.supervisor.runtimePacks.startDownload(.vmlx)
        }
    }

    var body: some View {
        let label = download.model.label
        let size = DownloadSection.text(download.total)
        let unfit = "Needs more memory than this Mac has."
        LabeledContent {
            HStack(spacing: 2) {
                if download.state == .installed {
                    if chosen {
                        Image(systemName: "checkmark")
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(.tint)
                            .padding(.trailing, 4)
                            .accessibilityLabel("Active")
                    }
                    if let onOpenChat, selectable {
                        Button("Chat", action: onOpenChat).buttonStyle(.cloakPush).controlSize(.mini).padding(.trailing, 4)
                            .tip("Select \(label) and start a Local Chat.")
                    }
                } else if let state {
                    StatusPill(state.text, state.tone).padding(.trailing, 4)
                }
                if let update = updateInfo, update.updateAvailable, download.state == .installed {
                    let delta = update.deltaBytes > 0 ? " (\(DownloadSection.text(Int(update.deltaBytes))))" : ""
                    Button("Update\(delta)") { download.repair() }.buttonStyle(.cloakPush).controlSize(.mini).padding(.trailing, 4)
                        .tip("Newer Hugging Face weights detected\(delta). Click to update.")
                }
                if let onTogglePin, selectable {
                    SymbolButton(pinned ? "Unpin model" : "Pin favorite", symbol: pinned ? "pin.fill" : "pin", action: onTogglePin).overhanging()
                }
                Text(size).monospacedDigit().foregroundStyle(download.fits ? .secondary : .tertiary).padding(.trailing, 4)
                if let repoURL = download.model.repositoryURL {
                    SymbolButton("Open on Hugging Face", symbol: "arrow.up.right.square") { NSWorkspace.shared.open(repoURL) }.overhanging()
                }
                if download.isUnderWay {
                    let status = DownloadSection.status(download.state)
                    let progress = "\(status), \(DownloadSection.text(download.done)) of \(size)"
                    if let waiting { Image(systemName: waiting).foregroundStyle(.secondary).tip(status).accessibilityHidden(true) }
                    ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                        .progressViewStyle(.circular).controlSize(.small).frame(width: 28, height: 28).overhanging()
                        .tip(progress).accessibilityLabel("Download").accessibilityValue(progress)
                    SymbolButton("Pause", symbol: "pause.circle") { download.pause() }.overhanging()
                } else if download.state != .installed {
                    SymbolButton(download.done > 0 ? "Continue" : "Download", symbol: "arrow.down.circle") { startModelDownload() }
                        .disabled(download.blocked != nil).overhanging()
                }
                if !download.rewords, download.isUnderWay || download.done > 0 || download.hasPartials {
                    SymbolButton("Remove", symbol: "trash") { removing = true }.overhanging()
                }
            }
        } label: {
            if selectable {
                Button(action: choose) {
                    HStack(spacing: 8) {
                        Image(systemName: chosen ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(chosen ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).accessibilityHidden(true)
                        rowText(label)
                    }.frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect)
                }
                .buttonStyle(.plain).disabled(!download.fits)
                .accessibilityAddTraits(chosen ? .isSelected : []).accessibilityHint(download.fits ? "" : unfit)
            } else { rowText(label) }
        }
        .padding(.horizontal, isNew ? 8 : 0).padding(.vertical, isNew ? 5 : 0)
        .background(isNew ? Color.accentColor.opacity(0.05) : .clear, in: RoundedRectangle(cornerRadius: 8))
        .overlay { if isNew { RoundedRectangle(cornerRadius: 8).stroke(Color.accentColor.opacity(0.65), lineWidth: 1) } }
        .tip(download.fits ? "" : unfit)
        .alert("Remove \(label)", isPresented: $removing) {
            Button("Remove", role: .destructive) { download.remove() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Its files are deleted from this Mac. You can download it again.") }
    }

    private func rowText(_ label: String) -> some View {
        let record = LocalModelCatalog.builtInRecord(for: download.model.name)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(label)
                if isNew {
                    Text("NEW").font(.system(size: 9, weight: .bold)).foregroundStyle(.white)
                        .padding(.horizontal, 5).padding(.vertical, 1.5).background(Color.accentColor, in: Capsule()).fixedSize()
                }
                if let highlight = record?.highlightBadge {
                    Label(highlight, systemImage: "star.fill").font(.caption2.weight(.semibold)).foregroundStyle(.tint)
                        .lineLimit(1).fixedSize().padding(.horizontal, 6).padding(.vertical, 1.5).background(.tint.opacity(0.14), in: Capsule())
                }
                if let record {
                    InfoButton(record.name, note: "\(record.engine) · \(record.license) · rev \(record.revision.prefix(8))\n\n\(record.evidence)")
                }
            }
            if let subtitle { Text(subtitle).font(.caption).foregroundStyle(.secondary).monospacedDigit() }
            let extraBadges = ggufBadges.filter { !(record?.capabilities.badges.contains($0) ?? false) }
            if (record != nil && !(record?.capabilities.badges.isEmpty ?? true)) || !extraBadges.isEmpty || !download.fits {
                HStack(spacing: 4) {
                    if !download.fits, let record { StatusPill("Needs \(record.minMacRAMGiB) GB", .off) }
                    ForEach((record?.capabilities.badges ?? []) + extraBadges, id: \.self) { pill in
                        Text(pill).font(.caption2).foregroundStyle(.secondary).lineLimit(1).fixedSize()
                            .padding(.horizontal, 5).padding(.vertical, 1.5).background(Color.primary.opacity(0.06), in: Capsule())
                    }
                }.padding(.top, 1)
            }
            if let problem { Text(problem).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            if download.state != .installed, let url = download.model.files.first?.url ?? download.model.repositoryURL {
                DownloadSourceLink(url: url)
            }
        }
    }

    private var subtitle: String? {
        if !selectable && download.rewords { return "Prompt rewriter" }
        if let record = LocalModelCatalog.builtInRecord(for: download.model.name) {
            return (best ? "Recommended for this Mac · " : "\(record.role.title) · ") + record.resourceSummary
        }
        return best ? "Best for this Mac" : nil
    }

    private var state: (text: String, tone: Tone)? {
        if download.isUnderWay || download.done > 0 || download.state == .stopped(.paused) || DownloadSection.tone(download.state) == .blocked {
            return (DownloadSection.status(download.state), DownloadSection.tone(download.state))
        }
        return download.fits ? ("Not downloaded", .off) : nil
    }

    private var waiting: String? {
        switch download.state {
        case .waitingForNetwork: "wifi.slash"
        case .retrying: "exclamationmark.arrow.circlepath"
        case .downloading, .installed, .stopped: nil
        }
    }

    private var problem: String? {
        guard !download.isUnderWay else { return nil }
        if let block = download.blocked, case .disk = block { return DownloadSection.text(block) }
        return DownloadSection.note(download)
    }
}
