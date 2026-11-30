import CloakControl
import CryptoKit
import Foundation
import Observation
import os

/// Manages SHA-256-pinned on-demand runtime packs (`vmlx` Apple Silicon MLX
/// worker and `linux_vm` sealed Linux microVM) so Cloak's base download stays
/// tiny (~30–40 MB) while heavy runtimes are fetched, verified, and unpacked
/// only when a user actually selects a feature that needs them.
///
/// Security invariants:
/// - Every runtime archive's exact byte size and SHA-256 are pinned in the
///   Developer-ID-signed, Apple-notarized `Contents/Resources/manifest.json`.
/// - Partial downloads stream to `runtimes/.<id>.tar.gz.part` and fail closed
///   (deleting the partial) on any size or SHA-256 mismatch.
/// - Tar entries are pre-audited to reject absolute paths, `..` traversal,
///   symlinks, hardlinks, and device nodes before extraction into an owner-only
///   staging folder.
/// - Every extracted file is independently verified against its per-file
///   `Manifest.Pin.sha256` before being atomically renamed into `runtimes/`.
@MainActor
@Observable
public final class RuntimePackManager {
    public enum PackState: Sendable, Equatable {
        /// Every part of this pack ships directly inside `Cloak.app/Contents/Resources/`.
        case bundled
        /// Every part is installed and verified under `Application Support/Regents Cloak/runtimes/`.
        case installed(bytesOnDisk: Int64)
        /// Not installed yet; can be downloaded on demand from the pinned release URL.
        case notInstalled
        /// Actively downloading the SHA-256-pinned archive.
        case downloading(bytesDone: Int64, totalBytes: Int64)
        /// Verifying archive checksum, unpacking, and checking per-file pins.
        case extracting
        /// Download or verification failed (fails closed; user can retry).
        case failed(String)

        public var isReady: Bool {
            switch self {
            case .bundled, .installed: true
            default: false
            }
        }

        public var isBusy: Bool {
            switch self {
            case .downloading, .extracting: true
            default: false
            }
        }
    }

    public let manifest: Manifest
    public let layout: Layout
    public private(set) var states: [Manifest.RuntimePackID: PackState] = [:]

    @ObservationIgnored private var inflight: [Manifest.RuntimePackID: Task<Void, any Error>] = [:]
    @ObservationIgnored private let session: URLSession
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "runtime-packs")

    public init(manifest: Manifest, layout: Layout, session: URLSession? = nil) {
        self.manifest = manifest
        self.layout = layout
        if let session {
            self.session = session
        } else {
            let config = URLSessionConfiguration.ephemeral
            config.waitsForConnectivity = false
            config.timeoutIntervalForRequest = 45
            config.timeoutIntervalForResource = 3600
            self.session = URLSession(configuration: config)
        }
        refresh()
    }

    /// Current state of `id`, defaulting to `.bundled` if all parts exist in the bundle.
    public func state(for id: Manifest.RuntimePackID) -> PackState {
        states[id] ?? computeLocalState(for: id)
    }

    /// True if any on-demand runtime pack is currently downloading or extracting.
    public var activeDownload: (pack: Manifest.RuntimePack, state: PackState)? {
        for pack in manifest.runtimePacks {
            let st = state(for: pack.id)
            if st.isBusy {
                return (pack, st)
            }
        }
        return nil
    }

    /// Refreshes on-disk presence of all configured runtime packs synchronously
    /// (fast file-attribute check; full SHA-256 verification happens before launch).
    public func refresh() {
        for pack in manifest.runtimePacks {
            if case .downloading = states[pack.id] { continue }
            if case .extracting = states[pack.id] { continue }
            states[pack.id] = computeLocalState(for: pack.id)
        }
    }

    /// Refreshes runtime pack state off `@MainActor`.
    public func refreshAsync() {
        let packs = manifest.runtimePacks
        let manifest = self.manifest
        let layout = self.layout
        Task { [weak self] in
            let computed = await Task.detached(priority: .utility) {
                var out: [Manifest.RuntimePackID: PackState] = [:]
                for pack in packs {
                    out[pack.id] = Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout)
                }
                return out
            }.value
            guard let self else { return }
            for (id, st) in computed {
                if self.inflight[id] == nil {
                    self.states[id] = st
                }
            }
        }
    }

    /// Starts downloading `id` in the background (idempotent if already ready or downloading).
    public func startDownload(_ id: Manifest.RuntimePackID) {
        guard !state(for: id).isReady, inflight[id] == nil else { return }
        _ = launchInstallTask(for: id)
    }

    /// Ensures `id` is bundled or installed and SHA-256-verified on disk,
    /// downloading and unpacking it on demand if missing. Safe to call concurrently.
    public func ensureInstalled(_ id: Manifest.RuntimePackID) async throws(Failure) {
        let pins = pinsForPack(id)
        if !pins.isEmpty, await Self.allPinsVerified(pins, layout: layout) {
            states[id] = computeLocalState(for: id)
            return
        }
        guard manifest.pack(id) != nil else {
            throw Failure(.partMissing, "\(id.rawValue): runtime pack is not configured in manifest and its files are missing")
        }
        let task = inflight[id] ?? launchInstallTask(for: id)
        do {
            try await task.value
        } catch let failure as Failure {
            throw failure
        } catch is CancellationError {
            throw Failure(.partMissing, "\(id.rawValue): runtime download cancelled")
        } catch {
            throw Failure(.partMissing, "\(id.rawValue): \(error.localizedDescription)")
        }
    }

    /// Cancels an active runtime pack download and removes partial files.
    public func cancel(_ id: Manifest.RuntimePackID) {
        inflight[id]?.cancel()
        inflight[id] = nil
        let partFile = partialArchiveURL(for: id)
        try? FileManager.default.removeItem(at: partFile)
        states[id] = computeLocalState(for: id)
    }

    /// Removes an installed on-demand runtime pack from Application Support to
    /// reclaim disk space. Bundled packs are read-only and never removed.
    public func remove(_ id: Manifest.RuntimePackID) {
        cancel(id)
        guard let pack = manifest.pack(id) else { return }
        let pins = pack.parts.compactMap { manifest.pin(for: $0) }
        guard !pins.allSatisfy({ layout.isBundled($0) }) else { return }
        for pin in pins {
            try? FileManager.default.removeItem(at: layout.installedRuntimeURL(pin))
        }
        // Also remove any copied worker binaries when removing the vmlx pack so
        // disk space is reclaimed cleanly.
        if id == .vmlx {
            try? FileManager.default.removeItem(at: layout.vmlxWorker)
            try? FileManager.default.removeItem(at: layout.vmlxMetallib.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent())
        }
        states[id] = computeLocalState(for: id)
        logger.notice("removed on-demand runtime pack \(id.rawValue, privacy: .public)")
    }

    // MARK: - Private

    private func pinsForPack(_ id: Manifest.RuntimePackID) -> [Manifest.Pin] {
        if let pack = manifest.pack(id) {
            return pack.parts.compactMap { manifest.pin(for: $0) }
        }
        switch id {
        case .vmlx:
            return [.vmlxWorker, .vmlxMetallib].compactMap { manifest.pin(for: $0) }
        case .linuxVM:
            return [.kernel, .initrd].compactMap { manifest.pin(for: $0) }
        }
    }

    private func computeLocalState(for id: Manifest.RuntimePackID) -> PackState {
        if let pack = manifest.pack(id) {
            return Self.inspectLocalState(pack: pack, manifest: manifest, layout: layout)
        }
        let pins = pinsForPack(id)
        if !pins.isEmpty && pins.allSatisfy({ layout.isBundled($0) }) {
            return .bundled
        }
        return .notInstalled
    }

    private nonisolated static func inspectLocalState(
        pack: Manifest.RuntimePack,
        manifest: Manifest,
        layout: Layout
    ) -> PackState {
        let pins = pack.parts.compactMap { manifest.pin(for: $0) }
        guard !pins.isEmpty else { return .notInstalled }
        if pins.allSatisfy({ layout.isBundled($0) }) {
            return .bundled
        }
        var totalBytes: Int64 = 0
        for pin in pins {
            let path = layout.installedRuntimeURL(pin).path
            guard let attrs = try? FileManager.default.attributesOfItem(atPath: path),
                  attrs[.type] as? FileAttributeType == .typeRegular,
                  let size = attrs[.size] as? NSNumber
            else {
                return .notInstalled
            }
            totalBytes += size.int64Value
        }
        return .installed(bytesOnDisk: totalBytes)
    }

    private func partialArchiveURL(for id: Manifest.RuntimePackID) -> URL {
        layout.runtimes.appending(path: ".\(id.rawValue).tar.gz.part")
    }

    private func launchInstallTask(for id: Manifest.RuntimePackID) -> Task<Void, any Error> {
        let task = Task<Void, any Error> { [weak self] in
            guard let self else { return }
            defer {
                self.inflight[id] = nil
            }
            guard let pack = self.manifest.pack(id) else {
                throw Failure(.partMissing, "\(id.rawValue): missing pack descriptor")
            }
            let pins = pack.parts.compactMap { self.manifest.pin(for: $0) }
            guard pins.count == pack.parts.count else {
                throw Failure(.partMissing, "\(id.rawValue): manifest missing one or more part pins")
            }

            let partURL = self.partialArchiveURL(for: id)
            self.states[id] = .downloading(bytesDone: 0, totalBytes: Int64(pack.archiveSize))
            self.logger.notice("downloading runtime pack \(id.rawValue, privacy: .public) (\(pack.archiveSize) bytes)")

            do {
                try await Self.downloadAndVerifyArchive(
                    pack: pack,
                    partURL: partURL,
                    session: self.session,
                    onProgress: { [weak self] done, total in
                        Task { @MainActor in
                            guard let self, self.inflight[id] != nil else { return }
                            self.states[id] = .downloading(bytesDone: done, totalBytes: total)
                        }
                    }
                )
                try Task.checkCancellation()
                self.states[id] = .extracting
                let installedBytes = try await Self.extractAndInstall(
                    pack: pack,
                    pins: pins,
                    archiveURL: partURL,
                    layout: self.layout
                )
                try? FileManager.default.removeItem(at: partURL)
                self.states[id] = .installed(bytesOnDisk: installedBytes)
                self.logger.notice("installed verified runtime pack \(id.rawValue, privacy: .public) (\(installedBytes) bytes)")
            } catch is CancellationError {
                self.states[id] = self.computeLocalState(for: id)
                throw CancellationError()
            } catch let failure as Failure {
                self.states[id] = .failed(failure.detail)
                self.logger.error("runtime pack \(id.rawValue, privacy: .public) failed: \(failure.detail, privacy: .public)")
                throw failure
            } catch {
                let message = error.localizedDescription
                self.states[id] = .failed(message)
                self.logger.error("runtime pack \(id.rawValue, privacy: .public) failed: \(message, privacy: .public)")
                throw Failure(.partMissing, "\(id.rawValue): \(message)")
            }
        }
        inflight[id] = task
        return task
    }

    @concurrent
    private static func allPinsVerified(_ pins: [Manifest.Pin], layout: Layout) async -> Bool {
        for pin in pins {
            let url = layout.url(pin)
            guard (try? await Checks.sha256(url)) == pin.sha256 else { return false }
        }
        return true
    }

    @concurrent
    private static func downloadAndVerifyArchive(
        pack: Manifest.RuntimePack,
        partURL: URL,
        session: URLSession,
        onProgress: @escaping @Sendable (Int64, Int64) -> Void
    ) async throws {
        let fm = FileManager.default
        try fm.createDirectory(at: partURL.deletingLastPathComponent(), withIntermediateDirectories: true)

        var existingSize: Int64 = 0
        if let attrs = try? fm.attributesOfItem(atPath: partURL.path),
           let size = attrs[.size] as? NSNumber {
            existingSize = size.int64Value
        }
        if existingSize > Int64(pack.archiveSize) {
            try? fm.removeItem(at: partURL)
            existingSize = 0
        }

        // Fast path: if a complete partial already sits on disk, verify its SHA-256 directly.
        if existingSize == Int64(pack.archiveSize) && existingSize > 0 {
            if (try? await Checks.sha256(partURL)) == pack.archiveSHA256 {
                onProgress(existingSize, Int64(pack.archiveSize))
                return
            }
            try? fm.removeItem(at: partURL)
            existingSize = 0
        }

        var request = URLRequest(url: pack.archiveURL)
        if existingSize > 0 {
            request.setValue("bytes=\(existingSize)-", forHTTPHeaderField: "Range")
        }

        let (bytes, response) = try await session.bytes(for: request)
        if let http = response as? HTTPURLResponse {
            if http.statusCode == 200 {
                // Server ignored Range and sent the full archive from byte 0.
                try? fm.removeItem(at: partURL)
                existingSize = 0
            } else if http.statusCode != 206 {
                throw Failure(.partMissing, "\(pack.id.rawValue): download server returned HTTP \(http.statusCode)")
            }
        }

        var hasher = SHA256()
        if existingSize > 0 {
            let existingHandle = try FileHandle(forReadingFrom: partURL)
            defer { try? existingHandle.close() }
            while let chunk = try existingHandle.read(upToCount: 4 << 20), !chunk.isEmpty {
                hasher.update(data: chunk)
            }
        } else {
            fm.createFile(atPath: partURL.path, contents: nil, attributes: [.posixPermissions: 0o600])
        }

        let writeHandle = try FileHandle(forWritingTo: partURL)
        defer { try? writeHandle.close() }
        try writeHandle.seekToEnd()

        var written = existingSize
        let total = Int64(pack.archiveSize)
        var buffer = Data()
        buffer.reserveCapacity(256 * 1024)
        var lastReported: Int64 = written
        onProgress(written, total)

        for try await byte in bytes {
            try Task.checkCancellation()
            buffer.append(byte)
            if buffer.count >= 256 * 1024 {
                hasher.update(data: buffer)
                try writeHandle.write(contentsOf: buffer)
                written += Int64(buffer.count)
                buffer.removeAll(keepingCapacity: true)
                if written - lastReported >= 512 * 1024 || written == total {
                    lastReported = written
                    onProgress(written, total)
                }
            }
        }
        if !buffer.isEmpty {
            hasher.update(data: buffer)
            try writeHandle.write(contentsOf: buffer)
            written += Int64(buffer.count)
            buffer.removeAll(keepingCapacity: false)
        }
        try writeHandle.synchronize()
        onProgress(written, total)

        let digest = hasher.finalize().map { String(format: "%02x", $0) }.joined()
        guard written == total, digest == pack.archiveSHA256 else {
            try? fm.removeItem(at: partURL)
            throw Failure(
                .partChanged,
                "\(pack.id.rawValue): archive verification failed (expected \(pack.archiveSize) bytes / \(pack.archiveSHA256.prefix(12)), got \(written) bytes / \(digest.prefix(12)))"
            )
        }
    }

    @concurrent
    private static func extractAndInstall(
        pack: Manifest.RuntimePack,
        pins: [Manifest.Pin],
        archiveURL: URL,
        layout: Layout
    ) async throws -> Int64 {
        let fm = FileManager.default
        // 1. Pre-audit archive entries before unpacking a single byte: reject absolute
        //    paths, parent-directory traversal (`..`), symlinks, hardlinks, and device nodes.
        let listing = try runTar(["-tvzf", archiveURL.path])
        for rawLine in listing.split(separator: "\n") {
            let line = String(rawLine)
            guard let modeChar = line.first else { continue }
            guard modeChar == "-" || modeChar == "d" else {
                throw Failure(.partChanged, "\(pack.id.rawValue): archive contains disallowed non-regular entry: \(line)")
            }
        }
        let paths = try runTar(["-tzf", archiveURL.path])
        for rawEntry in paths.split(separator: "\n") {
            let entry = String(rawEntry)
            if entry.hasPrefix("/") || entry.split(separator: "/").contains("..") {
                throw Failure(.partChanged, "\(pack.id.rawValue): archive contains unsafe path: \(entry)")
            }
        }

        // 2. Unpack into an isolated staging directory under `runtimes/`.
        let staging = layout.runtimes.appending(path: ".staging-\(UUID().uuidString)")
        try fm.createDirectory(at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: staging) }

        _ = try runTar(["-xzf", archiveURL.path, "-C", staging.path, "--no-same-owner", "--no-same-permissions"])

        // 3. Independently verify every pinned file's type and exact SHA-256 before installation.
        var totalBytes: Int64 = 0
        for pin in pins {
            let staged = staging.appending(path: pin.path)
            let attrs = try fm.attributesOfItem(atPath: staged.path)
            guard attrs[.type] as? FileAttributeType == .typeRegular else {
                throw Failure(.partChanged, "\(pin.part.rawValue): extracted entry is not a regular file")
            }
            let digest = try await Checks.sha256(staged)
            guard digest == pin.sha256 else {
                throw Failure(.partChanged, "\(pin.part.rawValue): extracted sha256 \(digest) differs from pinned \(pin.sha256)")
            }
            totalBytes += (attrs[.size] as? NSNumber)?.int64Value ?? 0
        }

        // 4. Atomically move each verified file into `runtimes/<pin.path>`.
        for pin in pins {
            let staged = staging.appending(path: pin.path)
            let destination = layout.installedRuntimeURL(pin)
            let parent = destination.deletingLastPathComponent()
            try fm.createDirectory(at: parent, withIntermediateDirectories: true)
            try fm.setAttributes([.posixPermissions: pin.part.installPermissions], ofItemAtPath: staged.path)
            let temp = parent.appending(path: ".\(UUID().uuidString).install")
            try fm.moveItem(at: staged, to: temp)
            if rename(temp.path, destination.path) != 0 {
                let err = errno
                try? fm.removeItem(at: temp)
                throw Failure(.partMissing, "\(pin.part.rawValue): atomic install failed (errno \(err))")
            }
        }

        return totalBytes
    }

    private nonisolated static func runTar(_ arguments: [String]) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        process.arguments = arguments
        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()
        let outData = stdout.fileHandleForReading.readDataToEndOfFile()
        let errData = stderr.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            let errText = String(decoding: errData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw Failure(.partChanged, "tar exited \(process.terminationStatus): \(errText)")
        }
        return String(decoding: outData, as: UTF8.self)
    }
}
