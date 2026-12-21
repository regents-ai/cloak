import CloakControl
import CryptoKit
import Foundation
import Network
import Observation
import os
public enum PackDownloadTransport: Sendable, Equatable {
    case direct, offline, torRequiredUnavailable(String), torSocks5(host: String, port: UInt16), torHTTPConnectProxy(host: String, port: UInt16), torUnixSocket(path: String)
    public var usesTor: Bool {
        switch self { case .torSocks5, .torHTTPConnectProxy, .torUnixSocket: true; default: false }
    }
}
private final class LoopbackUnixRelay: Sendable {
    let port: UInt16; private let listener: NWListener
    private static let queue = DispatchQueue(label: "sh.regents.cloak.runtime-pack.tor-bridge")
    private init(port: UInt16, listener: NWListener) { self.port = port; self.listener = listener }
    private static func makeListener(unixSocketPath: String) throws(Failure) -> NWListener {
        guard FileManager.default.fileExists(atPath: unixSocketPath) else { throw Failure(.partMissing, "Tor SOCKS5 socket unavailable; refusing clearnet runtime pack download.") }
        let params = NWParameters.tcp; params.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        let listener: NWListener; do { listener = try NWListener(using: params) } catch { throw Failure(.partMissing, "Could not bind Tor loopback bridge.") }
        listener.newConnectionHandler = { client in
            client.start(queue: Self.queue)
            let upstream = NWConnection(to: .unix(path: unixSocketPath), using: .tcp)
            upstream.stateUpdateHandler = { state in
                switch state {
                case .ready: upstream.stateUpdateHandler = nil; Self.pump(client, upstream); Self.pump(upstream, client)
                case .failed, .waiting, .cancelled: client.cancel(); upstream.cancel()
                default: break
                }
            }
            upstream.start(queue: Self.queue)
        }
        return listener
    }
    static func startAsync(unixSocketPath: String) async throws(Failure) -> LoopbackUnixRelay {
        let listener = try makeListener(unixSocketPath: unixSocketPath)
        let port: UInt16? = await withTaskCancellationHandler {
            await withCheckedContinuation { cont in
                let resumed = OSAllocatedUnfairLock(initialState: false)
                let finish: @Sendable (UInt16?) -> Void = { value in
                    guard resumed.withLock({ let was = $0; $0 = true; return !was }) else { return }
                    listener.stateUpdateHandler = nil
                    cont.resume(returning: value)
                }
                listener.stateUpdateHandler = { state in
                    switch state {
                    case .ready: finish(listener.port?.rawValue)
                    case .failed, .waiting, .cancelled: finish(nil)
                    default: break
                    }
                }
                Self.queue.asyncAfter(deadline: .now() + .seconds(5)) { finish(nil) }
                listener.start(queue: Self.queue)
            }
        } onCancel: { listener.cancel() }
        guard !Task.isCancelled, let port, port > 0 else { listener.cancel(); throw Failure(.partMissing, "Tor loopback bridge failed to start.") }
        return LoopbackUnixRelay(port: port, listener: listener)
    }
    init(unixSocketPath: String) throws(Failure) {
        let listener = try Self.makeListener(unixSocketPath: unixSocketPath)
        let sem = DispatchSemaphore(value: 0), portBox = OSAllocatedUnfairLock<UInt16?>(initialState: nil)
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready: portBox.withLock { $0 = listener.port?.rawValue }; listener.stateUpdateHandler = nil; sem.signal()
            case .failed, .waiting, .cancelled: listener.stateUpdateHandler = nil; sem.signal()
            default: break
            }
        }
        listener.start(queue: Self.queue); _ = sem.wait(timeout: .now() + 5)
        guard let bound = portBox.withLock({ $0 }), bound > 0 else { listener.cancel(); throw Failure(.partMissing, "Tor loopback bridge failed to start.") }
        self.port = bound; self.listener = listener
    }
    func stop() { listener.cancel() }
    private static func pump(_ src: NWConnection, _ dst: NWConnection) {
        src.receive(minimumIncompleteLength: 1, maximumLength: 65536) { data, _, done, err in
            guard err == nil, data != nil || done else { src.cancel(); dst.cancel(); return }
            dst.send(content: data, contentContext: done ? .finalMessage : .defaultMessage, isComplete: done, completion: .contentProcessed { sendErr in
                if sendErr != nil || done { src.cancel(); dst.cancel() } else { pump(src, dst) }
            })
        }
    }
}
@MainActor @Observable
public final class RuntimePackManager {
    public enum PackState: Sendable, Equatable {
        case bundled, installed(bytesOnDisk: Int64), stalePin(bytesOnDisk: Int64), notInstalled, startingTor, downloading(bytesDone: Int64, totalBytes: Int64), extracting, waitingForTor(String), failed(String)
        public var isReady: Bool { switch self { case .bundled, .installed: true; default: false } }
        public var isBusy: Bool { switch self { case .startingTor, .downloading, .extracting: true; default: false } }
        public var isWaitingForTor: Bool { if case .waitingForTor = self { true } else { false } }
        public var isFailed: Bool { if case .failed = self { true } else { false } }
        public var isStale: Bool { if case .stalePin = self { true } else { false } }
    }
    public let manifest: Manifest; public let layout: Layout
    public private(set) var states: [Manifest.RuntimePackID: PackState] = [:]
    public private(set) var activeViaTor: Set<Manifest.RuntimePackID> = []
    @ObservationIgnored public var fundsTransportProvider: (@MainActor @Sendable (Manifest.RuntimePackID) async throws -> PackDownloadTransport)?
    @ObservationIgnored public var fundsTransportResolver: (@MainActor @Sendable (Manifest.RuntimePackID, Bool) async throws -> PackDownloadTransport)?
    @ObservationIgnored public var transportProvider: (@MainActor @Sendable (Manifest.RuntimePackID) async throws -> PackDownloadTransport)?
    @ObservationIgnored public var transportResolver: (@MainActor @Sendable (Manifest.RuntimePackID, Bool) async throws -> PackDownloadTransport)?
    @ObservationIgnored public var needsTorBeforeDownload: (@MainActor (Manifest.RuntimePackID) -> Bool)?
    @ObservationIgnored public var onPackInstallFinished: (@MainActor @Sendable (Manifest.RuntimePackID) -> Void)?
    @ObservationIgnored private var inflight: [Manifest.RuntimePackID: (task: Task<Void, any Error>, prior: PackState)] = [:]
    @ObservationIgnored private var versions: [Manifest.RuntimePackID: UUID] = [:]
    @ObservationIgnored private let session: URLSession; @ObservationIgnored private let injectedSession: Bool
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "runtime-packs")
    public init(manifest: Manifest, layout: Layout, session: URLSession? = nil, fundsTransportProvider: (@MainActor @Sendable (Manifest.RuntimePackID) async throws -> PackDownloadTransport)? = nil) {
        self.manifest = manifest; self.layout = layout; self.fundsTransportProvider = fundsTransportProvider
        if let session { self.session = session; self.injectedSession = true } else {
            let cfg = URLSessionConfiguration.ephemeral; cfg.waitsForConnectivity = false; cfg.timeoutIntervalForRequest = 45; cfg.timeoutIntervalForResource = 3600
            self.session = URLSession(configuration: cfg); self.injectedSession = false
        }
        refresh()
    }
    public nonisolated static func proxyDictionary(for transport: PackDownloadTransport) -> [AnyHashable: Any]? {
        switch transport {
        case .torSocks5(let host, let port): ["SOCKSEnable": 1, "SOCKSProxy": host, "SOCKSPort": Int(port), "HTTPEnable": 0, "HTTPSEnable": 0]
        case .torHTTPConnectProxy(let host, let port): ["HTTPSEnable": 1, "HTTPSProxy": host, "HTTPSPort": Int(port), "HTTPEnable": 0, "SOCKSEnable": 0]
        case .direct, .offline, .torRequiredUnavailable, .torUnixSocket: nil
        }
    }
    public nonisolated static func makeSession(
        for transport: PackDownloadTransport,
        protocolClasses: [AnyClass]? = nil,
        delegate: (any URLSessionDelegate & Sendable)? = nil
    ) throws(Failure) -> (session: URLSession, cleanup: @Sendable () -> Void) {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.waitsForConnectivity = false
        cfg.httpCookieStorage = nil
        cfg.httpShouldSetCookies = false
        cfg.urlCache = nil
        cfg.requestCachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        cfg.timeoutIntervalForRequest = 45
        cfg.timeoutIntervalForResource = 3600
        if let protocolClasses {
            cfg.protocolClasses = protocolClasses
        }
        var relay: LoopbackUnixRelay?
        switch transport {
        case .offline:
            throw Failure(.partMissing, "Local only blocks runtime pack downloads. Saved data remains available offline.")
        case .torRequiredUnavailable(let reason):
            throw Failure(.partMissing, reason)
        case .torSocks5, .torHTTPConnectProxy:
            cfg.connectionProxyDictionary = proxyDictionary(for: transport)
        case .torUnixSocket(let path):
            let r = try LoopbackUnixRelay(unixSocketPath: path)
            relay = r
            cfg.connectionProxyDictionary = proxyDictionary(for: .torSocks5(host: "127.0.0.1", port: r.port))
        case .direct:
            break
        }
        let s = URLSession(configuration: cfg, delegate: delegate, delegateQueue: nil)
        let activeRelay = relay
        return (s, {
            s.finishTasksAndInvalidate()
            activeRelay?.stop()
        })
    }

    public nonisolated static func makeSessionAsync(
        for transport: PackDownloadTransport,
        protocolClasses: [AnyClass]? = nil,
        delegate: (any URLSessionDelegate & Sendable)? = nil
    ) async throws(Failure) -> (session: URLSession, cleanup: @Sendable () -> Void) {
        if case .torUnixSocket(let path) = transport {
            let relay = try await LoopbackUnixRelay.startAsync(unixSocketPath: path)
            let built = try makeSession(
                for: .torSocks5(host: "127.0.0.1", port: relay.port),
                protocolClasses: protocolClasses,
                delegate: delegate
            )
            return (built.session, {
                built.cleanup()
                relay.stop()
            })
        }
        return try makeSession(for: transport, protocolClasses: protocolClasses, delegate: delegate)
    }
    public func state(for id: Manifest.RuntimePackID) -> PackState { states[id] ?? computeLocalState(for: id) }
    public var activeDownload: (pack: Manifest.RuntimePack, state: PackState)? {
        for pack in manifest.runtimePacks { let st = state(for: pack.id); if st.isBusy { return (pack, st) } }; return nil
    }
    public func isDownloadingOverTor(_ id: Manifest.RuntimePackID) -> Bool { activeViaTor.contains(id) }
    public func packNeedsTorStart(_ id: Manifest.RuntimePackID) -> Bool { needsTorBeforeDownload?(id) ?? false }
    public func hasInstalledFilesOnDisk(_ id: Manifest.RuntimePackID) -> Bool {
        let pins = pinsForPack(id)
        guard manifest.pack(id) != nil, !pins.isEmpty, !pins.allSatisfy({ layout.isBundled($0) }) else { return false }
        if id.isDirectoryPack, FileManager.default.fileExists(atPath: layout.runtimePacksRoot.appending(path: id.rawValue).path) { return true }
        return pins.contains { FileManager.default.fileExists(atPath: layout.installedRuntimeURL($0).path) }
    }
    public func refresh() {
        for pack in manifest.runtimePacks where !(states[pack.id]?.isBusy == true) {
            let local = computeLocalState(for: pack.id)
            if case .stalePin = states[pack.id], case .installed = local { continue }
            if case .waitingForTor = states[pack.id], !local.isReady { continue }
            if case .failed = states[pack.id], !local.isReady { continue }
            states[pack.id] = local
        }
    }
    public func refreshAsync() { Task { [weak self] in await self?.refreshVerified() } }
    func refreshVerified() async {
        for pack in manifest.runtimePacks where states[pack.id]?.isBusy != true {
            let id = pack.id, version = versions[id]
            let st = await Task.detached(priority: .utility) { [manifest, layout] in
                let local = Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout)
                if case .installed(let bytes) = local, !(await Self.allPinsVerified(pack.parts.compactMap { manifest.pin(for: $0) }, layout: layout)) { return PackState.stalePin(bytesOnDisk: bytes) }
                return local
            }.value
            if version != versions[id] { continue }
            if case .waitingForTor = states[id], !st.isReady { continue }
            if case .failed = states[id], !st.isReady { continue }
            states[id] = st
        }
    }
    public func isPackEligibleOnThisMac(_ id: Manifest.RuntimePackID) -> Bool {
        !id.requiresMacOS26_2Arm64 || MacHardwareProfile.supportsManagedMlxServe
    }
    public func startDownload(_ id: Manifest.RuntimePackID, transport: PackDownloadTransport? = nil, allowTorAutoStart: Bool = true) {
        guard isPackEligibleOnThisMac(id) else {
            states[id] = .failed("mlx-serve runtime pack requires Apple Silicon and macOS 26.2 or later.")
            return
        }
        if let pack = manifest.pack(id), !state(for: id).isReady, !state(for: id).isBusy { _ = launchInstallTask(pack, explicitTransport: transport, allowTorAutoStart: allowTorAutoStart) }
    }
    public func isVerifiedOnDisk(_ id: Manifest.RuntimePackID) async -> Bool {
        let pins = pinsForPack(id)
        guard !pins.isEmpty else { return false }
        return await Self.allPinsVerified(pins, layout: layout)
    }
    public func ensureInstalled(_ id: Manifest.RuntimePackID, transport: PackDownloadTransport? = nil, allowTorAutoStart: Bool = true) async throws(Failure) {
        guard isPackEligibleOnThisMac(id) else {
            throw Failure(.partMissing, "\(id.rawValue): requires Apple Silicon and macOS 26.2 or later.")
        }
        let pins = pinsForPack(id), version = versions[id]
        let verified = !pins.isEmpty && states[id]?.isBusy != true ? await Self.allPinsVerified(pins, layout: layout) : false
        let task: Task<Void, any Error>
        if let active = inflight[id]?.task, !active.isCancelled { task = active }
        else if Task.isCancelled { throw Failure(.partMissing, "\(id.rawValue): runtime download cancelled") }
        else if version != versions[id] {
            if state(for: id).isReady, !pins.isEmpty, await Self.allPinsVerified(pins, layout: layout) { return }
            throw Failure(.partMissing, "\(id.rawValue): runtime check interrupted. Try again.")
        }
        else if verified { states[id] = computeLocalState(for: id); return }
        else if let pack = manifest.pack(id) { task = launchInstallTask(pack, explicitTransport: transport, allowTorAutoStart: allowTorAutoStart) }
        else { throw Failure(.partMissing, "\(id.rawValue): runtime pack is not configured in manifest and its files are missing") }
        do { try await task.value } catch let f as Failure { throw f } catch is CancellationError { throw Failure(.partMissing, "\(id.rawValue): runtime download cancelled") } catch { throw Failure(.partMissing, "\(id.rawValue): \(error.localizedDescription)") }
    }
    public func cancel(_ id: Manifest.RuntimePackID) {
        if let active = inflight[id], !active.task.isCancelled {
            versions[id] = UUID()
            activeViaTor.remove(id)
            active.task.cancel()
            states[id] = active.prior
            onPackInstallFinished?(id)
        }
    }
    public func cancelAll() {
        for id in Array(inflight.keys) { cancel(id) }
    }
    public func remove(_ id: Manifest.RuntimePackID) {
        cancel(id)
        versions[id] = UUID()
        try? FileManager.default.removeItem(at: partialArchiveURL(for: id))
        let pins = pinsForPack(id)
        guard manifest.pack(id) != nil, !pins.allSatisfy({ layout.isBundled($0) }) else { return }
        if id.isDirectoryPack { try? FileManager.default.removeItem(at: layout.runtimePacksRoot.appending(path: id.rawValue)) } else { for pin in pins { try? FileManager.default.removeItem(at: layout.installedRuntimeURL(pin)) } }
        if id == .vmlx { try? FileManager.default.removeItem(at: layout.vmlxWorker); try? FileManager.default.removeItem(at: layout.vmlxMetallib.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()) }
        states[id] = computeLocalState(for: id); logger.notice("removed on-demand runtime pack \(id.rawValue, privacy: .public)")
    }
    private func pinsForPack(_ id: Manifest.RuntimePackID) -> [Manifest.Pin] {
        let fallback: [Manifest.Part]
        switch id {
        case .vmlx: fallback = [.vmlxWorker, .vmlxMetallib]
        case .linuxVM: fallback = [.kernel, .initrd]
        case .privacyPoolsV2: fallback = [.privacyPoolsNode, .privacyPoolsWorker]
        case .zcash: fallback = [.zcashWallet]
        case .aztec: fallback = [.aztecHelper, .aztecProver, .aztecCrs]
        case .zama: fallback = [.zamaNode, .zamaWorker]
        case .seal: fallback = [.sealCli]
        case .orbioIncognito: fallback = [.orbioNode, .orbioWorker]
        case .mlxServe: fallback = [.mlxServeBinary, .mlxServeMetallib]
        }
        return (manifest.pack(id)?.parts ?? fallback).compactMap { manifest.pin(for: $0) }
    }
    private func computeLocalState(for id: Manifest.RuntimePackID) -> PackState {
        if let pack = manifest.pack(id) { return Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout) }
        let pins = pinsForPack(id); return (!pins.isEmpty && pins.allSatisfy { layout.isBundled($0) }) ? .bundled : .notInstalled
    }
    private nonisolated static func inspectLocalState(pack: Manifest.RuntimePack, manifest: Manifest, layout: Layout) -> PackState {
        let pins = pack.parts.compactMap { manifest.pin(for: $0) }; guard !pins.isEmpty else { return .notInstalled }
        if pins.allSatisfy({ layout.isBundled($0) }) { return .bundled }
        var total: Int64 = 0
        for pin in pins {
            guard let attrs = try? FileManager.default.attributesOfItem(atPath: layout.installedRuntimeURL(pin).path), attrs[.type] as? FileAttributeType == .typeRegular, let sz = attrs[.size] as? NSNumber else { return .notInstalled }
            total += sz.int64Value
        }
        return .installed(bytesOnDisk: pack.id.isDirectoryPack ? max(total, directoryBytes(layout.runtimePacksRoot.appending(path: pack.id.rawValue))) : total)
    }
    private nonisolated static func directoryBytes(_ dir: URL) -> Int64 {
        guard let it = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]) else { return 0 }
        var sum: Int64 = 0; for case let url as URL in it { if let v = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]), v.isRegularFile == true { sum += Int64(v.fileSize ?? 0) } }; return sum
    }
    private func partialArchiveURL(for id: Manifest.RuntimePackID) -> URL { layout.runtimes.appending(path: ".\(id.rawValue).tar.gz.part") }
    private func launchInstallTask(_ pack: Manifest.RuntimePack, explicitTransport: PackDownloadTransport?, allowTorAutoStart: Bool) -> Task<Void, any Error> {
        let id = pack.id, token = UUID(), previous = inflight[id]?.task, partURL = partialArchiveURL(for: id)
        let pins = pinsForPack(id), prior: PackState
        if case .installed(let bytes) = states[id] { prior = .stalePin(bytesOnDisk: bytes) } else { prior = state(for: id) }
        versions[id] = token
        let resolvingTor = explicitTransport == nil && allowTorAutoStart && (needsTorBeforeDownload?(id) ?? (id.isFundsPack && (fundsTransportResolver != nil || fundsTransportProvider != nil)))
        states[id] = resolvingTor ? .startingTor : .downloading(bytesDone: 0, totalBytes: Int64(pack.archiveSize))
        let task = Task<Void, any Error> { [self] in
            // A cancelled writer must release the shared partial archive before retry.
            _ = await previous?.result
            defer {
                if Task.isCancelled { try? FileManager.default.removeItem(at: partURL) }
                if versions[id] == token {
                    activeViaTor.remove(id)
                    inflight[id] = nil
                    onPackInstallFinished?(id)
                } else if !state(for: id).isBusy {
                    onPackInstallFinished?(id)
                }
            }
            do {
                try Task.checkCancellation()
                guard pins.count == pack.parts.count else { throw Failure(.partMissing, "\(id.rawValue): manifest missing one or more part pins") }
                let resolvedTransport: PackDownloadTransport?
                if let explicitTransport { resolvedTransport = explicitTransport }
                else if id.isFundsPack, let resolver = self.fundsTransportResolver { resolvedTransport = try await resolver(id, allowTorAutoStart) }
                else if id.isFundsPack, let provider = self.fundsTransportProvider { resolvedTransport = try await provider(id) }
                else if id.isFundsPack, !self.injectedSession { resolvedTransport = .torRequiredUnavailable("Downloads over Tor so GitHub and your ISP don’t log Private Money opt-in.") }
                else if let resolver = self.transportResolver { resolvedTransport = try await resolver(id, allowTorAutoStart) }
                else if let provider = self.transportProvider { resolvedTransport = try await provider(id) }
                else { resolvedTransport = nil }
                try Task.checkCancellation()
                guard versions[id] == token else { throw CancellationError() }
                if case .torRequiredUnavailable(let reason) = resolvedTransport {
                    states[id] = .waitingForTor(reason)
                    logger.notice("runtime pack \(id.rawValue, privacy: .public) waiting for Tor: \(reason, privacy: .public)")
                    throw Failure(.partMissing, reason)
                }
                if resolvedTransport?.usesTor == true { activeViaTor.insert(id) } else { activeViaTor.remove(id) }
                states[id] = .downloading(bytesDone: 0, totalBytes: Int64(pack.archiveSize))
                let dlSession: URLSession; let cleanup: @Sendable () -> Void
                if let resolvedTransport { let built = try await Self.makeSessionAsync(for: resolvedTransport, protocolClasses: self.injectedSession ? self.session.configuration.protocolClasses : nil); dlSession = built.session; cleanup = built.cleanup } else { dlSession = self.session; cleanup = {} }
                defer { cleanup() }
                try Task.checkCancellation()
                try await Self.downloadAndVerifyArchive(pack: pack, partURL: partURL, session: dlSession) { [weak self] done, total in
                    Task { @MainActor in guard let self, self.versions[id] == token, case .downloading(let current, _) = self.states[id], done >= current else { return }; self.states[id] = .downloading(bytesDone: done, totalBytes: total) }
                }
                try Task.checkCancellation()
                guard versions[id] == token else { throw CancellationError() }
                states[id] = .extracting
                let staging = layout.runtimes.appending(path: ".staging-\(token)")
                var keepBackup = false
                defer { if !keepBackup { Task.detached(priority: .utility) { try? FileManager.default.removeItem(at: staging) } } }
                let bytes = try await Self.extract(pack: pack, pins: pins, archiveURL: partURL, staging: staging)
                // No suspension between the last cancellable point, publication and Installed.
                try Task.checkCancellation()
                guard versions[id] == token else { throw CancellationError() }
                try publish(pack, pins: pins, staging: staging, keepBackup: &keepBackup)
                states[id] = .installed(bytesOnDisk: bytes)
                try? FileManager.default.removeItem(at: partURL)
                logger.notice("installed verified runtime pack \(id.rawValue, privacy: .public) (\(bytes) bytes)")
            } catch {
                try Task.checkCancellation()
                let failure = error as? Failure ?? Failure(.partMissing, "\(id.rawValue): \(error.localizedDescription)")
                if versions[id] == token, !states[id].map(\.isWaitingForTor).unwrapOrFalse { states[id] = .failed(failure.detail) }
                logger.error("runtime pack \(id.rawValue, privacy: .public) failed: \(failure.detail, privacy: .public)")
                throw failure
            }
        }
        inflight[id] = (task, prior)
        return task
    }
    @concurrent private static func allPinsVerified(_ pins: [Manifest.Pin], layout: Layout) async -> Bool {
        for pin in pins { guard (try? await Checks.sha256(layout.url(pin))) == pin.sha256 else { return false } }; return true
    }
    /// Streams runtime pack chunks directly to disk and SHA-256 without per-byte async overhead,
    /// enforcing an exact `archiveSize` ceiling and refusing HTTPS→HTTP downgrade redirects.
    private final class ArchiveStreamDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
        private struct State {
            var handle: FileHandle?
            var hasher = SHA256()
            var written: Int64 = 0
            var lastReported: Int64 = 0
            var continuation: CheckedContinuation<Void, any Error>?
        }
        private let pack: Manifest.RuntimePack
        private let partURL: URL
        private let initialExistingSize: Int64
        private let onProgress: @Sendable (Int64, Int64) -> Void
        private let state: OSAllocatedUnfairLock<State>
        private var total: Int64 { Int64(pack.archiveSize) }

        init(pack: Manifest.RuntimePack, partURL: URL, existingSize: Int64, onProgress: @escaping @Sendable (Int64, Int64) -> Void, continuation: CheckedContinuation<Void, any Error>) {
            self.pack = pack; self.partURL = partURL; self.initialExistingSize = existingSize; self.onProgress = onProgress
            self.state = OSAllocatedUnfairLock(initialState: State(continuation: continuation))
        }

        func finish(_ result: Result<Void, any Error>, deletePartial: Bool = false) {
            let cont: CheckedContinuation<Void, any Error>? = state.withLock { s in
                if let h = s.handle {
                    if case .success = result { try? h.synchronize() }
                    try? h.close()
                    s.handle = nil
                }
                let c = s.continuation; s.continuation = nil; return c
            }
            if deletePartial { try? FileManager.default.removeItem(at: partURL) }
            cont?.resume(with: result)
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            if pack.archiveURL.scheme?.lowercased() == "https", request.url?.scheme?.lowercased() != "https" {
                finish(.failure(Failure(.partMissing, "\(pack.id.rawValue): refused insecure HTTP redirect.")))
                task.cancel(); completionHandler(nil); return
            }
            completionHandler(request)
        }

        func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
            var existingSize = initialExistingSize
            if let http = response as? HTTPURLResponse {
                if http.statusCode == 200 {
                    try? FileManager.default.removeItem(at: partURL); existingSize = 0
                } else if http.statusCode != 206 {
                    finish(.failure(Failure(.partMissing, "\(pack.id.rawValue): download server returned HTTP \(http.statusCode)")))
                    completionHandler(.cancel); return
                }
            }
            if response.expectedContentLength > 0, existingSize > total || response.expectedContentLength > total - existingSize {
                let expected = existingSize <= total && response.expectedContentLength <= Int64.max - existingSize
                    ? "\(existingSize + response.expectedContentLength)"
                    : "overflow"
                finish(.failure(Failure(.partChanged, "\(pack.id.rawValue): archive exceeds pinned size (\(expected) > \(total) bytes)")), deletePartial: true)
                completionHandler(.cancel); return
            }
            do {
                var hasher = SHA256()
                if existingSize > 0 {
                    let rh = try FileHandle(forReadingFrom: partURL); defer { try? rh.close() }
                    while let chunk = try rh.read(upToCount: 4 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
                } else {
                    FileManager.default.createFile(atPath: partURL.path, contents: nil, attributes: [.posixPermissions: 0o600])
                }
                let wh = try FileHandle(forWritingTo: partURL); try wh.seekToEnd()
                let initialHasher = hasher, initialSize = existingSize
                let active = state.withLock { s -> Bool in
                    guard s.continuation != nil else { try? wh.close(); return false }
                    s.handle = wh; s.hasher = initialHasher; s.written = initialSize; s.lastReported = initialSize
                    return true
                }
                if active { onProgress(initialSize, total); completionHandler(.allow) } else { completionHandler(.cancel) }
            } catch {
                finish(.failure(error)); completionHandler(.cancel)
            }
        }

        func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
            guard !data.isEmpty else { return }
            enum Step { case ok(Int64?), overflow(Int64), failed(any Error), inactive }
            let step: Step = state.withLock { s in
                guard s.continuation != nil, let wh = s.handle else { return .inactive }
                let incoming = Int64(data.count)
                if s.written > total || incoming > total - s.written {
                    return .overflow(s.written.addingReportingOverflow(incoming).partialValue)
                }
                let nextWritten = s.written + incoming
                do {
                    s.hasher.update(data: data)
                    try wh.write(contentsOf: data)
                    s.written = nextWritten
                    if nextWritten - s.lastReported >= 512 * 1024 || nextWritten == total {
                        s.lastReported = nextWritten; return .ok(nextWritten)
                    }
                    return .ok(nil)
                } catch { return .failed(error) }
            }
            switch step {
            case .ok(let report): if let report { onProgress(report, total) }
            case .overflow(let got):
                dataTask.cancel()
                finish(.failure(Failure(.partChanged, "\(pack.id.rawValue): archive exceeds pinned size (\(got) > \(total) bytes)")), deletePartial: true)
            case .failed(let err):
                dataTask.cancel(); finish(.failure(err))
            case .inactive: break
            }
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
            if let error {
                let mapped: any Error = (error as? URLError)?.code == .cancelled ? CancellationError() : error
                finish(.failure(mapped)); return
            }
            let summary: (written: Int64, digest: String)? = state.withLock { s in
                guard s.continuation != nil else { return nil }
                if let h = s.handle { try? h.synchronize(); try? h.close(); s.handle = nil }
                return (s.written, s.hasher.finalize().cloakHexString)
            }
            guard let summary else { return }
            onProgress(summary.written, total)
            guard summary.written == total, summary.digest == pack.archiveSHA256 else {
                finish(.failure(Failure(.partChanged, "\(pack.id.rawValue): archive verification failed (expected \(pack.archiveSize) bytes / \(pack.archiveSHA256.prefix(12)), got \(summary.written) bytes / \(summary.digest.prefix(12)))")), deletePartial: true)
                return
            }
            finish(.success(()))
        }
    }

    @concurrent private static func downloadAndVerifyArchive(pack: Manifest.RuntimePack, partURL: URL, session: URLSession, onProgress: @escaping @Sendable (Int64, Int64) -> Void) async throws {
        let fm = FileManager.default, total = Int64(pack.archiveSize); try fm.createDirectory(at: partURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        var existingSize = ((try? fm.attributesOfItem(atPath: partURL.path)[.size] as? NSNumber)?.int64Value) ?? 0
        if existingSize > total { try? fm.removeItem(at: partURL); existingSize = 0 }
        if existingSize == total && existingSize > 0 { if (try? await Checks.sha256(partURL)) == pack.archiveSHA256 { onProgress(existingSize, total); return }; try? fm.removeItem(at: partURL); existingSize = 0 }
        var req = URLRequest(url: pack.archiveURL); if existingSize > 0 { req.setValue("bytes=\(existingSize)-", forHTTPHeaderField: "Range") }
        let startSize = existingSize
        try await session.cloakRunDataTask(
            for: req,
            makeDelegate: { ArchiveStreamDelegate(pack: pack, partURL: partURL, existingSize: startSize, onProgress: onProgress, continuation: $0) },
            onCancelled: { $0.finish(.failure(CancellationError())) }
        )
    }
    @concurrent private static func extract(pack: Manifest.RuntimePack, pins: [Manifest.Pin], archiveURL: URL, staging: URL) async throws -> Int64 {
        let fm = FileManager.default
        for line in try runTar(["-tvzf", archiveURL.path]).split(separator: "\n") { guard let ch = line.first else { continue }; guard ch == "-" || ch == "d" else { throw Failure(.partChanged, "\(pack.id.rawValue): archive contains disallowed non-regular entry: \(line)") } }
        for entry in try runTar(["-tzf", archiveURL.path]).split(separator: "\n") { if entry.hasPrefix("/") || entry.split(separator: "/").contains("..") { throw Failure(.partChanged, "\(pack.id.rawValue): archive contains unsafe path: \(entry)") } }
        try fm.createDirectory(at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        _ = try runTar(["-xzf", archiveURL.path, "-C", staging.path, "--no-same-owner", "--no-same-permissions"])
        var totalBytes: Int64 = 0
        for pin in pins {
            let staged = staging.appending(path: pin.path), attrs = try fm.attributesOfItem(atPath: staged.path)
            guard attrs[.type] as? FileAttributeType == .typeRegular else { throw Failure(.partChanged, "\(pin.part.rawValue): extracted entry is not a regular file") }
            let digest = try await Checks.sha256(staged); guard digest == pin.sha256 else { throw Failure(.partChanged, "\(pin.part.rawValue): extracted sha256 \(digest) differs from pinned \(pin.sha256)") }
            try fm.setAttributes([.posixPermissions: pin.part.installPermissions], ofItemAtPath: staged.path)
            totalBytes += (attrs[.size] as? NSNumber)?.int64Value ?? 0
        }
        return pack.id.isDirectoryPack ? max(totalBytes, directoryBytes(staging.appending(path: pack.id.rawValue))) : totalBytes
    }
    private func publish(_ pack: Manifest.RuntimePack, pins: [Manifest.Pin], staging: URL, keepBackup: inout Bool) throws {
        let fm = FileManager.default
        let files = pack.id.isDirectoryPack ? [(staging.appending(path: pack.id.rawValue), layout.runtimePacksRoot.appending(path: pack.id.rawValue))]
            : pins.map { (staging.appending(path: $0.path), layout.installedRuntimeURL($0)) }
        var changes: [(URL, URL, UInt32)] = []
        for (_, dst) in files { try fm.createDirectory(at: dst.deletingLastPathComponent(), withIntermediateDirectories: true) }
        for (src, dst) in files {
            var directory = ObjCBool(false)
            let mode = UInt32(fm.fileExists(atPath: dst.path, isDirectory: &directory) && directory.boolValue == pack.id.isDirectoryPack ? RENAME_SWAP : RENAME_EXCL)
            if renamex_np(src.path, dst.path, mode) != 0 {
                let error = POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                for (old, live, mode) in changes.reversed() where renamex_np(live.path, old.path, mode) != 0 { keepBackup = true }
                if keepBackup { throw Failure(.partMissing, "Couldn’t restore the previous runtime. Backup kept in \(staging.lastPathComponent).") }
                throw error
            }
            changes.append((src, dst, mode))
        }
    }
    private nonisolated static func runTar(_ arguments: [String]) throws -> String {
        let p = Process(), out = Pipe(), err = Pipe()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/tar"); p.arguments = arguments; p.standardInput = FileHandle.nullDevice; p.standardOutput = out; p.standardError = err
        try p.run()
        let errBox = OSAllocatedUnfairLock<Data>(initialState: Data()), group = DispatchGroup()
        group.enter(); DispatchQueue.global(qos: .utility).async { let d = err.fileHandleForReading.readDataToEndOfFile(); errBox.withLock { $0 = d }; group.leave() }
        let outData = out.fileHandleForReading.readDataToEndOfFile(); group.wait(); p.waitUntilExit(); let errData = errBox.withLock { $0 }
        guard p.terminationStatus == 0 else { throw Failure(.partChanged, "tar exited \(p.terminationStatus): \(String(decoding: errData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))") }
        return String(decoding: outData, as: UTF8.self)
    }
}

private extension Optional where Wrapped == Bool {
    var unwrapOrFalse: Bool { self ?? false }
}

/// Pure presentation helpers for Optional Runtime Packs grouping, smart expansion, and calm Tor-gated summaries.
public enum RuntimePackPresentation {
    public struct GroupSlice: Equatable, Sendable {
        public let group: Manifest.RuntimePackID.PackGroup
        public let packs: [Manifest.RuntimePack]
        public let shouldAutoExpand: Bool
        public let installedCount: Int
        public let staleCount: Int
        public let activeCount: Int
        public let waitingForTorCount: Int
        public let failedCount: Int
    }

    public struct Overview: Equatable, Sendable {
        public let groups: [GroupSlice]
        public let activePacks: [Manifest.RuntimePack]
        public let readyToUpdatePacks: [Manifest.RuntimePack]
        public let torOptInStalePacks: [Manifest.RuntimePack]
        public let waitingForTorPacks: [Manifest.RuntimePack]
        public let failedPacks: [Manifest.RuntimePack]
        public let allBusyStartingTor: Bool
    }

    public static func shouldAutoExpand(states: [RuntimePackManager.PackState]) -> Bool {
        states.contains { $0.isBusy || $0.isStale || $0.isWaitingForTor || $0.isFailed }
    }

    public static func buildOverview(
        packs: [Manifest.RuntimePack],
        stateFor: (Manifest.RuntimePackID) -> RuntimePackManager.PackState,
        isEligible: (Manifest.RuntimePackID) -> Bool,
        torConnected: Bool,
        torOnlyProfile: Bool,
        packNeedsTor: ((Manifest.RuntimePackID) -> Bool)? = nil
    ) -> Overview {
        var groups: [GroupSlice] = []
        var activePacks: [Manifest.RuntimePack] = []
        var readyToUpdatePacks: [Manifest.RuntimePack] = []
        var torOptInStalePacks: [Manifest.RuntimePack] = []
        var waitingForTorPacks: [Manifest.RuntimePack] = []
        var failedPacks: [Manifest.RuntimePack] = []

        for group in Manifest.RuntimePackID.PackGroup.allCases {
            let groupPacks = packs.filter { $0.id.packGroup == group }
            guard !groupPacks.isEmpty else { continue }
            let groupStates = groupPacks.map { stateFor($0.id) }
            groups.append(GroupSlice(
                group: group,
                packs: groupPacks,
                shouldAutoExpand: shouldAutoExpand(states: groupStates),
                installedCount: groupStates.count(where: \.isReady),
                staleCount: groupStates.count(where: \.isStale),
                activeCount: groupStates.count(where: \.isBusy),
                waitingForTorCount: groupStates.count(where: \.isWaitingForTor),
                failedCount: groupStates.count(where: \.isFailed)
            ))
            for (pack, st) in zip(groupPacks, groupStates) {
                if st.isBusy { activePacks.append(pack) }
                guard isEligible(pack.id) else { continue }
                switch st {
                case .stalePin:
                    let needsTorNow = packNeedsTor?(pack.id) ?? (!torConnected && (pack.id.isFundsPack || torOnlyProfile))
                    if needsTorNow { torOptInStalePacks.append(pack) } else { readyToUpdatePacks.append(pack) }
                case .waitingForTor:
                    waitingForTorPacks.append(pack)
                case .failed:
                    failedPacks.append(pack)
                default:
                    break
                }
            }
        }
        let allStartingTor = !activePacks.isEmpty && activePacks.allSatisfy { stateFor($0.id) == .startingTor }
        return Overview(
            groups: groups,
            activePacks: activePacks,
            readyToUpdatePacks: readyToUpdatePacks,
            torOptInStalePacks: torOptInStalePacks,
            waitingForTorPacks: waitingForTorPacks,
            failedPacks: failedPacks,
            allBusyStartingTor: allStartingTor
        )
    }
}
