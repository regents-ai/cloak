import CloakFFI
import Darwin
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
    public enum Verification: Sendable, Equatable { case verified, mismatch(Manifest.Model.File) }

    public private(set) var state: State {
        didSet {
            guard state != oldValue else { return }
            if case .stopped = state { pendingStart = nil }
            logger.info("\(String(describing: oldValue), privacy: .public) --> \(String(describing: self.state), privacy: .public)")
            if state != .downloading { followNetwork(); resetSpeed() }
        }
    }
    public private(set) var bytesPerSecond: Double?
    public private(set) var isReplacing = false
    public private(set) var isVerifying = false
    public private(set) var verification: Verification?
    public private(set) var removalError: String?
    public var secondsLeft: Double? { bytesPerSecond.flatMap { $0 > 0 ? Double(total - done) / $0 : nil } }
    private var inPlace: Set<String> = []; private var partial: [String: Int] = [:]; private var partialOnDisk: Set<String> = []; private var free: Int?
    private var willStage = false; private var stagingDone = 0
    public let model: Manifest.Model; public let rewords: Bool; public let fits: Bool; public let total: Int; public let hosts: [String]
    static let diskSpare = 1 << 30
    @ObservationIgnored public var onTransferStarted: (@MainActor () -> Void)?
    @ObservationIgnored private var pendingStart: (@MainActor (_ transferring: Bool) -> Void)?
    @ObservationIgnored public var policyProvider: (@MainActor () -> (profileRaw: String, offlineSessionEnforced: Bool))?
    @ObservationIgnored var fetchOverride: (@MainActor (Manifest.Model.File) async throws -> Void)?
    @ObservationIgnored private let files: [Manifest.Model.File]
    private let installedFolder, stagingFolder: URL
    private var folder: URL { isReplacing ? stagingFolder : installedFolder }
    @ObservationIgnored private let reuseRoots: [URL]
    private static let waits: [Duration] = [.seconds(2), .seconds(4), .seconds(8)]; private static let speedWindow = Duration.seconds(5)
    @ObservationIgnored private var work: Task<Void, Never>?; @ObservationIgnored private var watch: Task<Void, Never>?
    @ObservationIgnored private var diskScan: Task<Void, Never>?
    private var activeTaskID: String?
    @ObservationIgnored private var online = true; @ObservationIgnored private var samples: [(at: ContinuousClock.Instant, bytes: Int)] = []
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "download")

    isolated deinit { work?.cancel(); watch?.cancel(); diskScan?.cancel() }

    public init(model: Manifest.Model, manifest: Manifest, layout: Layout) {
        self.model = model; rewords = model.name == manifest.model; fits = model.memory == 0 ? true : manifest.answerCheck(model, hardware: .current).1 == nil
        // Only committed views are candidates. Both source and copy must match the built-in pin.
        installedFolder = layout.model(model)
        stagingFolder = layout.support.appending(path: "model-updates").appending(path: model.name)
        reuseRoots = [installedFolder, layout.support.appending(path: "model-share/runtime-views")] + LocalWeightCacheReuse.defaultSearchRoots()
        files = model.files; total = model.size
        hosts = files.compactMap { $0.url.host() }.reduce(into: []) { if !$0.contains($1) { $0.append($1) } }
        state = .stopped(nil); let s = Self.scanFiles(files: files, folder: folder); inPlace = s.inPlace; partial = s.partial; partialOnDisk = s.partialOnDisk
        if inPlace.count == files.count { state = .installed } else { updateStagingPreflight(s) }
        refreshAsync()
    }
    public convenience init(adapter: Manifest.Model.Adapter, manifest: Manifest, layout: Layout) { self.init(model: adapter.asDownloadModel(), manifest: manifest, layout: layout) }

    private nonisolated static func doneBytes(files: [Manifest.Model.File], inPlace: Set<String>, partial: [String: Int]) -> Int {
        files.reduce(0) { $0 + (inPlace.contains($1.path) ? $1.size : min(partial[$1.path] ?? 0, $1.size)) }
    }
    public var done: Int { Self.doneBytes(files: files, inPlace: inPlace, partial: partial) }
    /// The local lookup can verify and install every file without starting a transfer.
    public var isCheckingLocal: Bool { state == .downloading && activeTaskID == nil && !isVerifying }
    public var hasPartials: Bool { !partialOnDisk.isEmpty || partial.values.contains { $0 > 0 } }
    public var isUnderWay: Bool { switch state { case .downloading, .waitingForNetwork, .retrying: true; case .installed, .stopped: false } }
    public var sourceURL: URL? {
        if state == .installed, case .mismatch(let file) = verification { return file.url }
        return files.first { !inPlace.contains($0.path) }?.url ?? files.first?.url
    }
    public func installedFilesMatchPins() async throws -> Bool {
        let mismatch = try await firstMismatch(in: installedFolder)
        try Task.checkCancellation()
        if state == .installed { verification = mismatch.map(Verification.mismatch) ?? .verified }
        return mismatch == nil
    }
    public func dismissVerification() { verification = nil }
    private func firstMismatch(in directory: URL) async throws -> Manifest.Model.File? {
        guard !files.isEmpty else { throw CocoaError(.fileReadCorruptFile) }
        for file in files {
            try Task.checkCancellation()
            guard Checks.isInPlace(file, in: directory),
                  try await Checks.sha256(directory.appending(path: file.path)) == file.sha256 else { return file }
        }
        return nil
    }
    public var blocked: Block? {
        guard fits else { return .mac }
        let rem: Int
        if state == .installed, case .mismatch = verification { rem = total }
        else if !isReplacing, willStage { rem = total - stagingDone }
        else { rem = total - done }
        return free.flatMap { $0 < rem + Self.diskSpare ? .disk(needed: rem + Self.diskSpare, free: $0) : nil }
    }

    private func syncStateFromDisk() {
        guard !isReplacing else { return }
        let next: State? = inPlace.count == files.count ? .installed : (state == .installed ? .stopped(nil) : nil)
        if next != .installed { verification = nil }
        if let next, state != next { state = next }
    }
    public func refresh() { guard !isUnderWay else { return }; read(); syncStateFromDisk() }

    nonisolated private static let freeSpaceCache = Mutex<(path: String, bytes: Int?, at: ContinuousClock.Instant)?>(nil)
    nonisolated private static func existingAncestor(_ folder: URL) -> URL {
        var u = folder; while !FileManager.default.fileExists(atPath: u.path), u.pathComponents.count > 1 { u.deleteLastPathComponent() }; return u
    }
    nonisolated private static func cachedFreeSpace(at folder: URL) -> Int? {
        let ex = existingAncestor(folder), key = ex.path, now = ContinuousClock.now
        if let e = freeSpaceCache.withLock({ $0 }), e.path == key, e.at.duration(to: now) < .seconds(2) { return e.bytes }
        let b = freeSpace(at: ex); freeSpaceCache.withLock { $0 = (key, b, now) }; return b
    }
    nonisolated private static func scanFiles(files: [Manifest.Model.File], folder: URL) -> (inPlace: Set<String>, partial: [String: Int], partialOnDisk: Set<String>) {
        let ip = Set(files.filter { Checks.isInPlace($0, in: folder) }.map(\.path))
        let remaining = files.filter { !ip.contains($0.path) }
        let partMap = Dictionary(uniqueKeysWithValues: remaining.map { ($0.path, Self.partialBytes(for: $0, in: folder)) })
        let onDisk = Set(remaining.filter {
            FileManager.default.fileExists(atPath: Self.partial(for: $0, in: folder).path)
                || FileManager.default.fileExists(atPath: Self.checkpoint(for: $0, in: folder).path)
        }.map(\.path))
        return (ip, partMap, onDisk)
    }
    nonisolated private static func needsStaging(files: [Manifest.Model.File], installedFolder: URL, inPlace: Set<String>, hasPartials: Bool) -> Bool {
        if !hasPartials { return (try? FileManager.default.contentsOfDirectory(atPath: installedFolder.path).isEmpty) == false }
        return files.contains { !inPlace.contains($0.path) && FileManager.default.fileExists(atPath: installedFolder.appending(path: $0.path).path) }
    }
    @concurrent private static func scanDisk(
        files: [Manifest.Model.File], folder: URL, installedFolder: URL, stagingFolder: URL, isReplacing: Bool
    ) async -> (Set<String>, [String: Int], Set<String>, Int?, Bool, Int) {
        let (ip, p, od) = scanFiles(files: files, folder: folder)
        let ws = !isReplacing && ip.count < files.count && needsStaging(files: files, installedFolder: installedFolder, inPlace: ip, hasPartials: !od.isEmpty || p.values.contains { $0 > 0 })
        let sd = ws ? { let st = scanFiles(files: files, folder: stagingFolder); return doneBytes(files: files, inPlace: st.inPlace, partial: st.partial) }() : 0
        return (ip, p, od, cachedFreeSpace(at: folder), ws, sd)
    }
    private func updateStagingPreflight(_ s: (inPlace: Set<String>, partial: [String: Int], partialOnDisk: Set<String>)) {
        let ws = !isReplacing && s.inPlace.count < files.count && Self.needsStaging(files: files, installedFolder: installedFolder, inPlace: s.inPlace, hasPartials: !s.partialOnDisk.isEmpty || s.partial.values.contains { $0 > 0 })
        let sd = ws ? { let st = Self.scanFiles(files: files, folder: stagingFolder); return Self.doneBytes(files: files, inPlace: st.inPlace, partial: st.partial) }() : 0
        if willStage != ws { willStage = ws }; if stagingDone != sd { stagingDone = sd }
    }

    public func refreshAsync() {
        guard !isUnderWay else { return }; let files = self.files, folder = self.folder, inst = self.installedFolder, stg = self.stagingFolder, rep = self.isReplacing
        diskScan?.cancel()
        diskScan = Task { [weak self] in
            let (inPlace, partial, partialOnDisk, free, ws, sd) = await Self.scanDisk(files: files, folder: folder, installedFolder: inst, stagingFolder: stg, isReplacing: rep)
            guard let self, !Task.isCancelled, !self.isUnderWay else { return }
            if self.inPlace != inPlace { self.inPlace = inPlace }
            if self.partial != partial { self.partial = partial }
            if self.partialOnDisk != partialOnDisk { self.partialOnDisk = partialOnDisk }
            if self.free != free { self.free = free }
            if self.willStage != ws { self.willStage = ws }; if self.stagingDone != sd { self.stagingDone = sd }
            self.syncStateFromDisk()
        }
    }

    private func hasSpace(in directory: URL) -> Bool {
        let s = Self.scanFiles(files: files, folder: directory), f = Self.freeSpace(at: directory)
        if free != f { free = f }
        let rem = total - Self.doneBytes(files: files, inPlace: s.inPlace, partial: s.partial)
        return fits && (f.map { $0 >= rem + Self.diskSpare } ?? true)
    }

    public func start(onAccepted: (@MainActor () -> Void)? = nil) {
        guard case .stopped = state else { return }
        refresh()
        guard case .stopped = state else { return }
        // A new Cloak release may change the length or names of pinned files.
        // Keep a previous install separate from the transfer, including on retry.
        if !isReplacing, needsStaging {
            guard hasSpace(in: stagingFolder) else { return }
            isReplacing = true
            read()
        }
        guard blocked == nil else { return }
        removalError = nil
        // A local import can finish without ever requesting a network transfer.
        pendingStart = { [onTransferStarted] transferring in
            if transferring { onTransferStarted?() }
            onAccepted?()
        }
        begin()
    }
    private func acceptStart(transferring: Bool) {
        let action = pendingStart
        pendingStart = nil
        action?(transferring)
    }
    private var needsStaging: Bool { Self.needsStaging(files: files, installedFolder: installedFolder, inPlace: inPlace, hasPartials: hasPartials) }
    public func pause() {
        guard isUnderWay else { return }
        let cancellingTaskID = activeTaskID
        work?.cancel(); state = .stopped(.paused)
        after { d in
            if let tid = cancellingTaskID { await d.waitForFFITaskStop(tid) }
            d.read()
            d.syncStateFromDisk()
        }
    }
    public func cancel() {
        guard state != .installed else { return }
        let cancellingTaskID = activeTaskID, discardReplacement = isReplacing
        work?.cancel(); state = .stopped(nil)
        if discardReplacement { isReplacing = false; refresh() }
        after { d in
            if let tid = cancellingTaskID { await d.waitForFFITaskStop(tid) }
            if discardReplacement {
                try? FileManager.default.removeItem(at: d.stagingFolder)
                return
            }
            for f in d.files where !d.inPlace.contains(f.path) {
                d.removePartial(f)
            }; d.read()
        }
    }
    public func remove() {
        precondition(!rewords, "the model that rewords is never removed")
        if isReplacing { cancel(); return }
        verification = nil
        removalError = nil
        let cancellingTaskID = activeTaskID
        work?.cancel(); state = .stopped(nil)
        after { d in
            if let tid = cancellingTaskID { await d.waitForFFITaskStop(tid) }
            struct Req: Encodable { let modelsDir, modelId: String }; struct Res: Decodable { let removedFiles, preservedSidecars: [String] }
            let r: Res? = try? CloakFFI.invoke("models.delete_preserving_shared", params: Req(modelsDir: d.folder.deletingLastPathComponent().path, modelId: d.model.name))
            var deleteError: String?
            if r == nil || (r?.removedFiles.isEmpty == true && r?.preservedSidecars.isEmpty == true) {
                if FileManager.default.fileExists(atPath: d.folder.path) {
                    do { try FileManager.default.removeItem(at: d.folder) }
                    catch { deleteError = error.localizedDescription }
                }
            }
            try? FileManager.default.removeItem(at: d.stagingFolder)
            d.read()
            d.syncStateFromDisk()
            if let deleteError {
                d.removalError = "Could not delete model files: \(deleteError)"
            } else if d.done > 0 {
                d.removalError = "Some model files could not be removed from disk."
            }
        }
    }
    public func repair() {
        guard !isUnderWay else { return }
        let replace = FileManager.default.fileExists(atPath: installedFolder.path)
        guard hasSpace(in: replace ? stagingFolder : installedFolder) else { return }
        // SM-3: Check post-read disk preconditions before committing `isReplacing` or state change.
        let priorReplacing = isReplacing
        let priorState = state
        isReplacing = replace
        read()
        guard blocked == nil else {
            isReplacing = priorReplacing
            state = priorState
            read()
            syncStateFromDisk()
            return
        }
        removalError = nil
        state = .stopped(nil)
        begin()
    }

    private func begin() { state = .downloading; after { await $0.download() } }
    private func after(_ step: @escaping @MainActor (ModelDownload) async -> Void) {
        let prev = work; work = Task { await prev?.value; guard !Task.isCancelled else { return }; await step(self) }
    }
    private func read() {
        // A local copy can finish before an earlier background scan returns.
        diskScan?.cancel()
        let s = Self.scanFiles(files: files, folder: folder), f = Self.freeSpace(at: folder)
        if inPlace != s.inPlace { inPlace = s.inPlace }
        if partial != s.partial { partial = s.partial }
        if partialOnDisk != s.partialOnDisk { partialOnDisk = s.partialOnDisk }
        if free != f { free = f }; updateStagingPreflight(s)
    }

    private func removePartial(_ file: Manifest.Model.File) {
        try? FileManager.default.removeItem(at: Self.partial(for: file, in: folder))
        try? FileManager.default.removeItem(at: Self.checkpoint(for: file, in: folder))
    }

    private func download() async {
        defer {
            // A pause can already have been followed by a new start.
            if !Task.isCancelled && isUnderWay && state != .waitingForNetwork {
                state = .stopped(nil)
            }
        }
        // SM-5: Refresh disk/partial state after awaiting prior queued work before starting transfer.
        read()
        guard blocked == nil else { return }
        var failures = 0
        while let file = files.first(where: { !Checks.isInPlace($0, in: folder) }) {
            if await LocalWeightCacheReuse.tryImportVerified(file: file, into: folder, searchRoots: reuseRoots) {
                guard !Task.isCancelled else { return }
                if partialOnDisk.contains(file.path) { removePartial(file) }
                read(); resetSpeed(); failures = 0; continue
            }
            let before = Self.partialBytes(for: file, in: folder)
            do {
                try Task.checkCancellation()
                // Lack of a network must never interrupt a fully local import.
                followNetwork()
                if let fetchOverride { try await fetchOverride(file) } else { try await fetchViaFFI(file) }
                read()
                failures = 0
            } catch let fault as Fault {
                guard !Task.isCancelled else { return }; read()
                switch fault {
                case .mismatch:
                    logger.error("\(file.path, privacy: .public) does not match its pin; its partial is deleted")
                    state = .stopped(.mismatch(file.path)); return
                case .problem(let p):
                    logger.error("\(file.path, privacy: .public): \(String(describing: p), privacy: .public)")
                    if p == .network, !online { state = .waitingForNetwork; return }
                    let retryable = switch p { case .write: false; case .status(let c): c == 429 || c >= 500; case .network, .other: true }
                    if Self.partialBytes(for: file, in: folder) > before { failures = 0 }
                    guard retryable, failures < Self.waits.count else { state = .stopped(.failed(p)); return }
                    state = .retrying(failures: failures + 1)
                    do { try await Task.sleep(for: Self.waits[failures]) } catch { return }
                    failures += 1; state = .downloading
                }
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }; read()
                logger.error("\(file.path, privacy: .public) unexpected error: \(error.localizedDescription, privacy: .public)")
                state = .stopped(.failed(.other(error.localizedDescription))); return
            }
        }
        guard !Task.isCancelled else { return }
        if isReplacing {
            watch?.cancel(); watch = nil
            isVerifying = true
            defer { isVerifying = false }
            do {
                let badFile = try await firstMismatch(in: stagingFolder)
                try Task.checkCancellation()
                if let badFile {
                    try FileManager.default.removeItem(at: stagingFolder.appending(path: badFile.path))
                    read(); state = .stopped(.mismatch(badFile.path)); return
                }
                // Swap whole directories in one filesystem operation. A failed
                // exchange leaves the installed folder in its original location.
                if renamex_np(stagingFolder.path, installedFolder.path, UInt32(RENAME_SWAP)) != 0 {
                    let swapErr = errno
                    if swapErr == ENOENT, !FileManager.default.fileExists(atPath: installedFolder.path) {
                        try FileManager.default.createDirectory(at: installedFolder.deletingLastPathComponent(), withIntermediateDirectories: true)
                        guard renamex_np(stagingFolder.path, installedFolder.path, UInt32(RENAME_EXCL)) == 0 else {
                            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                        }
                    } else {
                        throw POSIXError(POSIXErrorCode(rawValue: swapErr) ?? .EIO)
                    }
                }
                isReplacing = false
                verification = .verified
                try? FileManager.default.removeItem(at: stagingFolder)
            } catch {
                guard !Task.isCancelled else { return }
                read(); state = .stopped(.failed(.other(error.localizedDescription))); return
            }
        }
        read(); state = .installed
        acceptStart(transferring: false)
    }

    func waitForWork() async { await work?.value }

    private func fetchViaFFI(_ file: Manifest.Model.File) async throws {
        struct FFile: Encodable { let path, remotePath, sourceRepo, sourceRevision, sha256: String; let size: UInt64 }
        struct SReq: Encodable { let modelsDir, modelId: String; let files: [FFile]; let baseUrl: String; let reuseRoots: [String]; let securityProfile: String?; let offlineSessionEnforced: Bool }
        struct TReq: Encodable { let taskId: String }; struct SRes: Decodable { let taskId: String }
        struct PRes: Decodable { struct P: Decodable { let fileBytesDownloaded: UInt64 }; let status: String; let progress: P?; let error: String? }
        let p = Self.parseHFFileURL(file.url, fallbackPath: file.path)
        let pol = policyProvider?()
        let startRes: SRes
        do {
            startRes = try CloakFFI.invoke("models.download_start", params: SReq(
                modelsDir: folder.deletingLastPathComponent().path, modelId: model.name,
                files: [FFile(path: file.path, remotePath: p.remotePath, sourceRepo: p.repo, sourceRevision: p.revision, sha256: file.sha256, size: UInt64(max(0, file.size)))],
                baseUrl: p.baseURL, reuseRoots: [],
                securityProfile: pol?.profileRaw, offlineSessionEnforced: pol?.offlineSessionEnforced ?? false))
        } catch let error as CloakFFIError where error.code == "policy_blocked" {
            // A missing local file needs a user decision. Retrying the same
            // request cannot change the current offline or privacy setting.
            throw error
        } catch { throw Fault.problem(.other(error.localizedDescription)) }
        let tid = startRes.taskId
        activeTaskID = tid
        acceptStart(transferring: true)
        defer { if activeTaskID == tid { activeTaskID = nil } }
        try await withTaskCancellationHandler {
            while true {
                try Task.checkCancellation()
                let snap: PRes = try CloakFFI.invoke("models.download_progress", params: TReq(taskId: tid))
                if let pr = snap.progress { partial[file.path] = Int(min(pr.fileBytesDownloaded, UInt64(file.size))); measure() }
                switch snap.status {
                case "completed": partial[file.path] = file.size; measure(); return
                case "cancelled": throw CancellationError()
                case "failed": throw Self.classifyFFIError(snap.error ?? "download failed")
                default: try await Task.sleep(for: .milliseconds(120))
                }
            }
        } onCancel: { let _: [String: Bool]? = try? CloakFFI.invoke("models.download_cancel", params: TReq(taskId: tid)) }
    }

    private func waitForFFITaskStop(_ tid: String) async {
        struct TReq: Encodable { let taskId: String }
        struct SRes: Decodable { let status: String }
        for _ in 0..<15 {
            guard !Task.isCancelled else { return }
            guard let snap: SRes = try? CloakFFI.invoke("models.download_progress", params: TReq(taskId: tid)),
                  snap.status == "running" else { return }
            try? await Task.sleep(for: .milliseconds(25))
        }
    }

    private func measure() {
        let now = ContinuousClock.now, bytes = done
        if let last = samples.last, bytes < last.bytes { samples = [] }
        samples.append((now, bytes)); samples.removeAll { now - $0.at > Self.speedWindow }
        if let first = samples.first, now - first.at >= .seconds(1) { bytesPerSecond = Double(bytes - first.bytes) / ((now - first.at) / .seconds(1)) }
    }
    private func resetSpeed() { samples = []; if bytesPerSecond != nil { bytesPerSecond = nil } }
    private func followNetwork() {
        guard isUnderWay else { watch?.cancel(); watch = nil; online = true; return }
        if watch == nil { watch = Task { for await o in Self.paths() { networkChanged(o) } } }
    }
    private func networkChanged(_ online: Bool) {
        self.online = online
        switch (state, online) {
        case (.downloading, false), (.retrying, false):
            // SM-4: Wait for any in-flight FFI download task to quiesce before a reconnect begins a new one.
            let cancellingTaskID = activeTaskID
            work?.cancel()
            state = .waitingForNetwork
            if let cancellingTaskID {
                after { d in await d.waitForFFITaskStop(cancellingTaskID) }
            }
        case (.waitingForNetwork, true): begin()
        default: break
        }
    }
}

extension ModelDownload {
    enum Fault: Error, Equatable { case mismatch, problem(Problem) }
    private struct ParallelCheckpoint: Decodable {
        struct Segment: Decodable { let start: UInt64; let end: UInt64; let completed: UInt64 }
        let totalBytes: UInt64; let sha256: String; let segments: [Segment]
    }
    nonisolated static func partial(for file: Manifest.Model.File, in folder: URL) -> URL { folder.appending(path: file.path + ".part") }
    nonisolated static func checkpoint(for file: Manifest.Model.File, in folder: URL) -> URL { folder.appending(path: file.path + ".part.json") }
    nonisolated static func size(of url: URL) -> Int { (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0 }
    /// Returns true downloaded bytes for a partial file: reads `.part.json` segment totals for
    /// preallocated parallel range downloads (`set_len(file.size)`), falling back to file length
    /// only for single-stream sequential `.part` files that have no checkpoint sidecar.
    nonisolated static func partialBytes(for file: Manifest.Model.File, in folder: URL) -> Int {
        let partURL = partial(for: file, in: folder)
        guard FileManager.default.fileExists(atPath: partURL.path) else { return 0 }
        let ckptURL = checkpoint(for: file, in: folder)
        if FileManager.default.fileExists(atPath: ckptURL.path) {
            let totalU64 = UInt64(max(0, file.size))
            guard let data = try? Data(contentsOf: ckptURL),
                  let ckpt = try? JSONDecoder().decode(ParallelCheckpoint.self, from: data),
                  ckpt.totalBytes == totalU64,
                  ckpt.sha256.caseInsensitiveCompare(file.sha256) == .orderedSame,
                  Self.size(of: partURL) == file.size else { return 0 }
            var sum: UInt64 = 0
            for seg in ckpt.segments where seg.start <= seg.end {
                let cap = seg.end - seg.start + 1
                let add = min(seg.completed, cap)
                sum = sum >= totalU64 - add ? totalU64 : sum + add
            }
            return Int(min(sum, totalU64))
        }
        return min(Self.size(of: partURL), file.size)
    }
    nonisolated static func freeSpace(at folder: URL) -> Int? { (try? existingAncestor(folder).resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?.volumeAvailableCapacityForImportantUsage.map(Int.init) }
    nonisolated static func paths() -> AsyncStream<Bool> {
        AsyncStream { c in let m = NWPathMonitor(); m.pathUpdateHandler = { c.yield($0.status == .satisfied) }; c.onTermination = { _ in m.cancel() }; m.start(queue: DispatchQueue(label: "sh.regents.cloak.app.network")) }
    }
    nonisolated static func parseHFFileURL(_ url: URL, fallbackPath: String) -> (baseURL: String, repo: String, revision: String, remotePath: String) {
        let base = "\(url.scheme ?? "https")://\(url.host() ?? "huggingface.co")\(url.port.map { ":\($0)" } ?? "")", parts = url.pathComponents.filter { $0 != "/" }
        if let i = parts.firstIndex(of: "resolve"), i >= 2, i + 2 < parts.count { return (base, parts[0..<i].joined(separator: "/"), parts[i + 1], parts[(i + 2)...].joined(separator: "/")) }
        return (base, parts.prefix(2).joined(separator: "/"), "main", fallbackPath)
    }
    nonisolated static func classifyFFIError(_ msg: String) -> Fault {
        let low = msg.lowercased()
        if low.contains("didn't match") || low.contains("checksum") || low.contains("mismatch") { return .mismatch }
        if low.contains("free space") || low.contains("save the model") { return .problem(.write) }
        if let m = msg.firstMatch(of: /HTTP (\d{3})/), let code = Int(m.1) { return .problem(.status(code)) }
        return .problem(.network)
    }
}
