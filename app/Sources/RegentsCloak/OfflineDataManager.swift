import AppKit
import CloakChat
import CloakControl
import Foundation
import Observation
import os

/// Manages progressive, resumable direct HTTPS downloads for `OfflineDataset` collections.
@MainActor @Observable
final class OfflineDataManager {
    static let shared = OfflineDataManager()

    struct ProgressState: Equatable {
        var currentFileName: String; var completedBytes: Int64; var totalBytes: Int64; var completedFiles: Int; var totalFiles: Int
        var fraction: Double { totalBytes > 0 ? min(max(Double(completedBytes) / Double(totalBytes), 0), 1) : 0 }
    }

    let rootFolder: URL
    @ObservationIgnored private let defaults: UserDefaults
    var selectedLevel: [OfflineDatasetID: Int] = [:]
    private(set) var downloadedLevel: [OfflineDatasetID: Int] = [:]
    private(set) var installedFiles: [OfflineDatasetID: Set<String>] = [:]
    private(set) var activeDownloads: [OfflineDatasetID: ProgressState] = [:]
    private(set) var errors: [OfflineDatasetID: String] = [:]
    @ObservationIgnored private var tasks: [OfflineDatasetID: Task<Void, Never>] = [:]
    @ObservationIgnored private var activeTokens: [OfflineDatasetID: UUID] = [:]
    @ObservationIgnored private var tarTrackers: [OfflineDatasetID: ProcessTracker] = [:]

    private final class ProcessTracker: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false
        private var active: Process?
        func set(_ proc: Process?) -> Bool {
            lock.lock(); defer { lock.unlock() }
            if cancelled { if let proc, proc.isRunning { proc.terminate() }; return false }
            active = proc
            return true
        }
        func cancel() {
            let proc: Process? = lock.withLock { cancelled = true; let p = active; active = nil; return p }
            if let proc, proc.isRunning { proc.terminate() }
        }
        var isCancelled: Bool { lock.withLock { cancelled } }
    }

    init(rootFolder: URL = OfflineDataManager.defaultRootFolder, defaults: UserDefaults = .standard) {
        self.rootFolder = rootFolder; self.defaults = defaults
        for d in OfflineDataset.all {
            let dl = defaults.integer(forKey: downloadedKey(for: d.id))
            downloadedLevel[d.id] = dl
            applySelected(for: d, completeLevel: dl)
        }
    }

    static var defaultRootFolder: URL { Places.support.appending(path: "OfflineData", directoryHint: .isDirectory) }
    func folder(for id: OfflineDatasetID) -> URL { rootFolder.appending(path: id.rawValue, directoryHint: .isDirectory) }

    func setSelectedLevel(_ level: Int, for dataset: OfflineDataset) {
        let clamped = min(max(level, dataset.minLevel), dataset.maxLevel)
        selectedLevel[dataset.id] = clamped; defaults.set(clamped, forKey: selectedKey(for: dataset.id))
    }

    func refreshFromDiskAsync() {
        let root = rootFolder
        Task { [weak self] in
            let snapshots = await Task.detached(priority: .utility) { Self.scanDisk(root: root) }.value
            self?.applySnapshots(snapshots)
        }
    }

    func refreshFromDisk() { applySnapshots(Self.scanDisk(root: rootFolder)) }

    nonisolated private static func scanDisk(root: URL) -> [(OfflineDataset, Set<String>, Int)] {
        let fm = FileManager.default
        return OfflineDataset.all.map { d in
            let entries = (try? fm.contentsOfDirectory(atPath: root.appending(path: d.id.rawValue, directoryHint: .isDirectory).path)) ?? []
            let installed = Set(entries.filter { !$0.hasSuffix(".part") && !$0.hasPrefix(".") })
            return (d, installed, d.highestCompleteLevel(installed: installed))
        }
    }

    private func applySnapshots(_ snapshots: [(OfflineDataset, Set<String>, Int)]) {
        for (dataset, installed, completeLevel) in snapshots {
            installedFiles[dataset.id] = installed; downloadedLevel[dataset.id] = completeLevel
            defaults.set(completeLevel, forKey: downloadedKey(for: dataset.id))
            applySelected(for: dataset, completeLevel: completeLevel)
        }
    }

    private func applySelected(for d: OfflineDataset, completeLevel: Int) {
        let saved = defaults.integer(forKey: selectedKey(for: d.id))
        selectedLevel[d.id] = (saved >= d.minLevel && saved <= d.maxLevel) ? saved : max(completeLevel, d.minLevel)
    }

    func missingFiles(for dataset: OfflineDataset, upTo level: Int) -> [OfflineDatasetFile] {
        dataset.missingFiles(upTo: level, installed: installedFiles[dataset.id] ?? [])
    }

    func missingBytes(for dataset: OfflineDataset, upTo level: Int) -> Int64 {
        dataset.missingBytes(upTo: level, installed: installedFiles[dataset.id] ?? [])
    }

    func download(_ dataset: OfflineDataset, upTo level: Int) {
        guard tasks[dataset.id] == nil else { return }
        let profile = AppSettings.securityProfile(in: defaults)
        guard profile == .privateCloud else {
            errors[dataset.id] = "Offline data downloads use direct HTTPS and are paused under \(profile.title). Switch Connections to All modes to download."
            return
        }
        let targetLevel = min(max(level, dataset.minLevel), dataset.maxLevel)
        setSelectedLevel(targetLevel, for: dataset); errors[dataset.id] = nil
        let missing = missingFiles(for: dataset, upTo: targetLevel)
        guard !missing.isEmpty else { refreshFromDisk(); return }

        let totalBytes = missing.reduce(Int64(0)) { $0 + $1.expectedBytes }
        let dir = folder(for: dataset.id), id = dataset.id, runToken = UUID()
        let tracker = ProcessTracker()
        activeDownloads[id] = ProgressState(currentFileName: missing[0].filename, completedBytes: 0, totalBytes: totalBytes, completedFiles: 0, totalFiles: missing.count)
        activeTokens[id] = runToken
        tarTrackers[id] = tracker
        tasks[id] = Task { [weak self] in
            guard let self else { return }
            defer {
                if self.activeTokens[id] == runToken {
                    self.tasks[id] = nil; self.activeDownloads[id] = nil; self.activeTokens[id] = nil; self.tarTrackers[id] = nil; self.refreshFromDisk()
                }
            }
            do {
                try Self.ensurePrivateFolder(dir)
                var finishedPrior: Int64 = 0
                for (index, file) in missing.enumerated() {
                    try Task.checkCancellation()
                    guard self.activeTokens[id] == runToken else { return }
                    self.activeDownloads[id] = ProgressState(currentFileName: file.filename, completedBytes: finishedPrior, totalBytes: totalBytes, completedFiles: index, totalFiles: missing.count)
                    let dest = dir.appending(path: file.filename), part = dir.appending(path: file.filename + ".part"), base = finishedPrior
                    try await Self.downloadFile(from: file.url, partURL: part, destination: dest) { [weak self] received in
                        Task { @MainActor [weak self] in
                            guard let self, self.activeTokens[id] == runToken, var state = self.activeDownloads[id] else { return }
                            state.completedBytes = min(base + received, totalBytes); self.activeDownloads[id] = state
                        }
                    }
                    try Task.checkCancellation()
                    if file.extractTarGz {
                        try await withTaskCancellationHandler {
                            try await Task.detached(priority: .userInitiated) { try Self.extractTarGz(archive: dest, into: dir, tracker: tracker) }.value
                        } onCancel: { tracker.cancel() }
                        try? FileManager.default.removeItem(at: dest)
                    }
                    finishedPrior += file.expectedBytes; self.refreshFromDisk()
                }
                guard self.activeTokens[id] == runToken else { return }
                self.defaults.set(targetLevel, forKey: self.downloadedKey(for: id))
                self.defaults.set(targetLevel, forKey: self.selectedKey(for: id))
            } catch is CancellationError {
            } catch { if self.activeTokens[id] == runToken { self.errors[id] = error.localizedDescription } }
        }
    }

    func cancel(_ id: OfflineDatasetID) {
        activeTokens[id] = nil
        tarTrackers.removeValue(forKey: id)?.cancel()
        tasks[id]?.cancel(); tasks[id] = nil; activeDownloads[id] = nil; refreshFromDisk()
    }

    func remove(_ dataset: OfflineDataset) {
        let id = dataset.id
        let previous = tasks[id]
        cancel(id)
        errors[id] = nil; defaults.set(0, forKey: downloadedKey(for: id))
        defaults.set(dataset.minLevel, forKey: selectedKey(for: id))
        let targetDir = folder(for: id)
        if let previous {
            Task { @MainActor [weak self] in
                await previous.value
                guard let self, self.tasks[id] == nil else { return }
                try? FileManager.default.removeItem(at: targetDir)
                self.refreshFromDisk()
            }
        } else {
            try? FileManager.default.removeItem(at: targetDir)
            refreshFromDisk()
        }
    }

    func revealFolder(for id: OfflineDatasetID) {
        let dir = folder(for: id); try? Self.ensurePrivateFolder(dir); NSWorkspace.shared.open(dir)
    }

    private func selectedKey(for id: OfflineDatasetID) -> String { "offlineDatasetSelectedLevel.\(id.rawValue)" }
    private func downloadedKey(for id: OfflineDatasetID) -> String { "offlineDatasetDownloadedLevel.\(id.rawValue)" }

    nonisolated private static func ensurePrivateFolder(_ dir: URL) throws {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        var excluded = dir; var values = URLResourceValues(); values.isExcludedFromBackup = true; try? excluded.setResourceValues(values)
    }

    nonisolated private static func offlineError(_ code: Int, _ message: String) -> NSError {
        NSError(domain: "sh.regents.cloak.offline", code: code, userInfo: [NSLocalizedDescriptionKey: message])
    }

    nonisolated private static func extractTarGz(archive: URL, into directory: URL, tracker: ProcessTracker) throws {
        func runTar(_ arguments: [String], captureStderr: Bool = false) throws -> (status: Int32, text: String) {
            if tracker.isCancelled { throw CancellationError() }
            let proc = Process(); proc.executableURL = URL(filePath: "/usr/bin/tar"); proc.arguments = arguments
            let pipe = Pipe()
            proc.standardInput = FileHandle.nullDevice
            if captureStderr { proc.standardError = pipe } else { proc.standardOutput = pipe }
            guard tracker.set(proc) else { throw CancellationError() }
            defer { _ = tracker.set(nil) }
            try proc.run()
            let text = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            proc.waitUntilExit()
            if tracker.isCancelled { throw CancellationError() }
            return (proc.terminationStatus, text)
        }
        let modeRes = try runTar(["-tvzf", archive.path])
        guard modeRes.status == 0 else { throw offlineError(Int(modeRes.status), "Couldn't inspect \(archive.lastPathComponent).") }
        for line in modeRes.text.split(whereSeparator: \.isNewline) {
            guard let first = line.first, first == "-" || first == "d" else {
                throw offlineError(1, "Refused a link or special entry in \(archive.lastPathComponent).")
            }
        }
        let listRes = try runTar(["-tzf", archive.path])
        guard listRes.status == 0 else { throw offlineError(Int(listRes.status), "Couldn't inspect \(archive.lastPathComponent).") }
        for entry in listRes.text.split(whereSeparator: \.isNewline) {
            let p = String(entry)
            if p.hasPrefix("/") || p.split(separator: "/").contains("..") { throw offlineError(1, "Refused an unsafe file path in \(archive.lastPathComponent).") }
        }
        let unpack = try runTar(["-xzf", archive.path, "-C", directory.path], captureStderr: true)
        guard unpack.status == 0 else {
            throw offlineError(Int(unpack.status), "Couldn't unpack \(archive.lastPathComponent): \(unpack.text.trimmingCharacters(in: .whitespacesAndNewlines))")
        }
    }

    nonisolated private static func downloadFile(from url: URL, partURL: URL, destination: URL, onBytes: @escaping @Sendable (Int64) -> Void) async throws {
        let existingBytes = Int64((try? FileManager.default.attributesOfItem(atPath: partURL.path)[.size] as? NSNumber)?.int64Value ?? 0)
        let validatorURL = partURL.appendingPathExtension("etag")
        let savedValidator = (try? String(contentsOf: validatorURL, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines)
        var request = URLRequest(url: url); request.setValue("curl/8.7.1", forHTTPHeaderField: "User-Agent")
        if existingBytes > 0, let savedValidator, !savedValidator.isEmpty {
            request.setValue("bytes=\(existingBytes)-", forHTTPHeaderField: "Range"); request.setValue(savedValidator, forHTTPHeaderField: "If-Range")
        }
        let delegate = ResumableDownloadDelegate(destination: destination, partURL: partURL, validatorURL: validatorURL, existingBytes: (savedValidator?.isEmpty == false) ? existingBytes : 0, onBytes: onBytes)
        let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                delegate.setContinuation(continuation)
                let task = session.dataTask(with: request); delegate.setTask(task); task.resume()
            }
        } onCancel: { delegate.cancel() }
    }
}

private final class ResumableDownloadDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let destination, partURL, validatorURL: URL
    private let existingBytes: Int64; private let onBytes: @Sendable (Int64) -> Void
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, any Error>?
    private var task: URLSessionDataTask?; private var handle: FileHandle?
    private var written: Int64 = 0; private var lastReported: Int64 = 0; private var cancelled = false; private var failed = false; private var writeError: (any Error)?

    init(destination: URL, partURL: URL, validatorURL: URL, existingBytes: Int64, onBytes: @escaping @Sendable (Int64) -> Void) {
        self.destination = destination; self.partURL = partURL; self.validatorURL = validatorURL; self.existingBytes = existingBytes; self.onBytes = onBytes
    }

    func setContinuation(_ c: CheckedContinuation<Void, any Error>) {
        if lock.withLock({ if cancelled { return true }; continuation = c; return false }) { c.resume(throwing: CancellationError()) }
    }
    func setTask(_ t: URLSessionDataTask) { if lock.withLock({ task = t; return cancelled }) { t.cancel() } }
    func cancel() {
        let active = lock.withLock { () -> URLSessionDataTask? in cancelled = true; try? handle?.close(); handle = nil; return task }
        active?.cancel(); finish(.failure(CancellationError()))
    }
    private func finish(_ result: Result<Void, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<Void, any Error>? in try? handle?.close(); handle = nil; defer { continuation = nil }; return continuation }
        cont?.resume(with: result)
    }
    private func fail(_ code: Int, _ msg: String, _ handler: (URLSession.ResponseDisposition) -> Void) {
        handler(.cancel); finish(.failure(NSError(domain: "sh.regents.cloak.offline", code: code, userInfo: [NSLocalizedDescriptionKey: msg])))
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let http = response as? HTTPURLResponse else { fail(-1, "The server sent an unreadable reply.", completionHandler); return }
        if http.statusCode == 416 && existingBytes > 0 {
            try? FileManager.default.removeItem(at: partURL); try? FileManager.default.removeItem(at: validatorURL)
            fail(416, "The partial download didn't match. Click Download to start again.", completionHandler); return
        }
        guard http.statusCode == 200 || http.statusCode == 206 else { fail(http.statusCode, "Download failed with server error \(http.statusCode).", completionHandler); return }
        do {
            let fm = FileManager.default; var resuming = false
            if http.statusCode == 206 && existingBytes > 0 && fm.fileExists(atPath: partURL.path) {
                let cr = (http.value(forHTTPHeaderField: "Content-Range") ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard cr.hasPrefix("bytes \(existingBytes)-") else {
                    try? fm.removeItem(at: partURL); try? fm.removeItem(at: validatorURL)
                    fail(206, "The server sent the wrong part of the file. Click Download to start again.", completionHandler); return
                }
                resuming = true
            }
            if !resuming {
                if fm.fileExists(atPath: partURL.path) { try fm.removeItem(at: partURL) }
                fm.createFile(atPath: partURL.path, contents: nil, attributes: [.posixPermissions: 0o600])
                if let v = http.value(forHTTPHeaderField: "ETag") ?? http.value(forHTTPHeaderField: "Last-Modified"), !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    try? v.write(to: validatorURL, atomically: true, encoding: .utf8)
                } else { try? fm.removeItem(at: validatorURL) }
            }
            let fh = try FileHandle(forWritingTo: partURL); if resuming { try fh.seekToEnd() }
            lock.withLock { handle = fh; written = resuming ? existingBytes : 0; lastReported = written }
            if resuming { onBytes(existingBytes) }
            completionHandler(.allow)
        } catch { completionHandler(.cancel); finish(.failure(error)) }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let out: (report: Int64?, failure: (any Error)?, cancelTask: URLSessionDataTask?) = lock.withLock {
            guard !cancelled, !failed, let handle else { return (nil, nil, nil) }
            do {
                try handle.write(contentsOf: data); written += Int64(data.count)
                if written - lastReported >= 128 * 1024 { lastReported = written; return (written, nil, nil) }
                return (nil, nil, nil)
            } catch {
                let ns = error as NSError
                let err: any Error = (ns.code == NSFileWriteOutOfSpaceError || ns.code == Int(ENOSPC))
                    ? NSError(domain: "sh.regents.cloak.offline", code: Int(ENOSPC), userInfo: [NSLocalizedDescriptionKey: "Not enough free disk space to download \(destination.lastPathComponent). Free up space and click Download to resume."]) : error
                failed = true; writeError = err; return (nil, err, task)
            }
        }
        if let err = out.failure { finish(.failure(err)); out.cancelTask?.cancel(); return }
        if let report = out.report { onBytes(report) }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        if let err = lock.withLock({ writeError }) { finish(.failure(err)); return }
        if let error { finish(.failure((error as NSError).code == NSURLErrorCancelled ? CancellationError() : error)); return }
        let total = lock.withLock { () -> Int64 in try? handle?.close(); handle = nil; return written }
        onBytes(total)
        do {
            let fm = FileManager.default
            if fm.fileExists(atPath: destination.path) { try? fm.removeItem(at: destination) }
            try fm.moveItem(at: partURL, to: destination); try? fm.removeItem(at: validatorURL)
            finish(.success(()))
        } catch { finish(.failure(error)) }
    }
}
