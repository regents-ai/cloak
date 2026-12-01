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
            guard let handler = Self.handler else {
                client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
                return
            }
            do {
                let (response, data) = try handler(request)
                client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
                client?.urlProtocol(self, didLoad: data)
                client?.urlProtocolDidFinishLoading(self)
            } catch {
                client?.urlProtocol(self, didFailWithError: error)
            }
        }

        override func stopLoading() {}
    }

    private static func sha256Hex(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    private static func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-runtime-pack-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private static func makeTarGz(files: [(relPath: String, data: Data)], root: URL) throws -> Data {
        let stage = root.appending(path: "stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: stage, withIntermediateDirectories: true)
        for (relPath, data) in files {
            let url = stage.appending(path: relPath)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
        }
        let archive = root.appending(path: "archive-\(UUID().uuidString).tar.gz")
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        proc.arguments = ["-czf", archive.path, "-C", stage.path] + files.map(\.relPath)
        var env = ProcessInfo.processInfo.environment
        env["COPYFILE_DISABLE"] = "1"
        proc.environment = env
        try proc.run()
        proc.waitUntilExit()
        #expect(proc.terminationStatus == 0)
        return try Data(contentsOf: archive)
    }

    private static func stubSession(returning data: Data) -> URLSession {
        StubURLProtocol.handler = { request in
            let response = HTTPURLResponse(
                url: request.url!,
                statusCode: 200,
                httpVersion: "HTTP/1.1",
                headerFields: ["Content-Length": "\(data.count)"]
            )!
            return (response, data)
        }
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubURLProtocol.self]
        return URLSession(configuration: config)
    }

    @Test("Manifest decodes legacy JSON without runtime_packs and slim JSON with runtime_packs")
    func manifestDecodesWithAndWithoutRuntimePacks() throws {
        let legacyJSON = """
        {
          "release": "0.5.5",
          "build": "abc1234",
          "cloak_memory": 12884901888,
          "model": "qwen35-9b",
          "answer_models": [
            {
              "name": "qwen35-9b",
              "label": "Qwen 3.5 9B",
              "engine": "llama",
              "memory": 8589934592,
              "files": []
            }
          ],
          "pins": []
        }
        """
        let legacy = try JSONDecoder.snakeCase.decode(Manifest.self, from: Data(legacyJSON.utf8))
        #expect(legacy.runtimePacks.isEmpty)

        let slimJSON = """
        {
          "release": "0.5.5",
          "build": "abc1234",
          "cloak_memory": 12884901888,
          "model": "qwen35-9b",
          "answer_models": [
            {
              "name": "qwen35-9b",
              "label": "Qwen 3.5 9B",
              "engine": "llama",
              "memory": 8589934592,
              "files": []
            }
          ],
          "pins": [
            { "part": "vmlx_worker", "path": "worker/cloak-worker-vmlx", "sha256": "aaa" },
            { "part": "vmlx_metallib", "path": "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib", "sha256": "bbb" }
          ],
          "runtime_packs": [
            {
              "id": "vmlx",
              "title": "Apple Silicon MLX Engine (vMLX)",
              "summary": "Fast local MLX engine.",
              "archive_url": "https://example.invalid/Cloak-Runtime-vmlx-12345678.tar.gz",
              "archive_size": 1024,
              "archive_sha256": "deadbeef",
              "parts": ["vmlx_worker", "vmlx_metallib"]
            }
          ]
        }
        """
        let slim = try JSONDecoder.snakeCase.decode(Manifest.self, from: Data(slimJSON.utf8))
        #expect(slim.runtimePacks.count == 1)
        #expect(slim.pack(.vmlx)?.archiveSize == 1024)
        #expect(slim.pack(for: .vmlxWorker)?.id == .vmlx)
        #expect(slim.pack(for: .worker) == nil)
    }

    @Test("RuntimePackManager downloads, SHA-256 verifies, installs, and removes vmlx pack cleanly")
    @MainActor
    func downloadVerifyInstallAndRemovePack() async throws {
        let root = try Self.makeTempDir()
        defer { try? FileManager.default.removeItem(at: root) }

        let bundleDir = root.appending(path: "bundle")
        let supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let workerBytes = Data("#!/bin/sh\necho vmlx-worker\n".utf8)
        let metalBytes = Data([0x4d, 0x54, 0x4c, 0x42, 0x01, 0x02, 0x03, 0x04])
        let archiveData = try Self.makeTarGz(
            files: [
                ("worker/cloak-worker-vmlx", workerBytes),
                ("worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib", metalBytes),
            ],
            root: root
        )

        let workerPin = Manifest.Pin(part: .vmlxWorker, path: "worker/cloak-worker-vmlx", sha256: Self.sha256Hex(workerBytes))
        let metalPin = Manifest.Pin(
            part: .vmlxMetallib,
            path: "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib",
            sha256: Self.sha256Hex(metalBytes)
        )
        let pack = Manifest.RuntimePack(
            id: .vmlx,
            title: "vMLX",
            summary: "Test vMLX pack",
            archiveURL: URL(string: "https://example.invalid/Cloak-Runtime-vmlx-test.tar.gz")!,
            archiveSize: archiveData.count,
            archiveSHA256: Self.sha256Hex(archiveData),
            parts: [.vmlxWorker, .vmlxMetallib]
        )
        let model = Manifest.Model(name: "qwen35-9b", label: "Qwen 3.5 9B", engine: .llama, memory: 8 << 30, files: [])
        let manifest = Manifest(
            release: "0.5.5",
            build: "test",
            cloakMemory: 12 << 30,
            model: "qwen35-9b",
            answerModels: [model],
            pins: [workerPin, metalPin],
            runtimePacks: [pack]
        )
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: manifest, layout: layout, session: Self.stubSession(returning: archiveData))

        #expect(manager.state(for: .vmlx) == .notInstalled)
        try await manager.ensureInstalled(.vmlx)

        let expectedBytes = Int64(workerBytes.count + metalBytes.count)
        #expect(manager.state(for: .vmlx) == .installed(bytesOnDisk: expectedBytes))
        #expect(layout.url(workerPin) == layout.installedRuntimeURL(workerPin))
        #expect(try Data(contentsOf: layout.url(workerPin)) == workerBytes)
        #expect(try Data(contentsOf: layout.url(metalPin)) == metalBytes)

        let workerAttrs = try FileManager.default.attributesOfItem(atPath: layout.url(workerPin).path)
        let perms = (workerAttrs[.posixPermissions] as? NSNumber)?.intValue
        #expect(perms == 0o755)

        manager.remove(.vmlx)
        #expect(manager.state(for: .vmlx) == .notInstalled)
        #expect(!FileManager.default.fileExists(atPath: layout.installedRuntimeURL(workerPin).path))
    }

    @Test("RuntimePackManager fails closed on tampered archive SHA-256")
    @MainActor
    func tamperedArchiveFailsClosed() async throws {
        let root = try Self.makeTempDir()
        defer { try? FileManager.default.removeItem(at: root) }

        let bundleDir = root.appending(path: "bundle")
        let supportDir = root.appending(path: "support")
        try FileManager.default.createDirectory(at: bundleDir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)

        let workerBytes = Data("legit".utf8)
        let archiveData = try Self.makeTarGz(files: [("worker/cloak-worker-vmlx", workerBytes)], root: root)
        var tampered = archiveData
        tampered[tampered.count - 1] ^= 0xff

        let workerPin = Manifest.Pin(part: .vmlxWorker, path: "worker/cloak-worker-vmlx", sha256: Self.sha256Hex(workerBytes))
        let pack = Manifest.RuntimePack(
            id: .vmlx,
            title: "vMLX",
            summary: "Test",
            archiveURL: URL(string: "https://example.invalid/tampered.tar.gz")!,
            archiveSize: archiveData.count,
            archiveSHA256: Self.sha256Hex(archiveData),
            parts: [.vmlxWorker]
        )
        let model = Manifest.Model(name: "qwen35-9b", label: "Qwen 3.5 9B", engine: .llama, memory: 8 << 30, files: [])
        let manifest = Manifest(
            release: "0.5.5",
            build: "test",
            cloakMemory: 12 << 30,
            model: "qwen35-9b",
            answerModels: [model],
            pins: [workerPin],
            runtimePacks: [pack]
        )
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: manifest, layout: layout, session: Self.stubSession(returning: tampered))

        do {
            try await manager.ensureInstalled(.vmlx)
            Issue.record("Expected tampered archive to throw Failure(.partChanged)")
        } catch {
            #expect(error.reason == .partChanged)
        }
        #expect(!FileManager.default.fileExists(atPath: layout.installedRuntimeURL(workerPin).path))
    }

    @Test("RuntimePackManager detects bundled parts with zero download")
    @MainActor
    func bundledPartsNeedNoDownload() async throws {
        let root = try Self.makeTempDir()
        defer { try? FileManager.default.removeItem(at: root) }

        let bundleDir = root.appending(path: "bundle")
        let supportDir = root.appending(path: "support")
        let kernelURL = bundleDir.appending(path: "guest/Image")
        try FileManager.default.createDirectory(at: kernelURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)
        let kernelBytes = Data("kernel-image".utf8)
        try kernelBytes.write(to: kernelURL)

        let pin = Manifest.Pin(part: .kernel, path: "guest/Image", sha256: Self.sha256Hex(kernelBytes))
        let pack = Manifest.RuntimePack(
            id: .linuxVM,
            title: "Linux VM",
            summary: "Test",
            archiveURL: URL(string: "https://example.invalid/unreachable.tar.gz")!,
            archiveSize: 999,
            archiveSHA256: "0000",
            parts: [.kernel]
        )
        let model = Manifest.Model(name: "qwen35-9b", label: "Qwen 3.5 9B", engine: .llama, memory: 8 << 30, files: [])
        let manifest = Manifest(
            release: "0.5.5",
            build: "test",
            cloakMemory: 12 << 30,
            model: "qwen35-9b",
            answerModels: [model],
            pins: [pin],
            runtimePacks: [pack]
        )
        let layout = Layout(bundle: bundleDir, support: supportDir)
        let manager = RuntimePackManager(manifest: manifest, layout: layout)

        #expect(manager.state(for: .linuxVM) == .bundled)
        #expect(layout.url(pin) == kernelURL)
        try await manager.ensureInstalled(.linuxVM)
    }
}
