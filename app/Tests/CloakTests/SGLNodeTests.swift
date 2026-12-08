import CloakDarkbloom
import Foundation
import Testing

@Suite @MainActor
struct SGLNodeTests {
    private static func tempDir(_ name: String) throws -> URL {
        let dir = URL(filePath: NSTemporaryDirectory()).appending(path: "\(name)-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); return dir
    }

    @Test func environmentForcesTelemetryOffAndStartArgsExcludeLaunchd() {
        let env = SGLNode.processEnvironment(base: ["HOME": "/Users/test", "SGL_HEARTBEAT_TELEMETRY": "1", "AWS_SECRET_ACCESS_KEY": "nope"])
        #expect(env["SGL_HEARTBEAT_TELEMETRY"] == "0" && env["AWS_SECRET_ACCESS_KEY"] == nil && env["HOME"] == "/Users/test")
        let args = SGLNode.startArguments(configDir: URL(filePath: "/tmp/sgl/config"), modelPath: "/tmp/model.gguf", modelName: "llama-3.2-3b", resourcePercent: 50, contextSize: 4096)
        #expect(args.contains("start") && !args.contains("service") && args.contains("--resource-percent") && args.contains("50"))
    }

    @Test func downloadHostChecksumAndAllowlistFailClosed() throws {
        #expect(SGLNode.isAllowedHTTPS(URL(string: "https://github.com/Singularity-Layer/sgl-network-node/releases/download/v1.14.0/sgl-darwin-arm64")!, hosts: SGLNode.allowedDownloadHosts))
        #expect(!SGLNode.isAllowedHTTPS(URL(string: "http://github.com/a/b")!, hosts: SGLNode.allowedDownloadHosts))
        #expect(!SGLNode.isAllowedHTTPS(URL(string: "https://evil.example/sgl")!, hosts: SGLNode.allowedDownloadHosts))
        #expect(SGLNode.parseSha256Text("69b9ad26d18ef1356eb58d2f43bc3d1f4fe878c607b5a0098afdb4448e416672  sgl-darwin-arm64\n") == "69b9ad26d18ef1356eb58d2f43bc3d1f4fe878c607b5a0098afdb4448e416672")
        #expect(SGLNode.parseSha256Text("not-a-sha") == nil)
        let dir = try Self.tempDir("sgl-verify"); defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appending(path: "sgl"); try Data("mock-sgl-binary".utf8).write(to: file)
        let digest = try SGLNode.sha256File(file)
        #expect(try SGLNode.verifyBinary(file, allowedHashes: [digest], checkSignature: { _ in }) == digest)
        #expect(throws: SGLNodeFailure.self) { _ = try SGLNode.verifyBinary(file, allowedHashes: [String(repeating: "0", count: 64)], checkSignature: { _ in }) }
    }

    @Test func seatbeltProfileIsolatesCloakDataAndEnforcesReadOnlyModelUnderSandboxExec() throws {
        let base = try Self.tempDir("sgl-sb").resolvingSymlinksInPath(); defer { try? FileManager.default.removeItem(at: base) }
        let support = base.appending(path: "Regents Cloak"), sgl = support.appending(path: "sgl"), docs = base.appending(path: "Documents")
        try FileManager.default.createDirectory(at: sgl, withIntermediateDirectories: true); try FileManager.default.createDirectory(at: docs, withIntermediateDirectories: true)
        let vault = support.appending(path: "vault.json"), model = docs.appending(path: "model.gguf"), secretDoc = docs.appending(path: "tax.txt")
        try Data("SECRET".utf8).write(to: vault); try Data("GGUF".utf8).write(to: model); try Data("PRIVATE".utf8).write(to: secretDoc)
        let sbFile = base.appending(path: "cloak-sgl.sb")
        try Data(SGLNode.seatbeltProfile(home: base, supportRoot: support, sglRoot: sgl, modelPath: model.path).utf8).write(to: sbFile)
        func runSB(_ args: [String]) throws -> Int32 {
            let p = Process(); p.executableURL = URL(filePath: "/usr/bin/sandbox-exec"); p.arguments = ["-f", sbFile.path] + args
            p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run(); p.waitUntilExit(); return p.terminationStatus
        }
        #expect(try runSB(["/bin/cat", vault.path]) != 0 && runSB(["/bin/cat", secretDoc.path]) != 0)
        #expect(try runSB(["/bin/cat", model.path]) == 0 && runSB(["/bin/sh", "-c", "echo x > '\(sgl.appending(path: "ok.txt").path)'"]) == 0)
        #expect(try runSB(["/bin/sh", "-c", "echo bad >> '\(model.path)'"]) != 0)
    }

    @Test func securityProfileAndQoSBlockStartAndStopCleanly() throws {
        let dir = try Self.tempDir("sgl-mode"); defer { try? FileManager.default.removeItem(at: dir) }
        let sglRoot = dir.appending(path: "sgl"), cfgDir = SGLNode.configDir(in: sglRoot), model = dir.appending(path: "m.gguf")
        try FileManager.default.createDirectory(at: cfgDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.createDirectory(at: sglRoot.appending(path: "bin"), withIntermediateDirectories: true)
        try Data("bin".utf8).write(to: SGLNode.binaryURL(in: sglRoot)); try Data("m".utf8).write(to: model)
        let enc = JSONEncoder(); enc.keyEncodingStrategy = .convertToSnakeCase
        let cfgFile = cfgDir.appending(path: "node.json")
        try enc.encode(SGLNodeConfig(nodeId: "node-1", authToken: "tok-1", walletAddress: "So11111111111111111111111111111111111111112")).write(to: cfgFile)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: cfgFile.path)
        #expect(SGLNode.loadConfig(in: cfgDir)?.nodeId == "node-1")
        try FileManager.default.setAttributes([.posixPermissions: 0o666], ofItemAtPath: cfgFile.path)
        #expect(SGLNode.loadConfig(in: cfgDir) == nil)
        SGLNode.hardenConfigPermissions(in: cfgDir)
        #expect(SGLNode.loadConfig(in: cfgDir)?.nodeId == "node-1")
        let suiteName = "sgl-test-\(UUID().uuidString)", defaults = UserDefaults(suiteName: suiteName)!; defer { defaults.removePersistentDomain(forName: suiteName) }

        @MainActor final class Flags { var allowNetwork = false, onBattery = false }
        let flags = Flags()
        let mode = SGLNodeMode(root: sglRoot, supportRoot: dir, parts: .init(
            systemFits: { true }, allowsNetworkServing: { flags.allowNetwork },
            qosPolicy: { ServingQoSPolicy(pauseOnBattery: true, pauseOnHighThermal: true) },
            hostCondition: { ServingHostCondition(onBattery: flags.onBattery, thermal: .nominal, hour: 12) }
        ), defaults: defaults)
        mode.modelPath = model.path; mode.consentAccepted = true
        mode.start()
        if case .failed(let msg) = mode.state { #expect(msg.contains("All modes")) } else { Issue.record("expected All modes block, got \(mode.state)") }
        flags.allowNetwork = true; flags.onBattery = true; mode.start()
        #expect(mode.pausedByQoS && !mode.isServing)
        flags.allowNetwork = false; mode.enforceSecurityProfile(allowsNetworkServing: false)
        #expect(!mode.pausedByQoS && !mode.isServing)
    }
}
