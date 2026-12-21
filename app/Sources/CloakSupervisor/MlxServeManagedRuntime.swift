import CloakControl
import CloakFFI
import CryptoKit
import Darwin
import Foundation
import os
import Synchronization

public enum ManagedMlxEnginePreference: String, CaseIterable, Identifiable, Codable, Sendable {
    case vmlxWorker = "vmlx_worker"
    case managedMlxServe = "managed_mlx_serve"

    public var id: Self { self }
    public var title: String {
        switch self {
        case .vmlxWorker: "vmlx-worker (Default)"
        case .managedMlxServe: "Managed mlx-serve (macOS 26.2+)"
        }
    }
}

public enum MlxServeManagedError: Error, LocalizedError, Equatable, Sendable {
    case unsupportedPlatform
    case packNotInstalled
    case pinVerificationFailed(String)
    case unsafePath(String)
    case memoryGovernorBusy(String)
    case memoryGovernorUnavailable(String)
    case portUnavailable
    case spawnFailed(String)
    case healthTimeout(String)
    case requestTooLong
    case clientError(Int, String)
    case invalidResponse(String)

    public var errorDescription: String? {
        switch self {
        case .unsupportedPlatform:
            "Managed mlx-serve requires Apple Silicon and macOS 26.2 or later (macOS 15–26.1 uses vmlx-worker)."
        case .packNotInstalled:
            "Install the SHA-256-verified mlx-serve runtime pack (mlx_serve) first."
        case .pinVerificationFailed(let d):
            "Refusing to launch mlx-serve: \(d)"
        case .unsafePath(let d):
            "Refusing to launch mlx-serve with unsafe path: \(d)"
        case .memoryGovernorBusy(let d):
            "Insufficient unified memory for mlx-serve: \(d)"
        case .memoryGovernorUnavailable(let d):
            "Memory coordinator unavailable: \(d)"
        case .portUnavailable:
            "Could not reserve an ephemeral 127.0.0.1 loopback port for mlx-serve."
        case .spawnFailed(let d):
            "Could not start sandboxed mlx-serve: \(d)"
        case .healthTimeout(let d):
            "Managed mlx-serve did not report /health 200 ready: \(d)"
        case .requestTooLong:
            "The prompt exceeds the local request size limit."
        case .clientError(let status, let detail):
            detail.isEmpty ? "Managed mlx-serve returned HTTP \(status)." : detail
        case .invalidResponse(let d):
            "Managed mlx-serve returned an invalid response: \(d)"
        }
    }
}

public enum MlxServeHealthProbe: Equatable, Sendable {
    case ready
    case loading
    case warming
    case failed(Int)
}

/// Watchdog P1-1 / P1-2 / P2-1 / P2-2 compliant macOS 26.2+ Seatbelt-confined runtime
/// for Cloak's optional `mlx_serve` runtime pack (repackaged from MIT `ddalcu/mlx-serve` `>= v26.12.4`).
public actor MlxServeManagedRuntime {
    /// Upstream release provenance pinned for Regents Developer-ID repackaging (`app/build.sh`).
    /// Distinct from Cloak's repackaged signed `archiveSHA256` and per-file `Manifest.Pin` digests.
    public static let minimumUpstreamVersion = "26.12.4"
    public static let upstreamAssetFilename = "mlx-serve-bin-macos-arm64.tar.gz"
    public static let upstreamArchiveURL = "https://github.com/ddalcu/mlx-serve/releases/download/v26.12.5/mlx-serve-bin-macos-arm64.tar.gz"
    public static let upstreamArchiveSHA256 = "b77d81c7a1411a1efc63414daf1037a3b2156b38789b9f624350e7483723cefa"
    public static let maxHealthBodyBytes = 64 * 1024

    public struct RuntimeSnapshot: Equatable, Sendable {
        public let modelID: String
        public let pid: Int32
        public let estimatedBytes: UInt64
        public let isLoading: Bool
        public let baseURL: URL?
    }

    public struct RunningTarget: Equatable, Sendable {
        internal let runID: UUID
        public let baseURL: URL
        public let servedModelID: String
        public let pid: Int32
        public let wasWarm: Bool

        public init(baseURL: URL, servedModelID: String, pid: Int32, wasWarm: Bool) {
            self.init(runID: UUID(), baseURL: baseURL, servedModelID: servedModelID, pid: pid, wasWarm: wasWarm)
        }

        internal init(runID: UUID, baseURL: URL, servedModelID: String, pid: Int32, wasWarm: Bool) {
            self.runID = runID; self.baseURL = baseURL; self.servedModelID = servedModelID; self.pid = pid; self.wasWarm = wasWarm
        }
    }

    public struct LaunchSpec: Equatable, Sendable {
        public let binaryURL: URL
        public let metallibURL: URL
        public let modelPath: URL
        public let modelID: String
        public let estimatedBytes: UInt64
        public let gpuCeilingGiB: Int
        public let port: UInt16
        public let tmpDir: URL
        public let allowLossyInt8Experts: Bool

        public init(
            binaryURL: URL,
            metallibURL: URL,
            modelPath: URL,
            modelID: String,
            estimatedBytes: UInt64,
            gpuCeilingGiB: Int = MacHardwareProfile.current.mlxServeGpuCeilingGiB,
            port: UInt16,
            tmpDir: URL,
            allowLossyInt8Experts: Bool = false
        ) {
            self.binaryURL = binaryURL
            self.metallibURL = metallibURL
            self.modelPath = modelPath
            self.modelID = modelID
            self.estimatedBytes = estimatedBytes
            self.gpuCeilingGiB = max(4, min(4096, gpuCeilingGiB))
            self.port = port
            self.tmpDir = tmpDir
            self.allowLossyInt8Experts = allowLossyInt8Experts
        }
    }

    private struct ActiveProcess {
        let id: UUID
        let process: Process
        let exitTask: Task<Int32, Never>
        let exitWatcher: Task<Void, Never>
        let modelID: String
        var servedModelID: String
        let modelPath: String
        let estimatedBytes: UInt64
        let baseURL: URL
        let tmpDir: URL
        var inFlightRequests: Int = 0
        var idleRestTask: Task<Void, Never>?
    }

    private struct PendingStart {
        let id: UUID
        let modelID: String
        let modelPath: String
        let task: Task<RunningTarget, any Error>
        var waiters: Int
    }

    public struct WorkPreemptionTarget: Codable, Equatable, Hashable, Sendable {
        public let kind: String
        public let leaseId: UInt64

        public init(kind: String, leaseId: UInt64) {
            self.kind = kind
            self.leaseId = leaseId
        }
    }

    public struct EvictedModelReservation: Codable, Equatable, Hashable, Sendable {
        public let kind: String
        public let modelId: String
        public let estimatedBytes: UInt64
    }

    public struct EvictedAuxiliaryReservation: Codable, Equatable, Hashable, Sendable {
        public let kind: String
        public let estimatedBytes: UInt64
    }

    public struct AdmissionEvictionPlan: Equatable, Sendable {
        public let evictModels: [EvictedModelReservation]
        public let evictAuxiliaries: [EvictedAuxiliaryReservation]
        public let preemptWorkLeases: [WorkPreemptionTarget]

        public var isEmpty: Bool {
            evictModels.isEmpty && evictAuxiliaries.isEmpty && preemptWorkLeases.isEmpty
        }

        public init(
            evictModels: [EvictedModelReservation] = [],
            evictAuxiliaries: [EvictedAuxiliaryReservation] = [],
            preemptWorkLeases: [WorkPreemptionTarget] = []
        ) {
            self.evictModels = evictModels
            self.evictAuxiliaries = evictAuxiliaries
            self.preemptWorkLeases = preemptWorkLeases
        }
    }

    private var active: ActiveProcess?
    private var pendingStart: PendingStart?
    private let governor: CloakFFIHandle?
    private let allowUngovernedForTesting: Bool
    private let restAfter: @Sendable () -> Duration?
    private let stateClock = Mutex<UInt64>(0)
    private var onStateChanged: (@MainActor @Sendable (UInt64, RuntimeSnapshot?) -> Void)?
    private var onExecuteAdmissionPlan: (@MainActor @Sendable (AdmissionEvictionPlan) async -> Bool)?
    private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "mlx-serve-managed")

    public init(
        memoryGovernor: CloakFFIHandle? = nil,
        allowUngovernedForTesting: Bool = false,
        restAfter: @escaping @Sendable () -> Duration? = { nil },
        onStateChanged: (@MainActor @Sendable (UInt64, RuntimeSnapshot?) -> Void)? = nil,
        onExecuteAdmissionPlan: (@MainActor @Sendable (AdmissionEvictionPlan) async -> Bool)? = nil
    ) {
        self.governor = memoryGovernor
        self.allowUngovernedForTesting = allowUngovernedForTesting
        self.restAfter = restAfter
        self.onStateChanged = onStateChanged
        self.onExecuteAdmissionPlan = onExecuteAdmissionPlan
    }

    public func setStateObserver(_ observer: (@MainActor @Sendable (UInt64, RuntimeSnapshot?) -> Void)?) {
        self.onStateChanged = observer
    }

    public func setAdmissionPlanObserver(_ observer: (@MainActor @Sendable (AdmissionEvictionPlan) async -> Bool)?) {
        self.onExecuteAdmissionPlan = observer
    }

    /// Advances the shared monotonic state generation so synchronous `@MainActor` clears
    /// (such as `unloadLocalModels()` / `shutDown()`) reject earlier out-of-order callbacks.
    public nonisolated func bumpStateGeneration() -> UInt64 {
        stateClock.withLock {
            $0 &+= 1
            return $0
        }
    }

    public var isActiveOrStarting: Bool {
        active != nil || pendingStart != nil
    }

    /// Model ID of the currently running (already launched) process, excluding any in-flight start.
    public var activeModelID: String? {
        active?.modelID
    }

    /// Model ID of an in-flight `pendingStart`, if any.
    public var pendingModelID: String? {
        pendingStart?.modelID
    }

    public var runningBaseURL: URL? {
        guard let active, active.process.isRunning else { return nil }
        return active.baseURL
    }

    public var currentSnapshot: RuntimeSnapshot? {
        guard let active, active.process.isRunning else { return nil }
        return RuntimeSnapshot(
            modelID: active.modelID,
            pid: active.process.processIdentifier,
            estimatedBytes: active.estimatedBytes,
            isLoading: false,
            baseURL: active.baseURL
        )
    }

    private func notifyState(_ snapshot: RuntimeSnapshot?) {
        guard let observer = onStateChanged else { return }
        let generation = bumpStateGeneration()
        Task { @MainActor in observer(generation, snapshot) }
    }

    /// Reserves an ephemeral TCP port bound strictly to `127.0.0.1`.
    public static func reserveLoopbackPort() -> UInt16? { VerifiedScriptEnvelope.reserveLoopbackPort() }

    /// Canonicalizes paths via Darwin `realpath` and rejects control/Seatbelt-syntax characters.
    public static func canonicalSafePath(_ url: URL) throws(MlxServeManagedError) -> String {
        let resolved: String
        if let ptr = Darwin.realpath(url.path, nil) {
            defer { free(ptr) }
            resolved = String(cString: ptr)
        } else {
            resolved = url.resolvingSymlinksInPath().standardizedFileURL.path
        }
        let unsafe = resolved.utf8.contains { $0 < 0x20 || $0 == 0x22 || $0 == 0x5C || $0 == 0x28 || $0 == 0x29 }
        guard resolved.hasPrefix("/"), !unsafe else {
            throw .unsafePath(url.path)
        }
        return resolved
    }

    /// Builds arguments for mlx-serve 26.12.4 and later with strict loopback, strict model IDs,
    /// RAM-only operation (`--recall`, `--lan-share`, and SSD persistence disabled), and GPU ceiling.
    public static func buildArguments(for spec: LaunchSpec) throws(MlxServeManagedError) -> [String] {
        let modelCanonical = try canonicalSafePath(spec.modelPath)
        guard !modelCanonical.hasPrefix("-") else { throw .unsafePath(modelCanonical) }
        return [
            "--serve",
            "--model", modelCanonical,
            "--host", "127.0.0.1",
            "--port", String(spec.port),
            "--strict-model-ids",
            "--gpu-ceiling-gib", String(max(4, min(4096, spec.gpuCeilingGiB))),
            "--max-resident-models", "1",
            "--log-file", "off",
            "--shutdown-persist-secs", "0",
        ]
    }

    /// Builds a strict Seatbelt profile denying all non-loopback networking, allowing loopback
    /// bind/accept solely on the ephemeral assigned port, blocking writes outside `/dev/null` and
    /// Cloak's `0700` temp directory, and denying reads of Cloak's entire Application Support directory
    /// plus `~/.ssh`, Keychains, `~/.aws`, `~/.gnupg`, `~/.kube`, and `~/.netrc` before narrowly
    /// re-allowing read access solely to `packDirectory`, `modelPath`, and `tmpDirectory`.
    public static func sandboxPolicy(
        packDirectory: URL,
        modelPath: URL,
        tmpDirectory: URL,
        port: UInt16,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
    ) throws(MlxServeManagedError) -> String {
        let pack = try canonicalSafePath(packDirectory)
        let model = try canonicalSafePath(modelPath)
        let tmp = try canonicalSafePath(tmpDirectory)
        let home = try canonicalSafePath(homeDirectory)
        let blockedReads = [
            "\(home)/Library/Application Support/Regents Cloak",
            "\(home)/.ssh",
            "\(home)/Library/Keychains",
            "\(home)/.aws",
            "\(home)/.gnupg",
            "\(home)/.kube",
            "\(home)/.netrc",
        ]
        var policy = "(version 1)(allow default)(deny network*)"
        policy += "(allow network-bind (local tcp \"localhost:\(port)\"))"
        policy += "(allow network-inbound (local tcp \"localhost:\(port)\"))"
        policy += "(allow network-outbound (remote tcp \"localhost:\(port)\"))"
        policy += "(deny file-write*)"
        policy += "(allow file-write* (literal \"/dev/null\") (subpath \"\(tmp)\"))"
        for sensitive in blockedReads {
            policy += "(deny file-read* (subpath \"\(sensitive)\"))"
        }
        policy += "(allow file-read* (subpath \"\(pack)\") (subpath \"\(model)\") (subpath \"\(tmp)\"))"
        return policy
    }

    /// Builds a sanitized offline environment stripping all proxy variables.
    public static func sanitizedEnvironment(tmpDirectory: URL) throws(MlxServeManagedError) -> [String: String] {
        let tmp = try canonicalSafePath(tmpDirectory)
        return [
            "HOME": tmp,
            "TMPDIR": tmp,
            "PATH": "/usr/bin:/bin",
            "HF_HUB_OFFLINE": "1",
            "TRANSFORMERS_OFFLINE": "1",
            "NO_PROXY": "127.0.0.1,::1",
            "no_proxy": "127.0.0.1,::1",
        ]
    }

    public static func verifyPinnedFile(at url: URL, expectedSHA256: String, label: String) throws(MlxServeManagedError) {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              attrs[.type] as? FileAttributeType == .typeRegular else {
            throw .pinVerificationFailed("\(label) is missing or not a regular file.")
        }
        guard let actual = PostQuantumReleaseSignature.sha256Hex(ofFileAt: url) else {
            throw .pinVerificationFailed("\(label) could not be opened for SHA-256 check.")
        }
        guard actual.caseInsensitiveCompare(expectedSHA256) == .orderedSame else {
            throw .pinVerificationFailed("\(label) SHA-256 mismatch (expected \(expectedSHA256.prefix(12)), got \(actual.prefix(12))).")
        }
    }

    private static func loopbackGet(baseURL: URL, path: String, session: URLSession?) async -> (Data, HTTPURLResponse)? {
        let ownSession = session == nil
        let client = session ?? URLSession.cloakEphemeralNoRedirect(requestTimeout: 2, resourceTimeout: 3, bypassProxies: true)
        defer { if ownSession { client.invalidateAndCancel() } }
        var req = URLRequest(url: baseURL.appending(path: path))
        req.httpMethod = "GET"
        return try? await client.cloakBoundedData(for: req, maxBytes: maxHealthBodyBytes)
    }

    /// Bounded `<= 64 KiB` `/health` check distinguishing `200 ok` from `503 loading`/`warming`.
    public static func probeHealth(baseURL: URL, session: URLSession? = nil) async -> MlxServeHealthProbe {
        guard let (data, http) = await loopbackGet(baseURL: baseURL, path: "health", session: session) else {
            return .failed(0)
        }
        let low = String(decoding: data, as: UTF8.self).lowercased()
        if http.statusCode == 200 { return .ready }
        if http.statusCode == 503 {
            if low.contains("loading") { return .loading }
            if low.contains("warming") { return .warming }
        }
        return .failed(http.statusCode)
    }

    /// Bounded `<= 64 KiB` `GET /v1/models` query resolving the exact served model ID that
    /// `mlx-serve --strict-model-ids` expects for completions on this ephemeral loopback instance.
    public static func discoverServedModelID(
        baseURL: URL,
        fallbackModelID: String,
        session: URLSession? = nil
    ) async -> String {
        guard let (data, http) = await loopbackGet(baseURL: baseURL, path: "v1/models", session: session),
              (200...299).contains(http.statusCode),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let items = root["data"] as? [[String: Any]] else {
            return fallbackModelID
        }
        for item in items {
            if let id = (item["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty {
                return id
            }
        }
        return fallbackModelID
    }

    /// Builds a bounded OpenAI chat-completions JSON payload from `LocalMessage`s, preserving
    /// multimodal images (up to 4 per user turn), reasoning traces, and tool call schemas.
    public static func buildChatPayload(
        messages: [LocalMessage],
        servedModelID: String,
        reasoningEffort: LocalReasoningEffort? = nil,
        toolsJSON: String? = nil,
        streaming: Bool
    ) -> Data? {
        let trimmedModel = servedModelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedModel.isEmpty, !messages.isEmpty else { return nil }
        let hasImages = messages.contains { !$0.images.isEmpty }
        let wireMessages: [[String: Any]] = messages.map { msg in
            var dict: [String: Any] = ["role": msg.role]
            if msg.role == "user", !msg.images.isEmpty {
                var parts: [[String: Any]] = [["type": "text", "text": msg.content]]
                for img in msg.images.prefix(4) {
                    parts.append(["type": "image_url", "image_url": ["url": "data:image/jpeg;base64,\(img.base64EncodedString())"]])
                }
                dict["content"] = parts
            } else {
                dict["content"] = msg.content
            }
            if msg.role == "assistant" {
                if let thinking = msg.thinking, !thinking.isEmpty { dict["reasoning_content"] = thinking }
                if !msg.toolCalls.isEmpty {
                    dict["tool_calls"] = msg.toolCalls.prefix(32).map { tc -> [String: Any] in
                        ["id": tc.id, "type": "function", "function": ["name": tc.name, "arguments": tc.argumentsJSON]]
                    }
                }
            }
            if msg.role == "tool", let tcID = msg.toolCallID, !tcID.isEmpty {
                dict["tool_call_id"] = tcID
            }
            return dict
        }
        var payload: [String: Any] = [
            "model": trimmedModel,
            "messages": wireMessages,
            "stream": streaming,
        ]
        if streaming {
            payload["stream_options"] = ["include_usage": true]
        }
        if let effort = reasoningEffort {
            payload["reasoning_effort"] = effort.rawValue
        }
        if let toolsJSON, !toolsJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let parsedTools = try? JSONSerialization.jsonObject(with: Data(toolsJSON.utf8)) as? [[String: Any]],
           !parsedTools.isEmpty {
            payload["tools"] = parsedTools
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes]) else {
            return nil
        }
        let maxBytes = hasImages ? LocalLlama.maxMultimodalRequest : LocalLlama.maxRequest
        return encoded.count <= maxBytes ? encoded : nil
    }

    /// Parses an OpenAI chat completion JSON object (or SSE-reconstructed completion) into `LocalAnswer`.
    public static func parseCompletion(_ raw: Data) -> LocalAnswer? {
        guard let root = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
              let first = (root["choices"] as? [[String: Any]])?.first,
              let msg = first["message"] as? [String: Any] else { return nil }
        let content = (msg["content"] as? String) ?? ""
        let thinking = (msg["reasoning_content"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let rawCalls = (msg["tool_calls"] as? [[String: Any]]) ?? []
        let calls: [LocalToolCall] = rawCalls.compactMap { tc in
            guard let id = tc["id"] as? String,
                  let fn = tc["function"] as? [String: Any],
                  let name = fn["name"] as? String else { return nil }
            let args = (fn["arguments"] as? String) ?? "{}"
            return LocalToolCall(id: id, name: name, argumentsJSON: args)
        }
        let finish = (first["finish_reason"] as? String) ?? (calls.isEmpty ? "stop" : "tool_calls")
        return LocalAnswer(text: content, thinking: thinking, finishReason: finish, toolCalls: calls)
    }

    /// Dispatches a strictly loopback, no-redirect, bounded SSE/JSON completion against a managed
    /// `mlx-serve` endpoint and validates `--strict-model-ids` model echo via Rust FFI.
    public static func completeLoopback(
        baseURL: URL,
        servedModelID: String,
        body: Data,
        allowTools: Bool,
        timeout: TimeInterval = 600,
        session: URLSession? = nil,
        onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> LocalAnswer {
        guard baseURL.scheme?.lowercased() == "http",
              baseURL.host() == "127.0.0.1" || baseURL.host() == "::1" else {
            throw MlxServeManagedError.unsafePath(baseURL.absoluteString)
        }
        var request = URLRequest(url: baseURL.appending(path: "v1/chat/completions"))
        request.httpMethod = "POST"
        request.timeoutInterval = timeout
        request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")

        let ownSession = session == nil
        let client = session ?? URLSession.cloakEphemeralNoRedirect(requestTimeout: timeout, resourceTimeout: timeout, bypassProxies: true)
        defer { if ownSession { client.invalidateAndCancel() } }

        let rawReply: Data
        if onPartial != nil {
            let outcome = try await client.cloakStreamOrBufferLoopback(
                for: request,
                model: servedModelID,
                allowTools: allowTools,
                onPartial: onPartial,
                nonHTTPError: { MlxServeManagedError.invalidResponse("non-HTTP response") }
            )
            try Task.checkCancellation()
            switch outcome {
            case .sseComplete(let json):
                rawReply = json
            case .buffered(let data, let http):
                rawReply = try Self.validateHTTPStatus(data: data, http: http)
            }
        } else {
            let (data, http): (Data, HTTPURLResponse)
            do {
                (data, http) = try await client.cloakBoundedData(for: request, maxBytes: CloakLoopbackStreamDelegate.maxBufferedBytes)
            } catch is CancellationError {
                throw CancellationError()
            } catch let urlErr as URLError where urlErr.code == .cancelled {
                throw CancellationError()
            } catch {
                throw MlxServeManagedError.invalidResponse(error.localizedDescription)
            }
            rawReply = try Self.validateHTTPStatus(data: data, http: http)
        }

        try Task.checkCancellation()
        struct Check: Encodable { let completionBase64, model: String; let textOnly, strictModelEcho: Bool }
        try CloakFFI.invokeVoid("local_server.validate_completion", params: Check(
            completionBase64: rawReply.base64EncodedString(),
            model: servedModelID,
            textOnly: !allowTools,
            strictModelEcho: true
        ))
        guard let answer = parseCompletion(rawReply) else {
            throw MlxServeManagedError.invalidResponse("missing choices[0].message in completion JSON")
        }
        return answer
    }

    private static func validateHTTPStatus(data: Data, http: HTTPURLResponse) throws -> Data {
        if http.statusCode == 413 { throw MlxServeManagedError.requestTooLong }
        if (400...499).contains(http.statusCode) {
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            let detail = ((root?["error"] as? [String: Any])?["message"] as? String)
                ?? (root?["error"] as? String)
                ?? (root?["message"] as? String)
                ?? String(String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines).prefix(400))
            throw MlxServeManagedError.clientError(http.statusCode, detail)
        }
        guard (200...299).contains(http.statusCode) else {
            throw MlxServeManagedError.invalidResponse("HTTP \(http.statusCode)")
        }
        return data
    }

    private func cancelPendingWaiter(id: UUID) {
        guard var pending = pendingStart, pending.id == id else { return }
        pending.waiters = max(0, pending.waiters - 1)
        if pending.waiters == 0 {
            pending.task.cancel()
            pendingStart = nil
        } else {
            pendingStart = pending
        }
    }

    /// Reuses an already-warm resident Seatbelt `mlx-serve` process for `(modelID, modelPath)` or
    /// serializes a verified cold launch under `MemoryGovernor` mutual exclusion.
    /// Re-validates actor state in a loop after every suspension point to prevent re-entrancy races.
    public func ensureRunning(
        manifest: Manifest,
        layout: Layout,
        modelPath: URL,
        modelID: String,
        estimatedBytes: UInt64,
        onHealthProgress: (@Sendable (MlxServeHealthProbe) -> Void)? = nil
    ) async throws -> RunningTarget {
        let canonicalModel = try Self.canonicalSafePath(modelPath)
        var unhealthyRunIDs: Set<UUID> = []

        while true {
            try Task.checkCancellation()

            if var pending = pendingStart {
                if pending.modelID == modelID && pending.modelPath == canonicalModel {
                    pending.waiters += 1
                    pendingStart = pending
                    let pendingID = pending.id
                    let pendingTask = pending.task
                    let target = try await withTaskCancellationHandler {
                        try await pendingTask.value
                    } onCancel: {
                        Task { await self.cancelPendingWaiter(id: pendingID) }
                    }
                    guard active?.id == target.runID, active?.process.isRunning == true else {
                        continue
                    }
                    return RunningTarget(
                        runID: target.runID,
                        baseURL: target.baseURL,
                        servedModelID: target.servedModelID,
                        pid: target.pid,
                        wasWarm: false
                    )
                }
                pendingStart = nil
                pending.task.cancel()
                _ = try? await pending.task.value
                continue
            }

            if let current = active, current.process.isRunning,
               current.modelID == modelID, current.modelPath == canonicalModel,
               !unhealthyRunIDs.contains(current.id) {
                let probedID = current.id
                let probedURL = current.baseURL
                let probe = await Self.probeHealth(baseURL: probedURL)
                if probe == .ready,
                   let live = active,
                   live.id == probedID,
                   live.process.isRunning,
                   pendingStart == nil {
                    return RunningTarget(
                        runID: live.id,
                        baseURL: live.baseURL,
                        servedModelID: live.servedModelID,
                        pid: live.process.processIdentifier,
                        wasWarm: true
                    )
                }
                if probe != .ready {
                    unhealthyRunIDs.insert(probedID)
                }
                continue
            }

            // No suspension point between the checks above and assigning `pendingStart`, so
            // Swift actor isolation prevents overwriting another caller's concurrent launch.
            let pendingID = UUID()
            let task = Task<RunningTarget, any Error> {
                let url = try await self.start(
                    manifest: manifest,
                    layout: layout,
                    modelPath: modelPath,
                    modelID: modelID,
                    estimatedBytes: estimatedBytes,
                    onHealthProgress: onHealthProgress
                )
                guard let cur = self.active, cur.baseURL == url, cur.process.isRunning else {
                    throw MlxServeManagedError.spawnFailed("managed mlx-serve stopped before accepting requests.")
                }
                return RunningTarget(
                    runID: cur.id,
                    baseURL: url,
                    servedModelID: cur.servedModelID,
                    pid: cur.process.processIdentifier,
                    wasWarm: false
                )
            }
            pendingStart = PendingStart(id: pendingID, modelID: modelID, modelPath: canonicalModel, task: task, waiters: 1)
            defer { if pendingStart?.id == pendingID { pendingStart = nil } }
            return try await withTaskCancellationHandler {
                try await task.value
            } onCancel: {
                Task { await self.cancelPendingWaiter(id: pendingID) }
            }
        }
    }

    /// Interactive streaming completion over the resident Seatbelt-confined `mlx-serve` instance.
    public func answer(
        _ messages: [LocalMessage],
        manifest: Manifest,
        layout: Layout,
        modelPath: URL,
        modelID: String,
        estimatedBytes: UInt64,
        reasoningEffort: LocalReasoningEffort? = nil,
        toolsJSON: String? = nil,
        onStage: (@Sendable (LocalAnswerStage) -> Void)? = nil,
        onPartial: (@Sendable (String) -> Void)? = nil
    ) async throws -> LocalAnswer {
        let target = try await ensureRunning(
            manifest: manifest,
            layout: layout,
            modelPath: modelPath,
            modelID: modelID,
            estimatedBytes: estimatedBytes,
            onHealthProgress: { probe in
                if probe == .loading || probe == .warming { onStage?(.startingModel) }
            }
        )
        try Task.checkCancellation()

        let hasTools: Bool = {
            guard let toolsJSON, !toolsJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let parsed = try? JSONSerialization.jsonObject(with: Data(toolsJSON.utf8)) as? [[String: Any]] else {
                return false
            }
            return !parsed.isEmpty
        }()
        guard let body = Self.buildChatPayload(
            messages: messages,
            servedModelID: target.servedModelID,
            reasoningEffort: reasoningEffort,
            toolsJSON: toolsJSON,
            streaming: onPartial != nil
        ) else {
            throw MlxServeManagedError.requestTooLong
        }

        let runID = target.runID
        guard active?.id == runID, active?.process.isRunning == true else {
            throw MlxServeManagedError.spawnFailed("managed mlx-serve stopped before dispatching request.")
        }

        // Cancel idleRestTask atomically with acquiring the in-flight slot so early cancellation
        // or requestTooLong validation above can never leak an unarmed idleRestTask.
        active?.idleRestTask?.cancel()
        active?.idleRestTask = nil
        active?.inFlightRequests += 1
        var releasedInFlight = false
        func releaseInFlight(rearmIdleRest: Bool) {
            guard !releasedInFlight else { return }
            releasedInFlight = true
            guard active?.id == runID else { return }
            active?.inFlightRequests = max(0, (active?.inFlightRequests ?? 1) - 1)
            if rearmIdleRest, active?.inFlightRequests == 0 {
                scheduleIdleRest(for: runID)
            }
        }
        defer { releaseInFlight(rearmIdleRest: true) }

        onStage?(.answering)

        do {
            return try await Self.completeLoopback(
                baseURL: target.baseURL,
                servedModelID: target.servedModelID,
                body: body,
                allowTools: hasTools,
                onPartial: onPartial
            )
        } catch is CancellationError {
            // Decrement in-flight BEFORE post-cancel quiescence verification so concurrent active
            // requests are never torn down out from under another caller.
            releaseInFlight(rearmIdleRest: false)
            await Task { await self.confirmQuiescentAfterCancel(runID: runID, baseURL: target.baseURL) }.value
            throw CancellationError()
        }
    }

    public func start(
        manifest: Manifest,
        layout: Layout,
        modelPath: URL,
        modelID: String,
        estimatedBytes: UInt64,
        onHealthProgress: (@Sendable (MlxServeHealthProbe) -> Void)? = nil
    ) async throws -> URL {
        guard MacHardwareProfile.supportsManagedMlxServe else { throw MlxServeManagedError.unsupportedPlatform }
        guard let binPin = manifest.pin(for: .mlxServeBinary),
              let metallibPin = manifest.pin(for: .mlxServeMetallib) else {
            throw MlxServeManagedError.packNotInstalled
        }
        let binaryURL = layout.url(binPin)
        let metallibURL = layout.url(metallibPin)
        try Self.verifyPinnedFile(at: binaryURL, expectedSHA256: binPin.sha256, label: "mlx-serve")
        try Self.verifyPinnedFile(at: metallibURL, expectedSHA256: metallibPin.sha256, label: "mlx.metallib")

        await stopActiveProcess()
        try Task.checkCancellation()

        var acquiredLeaseId: UInt64?
        if let governor {
            struct AcquireReq: Encodable { let kind, modelId: String; let estimatedBytes: UInt64 }
            struct AbortReq: Encodable { let kind: String; let leaseId: UInt64 }
            struct RestoreReq: Encodable { let heavy: [EvictedModelReservation]; let auxiliaries: [EvictedAuxiliaryReservation] }
            struct AcquireRes: Decodable {
                let leaseId: UInt64?
                let blockedByInFlight: String?
                let awaitingWorkPreemption: Bool?
                let evictModelReservations: [EvictedModelReservation]?
                let evictAuxiliaryReservations: [EvictedAuxiliaryReservation]?
                let preemptWorkLeaseTokens: [WorkPreemptionTarget]?
            }
            let callAcquire: () throws -> AcquireRes = {
                do { return try governor.call("acquire_heavy", params: AcquireReq(kind: "localChat", modelId: modelID, estimatedBytes: estimatedBytes)) }
                catch { throw MlxServeManagedError.memoryGovernorUnavailable(error.localizedDescription) }
            }
            let executeOrRollback: (AdmissionEvictionPlan) async throws -> Bool = { evictionPlan in
                guard !evictionPlan.isEmpty else { return true }
                guard let observer = self.onExecuteAdmissionPlan else {
                    for t in evictionPlan.preemptWorkLeases { let _: [String: Bool]? = try? governor.call("abort_work_lease_preemption", params: AbortReq(kind: t.kind, leaseId: t.leaseId)) }
                    if !evictionPlan.evictModels.isEmpty || !evictionPlan.evictAuxiliaries.isEmpty {
                        let _: [String: Bool]? = try? governor.call("restore_unconfirmed_evictions", params: RestoreReq(heavy: evictionPlan.evictModels, auxiliaries: evictionPlan.evictAuxiliaries))
                    }
                    return false
                }
                let ok = await observer(evictionPlan)
                if !ok || Task.isCancelled {
                    for t in evictionPlan.preemptWorkLeases { let _: [String: Bool]? = try? governor.call("abort_work_lease_preemption", params: AbortReq(kind: t.kind, leaseId: t.leaseId)) }
                    return false
                }
                return true
            }
            var plan = try callAcquire()
            if plan.awaitingWorkPreemption == true {
                let pendingEvictions = AdmissionEvictionPlan(
                    evictModels: plan.evictModelReservations ?? [],
                    evictAuxiliaries: plan.evictAuxiliaryReservations ?? [],
                    preemptWorkLeases: plan.preemptWorkLeaseTokens ?? []
                )
                guard try await executeOrRollback(pendingEvictions) else {
                    try Task.checkCancellation()
                    throw MlxServeManagedError.memoryGovernorBusy("Required unload or background shutdown was not confirmed before loading \(modelID).")
                }
                plan = try callAcquire()
            }
            if plan.awaitingWorkPreemption == true || plan.blockedByInFlight != nil {
                throw MlxServeManagedError.memoryGovernorBusy(plan.blockedByInFlight ?? "active workload")
            }
            guard let leaseId = plan.leaseId, leaseId > 0 else {
                throw MlxServeManagedError.memoryGovernorUnavailable("Memory coordinator returned an invalid heavy lease token.")
            }
            acquiredLeaseId = leaseId
            let postEvictions = AdmissionEvictionPlan(
                evictModels: plan.evictModelReservations ?? [],
                evictAuxiliaries: plan.evictAuxiliaryReservations ?? [],
                preemptWorkLeases: plan.preemptWorkLeaseTokens ?? []
            )
            if !postEvictions.isEmpty {
                let confirmed = try await executeOrRollback(postEvictions)
                if !confirmed {
                    releaseGovernorOnEarlyFailure(modelID: modelID, leaseId: leaseId)
                    acquiredLeaseId = nil
                    try Task.checkCancellation()
                    throw MlxServeManagedError.memoryGovernorBusy("Required memory eviction could not be confirmed before loading \(modelID).")
                }
            }
        } else if !allowUngovernedForTesting {
            throw MlxServeManagedError.memoryGovernorUnavailable(
                "Memory governor handle is not initialized."
            )
        }

        notifyState(RuntimeSnapshot(modelID: modelID, pid: 0, estimatedBytes: estimatedBytes, isLoading: true, baseURL: nil))

        let tmpDir = layout.runtimePacksRoot.appending(path: "mlx_serve/.run-\(UUID().uuidString.prefix(8))")
        var tmpDirCreated = false
        var launched = false
        defer {
            if !launched {
                if tmpDirCreated { try? FileManager.default.removeItem(at: tmpDir) }
                notifyState(nil)
                releaseGovernorOnEarlyFailure(modelID: modelID, leaseId: acquiredLeaseId)
            }
        }
        do {
            try Places.makeOwnerOnly(tmpDir)
            tmpDirCreated = true
        } catch {
            throw MlxServeManagedError.spawnFailed(error.localizedDescription)
        }

        guard let port = Self.reserveLoopbackPort() else {
            throw MlxServeManagedError.portUnavailable
        }

        let spec = LaunchSpec(
            binaryURL: binaryURL, metallibURL: metallibURL, modelPath: modelPath,
            modelID: modelID, estimatedBytes: estimatedBytes, port: port, tmpDir: tmpDir
        )
        let packDir = binaryURL.deletingLastPathComponent()
        let args = try Self.buildArguments(for: spec)
        let policy = try Self.sandboxPolicy(packDirectory: packDir, modelPath: modelPath, tmpDirectory: tmpDir, port: port)
        let env = try Self.sanitizedEnvironment(tmpDirectory: tmpDir)
        let binCanonical = try Self.canonicalSafePath(binaryURL)
        let modelCanonical = try Self.canonicalSafePath(modelPath)

        try Task.checkCancellation()

        let process = Process()
        let (exits, exitCont) = AsyncStream.makeStream(of: Int32.self)
        process.terminationHandler = { proc in
            exitCont.yield(proc.terminationStatus)
            exitCont.finish()
        }
        process.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        process.arguments = ["-p", policy, binCanonical] + args
        process.environment = env
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
        } catch {
            exitCont.finish()
            throw MlxServeManagedError.spawnFailed(error.localizedDescription)
        }
        launched = true

        let exitTask = Task<Int32, Never> {
            var code: Int32 = -1
            for await status in exits { code = status }
            return code
        }
        let runID = UUID()
        let exitWatcher = Task { [weak self] in
            _ = await exitTask.value
            await self?.handleUnexpectedExit(id: runID)
        }
        let baseURL = URL(string: "http://127.0.0.1:\(port)")!
        active = ActiveProcess(
            id: runID,
            process: process,
            exitTask: exitTask,
            exitWatcher: exitWatcher,
            modelID: modelID,
            servedModelID: modelID,
            modelPath: modelCanonical,
            estimatedBytes: estimatedBytes,
            baseURL: baseURL,
            tmpDir: tmpDir
        )

        let deadline = ContinuousClock.now + .seconds(120)
        var lastProbe: MlxServeHealthProbe = .loading
        while ContinuousClock.now < deadline {
            if Task.isCancelled || !process.isRunning {
                await stopActiveProcess()
                try Task.checkCancellation()
                throw MlxServeManagedError.spawnFailed("mlx-serve exited before becoming ready (status \(process.terminationStatus)).")
            }
            let probe = await Self.probeHealth(baseURL: baseURL)
            lastProbe = probe
            onHealthProgress?(probe)
            if probe == .ready {
                let served = await Self.discoverServedModelID(baseURL: baseURL, fallbackModelID: modelID)
                if active?.id == runID {
                    active?.servedModelID = served
                    notifyState(RuntimeSnapshot(
                        modelID: modelID,
                        pid: process.processIdentifier,
                        estimatedBytes: estimatedBytes,
                        isLoading: false,
                        baseURL: baseURL
                    ))
                    scheduleIdleRest(for: runID)
                }
                logger.notice("managed Seatbelt mlx-serve ready on 127.0.0.1:\(port, privacy: .public) (model=\(served, privacy: .public))")
                return baseURL
            }
            try? await Task.sleep(for: .milliseconds(250))
        }
        await stopActiveProcess()
        throw MlxServeManagedError.healthTimeout(String(describing: lastProbe))
    }

    /// 4-state cancellation holding the `MemoryGovernor` heavy lease until any in-flight start
    /// settles and process termination confirms GPU compute quiescence (`SIGTERM` + 2s `SIGKILL`).
    public func stop() async {
        if let pending = pendingStart {
            pendingStart = nil
            pending.task.cancel()
            _ = try? await pending.task.value
        }
        await stopActiveProcess()
    }

    /// Waits up to `timeout` for `exitTask` inside non-cancelled unstructured tasks so caller
    /// cancellation never turns graceful `SIGTERM` teardown into a 100%-CPU busy-spin and a hung
    /// process never blocks `SIGKILL` escalation.
    public static func waitForExitOrTimeout(
        exitTask: Task<Int32, Never>,
        timeout: Duration = .seconds(2)
    ) async -> Bool {
        await withCheckedContinuation { continuation in
            let box = Mutex<CheckedContinuation<Bool, Never>?>(continuation)
            let finish: @Sendable (Bool) -> Void = { exited in
                let cont = box.withLock { c -> CheckedContinuation<Bool, Never>? in
                    let current = c
                    c = nil
                    return current
                }
                cont?.resume(returning: exited)
            }
            let timer = Task {
                do { try await Task.sleep(for: timeout) } catch { return }
                finish(false)
            }
            Task {
                _ = await exitTask.value
                timer.cancel()
                finish(true)
            }
        }
    }

    private func stopActiveProcess() async {
        guard let current = active else {
            notifyState(nil)
            return
        }
        active = nil
        current.idleRestTask?.cancel()
        current.exitWatcher.cancel()
        advanceGovernorCancel(modelID: current.modelID, phase: "requested", begin: true)
        advanceGovernorCancel(modelID: current.modelID, phase: "transportClosed", begin: false)
        if current.process.isRunning {
            current.process.terminate()
            advanceGovernorCancel(modelID: current.modelID, phase: "engineAcknowledged", begin: false)
            let exitedGracefully = await Self.waitForExitOrTimeout(exitTask: current.exitTask, timeout: .seconds(2))
            if !exitedGracefully && current.process.isRunning {
                kill(current.process.processIdentifier, SIGKILL)
            }
            _ = await current.exitTask.value
        }
        advanceGovernorCancel(modelID: current.modelID, phase: "computeQuiescent", begin: false)
        try? FileManager.default.removeItem(at: current.tmpDir)
        notifyState(nil)
    }

    private func handleUnexpectedExit(id: UUID) {
        guard let current = active, current.id == id else { return }
        active = nil
        current.idleRestTask?.cancel()
        advanceGovernorCancel(modelID: current.modelID, phase: "requested", begin: true)
        advanceGovernorCancel(modelID: current.modelID, phase: "computeQuiescent", begin: false)
        try? FileManager.default.removeItem(at: current.tmpDir)
        notifyState(nil)
        logger.warning("managed Seatbelt mlx-serve exited unexpectedly (model=\(current.modelID, privacy: .public))")
    }

    private func confirmQuiescentAfterCancel(runID: UUID, baseURL: URL) async {
        guard active?.id == runID, (active?.inFlightRequests ?? 0) == 0 else { return }
        for _ in 0..<3 {
            if await Self.probeHealth(baseURL: baseURL) == .ready {
                if active?.id == runID, (active?.inFlightRequests ?? 0) == 0 {
                    scheduleIdleRest(for: runID)
                }
                return
            }
            guard active?.id == runID, (active?.inFlightRequests ?? 0) == 0 else { return }
            try? await Task.sleep(for: .milliseconds(200))
        }
        if active?.id == runID, (active?.inFlightRequests ?? 0) == 0 {
            logger.warning("managed mlx-serve remained unresponsive after cancellation; recycling process to enforce GPU quiescence")
            await stopActiveProcess()
        }
    }

    private func scheduleIdleRest(for runID: UUID) {
        guard let delay = restAfter(), delay > .zero, active?.id == runID, active?.inFlightRequests == 0 else { return }
        active?.idleRestTask?.cancel()
        active?.idleRestTask = Task { [weak self] in
            do { try await Task.sleep(for: delay) } catch { return }
            await self?.restIfIdle(id: runID)
        }
    }

    private func restIfIdle(id: UUID) async {
        guard let current = active, current.id == id, current.inFlightRequests == 0 else { return }
        logger.info("managed Seatbelt mlx-serve rested after idle timeout to free unified memory")
        await stopActiveProcess()
    }

    private func callGovernor(_ op: String, modelID: String, phase: String? = nil) {
        guard let governor else { return }
        struct GovReq: Encodable { let kind = "localChat", modelId: String; let phase: String? }
        let _: [String: Bool]? = try? governor.call(op, params: GovReq(modelId: modelID, phase: phase))
    }

    private func releaseGovernorOnEarlyFailure(modelID: String, leaseId: UInt64?) {
        guard let governor else { return }
        struct ReleaseReq: Encodable {
            let kind = "localChat"
            let modelId: String
            let leaseId: UInt64?
        }
        let _: [String: Bool]? = try? governor.call(
            "release_heavy",
            params: ReleaseReq(modelId: modelID, leaseId: leaseId)
        )
    }

    private func advanceGovernorCancel(modelID: String, phase: String, begin: Bool) {
        callGovernor(begin ? "begin_cancel" : "advance_cancel_phase", modelID: modelID, phase: begin ? nil : phase)
    }
}
