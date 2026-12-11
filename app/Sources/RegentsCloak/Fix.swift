import AppKit
import CloakControl
import CloakSupervisor

/// Single actionable recovery offered for a supervisor stop reason.
enum Fix: Equatable {
    case start, download(underWay: Bool), repair, showModel

    @MainActor
    init?(for reason: Reason, download: ModelDownload) {
        switch reason {
        case .modelMissing: self = download.state == .installed ? .start : .download(underWay: download.isUnderWay)
        case .modelChanged: self = download.isUnderWay ? .download(underWay: true) : .repair
        case .torUnavailable, .torStopped, .workerUnavailable, .workerStopped, .guestFailed, .checkFailed: self = .start
        case .unsupportedHardware, .partMissing, .partChanged, .modelUnreadable: return nil
        }
    }

    @MainActor
    static func startStops(for reason: Reason, download: ModelDownload) -> Bool {
        switch Fix(for: reason, download: download) {
        case .start?, .repair?, .showModel?: false
        case .download?, nil: true
        }
    }

    var title: String {
        switch self {
        case .start: "Start Again"
        case .download(let underWay): underWay ? "Downloading Model…" : "Download Model"
        case .repair: "Repair Model"
        case .showModel: "Show in Finder"
        }
    }

    @MainActor
    static func showModel() {
        NSWorkspace.shared.activateFileViewerSelecting([Launch.layout.model(Launch.manifest.rewordingModel)])
    }
}

extension Reason {
    func title(with fix: Fix?) -> String { self == .modelMissing && fix == .start ? "The model has downloaded." : title }
    func remedy(with fix: Fix?) -> String { self == .modelMissing && fix == .start ? "Start again to use it." : remedy }
}
