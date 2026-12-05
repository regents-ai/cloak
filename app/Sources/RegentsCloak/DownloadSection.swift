import CloakSupervisor
import SwiftUI

/// The model's download (`ModelDownload`), in the Details window while the
/// model's files are not all in place: its size, where it comes from and
/// what that host sees, said before the button; then how far it has come,
/// why it stopped, and Download or Continue, Pause and Cancel. A download
/// certain to fail has its button disabled, with the reason beside it.
struct DownloadSection: View {
    let download: ModelDownload
    @State private var confirmingCancel = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let host = download.hosts.joined(separator: " and ")
        Section("Download \(download.model.label)") {
            Text("Cloak needs this model to start Tor. With rewriting on, it rewrites prompts on this Mac before they're sent.")
                .font(.callout)
            LabeledContent("Size", value: Self.text(download.total))
            LabeledContent("From", value: host)
            Text("This download goes straight to \(host) and its servers, which see this Mac's internet address. Messages take another route.")
                .font(.callout)
                .foregroundStyle(.secondary)
            if download.isUnderWay || download.done > 0 {
                VStack(alignment: .leading, spacing: 6) {
                    ProgressView(value: Double(download.done), total: Double(max(download.total, 1)))
                        .accessibilityLabel("Download")
                        .accessibilityValue(Self.progress(download))
                    HStack {
                        StatusPill(Self.status(download.state), Self.tone(download.state))
                        Spacer()
                        Text(Self.progress(download))
                            .monospacedDigit()
                            .contentTransition(.numericText())
                            .animation(reduceMotion ? nil : Motion.settle, value: Self.progress(download))
                            .accessibilityHidden(true)
                    }
                    .font(.callout)
                    .foregroundStyle(.secondary)
                }
                .transition(.opacity)
            }
            if let note = Self.note(download) {
                Label(note, systemImage: "exclamationmark.circle.fill")
                    .symbolRenderingMode(.multicolor)
                    .foregroundStyle(.secondary)
            }
            HStack(spacing: 8) {
                if !download.isUnderWay, let block = download.blocked {
                    Text(Self.text(block))
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                if download.isUnderWay || download.hasPartials {
                    Button("Cancel") { confirmingCancel = true }
                }
                if download.isUnderWay {
                    Button("Pause") { download.pause() }
                } else {
                    Button(download.done > 0 ? "Continue" : "Download") { download.start() }
                        .buttonStyle(.borderedProminent)
                        .disabled(download.blocked != nil)
                }
            }
        }
        .animation(reduceMotion ? nil : Motion.settle, value: download.isUnderWay)
        .confirmationDialog("Cancel download", isPresented: $confirmingCancel) {
            Button("Cancel Download", role: .destructive) { download.cancel() }
            Button("Keep Downloading", role: .cancel) {}
        } message: {
            Text("What has downloaded so far is deleted from this Mac.")
        }
    }

    /// What the download is doing: here, in Chat's download card, and in the
    /// help and VoiceOver's words for its row in Settings' Local Models
    /// while it is under way.
    static func status(_ state: ModelDownload.State) -> String {
        switch state {
        case .downloading: "Downloading"
        case .waitingForNetwork: "No network"
        case .retrying: "Trying again"
        case .stopped(.mismatch), .stopped(.failed): "Stopped"
        case .stopped(.paused), .stopped(nil), .installed: "Paused"
        }
    }

    /// The colour of `status`'s word.
    static func tone(_ state: ModelDownload.State) -> Tone {
        switch state {
        case .downloading: .working
        case .waitingForNetwork, .retrying: .attention
        case .stopped(.mismatch), .stopped(.failed): .blocked
        case .stopped(.paused), .stopped(nil), .installed: .off
        }
    }

    /// How far the download has come, then its speed and the time left once
    /// the speed is known: "3.2 of 10.2 GB · 24 MB/s · 12 min left".
    static func progress(_ download: ModelDownload) -> String {
        let (scale, unit, digits) = download.total >= 1_000_000_000 ? (1e9, "GB", 1) : (1e6, "MB", 0)
        let amount = { (bytes: Int) in (Double(bytes) / scale).formatted(.number.precision(.fractionLength(digits))) }
        let progress = "\(amount(download.done)) of \(amount(download.total)) \(unit)"
        guard download.state == .downloading, let speed = download.bytesPerSecond, let seconds = download.secondsLeft else { return progress }
        return "\(progress) · \(Self.speed(speed)) · \(timeLeft(seconds)) left"
    }

    /// Bytes a second in megabytes: "24 MB/s", or "0.4 MB/s" under one.
    private static func speed(_ bytesPerSecond: Double) -> String {
        let megabytes = bytesPerSecond / 1e6
        return "\(megabytes.formatted(.number.precision(.fractionLength(megabytes < 1 ? 1 : 0)))) MB/s"
    }

    /// Seconds to the minute past a minute: "1 hr, 5 min", "12 min", "40 sec".
    private static func timeLeft(_ seconds: Double) -> String {
        let rounded = seconds >= 60 ? (seconds / 60).rounded(.up) * 60 : max(seconds.rounded(.up), 1)
        return Duration.seconds(rounded).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated, maximumUnitCount: 2))
    }

    /// Why `download` stopped, said without claiming a cause it cannot know:
    /// here, in Chat's download card and under its row in Settings' Local
    /// Models.
    static func note(_ download: ModelDownload) -> String? {
        let host = download.hosts.joined(separator: " and ")
        return switch download.state {
        case .stopped(.mismatch):
            "A downloaded file didn't match the one Cloak expects, so it was deleted."
        case .stopped(.failed(let problem)):
            switch problem {
            case .network:
                "The download kept losing its connection. This usually means the network is unsteady."
            case .status(let code) where [401, 403, 429].contains(code):
                "\(host) refused the download (\(code)). This usually means it's limiting downloads from this address for a while."
            case .status(let code) where [404, 410].contains(code):
                "\(host) doesn't have the file (\(code)). It may have moved."
            case .status(let code) where (500...599).contains(code):
                "\(host) had a problem (\(code)). This usually passes within a few minutes."
            case .status(let code):
                "\(host) answered with an error (\(code))."
            case .write:
                "The download couldn't be saved. This usually means the disk is full."
            case .other(let description):
                "The download stopped: \(description)"
            }
        default:
            nil
        }
    }

    static func text(_ block: ModelDownload.Block) -> String {
        switch block {
        case .mac: "This Mac can't run the model."
        case .disk(let needed, let free): "Needs \(text(needed)) of space; \(text(free)) is free."
        }
    }

    static func text(_ bytes: Int) -> String {
        Int64(bytes).formatted(.byteCount(style: .file))
    }
}
