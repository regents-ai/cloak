import CryptoKit
import Foundation
import ImageIO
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
    public var controlEarnHandler: (@MainActor (CloakControlEarnRequest) -> Result<CloakCompanionControlStatus, CloakControlRejection>)?
    public var controlSecurityProfileHandler: (@MainActor (SecurityProfile) -> CloakCompanionControlStatus?)?
    public var onCompanionWake: (@MainActor () -> Void)?
    private var epoch = "", draining = false, notified = false
    private var search: Search?

    public init(helper: URL, store: URL, key: Data, pack: URL = LocalMediaSearch.pack, folders: @escaping @MainActor () -> [PhoneScreenshotFolder]) {
        self.helper = PhoneHelper(executable: helper, storage: store, key: key); self.pack = pack; self.folders = folders
    }

    public func command<T: Encodable & Sendable>(_ request: T) async throws -> Data {
        try await helper.command(request) { [weak self] in Task { @MainActor in await self?.drain() } }
    }

    public func share(folder id: String, with pair: String, enabled: Bool) async throws {
        if enabled && !folders().contains(where: { $0.id == id }) { throw CocoaError(.fileReadNoPermission) }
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

    private func drain() async {
        notified = true
        guard !draining else { return }
        draining = true; defer { draining = false }
        do {
            while notified {
                notified = false; onCompanionWake?()
                let delivery = try JSONDecoder().decode(Delivery.self, from: try await command(["command": "screens-next"]))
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
                    let compResp = await handleCompanion(compReq, shared: compDelivery.shared, rawPayload: rawPayload)
                    _ = try await command(CompanionReply(id: compReq.ticket, companionResponse: compResp)); notified = true
                }
            }
        } catch {}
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
            switch handler(req) {
            case .success(let status):
                guard let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 500) }
                return CompanionResponsePayload(code: 200, body: data)
            case .failure(let rej):
                let safeMsg = CloakCompanionRedactor.containsForbiddenLeak(rej.message) ? "Earn control unavailable." : rej.message
                return CompanionResponsePayload(code: rej.code, body: try? JSONSerialization.data(withJSONObject: ["error": rej.error, "message": safeMsg]))
            }
        case "control-security-profile":
            guard let req = request.controlSecurityProfile, req.securityProfile == SecurityProfile.localOnly.rawValue else {
                return CompanionResponsePayload(code: 403, body: try? JSONSerialization.data(withJSONObject: [
                    "error": "security_profile_escalation_blocked",
                    "message": "Remote mobile control can only lock Cloak Desktop to Local only.",
                ]))
            }
            guard let status = controlSecurityProfileHandler?(.localOnly),
                  let data = try? CloakCompanionRedactor.validatedControlStatusData(status) else { return CompanionResponsePayload(code: 503) }
            return CompanionResponsePayload(code: 200, body: data)
        default: return CompanionResponsePayload(code: 404)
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
        let bytes = try? await Task.detached(priority: .userInitiated) { try Self.preview(hit.sourceBytes(in: folder.url)) }.value
        guard folders().contains(where: { $0.id == folder.id }) else { return Response(code: 403) }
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

    public func stop() { search?.worker.cancel(); search = nil; Task { await helper.stop() } }
}

private actor PhoneHelper {
    private let executable, storage: URL
    private let key: Data
    private var process: Process?
    private var input, output, events: FileHandle?
    private var buffer = Data()

    init(executable: URL, storage: URL, key: Data) { self.executable = executable; self.storage = storage; self.key = key }

    func command<T: Encodable & Sendable>(_ request: T, wake: @escaping @Sendable () -> Void) throws -> Data {
        if process?.isRunning != true {
            events?.readabilityHandler = nil
            let worker = Process(), to = Pipe(), from = Pipe(), notifications = Pipe()
            worker.executableURL = executable
            worker.arguments = [storage.path, Host.current().localizedName ?? "Cloak on Mac"]
            worker.standardInput = to; worker.standardOutput = from; worker.standardError = notifications
            try worker.run()
            process = worker; input = to.fileHandleForWriting; output = from.fileHandleForReading; events = notifications.fileHandleForReading
            events?.readabilityHandler = { stream in if stream.availableData.isEmpty { stream.readabilityHandler = nil } else { wake() } }
            buffer.removeAll()
            do { _ = try exchange(["command": "open", "key": key.base64EncodedString()]) } catch { stop(); throw error }
        }
        return try exchange(request)
    }

    func stop() {
        events?.readabilityHandler = nil
        try? input?.close(); try? output?.close(); try? events?.close()
        if let p = process, p.isRunning { p.terminate() }
        process = nil; input = nil; output = nil; events = nil; buffer.removeAll()
    }

    private func exchange<T: Encodable>(_ request: T) throws -> Data {
        guard let input, let output else { throw CocoaError(.fileReadUnknown) }
        var data = try JSONEncoder().encode(request); data.append(10)
        try input.write(contentsOf: data)
        while !buffer.contains(10) {
            let chunk = output.availableData
            guard !chunk.isEmpty, buffer.count < 24 * 1024 * 1024 else { throw CocoaError(.fileReadUnknown) }
            buffer.append(chunk)
        }
        let end = buffer.firstIndex(of: 10)!
        let line = Data(buffer[..<end]); buffer.removeSubrange(...end)
        if let failure = try? JSONDecoder().decode(PhoneServiceError.self, from: line) { throw failure }
        return line
    }
}

private struct PhoneServiceError: Decodable, LocalizedError {
    let error: String
    var errorDescription: String? { error }
}
