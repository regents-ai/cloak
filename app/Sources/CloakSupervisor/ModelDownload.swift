import CryptoKit
import Foundation
import Network
import Observation
import os
import Synchronization

@MainActor @Observable
public final class ModelDownload {
    public enum State: Sendable, Equatable { case installed, stopped(Stop?), downloading, waitingForNetwork, retrying(failures: Int) }
    public enum Stop: Sendable, Equatable { case paused, mismatch(String), failed(Problem) }
    public enum Problem: Sendable, Equatable { case network, status(Int), write, other(String) }
    public enum Block: Sendable, Equatable { case mac, disk(needed: Int, free: Int) }

    public private(set) var state: State {
        didSet {
            guard state != oldValue else { return }
            logger.info("\(String(describing: oldValue), privacy: .public) --> \(String(describing: self.state), privacy: .public)")
            followNetwork(); if state != .downloading { resetSpeed() }
        }
    }

    public private(set) var bytesPerSecond: Double?
    public var secondsLeft: Double? { bytesPerSecond.flatMap { $0 > 0 ? Double(total - done) / $0 : nil } }
    private var inPlace: Set<String> = []; private var partial: [String: Int] = [:]; private var free: Int?
    public let model: Manifest.Model; public let rewords: Bool; public let fits: Bool; public let total: Int; public let hosts: [String]
    static let diskSpare = 1 << 30
    @ObservationIgnored public var onWillStart: (@MainActor () -> Void)?
    @ObservationIgnored private let files: [Manifest.Model.File]; @ObservationIgnored private let folder: URL
    private static let waits: [Duration] = [.seconds(2), .seconds(4), .seconds(8)]; private static let speedWindow = Duration.seconds(5)
    @ObservationIgnored private lazy var session: URLSession = Self.session()
    @ObservationIgnored private var work: Task<Void, Never>?; @ObservationIgnored private var watch: Task<Void, Never>?
    @ObservationIgnored private var online = true; @ObservationIgnored private var samples: [(at: ContinuousClock.Instant, bytes: Int)] = []
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "download")

    public init(model: Manifest.Model, manifest: Manifest, layout: Layout) {
        self.model = model; rewords = model.name == manifest.model
        fits = model.memory == 0 ? true : manifest.answerCheck(model, hardware: .current).1 == nil
        files = model.files; folder = layout.model(model); total = model.size
        hosts = files.compactMap { $0.url.host() }.reduce(into: []) { if !$0.contains($1) { $0.append($1) } }
        state = .stopped(nil)
        let scanned = Self.scanFiles(files: files, folder: folder)
        inPlace = scanned.inPlace; partial = scanned.partial; if inPlace.count == files.count { state = .installed }
        refreshAsync()
    }

    public convenience init(adapter: Manifest.Model.Adapter, manifest: Manifest, layout: Layout) {
        self.init(model: adapter.asDownloadModel(), manifest: manifest, layout: layout)
    }

    public var done: Int { files.reduce(0) { $0 + (inPlace.contains($1.path) ? $1.size : min(partial[$1.path] ?? 0, $1.size)) } }
    public var hasPartials: Bool { partial.values.contains { $0 > 0 } }
    public var isUnderWay: Bool { switch state { case .downloading, .waitingForNetwork, .retrying: true; case .installed, .stopped: false } }

    public func installedFilesMatchPins() async throws -> Bool {
        for f in files { guard Checks.isInPlace(f, in: folder), try await Checks.sha256(folder.appending(path: f.path)) == f.sha256 else { return false } }
        return true
    }

    public var blocked: Block? {
        guard fits else { return .mac }
        let rem = files.reduce(0) { $0 + (inPlace.contains($1.path) ? 0 : $1.size - min(partial[$1.path] ?? 0, $1.size)) }
        return free.flatMap { $0 < rem + Self.diskSpare ? .disk(needed: rem + Self.diskSpare, free: $0) : nil }
    }

    private func syncStateFromDisk() {
        let next: State? = inPlace.count == files.count ? .installed : (state == .installed ? .stopped(nil) : nil)
        if let next, state != next { state = next }
    }
    public func refresh() { guard !isUnderWay else { return }; read(); syncStateFromDisk() }

    nonisolated private static let freeSpaceCache = Mutex<(path: String, bytes: Int?, at: ContinuousClock.Instant)?>(nil)
    nonisolated private static func existingAncestor(_ folder: URL) -> URL {
        var url = folder; while !FileManager.default.fileExists(atPath: url.path), url.pathComponents.count > 1 { url.deleteLastPathComponent() }; return url
    }
    nonisolated private static func cachedFreeSpace(at folder: URL) -> Int? {
        let existing = existingAncestor(folder), key = existing.path, now = ContinuousClock.now
        if let e = freeSpaceCache.withLock({ $0 }), e.path == key, e.at.duration(to: now) < .seconds(2) { return e.bytes }
        let bytes = freeSpace(at: existing); freeSpaceCache.withLock { $0 = (key, bytes, now) }; return bytes
    }
    nonisolated private static func scanFiles(files: [Manifest.Model.File], folder: URL) -> (inPlace: Set<String>, partial: [String: Int]) {
        let inPlace = Set(files.filter { Checks.isInPlace($0, in: folder) }.map(\.path))
        let partial = Dictionary(uniqueKeysWithValues: files.filter { !inPlace.contains($0.path) }.map { ($0.path, Self.size(of: Self.partial(for: $0, in: folder))) })
        return (inPlace, partial)
    }
    @concurrent private static func scanDisk(files: [Manifest.Model.File], folder: URL) async -> (Set<String>, [String: Int], Int?) {
        let (inPlace, partial) = scanFiles(files: files, folder: folder); return (inPlace, partial, cachedFreeSpace(at: folder))
    }

    public func refreshAsync() {
        guard !isUnderWay else { return }
        let files = self.files, folder = self.folder
        Task { [weak self] in
            let (inPlace, partial, free) = await Self.scanDisk(files: files, folder: folder)
            guard let self, !self.isUnderWay else { return }
            if self.inPlace != inPlace { self.inPlace = inPlace }
            if self.partial != partial { self.partial = partial }
            if self.free != free { self.free = free }
            self.syncStateFromDisk()
        }
    }

    public func start() {
        guard case .stopped = state else { return }
        refresh(); guard case .stopped = state, blocked == nil else { return }; onWillStart?(); begin()
    }
    public func pause() {
        guard isUnderWay else { return }
        work?.cancel(); state = .stopped(.paused)
        after { d in d.read(); if d.inPlace.count == d.files.count { d.state = .installed } }
    }
    public func cancel() {
        guard state != .installed else { return }
        work?.cancel(); state = .stopped(nil)
        after { d in for f in d.files where !d.inPlace.contains(f.path) { try? FileManager.default.removeItem(at: Self.partial(for: f, in: d.folder)) }; d.read() }
    }
    public func remove() {
        precondition(!rewords, "the model that rewords is never removed")
        work?.cancel(); state = .stopped(nil); after { d in try? FileManager.default.removeItem(at: d.folder); d.read() }
    }
    public func repair() {
        work?.cancel(); state = .stopped(nil)
        after { d in try? FileManager.default.removeItem(at: d.folder); d.read(); if d.blocked == nil { d.state = .downloading; await d.download() } }
    }

    private func begin() { state = .downloading; after { await $0.download() } }
    private func after(_ step: @escaping @MainActor (ModelDownload) async -> Void) {
        let prev = work; work = Task { await prev?.value; guard !Task.isCancelled else { return }; await step(self) }
    }
    private func read() {
        let s = Self.scanFiles(files: files, folder: folder), f = Self.freeSpace(at: folder)
        if inPlace != s.inPlace { inPlace = s.inPlace }
        if partial != s.partial { partial = s.partial }
        if free != f { free = f }
    }

    private func download() async {
        var failures = 0
        while let file = files.first(where: { !Checks.isInPlace($0, in: folder) }) {
            if await LocalWeightCacheReuse.tryImportVerified(file: file, into: folder) {
                guard !Task.isCancelled else { return }; read(); resetSpeed(); failures = 0; continue
            }
            let before = Self.size(of: Self.partial(for: file, in: folder))
            do { try await fetch(file); failures = 0 }
            catch let fault as Fault {
                guard !Task.isCancelled else { return }; read()
                switch fault {
                case .mismatch:
                    logger.error("\(file.path, privacy: .public) does not match its pin; its partial is deleted")
                    state = .stopped(.mismatch(file.path)); return
                case .problem(let p):
                    logger.error("\(file.path, privacy: .public): \(String(describing: p), privacy: .public)")
                    if p == .network, !online { state = .waitingForNetwork; return }
                    let retryable = switch p { case .write: false; case .status(let c): c == 429 || c >= 500; case .network, .other: true }
                    if Self.size(of: Self.partial(for: file, in: folder)) > before { failures = 0 }
                    guard retryable, failures < Self.waits.count else { state = .stopped(.failed(p)); return }
                    state = .retrying(failures: failures + 1)
                    do { try await Task.sleep(for: Self.waits[failures]) } catch { return }
                    failures += 1; state = .downloading
                }
            } catch { return }
        }
        guard !Task.isCancelled else { return }; read(); state = .installed
    }

    private func fetch(_ file: Manifest.Model.File) async throws {
        let (updates, update) = AsyncStream.makeStream(of: Int.self, bufferingPolicy: .bufferingNewest(1))
        let follow = Task { for await bytes in updates { partial[file.path] = bytes; measure() } }
        do { try await Self.fetch(file, into: folder, session: session) { update.yield($0) } }
        catch { update.finish(); await follow.value; throw error }
        update.finish(); await follow.value
    }

    private func measure() {
        let now = ContinuousClock.now, bytes = done
        if let last = samples.last, bytes < last.bytes { samples = [] }
        samples.append((now, bytes)); samples.removeAll { now - $0.at > Self.speedWindow }
        guard let first = samples.first, now - first.at >= .seconds(1) else { return }
        bytesPerSecond = Double(bytes - first.bytes) / ((now - first.at) / .seconds(1))
    }
    private func resetSpeed() { samples = []; if bytesPerSecond != nil { bytesPerSecond = nil } }
    private func followNetwork() {
        guard isUnderWay else { watch?.cancel(); watch = nil; online = true; return }
        guard watch == nil else { return }
        watch = Task { for await online in Self.paths() { networkChanged(online) } }
    }
    private func networkChanged(_ online: Bool) {
        self.online = online
        switch (state, online) {
        case (.downloading, false), (.retrying, false): work?.cancel(); state = .waitingForNetwork
        case (.waitingForNetwork, true): begin()
        default: break
        }
    }
}

extension ModelDownload {
    enum Fault: Error, Equatable { case mismatch, problem(Problem) }
    nonisolated static func partial(for file: Manifest.Model.File, in folder: URL) -> URL { folder.appending(path: file.path + ".part") }
    nonisolated static func size(of url: URL) -> Int { (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0 }
    nonisolated static func freeSpace(at folder: URL) -> Int? {
        (try? existingAncestor(folder).resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?.volumeAvailableCapacityForImportantUsage.map(Int.init)
    }
    nonisolated static func paths() -> AsyncStream<Bool> {
        AsyncStream { c in
            let m = NWPathMonitor(); m.pathUpdateHandler = { c.yield($0.status == .satisfied) }
            c.onTermination = { _ in m.cancel() }; m.start(queue: DispatchQueue(label: "sh.regents.cloak.app.network"))
        }
    }
    nonisolated static func session() -> URLSession {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.httpAdditionalHeaders = ["User-Agent": "curl/8.7.1"]; cfg.urlCache = nil
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData; cfg.timeoutIntervalForRequest = 60
        let q = OperationQueue(); q.maxConcurrentOperationCount = 1
        return URLSession(configuration: cfg, delegate: nil, delegateQueue: q)
    }

    @concurrent
    static func fetch(_ file: Manifest.Model.File, into folder: URL, session: URLSession, progress: @escaping @Sendable (Int) -> Void) async throws {
        let destination = folder.appending(path: file.path), partial = partial(for: file, in: folder)
        let handle: FileHandle
        do {
            try FileManager.default.createDirectory(at: partial.deletingLastPathComponent(), withIntermediateDirectories: true)
            if !FileManager.default.fileExists(atPath: partial.path) { try Data().write(to: partial) }
            handle = try FileHandle(forUpdating: partial)
        } catch { throw Fault.problem(.write) }

        var hasher = SHA256(), have = 0
        do {
            while try autoreleasepool(invoking: {
                try Task.checkCancellation()
                guard let block = try handle.read(upToCount: 8 << 20), !block.isEmpty else { return false }
                hasher.update(data: block); have += block.count; return true
            }) {}
        } catch { try? handle.close(); throw error is CancellationError ? error : Fault.problem(.write) }
        guard have < file.size else { try settle(file, handle: handle, hasher: hasher, size: have, partial: partial, destination: destination); return }
        do { try Task.checkCancellation() } catch { try? handle.close(); throw error }

        var req = URLRequest(url: file.url); if have > 0 { req.setValue("bytes=\(have)-", forHTTPHeaderField: "Range") }
        let transfer = Transfer(file: file, partial: partial, destination: destination, handle: handle, hasher: hasher, written: have, progress: progress)
        let task = session.dataTask(with: req); task.delegate = transfer
        try await withTaskCancellationHandler { task.resume(); try await transfer.outcome.wait() } onCancel: { task.cancel() }
    }

    nonisolated static func settle(_ file: Manifest.Model.File, handle: FileHandle, hasher: SHA256, size: Int, partial: URL, destination: URL) throws(Fault) {
        let digest = hasher.finalize().map { String(format: "%02x", $0) }.joined()
        guard size == file.size, digest == file.sha256 else { try? handle.close(); try? FileManager.default.removeItem(at: partial); throw .mismatch }
        do { try handle.synchronize(); try handle.close() } catch { throw .problem(.write) }
        guard rename(partial.path, destination.path) == 0 else { throw .problem(.write) }
    }
}

private final class Transfer: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    let outcome = Outcome()
    private let file: Manifest.Model.File, partial, destination: URL, progress: @Sendable (Int) -> Void
    private var handle: FileHandle?, hasher: SHA256, written, reported: Int
    private static let network: Set<URLError.Code> = [.notConnectedToInternet, .networkConnectionLost, .timedOut, .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .dataNotAllowed]

    init(file: Manifest.Model.File, partial: URL, destination: URL, handle: FileHandle, hasher: SHA256, written: Int, progress: @escaping @Sendable (Int) -> Void) {
        self.file = file; self.partial = partial; self.destination = destination; self.handle = handle
        self.hasher = hasher; self.written = written; reported = written; self.progress = progress
    }

    func urlSession(_ s: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        guard let handle else { return completionHandler(.cancel) }
        let http = response as? HTTPURLResponse
        switch http?.statusCode {
        case 206:
            guard (http?.value(forHTTPHeaderField: "Content-Range") ?? "").hasPrefix("bytes \(written)-") else {
                end(ModelDownload.Fault.problem(.other("the host sent another part of the file than the one asked for"))); return completionHandler(.cancel)
            }
        case 200:
            do { try handle.truncate(atOffset: 0) } catch { end(ModelDownload.Fault.problem(.write)); return completionHandler(.cancel) }
            hasher = SHA256(); written = 0; reported = 0; progress(0)
        default: end(ModelDownload.Fault.problem(.status(http?.statusCode ?? 0))); return completionHandler(.cancel)
        }
        completionHandler(.allow)
    }

    func urlSession(_ s: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard let handle else { return }
        guard written + data.count <= file.size else { dataTask.cancel(); mismatch(); return }
        do { try handle.write(contentsOf: data) } catch { dataTask.cancel(); end(ModelDownload.Fault.problem(.write)); return }
        hasher.update(data: data); written += data.count
        if written - reported >= 8 << 20 { reported = written; progress(written) }
    }

    func urlSession(_ s: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        guard let handle else { return }
        if let error {
            let code = (error as? URLError)?.code
            end(code == .cancelled ? CancellationError() : ModelDownload.Fault.problem(code.map(Self.network.contains) == true ? .network : .other(error.localizedDescription))); return
        }
        progress(written); guard written == file.size else { return end(ModelDownload.Fault.problem(.network)) }
        self.handle = nil
        do throws(ModelDownload.Fault) { try ModelDownload.settle(file, handle: handle, hasher: hasher, size: written, partial: partial, destination: destination); outcome.end(.success(())) }
        catch { outcome.end(.failure(error)) }
    }

    private func mismatch() { try? handle?.close(); handle = nil; try? FileManager.default.removeItem(at: partial); progress(0); outcome.end(.failure(ModelDownload.Fault.mismatch)) }
    private func end(_ error: any Error) { try? handle?.close(); handle = nil; progress(written); outcome.end(.failure(error)) }
}

private final class Outcome: Sendable {
    private enum Slot { case open, waiting(CheckedContinuation<Void, any Error>), ended(Result<Void, any Error>) }
    private let slot = Mutex(Slot.open)

    func wait() async throws {
        try await withCheckedThrowingContinuation { cont in
            let ended: Result<Void, any Error>? = slot.withLock { if case .ended(let r) = $0 { return r }; $0 = .waiting(cont); return nil }
            if let ended { cont.resume(with: ended) }
        }
    }

    func end(_ result: Result<Void, any Error>) {
        let waiting: CheckedContinuation<Void, any Error>? = slot.withLock {
            switch $0 { case .open: $0 = .ended(result); return nil; case .waiting(let c): $0 = .ended(result); return c; case .ended: return nil }
        }
        waiting?.resume(with: result)
    }
}
