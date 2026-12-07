import CloakControl
import Foundation

public enum CloakMenuStatus {
    public enum Tone: String, Sendable, Equatable { case ready, active, warning, error }

    public struct Snapshot: Sendable, Equatable {
        public var localRequests, cloudRequests: Int
        public var transcribingLocally, torStarting: Bool
        public var torStartingStep: String?
        public var torNeedsAttention, connectedAppsPaused, localModelMissing, modelDownloading, servingActive: Bool

        public init(
            localRequests: Int = 0, cloudRequests: Int = 0, transcribingLocally: Bool = false,
            torStarting: Bool = false, torStartingStep: String? = nil, torNeedsAttention: Bool = false,
            connectedAppsPaused: Bool = false, localModelMissing: Bool = false,
            modelDownloading: Bool = false, servingActive: Bool = false
        ) {
            self.localRequests = max(0, localRequests); self.cloudRequests = max(0, cloudRequests)
            self.transcribingLocally = transcribingLocally; self.torStarting = torStarting
            self.torStartingStep = torStartingStep; self.torNeedsAttention = torNeedsAttention
            self.connectedAppsPaused = connectedAppsPaused; self.localModelMissing = localModelMissing
            self.modelDownloading = modelDownloading; self.servingActive = servingActive
        }
    }

    public struct Presentation: Sendable, Equatable {
        public let title: String
        public let tone: Tone
        public init(title: String, tone: Tone) { self.title = title; self.tone = tone }
    }

    public static func resolve(_ snapshot: Snapshot) -> Presentation {
        let total = snapshot.localRequests + snapshot.cloudRequests
        if total >= 2 {
            return Presentation(title: snapshot.cloudRequests > 0 ? "\(total) requests · \(snapshot.cloudRequests) cloud" : "\(total) local requests", tone: .active)
        }
        if snapshot.transcribingLocally { return Presentation(title: "Transcribing", tone: .active) }
        if snapshot.torStarting {
            let detail = snapshot.torStartingStep?.trimmingCharacters(in: .whitespacesAndNewlines)
            return Presentation(title: detail.flatMap { $0.isEmpty ? nil : $0 } ?? "Connecting Tor…", tone: .active)
        }
        if snapshot.cloudRequests == 1 { return Presentation(title: "1 cloud request", tone: .active) }
        if snapshot.localRequests == 1 { return Presentation(title: "Answering", tone: .active) }
        if snapshot.connectedAppsPaused { return Presentation(title: "Apps paused", tone: .warning) }
        if snapshot.torNeedsAttention { return Presentation(title: "Tor stopped", tone: .error) }
        if snapshot.modelDownloading { return Presentation(title: "Downloading", tone: .active) }
        if snapshot.localModelMissing { return Presentation(title: "Model missing", tone: .warning) }
        if snapshot.servingActive { return Presentation(title: "Earning", tone: .ready) }
        return Presentation(title: "Ready", tone: .ready)
    }
}
