import CloakControl
import Foundation

/// Activity-aware menu bar status resolver for Cloak.
///
/// Decouples the menu bar status from the Tor/VM supervisor phase so local chat,
/// direct NEAR/Venice requests, and local Connected Apps never display a misleading
/// "Cloak is paused" state when Tor simply isn't needed.
public enum CloakMenuStatus {
    public enum Tone: String, Sendable, Equatable {
        case ready
        case active
        case warning
        case error
    }

    public struct Snapshot: Sendable, Equatable {
        public var localRequests: Int
        public var cloudRequests: Int
        public var transcribingLocally: Bool
        public var torStarting: Bool
        public var torStartingStep: String?
        public var torNeedsAttention: Bool
        public var connectedAppsPaused: Bool
        public var localModelMissing: Bool
        public var modelDownloading: Bool
        public var servingActive: Bool

        public init(
            localRequests: Int = 0,
            cloudRequests: Int = 0,
            transcribingLocally: Bool = false,
            torStarting: Bool = false,
            torStartingStep: String? = nil,
            torNeedsAttention: Bool = false,
            connectedAppsPaused: Bool = false,
            localModelMissing: Bool = false,
            modelDownloading: Bool = false,
            servingActive: Bool = false
        ) {
            self.localRequests = max(0, localRequests)
            self.cloudRequests = max(0, cloudRequests)
            self.transcribingLocally = transcribingLocally
            self.torStarting = torStarting
            self.torStartingStep = torStartingStep
            self.torNeedsAttention = torNeedsAttention
            self.connectedAppsPaused = connectedAppsPaused
            self.localModelMissing = localModelMissing
            self.modelDownloading = modelDownloading
            self.servingActive = servingActive
        }
    }

    public struct Presentation: Sendable, Equatable {
        public let title: String
        public let tone: Tone

        public init(title: String, tone: Tone) {
            self.title = title
            self.tone = tone
        }
    }

    public static func resolve(_ snapshot: Snapshot) -> Presentation {
        let total = snapshot.localRequests + snapshot.cloudRequests
        if total >= 2 {
            if snapshot.cloudRequests > 0 {
                return Presentation(
                    title: "\(total) requests · \(snapshot.cloudRequests) cloud",
                    tone: .active)
            }
            return Presentation(title: "\(total) local requests", tone: .active)
        }
        if snapshot.transcribingLocally {
            return Presentation(title: "Transcribing on this Mac…", tone: .active)
        }
        if snapshot.torStarting {
            let detail = snapshot.torStartingStep?.trimmingCharacters(in: .whitespacesAndNewlines)
            return Presentation(
                title: (detail?.isEmpty == false ? detail! : "Connecting through Tor…"),
                tone: .active)
        }
        if snapshot.cloudRequests == 1 {
            return Presentation(title: "1 cloud request", tone: .active)
        }
        if snapshot.localRequests == 1 {
            return Presentation(title: "Answering on this Mac…", tone: .active)
        }
        if snapshot.connectedAppsPaused {
            return Presentation(title: "Connected apps paused", tone: .warning)
        }
        if snapshot.torNeedsAttention {
            return Presentation(title: "Tor needs attention", tone: .error)
        }
        if snapshot.modelDownloading {
            return Presentation(title: "Downloading model…", tone: .active)
        }
        if snapshot.localModelMissing {
            return Presentation(title: "Model download needed", tone: .warning)
        }
        if snapshot.servingActive {
            return Presentation(title: "Ready · serving while idle", tone: .ready)
        }
        return Presentation(title: "Ready", tone: .ready)
    }
}
