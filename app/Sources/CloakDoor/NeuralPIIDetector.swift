import CloakControl
import Foundation
import NewmeanPII
import Observation
import os
import Synchronization

public struct NeuralSpan: Sendable, Equatable {
    public let range: Range<String.Index>
    public let kind: String
    public init(range: Range<String.Index>, kind: String) { self.range = range; self.kind = kind }
}

public enum NeuralDetectionError: Error, Equatable, Sendable {
    case modelNotLoaded(status: String)
    case inferenceFailed(String)

    public var userMessage: String {
        switch self {
        case .modelNotLoaded(let status): "Smart masking is unavailable (\(status))."
        case .inferenceFailed(let reason): "Smart masking failed (\(reason))."
        }
    }
}

public typealias NeuralSpanDetector = @Sendable (String) throws -> [NeuralSpan]

/// Manages the optional on-device `NewmeanPII` neural NER model (zero silent downloads,
/// stored in Application Support, excludes `.secret` and `.url`/`.urlL2`).
@MainActor
@Observable
public final class NeuralPIIManager {
    public enum Status: Equatable, Sendable {
        case notDownloaded, installed, downloading, loading, ready, failed(String)
    }

    public static let shared = NeuralPIIManager(
        directory: Places.support.appending(path: "models/newmean-pii", directoryHint: .isDirectory),
        size: .medium
    )

    public static let trackedLabels: Set<PIILabel> = [
        .person, .personL2, .org, .phone, .address, .idNumber, .financial, .dateOfBirth, .username, .email,
    ]

    public static let developerAllowList: [PIIAllowEntry] = [
        "Swift", "SwiftUI", "Apple", "macOS", "Xcode", "Metal", "MLX", "GGUF",
        "Rust", "Cargo", "Python", "TypeScript", "JavaScript", "React", "Solidity",
        "Ethereum", "Bitcoin", "Solana", "Base", "Tempo", "Arc", "USDC", "ETH", "ERC-20",
        "GitHub", "GitLab", "Docker", "Linux", "Postgres", "PostgreSQL", "Redis", "SQLite",
        "OpenAI", "Anthropic", "Claude", "Gemini", "Venice", "Boundless", "NEAR", "Tor",
        "Cloak", "Regents", "Regents Cloak", "Darkbloom", "Sparkle", "Stripe", "Circle",
        "Cloudflare", "Alloy", "Hugging Face", "Ollama", "LM Studio", "Antigravity", "Grok Build", "Cursor", "ChatGPT", "Codex", "OpenCode", "Goose", "Hermes", "Prime Agent", "Aider", "Cline", "Roo Code", "Continue", "Zed", "Obsidian", "MCP",
    ]

    public let directory: URL
    public let size: PIISize
    public let variant: PIIVariant
    public private(set) var status: Status = .notDownloaded {
        didSet { redactorBox.storage.withLock { $0.statusSummary = Self.statusSummary(for: status) } }
    }

    private struct BoxState: @unchecked Sendable { var redactor: PIIRedactor?; var statusSummary: String; var lastUsed: Date? }
    private final class RedactorBox: Sendable {
        let storage: Mutex<BoxState>
        init(statusSummary: String) { self.storage = Mutex(BoxState(redactor: nil, statusSummary: statusSummary, lastUsed: nil)) }
    }

    @ObservationIgnored private let store: PIIModelStore
    @ObservationIgnored private let redactorBox: RedactorBox
    @ObservationIgnored private var activeTask: Task<Void, Never>?
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "neural-pii")

    public init(directory: URL, size: PIISize = .medium, variant: PIIVariant? = nil) {
        self.directory = directory
        self.size = size
        self.variant = variant ?? size.defaultVariant
        self.store = PIIModelStore(directory: directory)
        let initial: Status = Self.filesPresentOnDisk(store: store, size: size, variant: self.variant) ? .installed : .notDownloaded
        self.redactorBox = RedactorBox(statusSummary: Self.statusSummary(for: initial))
        self.status = initial
    }

    private nonisolated static func statusSummary(for status: Status) -> String {
        switch status {
        case .notDownloaded: "model not downloaded"
        case .installed: "model installed on disk but not loaded"
        case .downloading: "model is still downloading"
        case .loading: "model is still loading"
        case .ready: "ready"
        case .failed(let message): message
        }
    }

    public var detector: NeuralSpanDetector {
        let box = redactorBox
        return { try Self.detectSpans(in: $0, box: box) }
    }

    public var totalBytes: Int { PIIModelFile.tokenizer(size).bytes + PIIModelFile.model(size, variant).bytes }
    public nonisolated static var buildInfo: String { PIIRedactor.buildInfo }
    public var formattedSize: String { String(format: "%.1f MB", Double(totalBytes) / 1_000_000.0) }
    public var modelDirectory: URL { store.modelDirectory(size) }
    public var isInstalledOnDisk: Bool { Self.filesPresentOnDisk(store: store, size: size, variant: variant) }
    public var isLoaded: Bool { redactorBox.storage.withLock { $0.redactor != nil } }

    public func refreshInstallState(loadIfPresent: Bool = true) {
        guard status != .downloading else { return }
        guard isInstalledOnDisk else {
            clearTaskAndRedactor()
            status = .notDownloaded
            return
        }
        if isLoaded { status = .ready; return }
        guard loadIfPresent else { status = .installed; return }
        if status != .loading { loadInstalledModel() }
    }

    public func unloadModel() {
        guard status != .downloading else { return }
        clearTaskAndRedactor()
        status = isInstalledOnDisk ? .installed : .notDownloaded
    }

    @discardableResult
    public func unloadIfIdle(maxIdle: TimeInterval = 60) -> Bool {
        guard status == .ready else { return false }
        let shouldUnload = redactorBox.storage.withLock { s in
            s.redactor != nil && (s.lastUsed.map { Date().timeIntervalSince($0) >= maxIdle } ?? true)
        }
        guard shouldUnload else { return false }
        unloadModel()
        return true
    }

    public func downloadAndLoad() {
        guard status != .downloading else { return }
        let store = self.store, size = self.size, variant = self.variant
        runLoadTask(initialStatus: .downloading, errorPrefix: "", logSuccess: true) {
            let config = URLSessionConfiguration.ephemeral
            config.httpCookieStorage = nil; config.urlCache = nil
            config.timeoutIntervalForRequest = 30; config.timeoutIntervalForResource = 120
            let session = URLSession(configuration: config)
            defer { session.invalidateAndCancel() }
            return try await store.download(size, variant: variant, session: session)
        }
    }

    public func removeModel() {
        clearTaskAndRedactor()
        try? FileManager.default.removeItem(at: modelDirectory)
        status = .notDownloaded
    }

    public nonisolated func detectSpans(in text: String) throws(NeuralDetectionError) -> [NeuralSpan] {
        try Self.detectSpans(in: text, box: redactorBox)
    }

    private nonisolated static func detectSpans(in text: String, box: RedactorBox) throws(NeuralDetectionError) -> [NeuralSpan] {
        let (redactor, summary) = box.storage.withLock { state -> (PIIRedactor?, String) in
            if state.redactor != nil { state.lastUsed = Date() }
            return (state.redactor, state.statusSummary)
        }
        guard let redactor else { throw .modelNotLoaded(status: summary) }
        guard !text.utf8.dropFirst().isEmpty else { return [] }
        do {
            return try redactor.detect(text).compactMap { span in
                guard let kind = Self.aliasKind(for: span.label), text[span.range].count >= 2 else { return nil }
                return NeuralSpan(range: span.range, kind: kind)
            }
        } catch {
            throw .inferenceFailed(error.localizedDescription)
        }
    }

    public nonisolated static func aliasKind(for label: PIILabel) -> String? {
        switch label.family {
        case .person, .personL2: "PERSON"
        case .org: "ORG"
        case .phone: "PHONE"
        case .address: "ADDRESS"
        case .idNumber: "ID"
        case .financial: "FIN"
        case .dateOfBirth: "DOB"
        case .username: "USER"
        case .email: "EMAIL"
        case .secret, .url, .urlL2: nil
        }
    }

    private func clearTaskAndRedactor() {
        activeTask?.cancel()
        activeTask = nil
        redactorBox.storage.withLock { $0.redactor = nil; $0.lastUsed = nil }
    }

    private func loadInstalledModel() {
        let dir = modelDirectory
        runLoadTask(initialStatus: .loading, errorPrefix: "Model verification failed: ", logSuccess: false) { dir }
    }

    private func runLoadTask(
        initialStatus: Status,
        errorPrefix: String,
        logSuccess: Bool,
        resolveDir: @escaping @Sendable () async throws -> URL
    ) {
        activeTask?.cancel()
        status = initialStatus
        let size = self.size, variant = self.variant
        activeTask = Task { [weak self] in
            do {
                let dir = try await resolveDir()
                try Task.checkCancellation()
                let loaded = try await Self.makeRedactor(from: dir, size: size, variant: variant)
                try Task.checkCancellation()
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = loaded }
                self.status = .ready
                if logSuccess {
                    self.logger.notice("loaded NewmeanPII \(size.rawValue, privacy: .public) (\(variant.rawValue, privacy: .public), \(PIIRedactor.buildInfo, privacy: .public))")
                }
            } catch is CancellationError {
                return
            } catch {
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = nil }
                self.status = .failed("\(errorPrefix)\(error.localizedDescription)")
                self.logger.error("NewmeanPII load failed: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    private nonisolated static func makeRedactor(from dir: URL, size: PIISize, variant: PIIVariant) async throws -> PIIRedactor {
        try await PIIRedactor(
            size: size, variant: variant, sensitivity: 0, labels: trackedLabels, regex: false,
            keepEmoji: false, wholeWords: true, strictShortNames: false, allow: developerAllowList,
            listsId: "cloak-dev-v1", modelDirectory: dir
        )
    }

    private nonisolated static func filesPresentOnDisk(store: PIIModelStore, size: PIISize, variant: PIIVariant) -> Bool {
        let dir = store.modelDirectory(size), fm = FileManager.default
        return [PIIModelFile.tokenizer(size), PIIModelFile.model(size, variant)].allSatisfy { file in
            (try? fm.attributesOfItem(atPath: dir.appendingPathComponent(file.path).path)[.size] as? Int) == file.bytes
        }
    }
}
