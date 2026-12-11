import CloakControl
import CryptoKit
import Foundation
import Metal

public struct Failure: Error, Sendable, Equatable {
    public var reason: Reason
    public var detail: String
    public init(_ reason: Reason, _ detail: String) { self.reason = reason; self.detail = detail }
}

enum Checks {
    struct Hardware: Sendable {
        var appleSilicon: Bool; var memory: UInt64; var graphicsLimit: UInt64?
        static let current: Hardware = {
            var arm: Int32 = 0, size = MemoryLayout<Int32>.size
            let found = sysctlbyname("hw.optional.arm64", &arm, &size, nil, 0) == 0
            return Hardware(appleSilicon: found && arm == 1, memory: ProcessInfo.processInfo.physicalMemory, graphicsLimit: MTLCreateSystemDefaultDevice()?.recommendedMaxWorkingSetSize)
        }()
    }

    static let graphicsSpare: UInt64 = 1 << 30
    static let keptForMacOS: UInt64 = 4 << 30
    enum Purpose { case torStartup, doctor }

    static func run(_ manifest: Manifest, _ layout: Layout, hardware: Hardware, for purpose: Purpose) async -> [(Finding, Failure?)] {
        let model = manifest.rewordingModel
        var results = [manifest.answerCheck(model, hardware: hardware)]
        for pin in manifest.pins {
            if let pack = manifest.pack(for: pin.part), !layout.isBundled(pin) {
                if purpose == .torStartup && pack.id != .linuxVM { continue }
                if purpose == .doctor && !FileManager.default.isReadableFile(atPath: layout.installedRuntimeURL(pin).path) {
                    results.append((Finding(name: pin.part.rawValue, passed: true, detail: "\(pack.title): available on demand (not installed yet)"), nil))
                    continue
                }
            }
            results.append(await pinCheck(pin, at: layout.url(pin)))
        }
        results.append(modelCheck(model, in: layout.model(model)))
        return results
    }

    static func hardwareCheck(_ hardware: Hardware, model: UInt64, cloak: UInt64) -> (Finding, Failure?) {
        let text = Memory.text
        let cloakRoom = max(hardware.memory, keptForMacOS) - keptForMacOS
        let modelRoom = hardware.graphicsLimit.map { max($0, graphicsSpare) - graphicsSpare }
        let modelLine = hardware.graphicsLimit.flatMap { limit in
            modelRoom.map { "Model: needs \(text(model)); room \(text($0)) (graphics limit \(text(limit)), less \(text(graphicsSpare)) spare)." }
        } ?? "Model: needs \(text(model)); the graphics limit cannot be read."
        let detail = [
            "\(hardware.appleSilicon ? "Apple silicon" : "Not Apple silicon, which Cloak needs"); \(text(hardware.memory)) of memory.",
            modelLine,
            "All of Cloak: needs \(text(cloak)); room \(text(cloakRoom)) (\(text(hardware.memory)), less \(text(keptForMacOS)) for macOS).",
        ].joined(separator: " ")
        let passed = hardware.appleSilicon && modelRoom.map { model <= $0 } == true && cloak <= cloakRoom
        return (Finding(name: "Mac", passed: passed, detail: detail), passed ? nil : Failure(.unsupportedHardware, detail))
    }

    static func pinCheck(_ pin: Manifest.Pin, at url: URL) async -> (Finding, Failure?) {
        let name = pin.part.rawValue
        guard FileManager.default.isReadableFile(atPath: url.path) else {
            let d = "\(url.path) is missing"; return (Finding(name: name, passed: false, detail: d), Failure(.partMissing, "\(name): \(d)"))
        }
        let digest: String
        do { digest = try await sha256(url) }
        catch { let d = "cannot read \(url.path): \(error)"; return (Finding(name: name, passed: false, detail: d), Failure(.partMissing, "\(name): \(d)")) }
        guard digest == pin.sha256 else {
            let d = "\(url.path) has sha256 \(digest), pinned \(pin.sha256)"; return (Finding(name: name, passed: false, detail: d), Failure(.partChanged, "\(name): \(d)"))
        }
        return (Finding(name: name, passed: true, detail: "\(url.path) matches its pin"), nil)
    }

    static func modelCheck(_ model: Manifest.Model, in directory: URL) -> (Finding, Failure?) {
        let wrong = model.files.filter { !isInPlace($0, in: directory) }
        guard wrong.isEmpty else {
            let d = "\(directory.path): missing or incomplete: \(wrong.map(\.path).joined(separator: ", "))"
            return (Finding(name: "model", passed: false, detail: d), Failure(.modelMissing, d))
        }
        return (Finding(name: "model", passed: true, detail: "\(model.name): \(model.files.count) files, \(model.size) bytes in \(directory.path)"), nil)
    }

    static func isInPlace(_ file: Manifest.Model.File, in directory: URL) -> Bool {
        let a = try? FileManager.default.attributesOfItem(atPath: directory.appending(path: file.path).path)
        return a?[.type] as? FileAttributeType == .typeRegular && (a?[.size] as? Int) == file.size
    }

    @concurrent
    static func sha256(_ url: URL) async throws -> String {
        let h = try FileHandle(forReadingFrom: url); defer { try? h.close() }
        var hasher = SHA256()
        while let block = try h.read(upToCount: 8 << 20), !block.isEmpty {
            try Task.checkCancellation()
            hasher.update(data: block)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}
