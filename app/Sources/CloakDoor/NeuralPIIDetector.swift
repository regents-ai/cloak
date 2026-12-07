import CloakControl
import Foundation
import NewmeanPII
import Observation
import os
import Synchronization

/// A single entity span detected by the on-device neural PII model, mapped to a
/// `RedactionMap` alias namespace (`PERSON`, `ORG`, `PHONE`, `ADDRESS`, `ID`, `FIN`,
/// `DOB`, `USER`, or `EMAIL`).
public struct NeuralSpan: Sendable, Equatable {
    public let range: Range<String.Index>
    public let kind: String

    public init(range: Range<String.Index>, kind: String) {
        self.range = range
        self.kind = kind
    }
}

/// Why on-device neural PII inspection could not complete. Always distinct from
/// "inspection ran cleanly and found zero sensitive entities."
public enum NeuralDetectionError: Error, Equatable, Sendable {
    case modelNotLoaded(status: String)
    case inferenceFailed(String)

    public var userMessage: String {
        switch self {
        case .modelNotLoaded(let status):
            "Smart masking is unavailable (\(status))."
        case .inferenceFailed(let reason):
            "Smart masking failed (\(reason))."
        }
    }
}

/// Synchronous, thread-safe neural span detector injected into `RedactionMap` and
/// `PrivacyShield`. Throws `NeuralDetectionError` (or any inspection error) when
/// unavailable or failing so callers NEVER confuse an inspection failure with
/// "no PII found."
public typealias NeuralSpanDetector = @Sendable (String) throws -> [NeuralSpan]

/// Manages the optional on-device `NewmeanPII` (Apache-2.0, pure-C arm64 NEON)
/// neural NER model behind `PrivacyShield`.
///
/// Design invariants:
/// - **Zero silent downloads:** Model weights (~12.1 MB, SHA-256 verified against the
///   pinned pins in `NewmeanPII`) are NEVER downloaded automatically. The user explicitly
///   downloads or removes them from Connected Apps → Firewall.
/// - **Local Application Support storage:** Stored under
///   `~/Library/Application Support/Regents Cloak/models/newmean-pii/` rather than
///   `Caches/`, so macOS never evicts weights behind the user's back.
/// - **Strict separation from the secret check:** `.secret` and `.url` / `.urlL2` are
///   excluded so deterministic secret check hard-blocking stays authoritative and
///   API/documentation URLs are never mangled.
@MainActor
@Observable
public final class NeuralPIIManager {
    public enum Status: Equatable, Sendable {
        case notDownloaded
        /// Verified model files exist on disk, but the detector is toggled off and unloaded from RAM.
        case installed
        case downloading
        case loading
        case ready
        case failed(String)
    }

    public static let shared = NeuralPIIManager(
        directory: Places.support.appending(path: "models/newmean-pii", directoryHint: .isDirectory),
        size: .medium
    )

    /// Labels delegated to the neural model. Deliberately excludes `.secret` (handled by
    /// Cloak's fail-closed secret check) and `.url` / `.urlL2` (to preserve code/doc URLs).
    public static let trackedLabels: Set<PIILabel> = [
        .person, .personL2, .org, .phone, .address,
        .idNumber, .financial, .dateOfBirth, .username, .email,
    ]

    /// Curated developer, Apple, AI, and crypto identifiers suppressed from neural NER
    /// so technical coding prompts never over-redact standard tools or chains.
    public static let developerAllowList: [PIIAllowEntry] = [
        "Swift", "SwiftUI", "Apple", "macOS", "Xcode", "Metal", "MLX", "GGUF",
        "Rust", "Cargo", "Python", "TypeScript", "JavaScript", "React", "Solidity",
        "Ethereum", "Bitcoin", "Solana", "Base", "Tempo", "Arc", "USDC", "ETH", "ERC-20",
        "GitHub", "GitLab", "Docker", "Linux", "Postgres", "PostgreSQL", "Redis", "SQLite",
        "OpenAI", "Anthropic", "Claude", "Gemini", "Venice", "Boundless", "NEAR", "Tor",
        "Cloak", "Regents", "Regents Cloak", "Darkbloom", "Sparkle", "Stripe", "Circle",
        "Cloudflare", "Alloy", "Hugging Face", "Ollama", "LM Studio", "Grok Build", "Cursor", "Codex", "OpenCode", "Goose", "Hermes", "Prime Agent", "Aider", "Cline", "Roo Code", "Continue", "Zed", "Obsidian", "MCP",
    ]

    public let directory: URL
    public let size: PIISize
    public let variant: PIIVariant
    public private(set) var status: Status = .notDownloaded {
        didSet {
            redactorBox.storage.withLock { $0.statusSummary = Self.statusSummary(for: status) }
        }
    }

    private struct BoxState: @unchecked Sendable {
        var redactor: PIIRedactor?
        var statusSummary: String
        var lastUsed: Date?
    }

    private final class RedactorBox: Sendable {
        let storage: Mutex<BoxState>

        init(statusSummary: String) {
            self.storage = Mutex(BoxState(redactor: nil, statusSummary: statusSummary, lastUsed: nil))
        }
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

    /// Returns a `@Sendable` throwing span-detector closure referencing only the thread-safe
    /// in-memory model handle (safe to pass into background pipelines like `Door.Parts`).
    public var detector: NeuralSpanDetector {
        let box = redactorBox
        return { text in
            try Self.detectSpans(in: text, box: box)
        }
    }

    /// Exact total size of the pinned tokenizer + quantized model weights in bytes.
    public var totalBytes: Int {
        PIIModelFile.tokenizer(size).bytes + PIIModelFile.model(size, variant).bytes
    }

    /// Underlying `NewmeanPII` engine build description (e.g. SIMD architecture).
    public nonisolated static var buildInfo: String {
        PIIRedactor.buildInfo
    }

    /// Human-readable download footprint (e.g. `"12.1 MB"`).
    public var formattedSize: String {
        let mb = Double(totalBytes) / 1_000_000.0
        return String(format: "%.1f MB", mb)
    }

    /// Directory containing the verified tokenizer and weight file for `size`.
    public var modelDirectory: URL {
        store.modelDirectory(size)
    }

    /// True when the pinned model files already exist on disk at their expected byte sizes.
    public var isInstalledOnDisk: Bool {
        Self.filesPresentOnDisk(store: store, size: size, variant: variant)
    }

    /// True when the model is loaded in memory and actively scanning text.
    public var isLoaded: Bool {
        redactorBox.storage.withLock { $0.redactor != nil }
    }

    /// Checks disk locally (zero network calls) and loads the neural model into memory
    /// if already installed and `loadIfPresent == true`. Safe to call at launch or when
    /// toggling the setting on/off.
    public func refreshInstallState(loadIfPresent: Bool = true) {
        guard status != .downloading else { return }
        guard Self.filesPresentOnDisk(store: store, size: size, variant: variant) else {
            activeTask?.cancel()
            activeTask = nil
            redactorBox.storage.withLock { $0.redactor = nil }
            status = .notDownloaded
            return
        }
        if isLoaded {
            status = .ready
            return
        }
        guard loadIfPresent else {
            status = .installed
            return
        }
        if status != .loading {
            loadInstalledModel()
        }
    }

    /// Unloads the model from RAM while keeping verified weights on disk (used when the
    /// user toggles Smart masking off without deleting the downloaded model).
    public func unloadModel() {
        guard status != .downloading else { return }
        activeTask?.cancel()
        activeTask = nil
        redactorBox.storage.withLock {
            $0.redactor = nil
            $0.lastUsed = nil
        }
        status = Self.filesPresentOnDisk(store: store, size: size, variant: variant) ? .installed : .notDownloaded
    }

    /// Unloads the in-memory `NewmeanPII` model if it has been unused for at least `maxIdle` seconds.
    @discardableResult
    public func unloadIfIdle(maxIdle: TimeInterval = 60) -> Bool {
        guard status == .ready else { return false }
        let shouldUnload = redactorBox.storage.withLock { state -> Bool in
            guard state.redactor != nil else { return false }
            guard let last = state.lastUsed else { return true }
            return Date().timeIntervalSince(last) >= maxIdle
        }
        guard shouldUnload else { return false }
        unloadModel()
        return true
    }

    /// Explicitly downloads the pinned tokenizer + quantized weights (~12.1 MB) from
    /// Hugging Face with SHA-256 verification and loads the model into memory.
    public func downloadAndLoad() {
        guard status != .downloading else { return }
        activeTask?.cancel()
        status = .downloading
        let store = self.store
        let size = self.size
        let variant = self.variant
        activeTask = Task { [weak self] in
            let config = URLSessionConfiguration.ephemeral
            config.httpCookieStorage = nil
            config.urlCache = nil
            config.timeoutIntervalForRequest = 30
            config.timeoutIntervalForResource = 120
            let session = URLSession(configuration: config)
            defer { session.invalidateAndCancel() }
            do {
                let dir = try await store.download(size, variant: variant, session: session)
                try Task.checkCancellation()
                let loaded = try await Self.makeRedactor(from: dir, size: size, variant: variant)
                try Task.checkCancellation()
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = loaded }
                self.status = .ready
                self.logger.notice("loaded NewmeanPII \(size.rawValue, privacy: .public) (\(variant.rawValue, privacy: .public), \(PIIRedactor.buildInfo, privacy: .public))")
            } catch is CancellationError {
                return
            } catch {
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = nil }
                self.status = .failed(error.localizedDescription)
                self.logger.error("NewmeanPII download/load failed: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    /// Unloads the model from RAM and deletes its local weight files from disk.
    public func removeModel() {
        activeTask?.cancel()
        activeTask = nil
        redactorBox.storage.withLock { $0.redactor = nil }
        try? FileManager.default.removeItem(at: modelDirectory)
        status = .notDownloaded
    }

    /// Thread-safe synchronous span detection for `RedactionMap` and `PrivacyShield`.
    /// Runs 100% offline in C (arm64 NEON); throws `NeuralDetectionError` if the model
    /// is not loaded or if inference fails so callers never silently treat an error as "no PII."
    public nonisolated func detectSpans(in text: String) throws(NeuralDetectionError) -> [NeuralSpan] {
        try Self.detectSpans(in: text, box: redactorBox)
    }

    private nonisolated static func detectSpans(in text: String, box: RedactorBox) throws(NeuralDetectionError) -> [NeuralSpan] {
        let snapshot = box.storage.withLock { state -> (PIIRedactor?, String) in
            if state.redactor != nil { state.lastUsed = Date() }
            return (state.redactor, state.statusSummary)
        }
        guard let redactor = snapshot.0 else {
            throw .modelNotLoaded(status: snapshot.1)
        }
        guard !text.utf8.dropFirst().isEmpty else { return [] }
        do {
            let spans = try redactor.detect(text)
            var mapped: [NeuralSpan] = []
            mapped.reserveCapacity(spans.count)
            for span in spans {
                guard let kind = Self.aliasKind(for: span.label) else { continue }
                let slice = text[span.range]
                guard slice.count >= 2 else { continue }
                mapped.append(NeuralSpan(range: span.range, kind: kind))
            }
            return mapped
        } catch {
            throw .inferenceFailed(error.localizedDescription)
        }
    }

    /// Maps `NewmeanPII` labels into Cloak `RedactionMap` alias kinds.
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

    // MARK: - Internal helpers

    private func loadInstalledModel() {
        activeTask?.cancel()
        status = .loading
        let dir = modelDirectory
        let size = self.size
        let variant = self.variant
        activeTask = Task { [weak self] in
            do {
                let loaded = try await Self.makeRedactor(from: dir, size: size, variant: variant)
                try Task.checkCancellation()
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = loaded }
                self.status = .ready
            } catch is CancellationError {
                return
            } catch {
                guard let self else { return }
                self.redactorBox.storage.withLock { $0.redactor = nil }
                self.status = .failed("Model verification failed: \(error.localizedDescription)")
                self.logger.error("NewmeanPII load failed: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    private nonisolated static func makeRedactor(from dir: URL, size: PIISize, variant: PIIVariant) async throws -> PIIRedactor {
        try await PIIRedactor(
            size: size,
            variant: variant,
            sensitivity: 0,
            labels: trackedLabels,
            regex: false,
            keepEmoji: false,
            wholeWords: true,
            strictShortNames: false,
            allow: developerAllowList,
            listsId: "cloak-dev-v1",
            modelDirectory: dir
        )
    }

    private nonisolated static func filesPresentOnDisk(store: PIIModelStore, size: PIISize, variant: PIIVariant) -> Bool {
        let dir = store.modelDirectory(size)
        let fm = FileManager.default
        let files = [PIIModelFile.tokenizer(size), PIIModelFile.model(size, variant)]
        return files.allSatisfy { file in
            let url = dir.appendingPathComponent(file.path)
            guard let attrs = try? fm.attributesOfItem(atPath: url.path),
                let fileSize = attrs[.size] as? Int
            else { return false }
            return fileSize == file.bytes
        }
    }
}
