import CloakChat
import CloakSupervisor
import SwiftUI

/// Truncates a long hex/identifier string keeping `head` leading and `tail` trailing characters.
func cloakShortMiddle(_ value: String, head: Int = 10, tail: Int = 6) -> String {
    value.count > head + tail + 3 ? "\(value.prefix(head))…\(value.suffix(tail))" : value
}

/// Shared non-vanishing download/setup card for verified runtime packs: always shows the full
/// clickable URL, exact bytes/percent + Cancel while downloading, Retry on failure, and a
/// dismissible Verified Completion state so users never see an install banner vanish abruptly.
struct RuntimePackInstallCard: View {
    let title: String; let pack: Manifest.RuntimePack?; let state: RuntimePackManager.PackState
    let fallbackURL: URL; let summary: String; let offlineNotice: String
    let online: Bool; var busyNote: String? = nil; var routeLabel: String? = nil; var errorDetail: String? = nil
    var readyDetail: String? = nil; var activateLabel: String? = nil; var activating: Bool = false
    let onStart: () -> Void; let onCancel: () -> Void; var onActivate: (() -> Void)? = nil; var onDismiss: (() -> Void)? = nil

    var body: some View {
        let sourceURL = pack?.archiveURL ?? fallbackURL
        let isStale: Bool = if case .stalePin = state { true } else { false }
        let suffix = routeLabel.map { " \($0)" } ?? ""
        VStack(alignment: .leading, spacing: 8) {
            Label(
                isStale ? "\(title) update required" : (state.isReady ? "\(title) installed & verified" : title),
                systemImage: state.isBusy ? "arrow.down.circle" : (state.isReady ? "checkmark.circle.fill" : "arrow.down.circle.fill")
            ).font(.callout.weight(.semibold)).foregroundStyle(state.isReady ? .green : (state.isBusy ? Color.primary : .orange))
                .fixedSize(horizontal: false, vertical: true)
            Text(isStale ? "Installed files match an earlier Cloak release. Update to match this build’s SHA-256 pin." : (state.isReady ? (readyDetail ?? "Verified against this build’s SHA-256 pin.") : summary))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            DownloadSourceLink(url: sourceURL)
            if let pack {
                let sizeText = CloakByteFormat.string(pack.archiveSize)
                if case .startingTor = state {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Starting Tor…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Button("Cancel Download", action: onCancel).controlSize(.small).fixedSize()
                    }
                } else if case .downloading(let done, let total) = state, total > 0 {
                    let clamped = min(max(Int64(0), done), total), pct = Int((Double(clamped) / Double(total) * 100).rounded())
                    ProgressView(value: Double(clamped), total: Double(total)).controlSize(.small).accessibilityLabel("\(title) download")
                    HStack(spacing: 8) {
                        Text("Downloading \(CloakByteFormat.string(clamped)) / \(CloakByteFormat.string(total)) (\(pct)%)\(suffix)…")
                            .font(.caption).monospacedDigit().foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Button("Cancel Download", action: onCancel).controlSize(.small).fixedSize()
                    }
                } else if case .extracting = state {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Verifying SHA-256 and unpacking…").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Button("Cancel Download", action: onCancel).controlSize(.small).fixedSize()
                    }
                } else if let busyNote {
                    HStack(spacing: 8) { ProgressView().controlSize(.small); Text(busyNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                } else if state.isReady {
                    HStack(spacing: 8) {
                        if activating { ProgressView().controlSize(.small); Text("Activating…").font(.caption).foregroundStyle(.secondary) }
                        else if let onActivate, let activateLabel { Button(activateLabel, action: onActivate).buttonStyle(.cloakProminent).controlSize(.small).fixedSize() }
                        if let onDismiss { Button("Dismiss", action: onDismiss).controlSize(.small).fixedSize() }
                    }
                } else {
                    if case .waitingForTor(let reason) = state { Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    else if case .failed(let msg) = state { Text(msg).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                    else if let errorDetail { Text(errorDetail).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
                    if !online { InlineNoticeBanner(offlineNotice, title: "Offline (Local Only)", tone: .off, symbol: "lock.fill") }
                    let label = isStale ? "Update \(sizeText)\(suffix)" : ({ if case .waitingForTor = state { return "Start Tor & Download (\(sizeText))" }; if case .failed = state { return "Retry Download (\(sizeText))" }; return "Download \(sizeText)\(suffix)" }())
                    Button(label, action: onStart).buttonStyle(.cloakProminent).controlSize(.small).disabled(!online).fixedSize()
                }
            } else {
                InlineNoticeBanner(summary, title: "\(title) Unavailable in This Build", tone: .attention, symbol: "exclamationmark.triangle.fill")
            }
        }
    }
}

/// Shared status pill for a runtime pack across Details and Settings.
struct RuntimePackStatusPill: View {
    let state: RuntimePackManager.PackState
    var isOptionalTorPack = false
    var viaTor = false
    var verifiedLabel = false
    var body: some View {
        switch state {
        case .bundled: CalmStatusLabel(verifiedLabel ? "Verified" : "Bundled", .ready, truncatable: false)
        case .installed: CalmStatusLabel(verifiedLabel ? "Verified" : "Installed", .ready, truncatable: false)
        case .stalePin: CalmStatusLabel(isOptionalTorPack ? "Optional update" : "Update available", isOptionalTorPack ? .off : .attention, truncatable: false)
        case .notInstalled: CalmStatusLabel("Not installed", .off, truncatable: false)
        case .startingTor: CalmStatusLabel("Starting Tor", .working, truncatable: false)
        case .downloading: CalmStatusLabel(viaTor ? "Downloading over Tor" : "Downloading", .working, truncatable: false)
        case .extracting: CalmStatusLabel(verifiedLabel ? "Verifying SHA-256" : "Checking", .working, truncatable: false)
        case .waitingForTor: CalmStatusLabel(isOptionalTorPack ? "Waiting for Tor · Optional" : "Waiting for Tor", .off, truncatable: false)
        case .failed: CalmStatusLabel("Failed", .attention, truncatable: false)
        }
    }
}

/// Shared download/extract/stale/failed detail row for runtime pack lists and banners.
struct RuntimePackStateDetail: View {
    let state: RuntimePackManager.PackState
    var subject: String? = nil; var progressLabel = "Download"; var viaTor = false; var staleNote: String? = nil; var verifiedNote: String? = nil
    var body: some View {
        let suffix = subject.map { " \($0)" } ?? ""
        let torSuffix = viaTor ? " over Tor" : ""
        switch state {
        case .startingTor:
            HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Starting Tor\(suffix.isEmpty ? "" : " for\(suffix)")…").font(.caption).foregroundStyle(.secondary) }
        case .downloading(let done, let total):
            if total > 0 {
                let pct = min(100, Int((Double(done) / Double(total)) * 100.0))
                HStack(spacing: 8) {
                    ProgressView(value: Double(done), total: Double(total)).controlSize(.small).accessibilityLabel(progressLabel)
                    Text("\(CloakByteFormat.string(done)) / \(CloakByteFormat.string(total)) (\(pct)%)\(torSuffix)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
            } else {
                HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Downloading\(suffix)\(torSuffix)…").font(.caption).foregroundStyle(.secondary) }
            }
        case .extracting:
            HStack(spacing: 6) { ProgressView().controlSize(.mini); Text("Verifying SHA-256 and unpacking\(suffix)…").font(.caption).foregroundStyle(.secondary) }
        case .waitingForTor(let reason):
            Text(reason).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        case .stalePin:
            if let staleNote { Text(staleNote).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        case .failed(let message):
            Text(message).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
        case .installed, .bundled:
            if let verifiedNote { Text(verifiedNote).font(.caption).foregroundStyle(.green) }
        case .notInstalled:
            EmptyView()
        }
    }
}

/// Displays the full, untruncated clickable source/download URL beside any app download.
struct DownloadSourceLink: View {
    let url: URL
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            Image(systemName: "link").font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true)
            Link(destination: url) {
                Text(verbatim: url.absoluteString)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.tint)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .buttonStyle(.plain)
            .textSelection(.enabled)
            .help("Open \(url.absoluteString)")
        }
    }
}

/// Model download section + shared download formatting helpers.
struct DownloadSection: View {
    let download: ModelDownload
    @State private var confirmingCancel = false
    @State private var showModeBar = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let host = download.hosts.joined(separator: " and ")
        Section("Download \(download.model.label)") {
            Text("With rewriting on, this model runs alongside Tor and rewords prompts on your Mac.").font(.callout)
            LabeledContent("Size", value: Self.text(download.total))
            LabeledContent("From", value: host)
            if let sourceURL = download.model.files.first?.url ?? download.model.repositoryURL {
                DownloadSourceLink(url: sourceURL)
            }
            Text("Cloak checks this Mac first. If a download is needed, \(host) and its servers can see your IP address.")
                .font(.callout).foregroundStyle(.secondary)
            if download.isUnderWay || download.done > 0 {
                ModelProgress(download: download, showStatus: true).transition(.opacity)
            }
            if let note = Self.note(download) {
                Label(note, systemImage: "exclamationmark.circle.fill").symbolRenderingMode(.multicolor).foregroundStyle(.secondary)
            }
            if showModeBar && !download.isUnderWay {
                InlineDownloadModeBar(
                    settings: AppSettings.standard,
                    targetLabel: download.model.label,
                    onContinue: {
                        showModeBar = false
                        download.start()
                    },
                    onDismiss: { showModeBar = false }
                )
            }
            HStack(spacing: 8) {
                if !download.isUnderWay, let block = download.blocked { Text(Self.text(block)).foregroundStyle(.secondary) }
                Spacer(minLength: 0)
                if download.isUnderWay || download.hasPartials { Button("Cancel") { confirmingCancel = true } }
                if download.isUnderWay { Button("Pause") { download.pause() } }
                else {
                    Button(download.done > 0 ? "Continue" : "Download") {
                        if AppSettings.standard.effectiveSecurityProfile.allowsDirectModelDownloads {
                            showModeBar = false
                            download.start()
                        } else {
                            showModeBar = true
                        }
                    }
                    .buttonStyle(.cloakProminent).disabled(download.blocked != nil)
                }
            }
        }
        .animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay)
        .confirmationDialog("Cancel download", isPresented: $confirmingCancel) {
            Button("Cancel Download", role: .destructive) { download.cancel() }
            Button("Keep Downloading", role: .cancel) {}
        } message: { Text("What has downloaded so far is deleted from this Mac.") }
    }

    static func status(_ state: ModelDownload.State) -> String {
        switch state {
        case .downloading: "Downloading"; case .waitingForNetwork: "No network"; case .retrying: "Trying again"
        case .stopped(.mismatch): "File mismatch"; case .stopped(.failed): "Failed"
        case .stopped(.paused), .stopped(nil): "Paused"; case .installed: "Installed"
        }
    }

    static func tone(_ state: ModelDownload.State) -> Tone {
        switch state {
        case .downloading: .working; case .waitingForNetwork, .retrying: .attention
        case .stopped(.mismatch), .stopped(.failed): .blocked; case .stopped(.paused), .stopped(nil), .installed: .off
        }
    }

    static func progress(_ download: ModelDownload) -> String {
        if let label = download.preparationLabel { return "\(label)…" }
        if download.total <= 0 { return Self.text(download.done) }
        let progress = "\(Self.text(download.done)) of \(Self.text(download.total))"
        guard download.state == .downloading, let speed = download.bytesPerSecond, speed > 0, let seconds = download.secondsLeft, seconds.isFinite, seconds > 0 else { return progress }
        return "\(progress) · \(Self.speed(speed)) · \(timeLeft(seconds)) left"
    }

    private static func speed(_ bytesPerSecond: Double) -> String {
        if bytesPerSecond < 100_000 { return "\(Self.text(Int(bytesPerSecond.rounded(.up))))/s" }
        let mb = bytesPerSecond / 1e6
        return "\(mb.formatted(.number.precision(.fractionLength(mb < 1 ? 1 : 0)))) MB/s"
    }

    private static func timeLeft(_ seconds: Double) -> String {
        let rounded = seconds >= 60 ? (seconds / 60).rounded(.up) * 60 : max(seconds.rounded(.up), 1)
        return Duration.seconds(rounded).formatted(.units(allowed: [.days, .hours, .minutes, .seconds], width: .abbreviated, maximumUnitCount: 2))
    }

    static func note(_ download: ModelDownload) -> String? {
        let host = download.hosts.joined(separator: " and ")
        return switch download.state {
        case .stopped(.mismatch): "A downloaded file didn't match the one Cloak expects, so it was deleted."
        case .stopped(.failed(let problem)):
            switch problem {
            case .network: "The download kept losing its connection. This usually means the network is unsteady."
            case .status(let code) where [401, 403, 429].contains(code): "\(host) refused the download (\(code)). This usually means it's limiting downloads from this address for a while."
            case .status(let code) where [404, 410].contains(code): "\(host) doesn't have the file (\(code)). It may have moved."
            case .status(let code) where (500...599).contains(code): "\(host) had a problem (\(code)). This usually passes within a few minutes."
            case .status(let code): "\(host) answered with an error (\(code))."
            case .write: "The download couldn't be saved. This usually means the disk is full."
            case .other(let description): "The download stopped: \(description)"
            }
        default: nil
        }
    }

    static func text(_ block: ModelDownload.Block) -> String {
        switch block {
        case .mac: "This Mac can't run the model."
        case .disk(let needed, let free): "Needs \(text(needed)) of space; \(text(free)) is free."
        }
    }

    static func text(_ bytes: Int) -> String { Int64(bytes).formatted(.byteCount(style: .file)) }
}
