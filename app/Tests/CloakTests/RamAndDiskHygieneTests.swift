import CloakHost
@testable import CloakSupervisor
import CryptoKit
import Foundation
import Testing

@Suite("RAM & Disk Hygiene (#5)")
struct RamAndDiskHygieneTests {
    private static func sha256Hex(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    private static func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appending(path: "cloak-hygiene-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    @Test("LocalWeightCacheReuse imports verified HF/Ollama/LM Studio blobs via zero-copy clonefile")
    func zeroCopyCloneFromLocalCaches() async throws {
        let root = try Self.makeTempDir()
        defer { try? FileManager.default.removeItem(at: root) }

        let hfBlobs = root.appending(path: "hf/models--org--model/blobs")
        let ollamaBlobs = root.appending(path: "ollama/blobs")
        let dest = root.appending(path: "cloak-models/test-model")
        try FileManager.default.createDirectory(at: hfBlobs, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: ollamaBlobs, withIntermediateDirectories: true)

        let weightA = Data("synthetic-gguf-weights-alpha-0123456789".utf8)
        let hashA = Self.sha256Hex(weightA)
        let hfBlobFile = hfBlobs.appending(path: hashA)
        try weightA.write(to: hfBlobFile)

        let weightB = Data("synthetic-mlx-weights-beta-9876543210".utf8)
        let hashB = Self.sha256Hex(weightB)
        let ollamaBlobFile = ollamaBlobs.appending(path: "sha256-\(hashB)")
        try weightB.write(to: ollamaBlobFile)

        let fileA = Manifest.Model.File(
            path: "model-a.gguf",
            size: weightA.count,
            sha256: hashA,
            url: URL(string: "https://example.invalid/a")!
        )
        let fileB = Manifest.Model.File(
            path: "weights/model-b.safetensors",
            size: weightB.count,
            sha256: hashB,
            url: URL(string: "https://example.invalid/b")!
        )

        let okA = await LocalWeightCacheReuse.tryImportVerified(
            file: fileA,
            into: dest,
            searchRoots: [root.appending(path: "hf"), ollamaBlobs]
        )
        let okB = await LocalWeightCacheReuse.tryImportVerified(
            file: fileB,
            into: dest,
            searchRoots: [root.appending(path: "hf"), ollamaBlobs]
        )
        #expect(okA)
        #expect(okB)

        // Delete original cache blobs to prove APFS clonefile/copy left an independent isolated copy.
        try FileManager.default.removeItem(at: hfBlobFile)
        try FileManager.default.removeItem(at: ollamaBlobFile)

        #expect(try Data(contentsOf: dest.appending(path: "model-a.gguf")) == weightA)
        #expect(try Data(contentsOf: dest.appending(path: "weights/model-b.safetensors")) == weightB)
    }

    @Test("LocalWeightCacheReuse fails closed on same-size tampered candidate file")
    func tamperedCandidateIsRejected() async throws {
        let root = try Self.makeTempDir()
        defer { try? FileManager.default.removeItem(at: root) }

        let lmStudio = root.appending(path: "lmstudio")
        let dest = root.appending(path: "cloak-models/tampered")
        try FileManager.default.createDirectory(at: lmStudio, withIntermediateDirectories: true)

        let genuine = Data("genuine-model-payload-123456".utf8)
        let tampered = Data("tamperd-model-payload-123456".utf8) // exact same byte length!
        #expect(genuine.count == tampered.count)

        try tampered.write(to: lmStudio.appending(path: "model.gguf"))
        let file = Manifest.Model.File(
            path: "model.gguf",
            size: genuine.count,
            sha256: Self.sha256Hex(genuine),
            url: URL(string: "https://example.invalid/model.gguf")!
        )

        let imported = await LocalWeightCacheReuse.tryImportVerified(
            file: file,
            into: dest,
            searchRoots: [lmStudio]
        )
        #expect(!imported)
        #expect(!FileManager.default.fileExists(atPath: dest.appending(path: "model.gguf").path))
    }

    @Test("Sealed Linux guest VM reserves >= 2048 MiB boot RAM for initramfs switch_root and >= 512 MiB idle balloon floor")
    @MainActor
    func sealedGuestMemoryFloorsPreventInitramfsEnospc() {
        #expect(Guest.defaultMemorySize >= 2048 << 20)
        #expect(Guest.idleBalloonTargetBytes >= 512 << 20)
        #expect(Guest.idleBalloonTargetBytes < Guest.defaultMemorySize)
    }
}
