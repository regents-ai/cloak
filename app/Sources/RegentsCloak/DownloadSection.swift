import CloakSupervisor
import SwiftUI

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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let host = download.hosts.joined(separator: " and ")
        Section("Download \(download.model.label)") {
            Text("Cloak needs this model to start Tor. With rewriting on, it rewrites prompts on this Mac before they're sent.").font(.callout)
            LabeledContent("Size", value: Self.text(download.total))
            LabeledContent("From", value: host)
            if let sourceURL = download.model.files.first?.url ?? download.model.repositoryURL {
                DownloadSourceLink(url: sourceURL)
            }
            Text("This download goes straight to \(host) and its servers, which see this Mac's internet address. Messages take another route.")
                .font(.callout).foregroundStyle(.secondary)
            if download.isUnderWay || download.done > 0 {
                VStack(alignment: .leading, spacing: 6) {
                    ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                        .accessibilityLabel("Download").accessibilityValue(Self.progress(download))
                    HStack {
                        StatusPill(Self.status(download.state), Self.tone(download.state))
                        Spacer()
                        Text(Self.progress(download)).monospacedDigit().contentTransition(.numericText())
                            .animation(reduceMotion ? nil : Motion.settle, value: Self.progress(download)).accessibilityHidden(true)
                    }
                    .font(.callout).foregroundStyle(.secondary)
                }
                .transition(.opacity)
            }
            if let note = Self.note(download) {
                Label(note, systemImage: "exclamationmark.circle.fill").symbolRenderingMode(.multicolor).foregroundStyle(.secondary)
            }
            HStack(spacing: 8) {
                if !download.isUnderWay, let block = download.blocked { Text(Self.text(block)).foregroundStyle(.secondary) }
                Spacer(minLength: 0)
                if download.isUnderWay || download.hasPartials { Button("Cancel") { confirmingCancel = true } }
                if download.isUnderWay { Button("Pause") { download.pause() } }
                else {
                    Button(download.done > 0 ? "Continue" : "Download") { download.start() }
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
        case .stopped(.mismatch), .stopped(.failed): "Stopped"; case .stopped(.paused), .stopped(nil), .installed: "Paused"
        }
    }

    static func tone(_ state: ModelDownload.State) -> Tone {
        switch state {
        case .downloading: .working; case .waitingForNetwork, .retrying: .attention
        case .stopped(.mismatch), .stopped(.failed): .blocked; case .stopped(.paused), .stopped(nil), .installed: .off
        }
    }

    static func progress(_ download: ModelDownload) -> String {
        let (scale, unit, digits) = download.total >= 1_000_000_000 ? (1e9, "GB", 1) : (1e6, "MB", 0)
        let amount = { (bytes: Int) in (Double(bytes) / scale).formatted(.number.precision(.fractionLength(digits))) }
        let progress = (download.total >= 1_000_000_000 && download.done > 0 && download.done < 100_000_000)
            ? "\(Self.text(download.done)) of \(amount(download.total)) GB"
            : "\(amount(download.done)) of \(amount(download.total)) \(unit)"
        guard download.state == .downloading, let speed = download.bytesPerSecond, let seconds = download.secondsLeft else { return progress }
        return "\(progress) · \(Self.speed(speed)) · \(timeLeft(seconds)) left"
    }

    private static func speed(_ bytesPerSecond: Double) -> String {
        let mb = bytesPerSecond / 1e6
        return "\(mb.formatted(.number.precision(.fractionLength(mb < 1 ? 1 : 0)))) MB/s"
    }

    private static func timeLeft(_ seconds: Double) -> String {
        let rounded = seconds >= 60 ? (seconds / 60).rounded(.up) * 60 : max(seconds.rounded(.up), 1)
        return Duration.seconds(rounded).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated, maximumUnitCount: 2))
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
