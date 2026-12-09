import CryptoKit
import Darwin
import Foundation
import ImageIO
import os
import Synchronization
import UniformTypeIdentifiers

public struct PhoneScreenshotFolder: Identifiable, Sendable {
    public let id, name: String
    public let url: URL
    let identity: ApprovedCollectionDirectory.Identity

    public init?(path: String, scope: String) {
        guard let root = try? ApprovedCollectionDirectory(URL(filePath: path)) else { return nil }
        identity = root.identity; url = root.url; name = url.lastPathComponent
        let parts = [scope, url.path, String(root.identity.device), String(root.identity.inode)]
        id = SHA256.hash(data: Data(parts.joined(separator: "\0").utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

@MainActor public final class PhoneScreenshotHost {
    private struct Request: Decodable { let ticket, operation: String; let searchID, folderID, resultID, query: String? }
    private struct Delivery: Decodable { let epoch: String; let shared: [String]; let request: Request? }
    private struct Response: Encodable {
        let code: Int; var body: Data?; var jpeg: Bool?
        static func json(_ value: Any, code: Int = 200) throws -> Self { Self(code: code, body: try JSONSerialization.data(withJSONObject: value)) }
    }
    private struct Reply: Encodable { let command = "screens-reply"; let id: String; let response: Response }
    private struct Share: Encodable { let command = "share-folder"; let id, folderID: String; let shared: Bool }
    private struct CompanionRequest: Decodable {
        let ticket, operation: String
        let chatTurn: CloakRemoteChatTurnRequest?
        let controlApps: CloakControlAppsRequest?
        let controlEarn: CloakControlEarnRequest?
        let controlSecurityProfile: CloakControlSecurityProfileRequest?
        let controlTaskmarket: CloakControlTaskmarketRequest?
        let controlTaskmarketTaskAction: CloakControlTaskmarketTaskActionRequest?
        let controlTaskmarketTasks: CloakControlTaskmarketTasksRequest?
        let yieldDarkbloom: Bool?
    }
    private struct CompanionDelivery: Decodable { let epoch: String; let shared: [String]; let request: CompanionRequest? }
    private struct CompanionResponsePayload: Encodable { let code: Int; var body: Data? }
    private struct CompanionReply: Encodable { let command = "companion-reply"; let id: String; let companionResponse: CompanionResponsePayload }
    private struct WalletSummaryPush: Encodable { let command = "wallets-summary-set"; let walletSummary: CloakCompanionWalletsSummary }
    private struct ApprovalCreateCommand: Encodable { let command = "approval-create"; let approval: CloakRemoteApprovalCreateInput }
    private struct GuardianSetCommand: Encodable { let command = "vault-guardian-set"; let guardianBundle: CloakGuardianBundle }
    private struct Search {
        let id, folderID, query: String; let worker: LocalMediaSearch
        var hits: [(String, LocalMediaMatch)] = []; var phase = "searching"; var error: String?
    }

    private let helper: PhoneHelper
    private let pack: URL
    private let index = LocalMediaSearch.Index()
    private let folders: @MainActor () -> [PhoneScreenshotFolder]
    public var walletSummaryProvider: (@MainActor () async -> CloakCompanionWalletsSummary?)?
    public var remoteChatTurnHandler: (@MainActor (CloakRemoteChatTurnRequest, [PhoneScreenshotFolder]) async throws -> CloakRemoteChatTurnResponse)?
    public var remoteChatStreamHandler: (@MainActor (CloakRemoteChatTurnRequest, [PhoneScreenshotFolder], @escaping @Sendable (String) -> Void) async throws -> CloakRemoteChatTurnResponse)?
    public var meshModelsProvider: (@MainActor () async -> Data?)?
    public var meshEmbeddingsHandler: (@MainActor (Data) async throws -> Data)?
    public var meshDecisionsHandler: (@MainActor (Data, Bool) async throws -> Data)?
    public var onMeshDarkbloomYield: (@MainActor (Bool) -> Void)?
    public var controlStatusProvider: (@MainActor () -> CloakCompanionControlStatus?)?
    public var controlAppsHandler: (@MainActor (Bool) -> CloakCompanionControlStatus?)?
    public var controlEarnHandler: (@MainActor (CloakControlEarnRequest) async -> Result<CloakCompanionControlStatus, CloakControlRejection>)?
    public var controlTaskmarketHandler: (@MainActor (CloakControlTaskmarketRequest) async -> Result<CloakCompanionControlStatus, CloakControlRejection>)?
    public var controlTaskmarketTaskActionHandler: (@MainActor (CloakControlTaskmarketTaskActionRequest) async -> Result<CloakCompanionControlStatus, CloakControlRejection>)?
    public var controlTaskmarketTasksHandler: (@MainActor (CloakControlTaskmarketTasksRequest) async -> Result<CloakTaskmarketTasksPage, CloakControlRejection>)?
    public var controlSecurityProfileHandler: (@MainActor (SecurityProfile) -> CloakCompanionControlStatus?)?
    public var onCompanionWake: (@MainActor () -> Void)?
    private let logger = Logger(subsystem: "sh.regents.cloak.companion", category: "host")
    private var epoch = "", draining = false, notified = false
    private var search: Search?
    private var lastSharedIDs: Set<String> = []
    private var activeCompanionTasks: [String: Task<Void, Never>] = [:]

    public init(helper: URL, store: URL, key: Data, pack: URL = LocalMediaSearch.pack, folders: @escaping @MainActor () -> [PhoneScreenshotFolder]) {
        self.helper = PhoneHelper(executable: helper, storage: store, key: key); self.pack = pack; self.folders = folders
    }

    public func command<T: Encodable & Sendable>(_ request: T) async throws -> Data {
        try await helper.command(request) { [weak self] in Task { @MainActor in await self?.drain() } }
    }

    public func share(folder id: String, with pair: String, enabled: Bool) async throws {
        if enabled && !folders().contains(where: { $0.id == id }) { throw CocoaError(.fileReadNoPermission) }
        if !enabled { lastSharedIDs.remove(id) }
        _ = try await command(Share(id: pair, folderID: id, shared: enabled))
    }

    public func publishWalletSummary(_ summary: CloakCompanionWalletsSummary) async throws {
        _ = try CloakCompanionRedactor.validatedSummaryData(summary)
        _ = try await command(WalletSummaryPush(walletSummary: summary))
    }

    public func createApproval(_ input: CloakRemoteApprovalCreateInput) async throws -> CloakRemoteApprovalRequest {
        try JSONDecoder().decode(CloakRemoteApprovalRequest.self, from: try await command(ApprovalCreateCommand(approval: input)))
    }

    public func cancelApproval(id: UUID) async throws {
        _ = try await command(["command": "approval-cancel", "id": id.uuidString.lowercased()])
    }

    public func stageGuardianBundle(_ bundle: CloakGuardianBundle) async throws {
        try CloakGuardianBuilder.verifyIntegrity(bundle)
        _ = try await command(GuardianSetCommand(guardianBundle: bundle))
    }

    public func clearGuardianBundle() async throws { _ = try await command(["command": "vault-guardian-clear"]) }

    private static let concurrentCompanionOps: Set<String> = [
        "chat-turn", "chat-stream", "mesh-embeddings", "mesh-decisions", "mesh-systemone",
    ]

    private func drain() async {
        notified = true
        guard !draining else { return }
        draining = true; defer { draining = false }
        do {
            while notified {
                notified = false; onCompanionWake?()
                let delivery = try JSONDecoder().decode(Delivery.self, from: try await command(["command": "screens-next"]))
                lastSharedIDs = Set(delivery.shared)
                if epoch != delivery.epoch {
                    epoch = delivery.epoch; search?.worker.cancel(); search = nil; index.clear()
                }
                if let request = delivery.request {
                    let response = (try? await handle(request, shared: delivery.shared)) ?? Response(code: 500)
                    _ = try await command(Reply(id: request.ticket, response: response)); notified = true
                }
                let compRaw = try await command(["command": "companion-next"])
                let compDelivery = try JSONDecoder().decode(CompanionDelivery.self, from: compRaw)
                if let compReq = compDelivery.request {
                    let rawPayload = Self.extractRawPayload(from: compRaw)
                    if Self.concurrentCompanionOps.contains(compReq.operation) {
                        // Dispatch long-running inference/mesh turns asynchronously so fast control
                        // commands (especially emergency `control-security-profile` lockdown) are never
                        // head-of-line blocked behind a streaming local generation.
                        let ticket = compReq.ticket
                        let shared = compDelivery.shared
                        let task = Task { @MainActor [weak self] in
                            guard let self else { return }
                            defer { self.activeCompanionTasks.removeValue(forKey: ticket) }
                            let compResp = await self.handleCompanion(compReq, shared: shared, rawPayload: rawPayload)
                            do {
                                _ = try await self.command(CompanionReply(id: ticket, companionResponse: compResp))
                            } catch {
                                self.logger.error("companion reply failed for \(compReq.operation, privacy: .public): \(error.localizedDescription, privacy: .public)")
                            }
                        }
                        activeCompanionTasks[ticket]?.cancel()
                        activeCompanionTasks[ticket] = task
                        notified = true
                    } else {
                        let compResp = await handleCompanion(compReq, shared: compDelivery.shared, rawPayload: rawPayload)
                        _ = try await command(CompanionReply(id: compReq.ticket, companionResponse: compResp)); notified = true
                    }
                }
            }
        } catch {
            logger.error("companion drain failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    private static func extractRawPayload(from delivery: Data) -> Data? {
        guard let root = try? JSONSerialization.jsonObject(with: delivery) as? [String: Any],
              let req = root["request"] as? [String: Any],
              let payload = req["rawPayload"], !(payload is NSNull) else { return nil }
        return try? JSONSerialization.data(withJSONObject: payload, options: [.withoutEscapingSlashes])
    }

    private func handleCompanion(_ request: CompanionRequest, shared: [String], rawPayload: Data?) async -> CompanionResponsePayload {
        switch request.operation {
        case "wallets-summary":
            guard let summary = await walletSummaryProvider?(),
                  let data = try? CloakCompanionRedactor.validatedSummaryData(summary) else { return CompanionResponsePayload(code: 503) }
            return CompanionResponsePayload(code: 200, body: data)
        case "chat-turn", "chat-stream":
            guard let turn = request.chatTurn, (remoteChatStreamHandler != nil || remoteChatTurnHandler != nil) else { return CompanionResponsePayload(code: 503) }
            guard let authorized = CloakRemoteChatPolicy.authorizeFolders(
                requestedIDs: turn.sharedFolderIDs ?? [], sharedIDs: shared, approvedFolders: folders())
            else { return CompanionResponsePayload(code: 403) }
            onMeshDarkbloomYield?(true); defer { onMeshDarkbloomYield?(false) }
            do {
                let reply: CloakRemoteChatTurnResponse
                if request.operation == "chat-stream", let streamHandler = remoteChatStreamHandler {
                    let (deltas, yieldDelta) = AsyncStream.makeStream(of: String.self)
                    let ticket = request.ticket, helperRef = helper
                    let consumer = Task {
                        struct Chunk: Encodable { let command = "companion-stream-chunk"; let id, text: String }
                        struct Ack: Decodable { let ok: Bool }
                        for await delta in deltas {
                            guard !delta.isEmpty, !CloakCompanionRedactor.containsForbiddenLeak(delta) else { continue }
                            if let raw = try? await helperRef.command(Chunk(id: ticket, text: delta), wake: {}),
                               let ack = try? JSONDecoder().decode(Ack.self, from: raw), !ack.ok { break }
                        }
                    }
                    defer { yieldDelta.finish() }
                    reply = try await streamHandler(turn, authorized) { delta in yieldDelta.yield(delta) }
                    yieldDelta.finish()
                    await consumer.value
                } else if let turnHandler = remoteChatTurnHandler {
                    reply = try await turnHandler(turn, authorized)
                } else {
                    reply = try await remoteChatStreamHandler!(turn, authorized, { _ in })
                }
                return CompanionResponsePayload(code: 200, body: try JSONEncoder().encode(reply))
            } catch {
                let msg = (error as? LocalizedError)?.errorDescription ?? "Cloak local model is unavailable."
                let safeMsg = CloakCompanionRedactor.containsForbiddenLeak(msg) ? "Cloak local model is unavailable." : msg
                return CompanionResponsePayload(code: 503, body: try? JSONSerialization.data(withJSONObject: ["error": safeMsg]))
            }
        case "mesh-models":
            guard let data = await meshModelsProvider?(), !CloakCompanionRedactor.containsForbiddenLeak(String(decoding: data, as: UTF8.self)) else {
                return CompanionResponsePayload(code: 503)
            }
            return CompanionResponsePayload(code: 200, body: data)
        case "mesh-embeddings":
            guard let handler = meshEmbeddingsHandler, let body = rawPayload else { return CompanionResponsePayload(code: 503) }
            onMeshDarkbloomYield?(true); defer { onMeshDarkbloomYield?(false) }
            do {
                let out = try await handler(body)
                return CloakCompanionRedactor.containsForbiddenLeak(String(decoding: out, as: UTF8.self)) ? CompanionResponsePayload(code: 500) : CompanionResponsePayload(code: 200, body: out)
            } catch { return CompanionResponsePayload(code: 503, body: try? JSONSerialization.data(withJSONObject: ["error": "Embeddings unavailable."])) }
        case "mesh-decisions", "mesh-systemone":
            guard let handler = meshDecisionsHandler, let body = rawPayload else { return CompanionResponsePayload(code: 503) }
            onMeshDarkbloomYield?(true); defer { onMeshDarkbloomYield?(false) }
            do {
                let out = try await handler(body, request.operation == "mesh-systemone")
                return CloakCompanionRedactor.containsForbiddenLeak(String(decoding: out, as: UTF8.self)) ? CompanionResponsePayload(code: 500) : CompanionResponsePayload(code: 200, body: out)
            } catch { return CompanionResponsePayload(code: 503, body: try? JSONSerialization.data(withJSONObject: ["error": "Decision engine unavailable."])) }
        case "control-status":
            guard let status = controlStatusProvider?(),
                  let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 503) }
            return CompanionResponsePayload(code: 200, body: data)
        case "control-apps":
            guard let req = request.controlApps, let status = controlAppsHandler?(req.paused),
                  let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 503) }
            return CompanionResponsePayload(code: 200, body: data)
        case "control-earn":
            guard let req = request.controlEarn, let handler = controlEarnHandler else { return CompanionResponsePayload(code: 503) }
            return encodeControlResult(await handler(req), fallbackError: "Earn control unavailable.")
        case "control-taskmarket":
            guard let req = request.controlTaskmarket, let handler = controlTaskmarketHandler else { return CompanionResponsePayload(code: 503) }
            return encodeControlResult(await handler(req), fallbackError: "Taskmarket control unavailable.")
        case "control-taskmarket-task-action":
            guard let req = request.controlTaskmarketTaskAction, let handler = controlTaskmarketTaskActionHandler else { return CompanionResponsePayload(code: 503) }
            return encodeControlResult(await handler(req), fallbackError: "Taskmarket task action unavailable.")
        case "control-taskmarket-tasks":
            guard let req = request.controlTaskmarketTasks, let handler = controlTaskmarketTasksHandler else { return CompanionResponsePayload(code: 503) }
            switch await handler(req) {
            case .success(let page):
                guard let data = try? CloakCompanionRedactor.validatedTaskmarketTasksData(page) else { return CompanionResponsePayload(code: 500) }
                return CompanionResponsePayload(code: 200, body: data)
            case .failure(let rej):
                let safeMsg = CloakCompanionRedactor.containsForbiddenLeak(rej.message) ? "Taskmarket tasks unavailable." : rej.message
                return CompanionResponsePayload(code: rej.code, body: try? JSONSerialization.data(withJSONObject: ["error": rej.error, "message": safeMsg, "detail": safeMsg]))
            }
        case "control-security-profile":
            guard let req = request.controlSecurityProfile, req.securityProfile == SecurityProfile.localOnly.rawValue else {
                return CompanionResponsePayload(code: 403, body: try? JSONSerialization.data(withJSONObject: [
                    "error": "security_profile_escalation_blocked",
                    "message": "Remote mobile control can only lock Cloak Desktop to Local only.",
                ]))
            }
            cancelInFlightRemoteWork()
            guard let status = controlSecurityProfileHandler?(.localOnly),
                  let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 503) }
            return CompanionResponsePayload(code: 200, body: data)
        default: return CompanionResponsePayload(code: 404)
        }
    }

    private func encodeControlResult(_ res: Result<CloakCompanionControlStatus, CloakControlRejection>, fallbackError: String) -> CompanionResponsePayload {
        switch res {
        case .success(let status):
            guard let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 500) }
            return CompanionResponsePayload(code: 200, body: data)
        case .failure(let rej):
            let safeMsg = CloakCompanionRedactor.containsForbiddenLeak(rej.message) ? fallbackError : rej.message
            return CompanionResponsePayload(code: rej.code, body: try? JSONSerialization.data(withJSONObject: ["error": rej.error, "message": safeMsg, "detail": safeMsg]))
        }
    }

    private func handle(_ request: Request, shared: [String]) async throws -> Response {
        let available = folders().filter { shared.contains($0.id) }
        if request.operation == "folders" { return try .json(["folders": available.map { ["id": $0.id, "name": $0.name] }]) }
        if request.operation == "start", let id = request.searchID, let query = request.query {
            guard let folder = available.first(where: { $0.id == request.folderID }) else { return Response(code: 403) }
            if let search, search.id == id {
                return search.folderID == folder.id && search.query == query ? try .json([:], code: 202) : Response(code: 409)
            }
            start(id: id, query: query, folder: folder)
            return try .json([:], code: 202)
        }
        if request.operation == "cancel" {
            if let search, search.id == request.searchID { search.worker.cancel(); self.search = nil }
            return Response(code: 204)
        }
        guard let search, search.id == request.searchID else { return Response(code: 404) }
        guard let folder = available.first(where: { $0.id == search.folderID }) else {
            search.worker.cancel(); self.search = nil; index.clear(); return Response(code: 403)
        }
        if request.operation == "status" {
            var result: [String: Any] = ["state": search.phase, "results": search.hits.map { ["id": $0.0, "name": $0.1.url.lastPathComponent] }]
            if let error = search.error { result["error"] = error }
            return try .json(result)
        }
        guard request.operation == "image", let hit = search.hits.first(where: { $0.0 == request.resultID })?.1 else { return Response(code: 404) }
        let searchID = search.id
        let bytes = try? await Task.detached(priority: .userInitiated) { try Self.preview(hit.sourceBytes(in: folder.url)) }.value
        guard self.search?.id == searchID, lastSharedIDs.contains(folder.id), folders().contains(where: { $0.id == folder.id }) else { return Response(code: 403) }
        guard let bytes else { return Response(code: 404) }
        return Response(code: 200, body: bytes, jpeg: true)
    }

    private func start(id: String, query: String, folder: PhoneScreenshotFolder) {
        search?.worker.cancel()
        let worker = LocalMediaSearch(index: index)
        search = Search(id: id, folderID: folder.id, query: query, worker: worker)
        let pack = pack
        Task {
            do {
                let hits = try await Task.detached(priority: .utility) { try worker.screenshots(query: query, folder: folder, pack: pack).matches }.value
                guard search?.worker === worker, folders().contains(where: { $0.id == folder.id }) else { return }
                search?.hits = hits.prefix(25).map { (UUID().uuidString.lowercased(), $0) }; search?.phase = "ready"
            } catch {
                guard search?.worker === worker else { return }
                search?.phase = "failed"
                search?.error = (error as? MediaSearchError)?.errorDescription ?? "Cloak could not search this folder."
            }
        }
    }

    private nonisolated static func preview(_ bytes: Data) throws -> Data {
        guard let image = CGImageSourceCreateWithData(bytes as CFData, nil),
              CGImageSourceGetType(image) as String? == UTType.png.identifier else { throw CocoaError(.fileReadCorruptFile) }
        for size in [1600, 900] {
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: size]
            guard let thumb = CGImageSourceCreateThumbnailAtIndex(image, 0, options as CFDictionary) else { throw CocoaError(.fileReadCorruptFile) }
            let out = NSMutableData()
            guard let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else { throw CocoaError(.fileWriteUnknown) }
            CGImageDestinationAddImage(dest, thumb, [kCGImageDestinationLossyCompressionQuality: 0.77] as CFDictionary)
            guard CGImageDestinationFinalize(dest) else { throw CocoaError(.fileWriteUnknown) }
            if out.length <= 1_480_000 { return out as Data }
        }
        throw CocoaError(.fileWriteUnknown)
    }

    private func cancelInFlightRemoteWork() {
        for task in activeCompanionTasks.values { task.cancel() }
        activeCompanionTasks.removeAll()
        search?.worker.cancel(); search = nil
    }

    public func stop() { cancelInFlightRemoteWork(); Task { await helper.stop() } }
}

private final class PhonePipeSession: @unchecked Sendable {
    private let process: Process
    private let input: FileHandle
    private let output: FileHandle
    private let events: FileHandle
    private let wakeReadFD: Int32
    private let wakeWriteFD: Int32
    private let ioQueue = DispatchQueue(label: "sh.regents.cloak.phone-helper.io", qos: .userInitiated)
    private let closed = Mutex(false)
    private var buffer = Data()

    init(executable: URL, storage: URL, wake: @escaping @Sendable () -> Void) throws {
        var fds: [Int32] = [-1, -1]
        guard Darwin.pipe(&fds) == 0 else { throw CocoaError(.fileReadUnknown) }
        _ = fcntl(fds[0], F_SETFL, fcntl(fds[0], F_GETFL) | O_NONBLOCK)
        _ = fcntl(fds[1], F_SETFL, fcntl(fds[1], F_GETFL) | O_NONBLOCK)
        _ = fcntl(fds[1], F_SETNOSIGPIPE, 1)
        wakeReadFD = fds[0]; wakeWriteFD = fds[1]

        let worker = Process(), to = Pipe(), from = Pipe(), notifications = Pipe()
        _ = fcntl(to.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        worker.executableURL = executable
        worker.arguments = [storage.path, Host.current().localizedName ?? "Cloak on Mac"]
        worker.standardInput = to; worker.standardOutput = from; worker.standardError = notifications
        do {
            try worker.run()
        } catch {
            Darwin.close(fds[0]); Darwin.close(fds[1])
            throw error
        }
        process = worker
        input = to.fileHandleForWriting
        output = from.fileHandleForReading
        events = notifications.fileHandleForReading
        events.readabilityHandler = { stream in
            if stream.availableData.isEmpty { stream.readabilityHandler = nil } else { wake() }
        }
    }

    var isAlive: Bool { !closed.withLock { $0 } && process.isRunning }

    func exchangeLine(_ payload: Data) async throws -> Data {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { cont in
                ioQueue.async { [self] in
                    cont.resume(with: Result { try self.exchangeBlocking(payload) })
                }
            }
        } onCancel: { [weak self] in
            self?.signalWake()
        }
    }

    private func exchangeBlocking(_ payload: Data) throws -> Data {
        guard !closed.withLock({ $0 }) else { throw CocoaError(.fileReadUnknown) }
        try input.write(contentsOf: payload)
        let outFD = output.fileDescriptor
        guard outFD >= 0 else { throw CocoaError(.fileReadUnknown) }
        var readBuf = [UInt8](repeating: 0, count: 8192)
        while !buffer.contains(10) {
            guard !closed.withLock({ $0 }), !Task.isCancelled else { throw CancellationError() }
            var pfds = [
                pollfd(fd: outFD, events: Int16(POLLIN), revents: 0),
                pollfd(fd: wakeReadFD, events: Int16(POLLIN), revents: 0),
            ]
            let rc = Darwin.poll(&pfds, 2, -1)
            if rc < 0 {
                if errno == EINTR { continue }
                throw CocoaError(.fileReadUnknown)
            }
            if (pfds[1].revents & Int16(POLLIN | POLLHUP | POLLERR)) != 0 || closed.withLock({ $0 }) {
                throw CancellationError()
            }
            if (pfds[0].revents & Int16(POLLIN | POLLHUP | POLLERR)) != 0 {
                let n = Darwin.read(outFD, &readBuf, readBuf.count)
                if n > 0 {
                    buffer.append(contentsOf: readBuf.prefix(n))
                    guard buffer.count < 24 * 1024 * 1024 else { throw CocoaError(.fileReadUnknown) }
                } else if n == 0 {
                    throw CocoaError(.fileReadUnknown)
                } else if errno != EINTR && errno != EAGAIN {
                    throw CocoaError(.fileReadUnknown)
                }
            }
        }
        let end = buffer.firstIndex(of: 10)!
        let line = Data(buffer[..<end]); buffer.removeSubrange(...end)
        if let failure = try? JSONDecoder().decode(PhoneServiceError.self, from: line) { throw failure }
        return line
    }

    private func signalWake() {
        var b: UInt8 = 1
        _ = Darwin.write(wakeWriteFD, &b, 1)
    }

    func close() {
        let first = closed.withLock { c -> Bool in if c { return false }; c = true; return true }
        guard first else { return }
        events.readabilityHandler = nil
        signalWake()
        try? input.close(); try? output.close(); try? events.close()
        if process.isRunning { process.terminate() }
        ioQueue.async { [wakeReadFD, wakeWriteFD] in
            Darwin.close(wakeReadFD); Darwin.close(wakeWriteFD)
        }
    }
}

private actor PhoneHelper {
    private let executable, storage: URL
    private let key: Data
    private var session: PhonePipeSession?
    private var busy = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    init(executable: URL, storage: URL, key: Data) { self.executable = executable; self.storage = storage; self.key = key }

    private func acquireTurn() async {
        while busy {
            await withCheckedContinuation { waiters.append($0) }
        }
        busy = true
    }

    private func releaseTurn() {
        busy = false
        if !waiters.isEmpty { waiters.removeFirst().resume() }
    }

    func command<T: Encodable & Sendable>(_ request: T, wake: @escaping @Sendable () -> Void) async throws -> Data {
        await acquireTurn()
        defer { releaseTurn() }
        try Task.checkCancellation()
        if session?.isAlive != true {
            session?.close(); session = nil
            let next = try PhonePipeSession(executable: executable, storage: storage, wake: wake)
            session = next
            do { _ = try await sendEncoded(["command": "open", "key": key.base64EncodedString()], on: next) }
            catch { next.close(); if session === next { session = nil }; throw error }
        }
        guard let active = session else { throw CocoaError(.fileReadUnknown) }
        do {
            return try await sendEncoded(request, on: active)
        } catch let serviceErr as PhoneServiceError {
            throw serviceErr
        } catch {
            active.close()
            if session === active { session = nil }
            throw error
        }
    }

    func stop() {
        session?.close()
        session = nil
    }

    private func sendEncoded<T: Encodable>(_ request: T, on active: PhonePipeSession) async throws -> Data {
        var data = try JSONEncoder().encode(request); data.append(10)
        return try await active.exchangeLine(data)
    }
}

private struct PhoneServiceError: Decodable, LocalizedError {
    let error: String
    var errorDescription: String? { error }
}
