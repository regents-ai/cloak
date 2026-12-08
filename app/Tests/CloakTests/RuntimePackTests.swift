import CloakControl
@testable import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("On-Demand Runtime Packs (#1)", .serialized)
struct RuntimePackTests {
    private final class StubURLProtocol: URLProtocol, @unchecked Sendable {
        nonisolated(unsafe) static var handler: (@Sendable (URLRequest) throws -> (HTTPURLResponse, Data))?
        override class func canInit(with request: URLRequest) -> Bool { true }
        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
        override func startLoading() {
            guard let handler = Self.handler else { client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse)); return }
            do {
                let (response, data) = try handler(request)
                client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
                client?.urlProtocol(self, didLoad: data); client?.urlProtocolDidFinishLoading(self)
            } catch { client?.urlProtocol(self, didFailWithError: error) }
        }
        override func stopLoading() {}
    }

    private static func sha256Hex(_ data: Data) -> String { SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }
    private static func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "cloak-runtime-pack-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); return dir
    }

    private static func makeTarGz(files: [(relPath: String, data: Data)], root: URL, tarArgs: [String]? = nil) throws -> Data {
        let stage = root.appending(path: "stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: stage, withIntermediateDirectories: true)
        for (relPath, data) in files {
            let url = stage.appending(path: relPath)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
        }
        let archive = root.appending(path: "archive-\(UUID().uuidString).tar.gz"), proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        proc.arguments = ["-czf", archive.path, "-C", stage.path] + (tarArgs ?? files.map(\.relPath))
        var env = ProcessInfo.processInfo.environment; env["COPYFILE_DISABLE"] = "1"; proc.environment = env
        try proc.run(); proc.waitUntilExit(); #expect(proc.terminationStatus == 0)
        return try Data(contentsOf: archive)
    }

    private static func stubSession(returning data: Data) -> URLSession {
        StubURLProtocol.handler = { req in
            (HTTPURLResponse(url: req.url!, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Length": "\(data.count)"])!, data)
        }
        let cfg = URLSessionConfiguration.ephemeral; cfg.protocolClasses = [StubURLProtocol.self]
        return URLSession(configuration: cfg)
    }

    private static func sampleManifest(pins: [Manifest.Pin], packs: [Manifest.RuntimePack]) -> Manifest {
        Manifest(release: "0.9.2", build: "test", cloakMemory: 12 << 30, model: "qwen35-9b",
                 answerModels: [Manifest.Model(name: "qwen35-9b", label: "Qwen 3.5 9B", engine: .llama, memory: 8 << 30, files: [])],
                 pins: pins, runtimePacks: packs)
    }

    @Test("Manifest decodes legacy JSON without runtime_packs and slim JSON with runtime_packs")
    func manifestDecodesWithAndWithoutRuntimePacks() throws {
        let legacyJSON = #"{"release":"0.5.5","build":"abc1234","cloak_memory":12884901888,"model":"qwen35-9b","answer_models":[{"name":"qwen35-9b","label":"Qwen 3.5 9B","engine":"llama","memory":8589934592,"files":[]}],"pins":[]}"#
        #expect(try JSONDecoder.snakeCase.decode(Manifest.self, from: Data(legacyJSON.utf8)).runtimePacks.isEmpty)

        let slimJSON = #"{"release":"0.9.2","build":"abc1234","cloak_memory":12884901888,"model":"qwen35-9b","answer_models":[{"name":"qwen35-9b","label":"Qwen 3.5 9B","engine":"llama","memory":8589934592,"files":[]}],"pins":[{"part":"vmlx_worker","path":"worker/cloak-worker-vmlx","sha256":"aaa"},{"part":"vmlx_metallib","path":"worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib","sha256":"bbb"},{"part":"ppv2_node","path":"anon_funds_ppv2/node","sha256":"ccc"},{"part":"ppv2_worker","path":"anon_funds_ppv2/worker/src/worker.mjs","sha256":"ddd"}],"runtime_packs":[{"id":"vmlx","title":"Apple Silicon MLX Engine (vMLX)","summary":"Fast local MLX engine.","archive_url":"https://example.invalid/Cloak-Runtime-vmlx-12345678.tar.gz","archive_size":1024,"archive_sha256":"deadbeef","parts":["vmlx_worker","vmlx_metallib"]},{"id":"anon_funds_ppv2","title":"Privacy Pools v2 Runtime","summary":"Sandboxed Node worker.","archive_url":"https://example.invalid/Cloak-Runtime-anon-funds-ppv2-87654321.tar.gz","archive_size":2048,"archive_sha256":"cafebabe","parts":["ppv2_node","ppv2_worker"]}]}"#
        let slim = try JSONDecoder.snakeCase.decode(Manifest.self, from: Data(slimJSON.utf8))
        #expect(slim.runtimePacks.count == 2)
        #expect(slim.pack(.vmlx)?.archiveSize == 1024)
        #expect(slim.pack(.privacyPoolsV2)?.archiveSize == 2048)
        #expect(slim.pack(for: .vmlxWorker)?.id == .vmlx)
        #expect(slim.pack(for: .privacyPoolsNode)?.id == .privacyPoolsV2)
        #expect(slim.pack(for: .worker) == nil)
    }

    @Test("RuntimePackManager downloads, SHA-256 verifies, installs, and removes vmlx pack cleanly")
    @MainActor func downloadVerifyInstallAndRemovePack() async throws {
        let root = try Self.makeTempDir(); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let workerBytes = Data("#!/bin/sh\necho vmlx-worker\n".utf8), metalBytes = Data([0x4d, 0x54, 0x4c, 0x42, 0x01, 0x02, 0x03, 0x04])
        let archiveData = try Self.makeTarGz(files: [("worker/cloak-worker-vmlx", workerBytes), ("worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib", metalBytes)], root: root)
        let workerPin = Manifest.Pin(part: .vmlxWorker, path: "worker/cloak-worker-vmlx", sha256: Self.sha256Hex(workerBytes))
        let metalPin = Manifest.Pin(part: .vmlxMetallib, path: "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib", sha256: Self.sha256Hex(metalBytes))
        let pack = Manifest.RuntimePack(id: .vmlx, title: "vMLX", summary: "Test vMLX pack", archiveURL: URL(string: "https://example.invalid/Cloak-Runtime-vmlx-test.tar.gz")!, archiveSize: archiveData.count, archiveSHA256: Self.sha256Hex(archiveData), parts: [.vmlxWorker, .vmlxMetallib])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: Self.sampleManifest(pins: [workerPin, metalPin], packs: [pack]), layout: layout, session: Self.stubSession(returning: archiveData))

        #expect(manager.state(for: .vmlx) == .notInstalled)
        try await manager.ensureInstalled(.vmlx)
        #expect(manager.state(for: .vmlx) == .installed(bytesOnDisk: Int64(workerBytes.count + metalBytes.count)))
        #expect(layout.url(workerPin) == layout.installedRuntimeURL(workerPin))
        #expect(try Data(contentsOf: layout.url(workerPin)) == workerBytes)
        #expect(try Data(contentsOf: layout.url(metalPin)) == metalBytes)
        #expect((try FileManager.default.attributesOfItem(atPath: layout.url(workerPin).path)[.posixPermissions] as? NSNumber)?.intValue == 0o755)
        manager.remove(.vmlx)
        #expect(manager.state(for: .vmlx) == .notInstalled)
        #expect(!FileManager.default.fileExists(atPath: layout.installedRuntimeURL(workerPin).path))
    }

    @Test("RuntimePackManager detects stale pins after app update and repairs via ensureInstalled")
    @MainActor func stalePinDetectedAndRepaired() async throws {
        let root = try Self.makeTempDir(); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let freshBytes = Data("#!/bin/sh\necho vmlx-new\n".utf8), staleBytes = Data("#!/bin/sh\necho vmlx-old\n".utf8)
        let archiveData = try Self.makeTarGz(files: [("worker/cloak-worker-vmlx", freshBytes)], root: root)
        let workerPin = Manifest.Pin(part: .vmlxWorker, path: "worker/cloak-worker-vmlx", sha256: Self.sha256Hex(freshBytes))
        let pack = Manifest.RuntimePack(id: .vmlx, title: "vMLX", summary: "Test", archiveURL: URL(string: "https://example.invalid/vmlx-new.tar.gz")!, archiveSize: archiveData.count, archiveSHA256: Self.sha256Hex(archiveData), parts: [.vmlxWorker])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let installedURL = layout.installedRuntimeURL(workerPin)
        try FileManager.default.createDirectory(at: installedURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try staleBytes.write(to: installedURL)

        let manager = RuntimePackManager(manifest: Self.sampleManifest(pins: [workerPin], packs: [pack]), layout: layout, session: Self.stubSession(returning: archiveData))
        await manager.refreshVerified()
        #expect(manager.state(for: .vmlx) == .stalePin(bytesOnDisk: Int64(staleBytes.count)))
        #expect(!manager.state(for: .vmlx).isReady)
        try await manager.ensureInstalled(.vmlx)
        #expect(manager.state(for: .vmlx) == .installed(bytesOnDisk: Int64(freshBytes.count)))
        #expect(try Data(contentsOf: installedURL) == freshBytes)
    }

    @Test("RuntimePackManager installs, upgrades, and removes anon_funds_ppv2 directory pack under runtime-packs")
    @MainActor func privacyPoolsV2DirectoryPackLifecycle() async throws {
        let root = try Self.makeTempDir(); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let nodeBytes = Data("#!/bin/sh\necho node-arm64\n".utf8)
        let workerBytes = Data("export const ok = true;\n".utf8)
        let adapterBytes = Data("export const adapter = 1;\n".utf8)
        let depBytes = Data("export default 42;\n".utf8)
        let files: [(String, Data)] = [
            ("anon_funds_ppv2/node", nodeBytes),
            ("anon_funds_ppv2/worker/src/worker.mjs", workerBytes),
            ("anon_funds_ppv2/worker/src/adapter.mjs", adapterBytes),
            ("anon_funds_ppv2/worker/node_modules/pkg/index.mjs", depBytes),
        ]
        let archiveData = try Self.makeTarGz(files: files, root: root, tarArgs: ["anon_funds_ppv2"])
        let nodePin = Manifest.Pin(part: .privacyPoolsNode, path: "anon_funds_ppv2/node", sha256: Self.sha256Hex(nodeBytes))
        let workerPin = Manifest.Pin(part: .privacyPoolsWorker, path: "anon_funds_ppv2/worker/src/worker.mjs", sha256: Self.sha256Hex(workerBytes))
        let pack = Manifest.RuntimePack(id: .privacyPoolsV2, title: "Privacy Pools v2 Runtime", summary: "Sandboxed worker", archiveURL: URL(string: "https://example.invalid/Cloak-Runtime-anon-funds-ppv2-test.tar.gz")!, archiveSize: archiveData.count, archiveSHA256: Self.sha256Hex(archiveData), parts: [.privacyPoolsNode, .privacyPoolsWorker])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: Self.sampleManifest(pins: [nodePin, workerPin], packs: [pack]), layout: layout, session: Self.stubSession(returning: archiveData))

        #expect(manager.state(for: .privacyPoolsV2) == .notInstalled)
        try await manager.ensureInstalled(.privacyPoolsV2)
        let expectedRoot = supportDir.appending(path: "runtime-packs/anon_funds_ppv2")
        #expect(layout.installedRuntimeURL(nodePin) == expectedRoot.appending(path: "node"))
        #expect(layout.installedRuntimeURL(workerPin) == expectedRoot.appending(path: "worker/src/worker.mjs"))
        #expect(try Data(contentsOf: expectedRoot.appending(path: "worker/src/adapter.mjs")) == adapterBytes)
        #expect(try Data(contentsOf: expectedRoot.appending(path: "worker/node_modules/pkg/index.mjs")) == depBytes)
        #expect((try FileManager.default.attributesOfItem(atPath: expectedRoot.appending(path: "node").path)[.posixPermissions] as? NSNumber)?.intValue == 0o755)
        await manager.refreshVerified()
        #expect(manager.state(for: .privacyPoolsV2).isReady)

        // Mutate node binary to verify stale-pin detection on directory packs
        try Data("drifted".utf8).write(to: expectedRoot.appending(path: "node"))
        await manager.refreshVerified()
        if case .stalePin = manager.state(for: .privacyPoolsV2) {} else { Issue.record("Expected stalePin after modifying installed node binary") }
        try await manager.ensureInstalled(.privacyPoolsV2)
        #expect(try Data(contentsOf: expectedRoot.appending(path: "node")) == nodeBytes)

        manager.remove(.privacyPoolsV2)
        #expect(manager.state(for: .privacyPoolsV2) == .notInstalled)
        #expect(!FileManager.default.fileExists(atPath: expectedRoot.path))
    }

    @Test("RuntimePackManager fails closed on tampered archive SHA-256")
    @MainActor func tamperedArchiveFailsClosed() async throws {
        let root = try Self.makeTempDir(); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let workerBytes = Data("legit".utf8)
        let archiveData = try Self.makeTarGz(files: [("worker/cloak-worker-vmlx", workerBytes)], root: root)
        var tampered = archiveData; tampered[tampered.count - 1] ^= 0xff
        let workerPin = Manifest.Pin(part: .vmlxWorker, path: "worker/cloak-worker-vmlx", sha256: Self.sha256Hex(workerBytes))
        let pack = Manifest.RuntimePack(id: .vmlx, title: "vMLX", summary: "Test", archiveURL: URL(string: "https://example.invalid/tampered.tar.gz")!, archiveSize: archiveData.count, archiveSHA256: Self.sha256Hex(archiveData), parts: [.vmlxWorker])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: Self.sampleManifest(pins: [workerPin], packs: [pack]), layout: layout, session: Self.stubSession(returning: tampered))

        do { try await manager.ensureInstalled(.vmlx); Issue.record("Expected tampered archive to throw Failure(.partChanged)") }
        catch { #expect(error.reason == .partChanged) }
        #expect(!FileManager.default.fileExists(atPath: layout.installedRuntimeURL(workerPin).path))
    }

    @Test("RuntimePackManager detects bundled parts with zero download")
    @MainActor func bundledPartsNeedNoDownload() async throws {
        let root = try Self.makeTempDir(); defer { try? FileManager.default.removeItem(at: root) }
        let bundleDir = root.appending(path: "bundle"), supportDir = root.appending(path: "support")
        let kernelURL = bundleDir.appending(path: "guest/Image")
        try FileManager.default.createDirectory(at: kernelURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)
        let kernelBytes = Data("kernel-image".utf8); try kernelBytes.write(to: kernelURL)

        let pin = Manifest.Pin(part: .kernel, path: "guest/Image", sha256: Self.sha256Hex(kernelBytes))
        let pack = Manifest.RuntimePack(id: .linuxVM, title: "Linux VM", summary: "Test", archiveURL: URL(string: "https://example.invalid/unreachable.tar.gz")!, archiveSize: 999, archiveSHA256: "0000", parts: [.kernel])
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: Self.sampleManifest(pins: [pin], packs: [pack]), layout: layout)

        #expect(manager.state(for: .linuxVM) == .bundled)
        #expect(layout.url(pin) == kernelURL)
        try await manager.ensureInstalled(.linuxVM)
    }
}
