import CloakControl
import CryptoKit
import Foundation
import Observation
import os

@MainActor @Observable
public final class RuntimePackManager {
    public enum PackState: Sendable, Equatable {
        case bundled, installed(bytesOnDisk: Int64), stalePin(bytesOnDisk: Int64), notInstalled, downloading(bytesDone: Int64, totalBytes: Int64), extracting, failed(String)
        public var isReady: Bool { switch self { case .bundled, .installed: true; default: false } }
        public var isBusy: Bool { switch self { case .downloading, .extracting: true; default: false } }
    }

    public let manifest: Manifest; public let layout: Layout
    public private(set) var states: [Manifest.RuntimePackID: PackState] = [:]
    @ObservationIgnored private var inflight: [Manifest.RuntimePackID: Task<Void, any Error>] = [:]
    @ObservationIgnored private var inflightTokens: [Manifest.RuntimePackID: UUID] = [:]
    @ObservationIgnored private var priorStates: [Manifest.RuntimePackID: PackState] = [:]
    @ObservationIgnored private let session: URLSession
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "runtime-packs")

    public init(manifest: Manifest, layout: Layout, session: URLSession? = nil) {
        self.manifest = manifest; self.layout = layout
        if let session { self.session = session } else {
            let cfg = URLSessionConfiguration.ephemeral
            cfg.waitsForConnectivity = false; cfg.timeoutIntervalForRequest = 45; cfg.timeoutIntervalForResource = 3600
            self.session = URLSession(configuration: cfg)
        }
        refresh()
    }

    public func state(for id: Manifest.RuntimePackID) -> PackState { states[id] ?? computeLocalState(for: id) }
    public var activeDownload: (pack: Manifest.RuntimePack, state: PackState)? {
        for pack in manifest.runtimePacks { let st = state(for: pack.id); if st.isBusy { return (pack, st) } }
        return nil
    }
    public func refresh() {
        for pack in manifest.runtimePacks where !(states[pack.id]?.isBusy == true) {
            let local = computeLocalState(for: pack.id)
            if case .stalePin = states[pack.id], case .installed = local { continue }
            states[pack.id] = local
        }
    }

    public func refreshAsync() { Task { [weak self] in await self?.refreshVerified() } }

    func refreshVerified() async {
        let packs = manifest.runtimePacks, manifest = self.manifest, layout = self.layout
        let computed = await Task.detached(priority: .utility) {
            var out: [Manifest.RuntimePackID: PackState] = [:]
            for pack in packs {
                var st = Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout)
                if case .installed(let bytes) = st {
                    let pins = pack.parts.compactMap { manifest.pin(for: $0) }
                    if !(await Self.allPinsVerified(pins, layout: layout)) { st = .stalePin(bytesOnDisk: bytes) }
                }
                out[pack.id] = st
            }
            return out
        }.value
        for (id, st) in computed where self.inflight[id] == nil { self.states[id] = st }
    }

    public func startDownload(_ id: Manifest.RuntimePackID) { guard !state(for: id).isReady, inflight[id] == nil else { return }; _ = launchInstallTask(for: id) }

    public func ensureInstalled(_ id: Manifest.RuntimePackID) async throws(Failure) {
        let pins = pinsForPack(id)
        if !pins.isEmpty, await Self.allPinsVerified(pins, layout: layout) { states[id] = computeLocalState(for: id); return }
        guard manifest.pack(id) != nil else { throw Failure(.partMissing, "\(id.rawValue): runtime pack is not configured in manifest and its files are missing") }
        let task = inflight[id] ?? launchInstallTask(for: id)
        do { try await task.value }
        catch let f as Failure { throw f }
        catch is CancellationError { throw Failure(.partMissing, "\(id.rawValue): runtime download cancelled") }
        catch { throw Failure(.partMissing, "\(id.rawValue): \(error.localizedDescription)") }
    }

    public func cancel(_ id: Manifest.RuntimePackID) {
        inflight[id]?.cancel(); inflight[id] = nil; inflightTokens[id] = nil
        try? FileManager.default.removeItem(at: partialArchiveURL(for: id))
        let prior = priorStates.removeValue(forKey: id)
        let local = computeLocalState(for: id)
        if case .stalePin = prior, case .installed = local { states[id] = prior; refreshAsync() }
        else { states[id] = local }
    }

    public func remove(_ id: Manifest.RuntimePackID) {
        priorStates[id] = nil; cancel(id); guard let pack = manifest.pack(id) else { return }
        let pins = pack.parts.compactMap { manifest.pin(for: $0) }
        guard !pins.allSatisfy({ layout.isBundled($0) }) else { return }
        if id == .privacyPoolsV2 {
            try? FileManager.default.removeItem(at: layout.runtimePacksRoot.appending(path: id.rawValue))
        } else {
            for pin in pins { try? FileManager.default.removeItem(at: layout.installedRuntimeURL(pin)) }
        }
        if id == .vmlx {
            try? FileManager.default.removeItem(at: layout.vmlxWorker)
            try? FileManager.default.removeItem(at: layout.vmlxMetallib.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent())
        }
        states[id] = computeLocalState(for: id); logger.notice("removed on-demand runtime pack \(id.rawValue, privacy: .public)")
    }

    private func pinsForPack(_ id: Manifest.RuntimePackID) -> [Manifest.Pin] {
        let fallback: [Manifest.Part] = switch id {
        case .vmlx: [.vmlxWorker, .vmlxMetallib]
        case .linuxVM: [.kernel, .initrd]
        case .privacyPoolsV2: [.privacyPoolsNode, .privacyPoolsWorker]
        }
        return (manifest.pack(id)?.parts ?? fallback).compactMap { manifest.pin(for: $0) }
    }
    private func computeLocalState(for id: Manifest.RuntimePackID) -> PackState {
        if let pack = manifest.pack(id) { return Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout) }
        let pins = pinsForPack(id); return (!pins.isEmpty && pins.allSatisfy { layout.isBundled($0) }) ? .bundled : .notInstalled
    }
    private nonisolated static func inspectLocalState(pack: Manifest.RuntimePack, manifest: Manifest, layout: Layout) -> PackState {
        let pins = pack.parts.compactMap { manifest.pin(for: $0) }
        guard !pins.isEmpty else { return .notInstalled }
        if pins.allSatisfy({ layout.isBundled($0) }) { return .bundled }
        var total: Int64 = 0
        for pin in pins {
            guard let attrs = try? FileManager.default.attributesOfItem(atPath: layout.installedRuntimeURL(pin).path),
                  attrs[.type] as? FileAttributeType == .typeRegular, let sz = attrs[.size] as? NSNumber else { return .notInstalled }
            total += sz.int64Value
        }
        return .installed(bytesOnDisk: pack.id == .privacyPoolsV2 ? max(total, directoryBytes(layout.runtimePacksRoot.appending(path: pack.id.rawValue))) : total)
    }
    private nonisolated static func directoryBytes(_ dir: URL) -> Int64 {
        guard let it = FileManager.default.enumerator(at: dir, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]) else { return 0 }
        var sum: Int64 = 0
        for case let url as URL in it {
            if let v = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]), v.isRegularFile == true { sum += Int64(v.fileSize ?? 0) }
        }
        return sum
    }
    private func partialArchiveURL(for id: Manifest.RuntimePackID) -> URL { layout.runtimes.appending(path: ".\(id.rawValue).tar.gz.part") }

    private func launchInstallTask(for id: Manifest.RuntimePackID) -> Task<Void, any Error> {
        let token = UUID(); let prior = states[id]
        priorStates[id] = prior; inflightTokens[id] = token
        let task = Task<Void, any Error> { [weak self] in
            guard let self else { return }
            defer {
                if self.inflightTokens[id] == token {
                    self.inflight[id] = nil; self.inflightTokens[id] = nil; self.priorStates[id] = nil
                }
            }
            guard let pack = self.manifest.pack(id) else { throw Failure(.partMissing, "\(id.rawValue): missing pack descriptor") }
            let pins = pack.parts.compactMap { self.manifest.pin(for: $0) }
            guard pins.count == pack.parts.count else { throw Failure(.partMissing, "\(id.rawValue): manifest missing one or more part pins") }
            let partURL = self.partialArchiveURL(for: id)
            self.states[id] = .downloading(bytesDone: 0, totalBytes: Int64(pack.archiveSize))
            self.logger.notice("downloading runtime pack \(id.rawValue, privacy: .public) (\(pack.archiveSize) bytes)")
            do {
                try await Self.downloadAndVerifyArchive(pack: pack, partURL: partURL, session: self.session) { [weak self] done, total in
                    Task { @MainActor in
                        guard let self, self.inflightTokens[id] == token, case .downloading = self.states[id] else { return }
                        self.states[id] = .downloading(bytesDone: done, totalBytes: total)
                    }
                }
                try Task.checkCancellation()
                guard self.inflightTokens[id] == token else { throw CancellationError() }
                self.states[id] = .extracting
                let installedBytes = try await Self.extractAndInstall(pack: pack, pins: pins, archiveURL: partURL, layout: self.layout)
                try Task.checkCancellation()
                guard self.inflightTokens[id] == token else { throw CancellationError() }
                try? FileManager.default.removeItem(at: partURL); self.states[id] = .installed(bytesOnDisk: installedBytes)
                self.logger.notice("installed verified runtime pack \(id.rawValue, privacy: .public) (\(installedBytes) bytes)")
            } catch is CancellationError {
                if self.inflightTokens[id] == token {
                    let local = self.computeLocalState(for: id)
                    if case .stalePin = prior, case .installed = local { self.states[id] = prior; self.refreshAsync() }
                    else { self.states[id] = local }
                }
                throw CancellationError()
            } catch let failure as Failure {
                if self.inflightTokens[id] == token { self.states[id] = .failed(failure.detail) }
                self.logger.error("runtime pack \(id.rawValue, privacy: .public) failed: \(failure.detail, privacy: .public)"); throw failure
            } catch {
                let msg = error.localizedDescription
                if self.inflightTokens[id] == token { self.states[id] = .failed(msg) }
                self.logger.error("runtime pack \(id.rawValue, privacy: .public) failed: \(msg, privacy: .public)")
                throw Failure(.partMissing, "\(id.rawValue): \(msg)")
            }
        }
        inflight[id] = task; return task
    }

    @concurrent private static func allPinsVerified(_ pins: [Manifest.Pin], layout: Layout) async -> Bool {
        for pin in pins { guard (try? await Checks.sha256(layout.url(pin))) == pin.sha256 else { return false } }
        return true
    }

    @concurrent private static func downloadAndVerifyArchive(pack: Manifest.RuntimePack, partURL: URL, session: URLSession, onProgress: @escaping @Sendable (Int64, Int64) -> Void) async throws {
        let fm = FileManager.default, total = Int64(pack.archiveSize)
        try fm.createDirectory(at: partURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        var existingSize = ((try? fm.attributesOfItem(atPath: partURL.path)[.size] as? NSNumber)?.int64Value) ?? 0
        if existingSize > total { try? fm.removeItem(at: partURL); existingSize = 0 }
        if existingSize == total && existingSize > 0 {
            if (try? await Checks.sha256(partURL)) == pack.archiveSHA256 { onProgress(existingSize, total); return }
            try? fm.removeItem(at: partURL); existingSize = 0
        }
        var req = URLRequest(url: pack.archiveURL); if existingSize > 0 { req.setValue("bytes=\(existingSize)-", forHTTPHeaderField: "Range") }
        let (bytes, response) = try await session.bytes(for: req)
        if let http = response as? HTTPURLResponse {
            if http.statusCode == 200 { try? fm.removeItem(at: partURL); existingSize = 0 }
            else if http.statusCode != 206 { throw Failure(.partMissing, "\(pack.id.rawValue): download server returned HTTP \(http.statusCode)") }
        }
        var hasher = SHA256()
        if existingSize > 0 {
            let rh = try FileHandle(forReadingFrom: partURL); defer { try? rh.close() }
            while let chunk = try rh.read(upToCount: 4 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        } else { fm.createFile(atPath: partURL.path, contents: nil, attributes: [.posixPermissions: 0o600]) }
        let wh = try FileHandle(forWritingTo: partURL); defer { try? wh.close() }; try wh.seekToEnd()
        var written = existingSize, lastReported = written, buffer = Data(); buffer.reserveCapacity(256 * 1024); onProgress(written, total)
        for try await byte in bytes {
            try Task.checkCancellation(); buffer.append(byte)
            if buffer.count >= 256 * 1024 {
                hasher.update(data: buffer); try wh.write(contentsOf: buffer); written += Int64(buffer.count); buffer.removeAll(keepingCapacity: true)
                if written - lastReported >= 512 * 1024 || written == total { lastReported = written; onProgress(written, total) }
            }
        }
        if !buffer.isEmpty { hasher.update(data: buffer); try wh.write(contentsOf: buffer); written += Int64(buffer.count) }
        try wh.synchronize(); onProgress(written, total)
        let digest = hasher.finalize().map { String(format: "%02x", $0) }.joined()
        guard written == total, digest == pack.archiveSHA256 else {
            try? fm.removeItem(at: partURL)
            throw Failure(.partChanged, "\(pack.id.rawValue): archive verification failed (expected \(pack.archiveSize) bytes / \(pack.archiveSHA256.prefix(12)), got \(written) bytes / \(digest.prefix(12)))")
        }
    }

    @concurrent private static func extractAndInstall(pack: Manifest.RuntimePack, pins: [Manifest.Pin], archiveURL: URL, layout: Layout) async throws -> Int64 {
        let fm = FileManager.default
        for line in try runTar(["-tvzf", archiveURL.path]).split(separator: "\n") {
            guard let ch = line.first else { continue }
            guard ch == "-" || ch == "d" else { throw Failure(.partChanged, "\(pack.id.rawValue): archive contains disallowed non-regular entry: \(line)") }
        }
        for entry in try runTar(["-tzf", archiveURL.path]).split(separator: "\n") {
            if entry.hasPrefix("/") || entry.split(separator: "/").contains("..") { throw Failure(.partChanged, "\(pack.id.rawValue): archive contains unsafe path: \(entry)") }
        }
        let staging = layout.runtimes.appending(path: ".staging-\(UUID().uuidString)")
        try fm.createDirectory(at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: staging) }
        _ = try runTar(["-xzf", archiveURL.path, "-C", staging.path, "--no-same-owner", "--no-same-permissions"])
        var totalBytes: Int64 = 0
        for pin in pins {
            let staged = staging.appending(path: pin.path), attrs = try fm.attributesOfItem(atPath: staged.path)
            guard attrs[.type] as? FileAttributeType == .typeRegular else { throw Failure(.partChanged, "\(pin.part.rawValue): extracted entry is not a regular file") }
            let digest = try await Checks.sha256(staged)
            guard digest == pin.sha256 else { throw Failure(.partChanged, "\(pin.part.rawValue): extracted sha256 \(digest) differs from pinned \(pin.sha256)") }
            totalBytes += (attrs[.size] as? NSNumber)?.int64Value ?? 0
        }
        if pack.id == .privacyPoolsV2 {
            for pin in pins { try fm.setAttributes([.posixPermissions: pin.part.installPermissions], ofItemAtPath: staging.appending(path: pin.path).path) }
            let srcDir = staging.appending(path: pack.id.rawValue), dstDir = layout.runtimePacksRoot.appending(path: pack.id.rawValue)
            try fm.createDirectory(at: layout.runtimePacksRoot, withIntermediateDirectories: true)
            let tmpDir = layout.runtimePacksRoot.appending(path: ".\(pack.id.rawValue)-\(UUID().uuidString).new")
            let oldDir = layout.runtimePacksRoot.appending(path: ".\(pack.id.rawValue)-\(UUID().uuidString).old")
            try fm.moveItem(at: srcDir, to: tmpDir)
            let hadExisting = fm.fileExists(atPath: dstDir.path)
            if hadExisting, rename(dstDir.path, oldDir.path) != 0 {
                let err = errno; try? fm.removeItem(at: tmpDir); throw Failure(.partMissing, "\(pack.id.rawValue): backup rename failed (errno \(err))")
            }
            if rename(tmpDir.path, dstDir.path) != 0 {
                let err = errno; if hadExisting { _ = rename(oldDir.path, dstDir.path) }; try? fm.removeItem(at: tmpDir)
                throw Failure(.partMissing, "\(pack.id.rawValue): atomic directory install failed (errno \(err))")
            }
            if hadExisting { try? fm.removeItem(at: oldDir) }
            return max(totalBytes, directoryBytes(dstDir))
        }
        for pin in pins {
            let staged = staging.appending(path: pin.path), dst = layout.installedRuntimeURL(pin), parent = dst.deletingLastPathComponent()
            try fm.createDirectory(at: parent, withIntermediateDirectories: true)
            try fm.setAttributes([.posixPermissions: pin.part.installPermissions], ofItemAtPath: staged.path)
            let tmp = parent.appending(path: ".\(UUID().uuidString).install"); try fm.moveItem(at: staged, to: tmp)
            if rename(tmp.path, dst.path) != 0 { let err = errno; try? fm.removeItem(at: tmp); throw Failure(.partMissing, "\(pin.part.rawValue): atomic install failed (errno \(err))") }
        }
        return totalBytes
    }

    private nonisolated static func runTar(_ arguments: [String]) throws -> String {
        let p = Process(), out = Pipe(), err = Pipe()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/tar"); p.arguments = arguments; p.standardInput = FileHandle.nullDevice; p.standardOutput = out; p.standardError = err
        try p.run()
        let errBox = OSAllocatedUnfairLock<Data>(initialState: Data()), group = DispatchGroup()
        group.enter(); DispatchQueue.global(qos: .utility).async { let d = err.fileHandleForReading.readDataToEndOfFile(); errBox.withLock { $0 = d }; group.leave() }
        let outData = out.fileHandleForReading.readDataToEndOfFile(); group.wait(); p.waitUntilExit()
        let errData = errBox.withLock { $0 }
        guard p.terminationStatus == 0 else { throw Failure(.partChanged, "tar exited \(p.terminationStatus): \(String(decoding: errData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))") }
        return String(decoding: outData, as: UTF8.self)
    }
}
