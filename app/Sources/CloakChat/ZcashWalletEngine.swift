import CloakControl
import CryptoKit
import Darwin
import Foundation
public enum ZcashRPCOp: String, Codable, Sendable, CaseIterable {
    case WalletCapabilities, CreateWallet, RestoreWallet, OpenWallet, LockWallet, GetSyncState, StartSync, PauseSync, GetBalances, NewReceiveAddress
    case ValidatePaymentRequest, PreparePayment, AuthorizePayment, SignAndPersist, Broadcast, Reconcile, GetHistory, PrepareMigration, ApproveMigration, ResumeMigration, ExportRecovery, Disconnect
}
public struct ZcashCapabilities: Codable, Equatable, Sendable { public let workerVersion: String; public let protocolVersion: Int; public let networks: [String]; public let supportsSaplingSpends, sqlcipherEnforced: Bool }
public struct ZcashWalletOpened: Codable, Equatable, Sendable { public let walletId, network, unifiedAddress: String; public let birthdayHeight: UInt64; public let useQsk: Bool?; public let pendingTxids: [String]? }
public struct ZcashSyncState: Codable, Equatable, Sendable { public let status: String; public let syncedHeight, chainTipHeight: UInt64; public let updatedAt, networkDisagreement: String? }
public struct ZcashBalances: Codable, Equatable, Sendable { public let totalZatoshis, availableZatoshis, pendingZatoshis, lockedZatoshis, syncedHeight, chainTipHeight: UInt64 }
public struct ZcashReceiveAddress: Codable, Equatable, Sendable { public let unifiedAddress: String; public let shieldedOnly: Bool; public let receivers: [String] }
public struct ZcashPaymentValidation: Codable, Equatable, Sendable { public let valid: Bool; public let normalizedRecipient, memo, poolEffect, error: String?; public let amountZatoshis: UInt64? }
public struct ZcashPreparedPayment: Codable, Equatable, Sendable { public let reviewId, recipient, poolEffect, consensusBranchId, routeEpoch: String; public let amountZatoshis, feeZatoshis, totalZatoshis, expiryHeight: UInt64; public let memo: String?; public let expectedConfirmations: Int }
public struct ZcashAuthorizationResult: Codable, Equatable, Sendable { public let reviewId: String; public let authorized: Bool }
public struct ZcashSignedResult: Codable, Equatable, Sendable { public let reviewId: String; public let transactionIds: [String]; public let durablyPersisted: Bool }
public struct ZcashBroadcastResult: Codable, Equatable, Sendable { public let submitted, outcomeUnknown: [String] }
public struct ZcashReconcileResult: Codable, Equatable, Sendable { public let confirmed, pending, expired, outcomeUnknown: [String] }
public struct ZcashHistoryItem: Codable, Equatable, Identifiable, Sendable { public let id, txid, direction, status: String; public let amountZatoshis: UInt64; public let feeZatoshis, height: UInt64?; public let timestamp, memoUntrusted, pool: String? }
public struct ZcashHistoryResult: Codable, Equatable, Sendable { public let items: [ZcashHistoryItem] }
public struct ZcashRecoveryExport: Codable, Equatable, Sendable { public let format: String; public let version: Int; public let envelopeBase64: String }
public struct ZcashAck: Codable, Equatable, Sendable { public let ok: Bool? }
public struct ZcashCreatedWallet: Codable, Equatable, Sendable { public let walletId, mnemonic24, unifiedAddress: String; public let birthdayHeight: UInt64; public let useQsk: Bool }
public protocol ZcashEngineTransport: Sendable { func sendLine(_ line: Data) async throws -> Data; func stop() async; var isRunning: Bool { get async } }
public enum ZcashSessionStateReducer {
    public static func mergePendingTxids(existing: [String], adding: [String]) -> [String] {
        var out = existing
        for tx in adding where !tx.isEmpty && !out.contains(tx) { out.append(tx) }
        return out
    }
    public enum SendFailureOutcome: Equatable, Sendable {
        case outcomeUnknown(txids: [String])
        case ready
        case offline
    }
    public static func outcomeAfterSendError(existingPending: [String], newlyPersisted: [String], online: Bool) -> SendFailureOutcome {
        let merged = mergePendingTxids(existing: existingPending, adding: newlyPersisted)
        if !merged.isEmpty { return .outcomeUnknown(txids: merged) }
        return online ? .ready : .offline
    }
    public static func shouldApplySyncResult(startedGen: UInt64, currentGen: UInt64, isLocked: Bool) -> Bool {
        startedGen == currentGen && !isLocked
    }
}
public actor SandboxedZcashTransport: ZcashEngineTransport {
    private final class BlockingPipeSession: @unchecked Sendable {
        let process: Process
        private let stdinHandle: FileHandle
        private let stdoutHandle: FileHandle
        private let wakeReadHandle: FileHandle
        private let wakeWriteHandle: FileHandle
        private let tunnel: ShieldedWalletTunnel?
        private let ioQueue = DispatchQueue(label: "sh.regents.cloak.zcash.transport.io")
        private let stateLock = NSLock()
        private var stopped = false
        private var lineBuffer = Data()

        init(process: Process, stdinHandle: FileHandle, stdoutHandle: FileHandle, wakeReadHandle: FileHandle, wakeWriteHandle: FileHandle, tunnel: ShieldedWalletTunnel?) {
            self.process = process
            self.stdinHandle = stdinHandle
            self.stdoutHandle = stdoutHandle
            self.wakeReadHandle = wakeReadHandle
            self.wakeWriteHandle = wakeWriteHandle
            self.tunnel = tunnel
        }

        var isRunning: Bool {
            stateLock.lock(); let active = !stopped; stateLock.unlock()
            return active && process.isRunning
        }

        func stop() {
            stateLock.lock()
            let alreadyStopped = stopped
            stopped = true
            stateLock.unlock()
            guard !alreadyStopped else { return }
            try? wakeWriteHandle.write(contentsOf: Data([1]))
            try? wakeWriteHandle.close()
            try? stdinHandle.close()
            tunnel?.stop()
            if process.isRunning { process.terminate() }
            ioQueue.async { [self] in
                Places.zeroize(&self.lineBuffer); self.lineBuffer = Data()
                try? self.stdoutHandle.close()
                try? self.wakeReadHandle.close()
            }
        }

        func exchangeLine(_ line: Data, completion: @escaping @Sendable (Result<Data, any Error>) -> Void) {
            ioQueue.async { [self] in
                var payload = line; payload.append(0x0A); defer { Places.zeroize(&payload) }
                guard isRunning else { completion(.failure(ZcashWalletError.stopped)); return }
                do { try stdinHandle.write(contentsOf: payload) } catch { stop(); completion(.failure(ZcashWalletError.stopped)); return }
                let outFD = stdoutHandle.fileDescriptor
                let wakeFD = wakeReadHandle.fileDescriptor
                var readBuf = [UInt8](repeating: 0, count: 16_384)
                while true {
                    if let nl = lineBuffer.firstIndex(of: 0x0A) {
                        let out = Data(lineBuffer[..<nl])
                        var p = Data(lineBuffer[...nl]); Places.zeroize(&p)
                        lineBuffer.removeSubrange(...nl)
                        completion(.success(out))
                        return
                    }
                    guard isRunning else { completion(.failure(ZcashWalletError.stopped)); return }
                    var pfds = [
                        pollfd(fd: outFD, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0),
                        pollfd(fd: wakeFD, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0),
                    ]
                    let pr = Darwin.poll(&pfds, 2, -1)
                    if pr < 0 {
                        if errno == EINTR { continue }
                        stop(); completion(.failure(ZcashWalletError.stopped)); return
                    }
                    if pfds[1].revents != 0 || !isRunning {
                        stop(); completion(.failure(ZcashWalletError.stopped)); return
                    }
                    if (pfds[0].revents & Int16(POLLIN | POLLHUP | POLLERR)) != 0 {
                        let n = Darwin.read(outFD, &readBuf, readBuf.count)
                        if n > 0 {
                            lineBuffer.append(contentsOf: readBuf[0..<n])
                            _ = readBuf.withUnsafeMutableBytes { memset($0.baseAddress, 0, n) }
                            if lineBuffer.count > 4 << 20 {
                                Places.zeroize(&lineBuffer); lineBuffer = Data()
                                stop(); completion(.failure(ZcashWalletError.unreadable)); return
                            }
                        } else if n == 0 || errno != EINTR {
                            stop(); completion(.failure(ZcashWalletError.stopped)); return
                        }
                    }
                }
            }
        }
    }

    private let session: BlockingPipeSession
    public static func verifyBinaryPin(at url: URL, expectedSHA256: String) throws(ZcashWalletError) {
        let exp = expectedSHA256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard exp.count == 64, exp.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else { throw .pinVerificationFailed("missing or invalid SHA-256 pin") }
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path), attrs[.type] as? FileAttributeType == .typeRegular else { throw .pinVerificationFailed("binary missing or not a regular file") }
        guard let fh = try? FileHandle(forReadingFrom: url) else { throw .pinVerificationFailed("unreadable binary") }; defer { try? fh.close() }
        var hasher = SHA256(); while let chunk = try? fh.read(upToCount: 4 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        let actual = hasher.finalize().map { String(format: "%02x", $0) }.joined(), a = Array(actual.utf8), e = Array(exp.utf8); var diff: UInt8 = 0
        for i in 0..<min(a.count, e.count) { diff |= a[i] ^ e[i] }
        guard a.count == e.count && diff == 0 else { throw .pinVerificationFailed("SHA-256 mismatch (got \(actual.prefix(12)), expected \(exp.prefix(12)))") }
    }
    public static func sandboxPolicy(tunnelPort: UInt16?) -> String {
        let base = "(version 1)(allow default)(deny network*)(allow network-bind (local unix-socket))(allow network-inbound (local unix-socket))"
        return tunnelPort.map { base + "(allow network-outbound (remote tcp \"localhost:\($0)\"))" } ?? base
    }
    public init(binaryURL: URL, expectedSHA256: String, tunnel: ShieldedWalletTunnel?, dataDirectory: URL) throws(ZcashWalletError) {
        try Self.verifyBinaryPin(at: binaryURL, expectedSHA256: expectedSHA256)
        let reqPipe = Pipe(), resPipe = Pipe(), wakePipe = Pipe()
        guard fcntl(reqPipe.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0,
              fcntl(wakePipe.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else { throw .cannotStart }
        var env = ["HOME": FileManager.default.homeDirectoryForCurrentUser.path, "CLOAK_ZCASH_DATA_DIR": dataDirectory.path]
        if let tunnel { env["HTTPS_PROXY"] = "http://127.0.0.1:\(tunnel.port)" } else { env["HTTPS_PROXY"] = "http://127.0.0.1:9"; env["HTTP_PROXY"] = "http://127.0.0.1:9" }
        let proc = Process(); proc.executableURL = URL(filePath: "/usr/bin/sandbox-exec"); proc.arguments = ["-p", Self.sandboxPolicy(tunnelPort: tunnel?.port), binaryURL.path]
        proc.environment = env; proc.standardInput = reqPipe.fileHandleForReading; proc.standardOutput = resPipe.fileHandleForWriting; proc.standardError = FileHandle.nullDevice
        do { try proc.run(); try reqPipe.fileHandleForReading.close(); try resPipe.fileHandleForWriting.close() }
        catch { if proc.isRunning { proc.terminate() }; throw .cannotStart }
        self.session = BlockingPipeSession(
            process: proc, stdinHandle: reqPipe.fileHandleForWriting, stdoutHandle: resPipe.fileHandleForReading,
            wakeReadHandle: wakePipe.fileHandleForReading, wakeWriteHandle: wakePipe.fileHandleForWriting, tunnel: tunnel)
    }
    public var isRunning: Bool { session.isRunning }
    public func sendLine(_ line: Data) async throws -> Data {
        let session = self.session
        guard session.isRunning else { throw ZcashWalletError.stopped }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                if Task.isCancelled {
                    session.stop()
                    continuation.resume(throwing: CancellationError())
                    return
                }
                session.exchangeLine(line) { result in
                    switch result {
                    case .success(let data): continuation.resume(returning: data)
                    case .failure(let error): continuation.resume(throwing: Task.isCancelled ? CancellationError() : error)
                    }
                }
            }
        } onCancel: {
            session.stop()
        }
    }
    public func stop() async { session.stop() }
}
public actor ZcashWalletEngine {
    public static let schemaVersion = 1
    private let transport: any ZcashEngineTransport; private let beforeProving: (@Sendable () async -> Void)?
    public private(set) var walletId: String; public let network: ZcashNetwork; public private(set) var sessionGeneration: UInt64
    public init(transport: any ZcashEngineTransport, network: ZcashNetwork, walletId: String = "default", sessionGeneration: UInt64 = 1, beforeProving: (@Sendable () async -> Void)? = nil) {
        self.transport = transport; self.network = network; self.walletId = walletId; self.sessionGeneration = sessionGeneration; self.beforeProving = beforeProving
    }
    public func setWalletId(_ id: String) { walletId = id }
    public func bumpSessionGeneration() -> UInt64 { sessionGeneration += 1; return sessionGeneration }
    public func stop() async { await transport.stop() }
    public var isRunning: Bool { get async { await transport.isRunning } }
    private struct RPCRequest<P: Encodable>: Encodable { let schemaVersion: Int; let opId, walletId, network: String; let sessionGeneration: UInt64; let op: String; let params: P }
    private struct RPCErrorBody: Decodable { let code, message: String }
    private struct RPCResponse<R: Decodable>: Decodable { let schemaVersion: Int; let opId: String; let ok: Bool; let result: R?; let error: RPCErrorBody? }
    private struct EmptyParams: Encodable {}
    public func call<P: Encodable, R: Decodable>(_ op: ZcashRPCOp, params: P) async throws -> R {
        if op == .SignAndPersist, let beforeProving { await beforeProving() }
        let opId = UUID().uuidString
        let req = RPCRequest(schemaVersion: Self.schemaVersion, opId: opId, walletId: walletId, network: network.rawValue, sessionGeneration: sessionGeneration, op: op.rawValue, params: params)
        var reqBytes: Data; do { reqBytes = try JSONEncoder().encode(req) } catch { throw ZcashWalletError.unreadable }; defer { Places.zeroize(&reqBytes) }
        var reply = try await transport.sendLine(reqBytes); defer { Places.zeroize(&reply) }
        let decoded: RPCResponse<R>; do { decoded = try JSONDecoder().decode(RPCResponse<R>.self, from: reply) } catch { throw ZcashWalletError.unreadable }
        guard decoded.schemaVersion == Self.schemaVersion, decoded.opId == opId else { throw ZcashWalletError.unreadable }
        if decoded.ok, let res = decoded.result { return res }
        if let err = decoded.error { throw ZcashWalletError.worker(code: err.code, message: err.message) }
        throw ZcashWalletError.unreadable
    }
    public func capabilities() async throws -> ZcashCapabilities { try await call(.WalletCapabilities, params: EmptyParams()) }
    public func createWallet(dbKeyHex: String, endpoint: String?) async throws -> ZcashCreatedWallet { struct P: Encodable { let dbKeyHex: String; let endpoint: String? }; return try await call(.CreateWallet, params: P(dbKeyHex: dbKeyHex, endpoint: endpoint)) }
    public func restoreWallet(mnemonic24: String, dbKeyHex: String, birthdayHeight: UInt64?, useQsk: Bool?, endpoint: String?) async throws -> ZcashWalletOpened { struct P: Encodable { let mnemonic24, dbKeyHex: String; let birthdayHeight: UInt64?; let useQsk: Bool?; let endpoint: String? }; return try await call(.RestoreWallet, params: P(mnemonic24: mnemonic24, dbKeyHex: dbKeyHex, birthdayHeight: birthdayHeight, useQsk: useQsk, endpoint: endpoint)) }
    public func openWallet(dbKeyHex: String, endpoint: String?) async throws -> ZcashWalletOpened { struct P: Encodable { let dbKeyHex: String; let endpoint: String? }; return try await call(.OpenWallet, params: P(dbKeyHex: dbKeyHex, endpoint: endpoint)) }
    public func lockWallet() async throws -> ZcashAck { try await call(.LockWallet, params: EmptyParams()) }
    public func getSyncState() async throws -> ZcashSyncState { try await call(.GetSyncState, params: EmptyParams()) }
    public func startSync() async throws -> ZcashSyncState { try await call(.StartSync, params: EmptyParams()) }
    public func pauseSync() async throws -> ZcashSyncState { try await call(.PauseSync, params: EmptyParams()) }
    public func getBalances() async throws -> ZcashBalances { try await call(.GetBalances, params: EmptyParams()) }
    public func newReceiveAddress() async throws -> ZcashReceiveAddress { try await call(.NewReceiveAddress, params: EmptyParams()) }
    public func validatePaymentRequest(_ raw: String) async throws -> ZcashPaymentValidation { struct P: Encodable { let request: String }; return try await call(.ValidatePaymentRequest, params: P(request: raw)) }
    public func preparePayment(recipient: String, amountZatoshis: UInt64, memo: String?, routeEpoch: String) async throws -> ZcashPreparedPayment { struct P: Encodable { let recipient: String; let amountZatoshis: UInt64; let memo: String?; let routeEpoch: String }; return try await call(.PreparePayment, params: P(recipient: recipient, amountZatoshis: amountZatoshis, memo: memo, routeEpoch: routeEpoch)) }
    public func authorizePayment(reviewId: String, approvalToken: String) async throws -> ZcashAuthorizationResult { struct P: Encodable { let reviewId, approvalToken: String }; return try await call(.AuthorizePayment, params: P(reviewId: reviewId, approvalToken: approvalToken)) }
    public func signAndPersist(reviewId: String) async throws -> ZcashSignedResult { struct P: Encodable { let reviewId: String }; return try await call(.SignAndPersist, params: P(reviewId: reviewId)) }
    public func broadcast(transactionIds: [String]) async throws -> ZcashBroadcastResult { struct P: Encodable { let transactionIds: [String] }; return try await call(.Broadcast, params: P(transactionIds: transactionIds)) }
    public func reconcile(transactionIds: [String]) async throws -> ZcashReconcileResult { struct P: Encodable { let transactionIds: [String] }; return try await call(.Reconcile, params: P(transactionIds: transactionIds)) }
    public func getHistory(limit: Int = 50) async throws -> ZcashHistoryResult { struct P: Encodable { let limit: Int }; return try await call(.GetHistory, params: P(limit: limit)) }
    public func prepareMigration() async throws -> ZcashAck { try await call(.PrepareMigration, params: EmptyParams()) }
    public func approveMigration(migrationId: String) async throws -> ZcashAck { struct P: Encodable { let migrationId: String }; return try await call(.ApproveMigration, params: P(migrationId: migrationId)) }
    public func resumeMigration(migrationId: String) async throws -> ZcashAck { struct P: Encodable { let migrationId: String }; return try await call(.ResumeMigration, params: P(migrationId: migrationId)) }
    public func exportRecovery(passphrase: String) async throws -> ZcashRecoveryExport { struct P: Encodable { let passphrase: String }; return try await call(.ExportRecovery, params: P(passphrase: passphrase)) }
    public func disconnect() async throws -> ZcashAck { try await call(.Disconnect, params: EmptyParams()) }
}
