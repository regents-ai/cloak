import CloakControl
import Foundation
private func repoURL(from url: URL) -> URL? {
    guard let scheme = url.scheme, let host = url.host() else { return nil }
    let parts = url.pathComponents.filter { $0 != "/" }
    return parts.count >= 2 ? URL(string: "\(scheme)://\(host)/\(parts[0])/\(parts[1])") : nil
}
public struct Manifest: Codable, Sendable, Equatable {
    public enum Part: String, Codable, Sendable, CaseIterable {
        case kernel, initrd, tor, libevent, worker
        case vmlxWorker = "vmlx_worker", vmlxMetallib = "vmlx_metallib"
        case nanoWorker = "nano_worker", nanoEngine = "nano_engine", nanoPreset = "nano_preset"
        case privacyPoolsNode = "ppv2_node", privacyPoolsWorker = "ppv2_worker"
        case orbioNode = "orbio_node", orbioWorker = "orbio_worker"
        case zcashWallet = "zcash_wallet", zcashSaplingSpend = "zcash_sapling_spend", zcashSaplingOutput = "zcash_sapling_output"
        case aztecHelper = "aztec_helper", aztecProver = "aztec_prover", aztecCrs = "aztec_crs"
        case zamaNode = "zama_node", zamaWorker = "zama_worker"
        case sealCli = "seal_cli"
        case mlxServeBinary = "mlx_serve_bin", mlxServeMetallib = "mlx_serve_metallib"
        case agentWorker = "agent_worker"
        case near, sender
        static let core: [Part] = [.kernel, .initrd, .tor, .libevent, .worker, .near, .sender]
        public var installPermissions: Int {
            switch self {
            case .worker, .vmlxWorker, .nanoWorker, .nanoEngine, .privacyPoolsNode, .orbioNode,
                 .zcashWallet, .aztecHelper, .aztecProver, .mlxServeBinary, .agentWorker, .tor,
                 .near, .sender:
                0o755
            case .zamaNode: 0o755
            case .sealCli: 0o755
            case .zamaWorker: 0o644
            case .kernel, .initrd, .libevent, .vmlxMetallib, .nanoPreset, .privacyPoolsWorker, .orbioWorker, .zcashSaplingSpend, .zcashSaplingOutput, .aztecCrs, .mlxServeMetallib: 0o644
            }
        }
    }
    public enum RuntimePackID: String, Codable, Sendable, CaseIterable, Identifiable {
        public enum PackGroup: String, Sendable, CaseIterable, Identifiable {
            case localAI
            case privateCloudSandbox
            case privateMoney
            public var id: String { rawValue }
            public var title: String {
                switch self {
                case .localAI: "Local AI (Optional)"
                case .privateCloudSandbox: "Private Cloud & Sealed Sandbox (Optional)"
                case .privateMoney: "Private Money (Opt-in · Over Tor)"
                }
            }
            public var subtitle: String {
                switch self {
                case .localAI: "Optional Apple Silicon engines — skip if you only use Cloud or GGUF."
                case .privateCloudSandbox: "Optional isolation runtimes — only needed for Tor-routed zkAPI, Sealed Agent Box, or Orbio."
                case .privateMoney: "Opt-in — only needed if you use Private Funds. Downloads over Tor so GitHub and your ISP don’t log Private Money opt-in."
                }
            }
            public var symbol: String {
                switch self {
                case .localAI: "cpu"
                case .privateCloudSandbox: "lock.shield"
                case .privateMoney: "shield.lefthalf.filled"
                }
            }
        }
        case vmlx, linuxVM = "linux_vm", privacyPoolsV2 = "anon_funds_ppv2", zcash = "anon_funds_zcash", aztec = "anon_funds_aztec", orbioIncognito = "orbio_incognito", mlxServe = "mlx_serve"
        case zama = "anon_funds_zama"
        case seal = "anon_funds_seal"
        public var id: String { rawValue }
        public var isDirectoryPack: Bool {
            self == .privacyPoolsV2 || self == .zcash || self == .aztec
                || self == .zama || self == .seal || self == .orbioIncognito || self == .mlxServe
        }
        public var isFundsPack: Bool {
            self == .privacyPoolsV2 || self == .zcash || self == .aztec || self == .zama || self == .seal
        }
        public var requiresMacOS26_2Arm64: Bool { self == .mlxServe }
        public var packGroup: PackGroup {
            switch self {
            case .vmlx, .mlxServe: .localAI
            case .linuxVM, .orbioIncognito: .privateCloudSandbox
            case .privacyPoolsV2, .zcash, .aztec, .zama, .seal: .privateMoney
            }
        }
    }
    public struct RuntimePack: Codable, Sendable, Equatable, Identifiable {
        public var id: RuntimePackID
        public var title, summary, archiveSHA256: String
        public var archiveURL: URL
        public var archiveSize: Int
        public var parts: [Part]
        private enum CodingKeys: String, CodingKey {
            case id, title, summary, archiveURL = "archiveUrl", archiveSize, archiveSHA256 = "archiveSha256", parts
        }
        public init(id: RuntimePackID, title: String, summary: String, archiveURL: URL, archiveSize: Int, archiveSHA256: String, parts: [Part]) {
            self.id = id; self.title = title; self.summary = summary; self.archiveURL = archiveURL
            self.archiveSize = archiveSize; self.archiveSHA256 = archiveSHA256; self.parts = parts
        }
    }
    public struct Pin: Codable, Sendable, Equatable {
        public var part: Part
        public var path, sha256: String
        public init(part: Part, path: String, sha256: String) { self.part = part; self.path = path; self.sha256 = sha256 }
    }
    public struct Model: Codable, Sendable, Equatable {
        public struct File: Codable, Sendable, Equatable {
            public var path, sha256: String
            public var size: Int
            public var url: URL
            public init(path: String, size: Int, sha256: String, url: URL) { self.path = path; self.size = size; self.sha256 = sha256; self.url = url }
        }
        public struct Adapter: Codable, Sendable, Equatable {
            public var name, label: String
            public var file: File
            public var scale: Float?
            public init(name: String, label: String, file: File, scale: Float? = nil) {
                self.name = name
                self.label = label
                self.file = file
                self.scale = scale
            }
            public var repositoryURL: URL? { repoURL(from: file.url) }
            public func asDownloadModel() -> Model { Model(name: name, label: label, memory: 0, files: [file]) }
        }
        public enum Engine: String, Codable, Sendable, Equatable { case llama, vmlx, nano }
        public var name, label: String
        public var engine: Engine
        public var memory: UInt64
        public var files: [File]
        public var unfilteredLora: Adapter?
        public init(name: String, label: String, engine: Engine = .llama, memory: UInt64, files: [File], unfilteredLora: Adapter? = nil) {
            self.name = name; self.label = label; self.engine = engine; self.memory = memory; self.files = files; self.unfilteredLora = unfilteredLora
        }
        public init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            name = try c.decode(String.self, forKey: .name); label = try c.decode(String.self, forKey: .label)
            engine = try c.decodeIfPresent(Engine.self, forKey: .engine) ?? .llama
            memory = try c.decode(UInt64.self, forKey: .memory); files = try c.decode([File].self, forKey: .files)
            unfilteredLora = try c.decodeIfPresent(Adapter.self, forKey: .unfilteredLora)
        }
        public var size: Int { files.reduce(0) { $0 + $1.size } }
        public var repositoryURL: URL? { files.first.flatMap { repoURL(from: $0.url) } }
    }
    public var release, build, model: String
    public var cloakMemory: UInt64
    public var answerModels: [Model]
    public var localVoice: Model?
    public var pins: [Pin]
    public var runtimePacks: [RuntimePack]
    public init(release: String, build: String, cloakMemory: UInt64, model: String, answerModels: [Model], pins: [Pin], runtimePacks: [RuntimePack] = [], localVoice: Model? = nil) {
        self.release = release; self.build = build; self.cloakMemory = cloakMemory; self.model = model
        self.answerModels = answerModels; self.localVoice = localVoice; self.pins = pins; self.runtimePacks = runtimePacks
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        release = try c.decode(String.self, forKey: .release); build = try c.decode(String.self, forKey: .build)
        cloakMemory = try c.decode(UInt64.self, forKey: .cloakMemory); model = try c.decode(String.self, forKey: .model)
        answerModels = try c.decode([Model].self, forKey: .answerModels); localVoice = try c.decodeIfPresent(Model.self, forKey: .localVoice)
        pins = try c.decode([Pin].self, forKey: .pins); runtimePacks = try c.decodeIfPresent([RuntimePack].self, forKey: .runtimePacks) ?? []
    }
    public func pin(for part: Part) -> Pin? { pins.first { $0.part == part } }
    public func pack(_ id: RuntimePackID) -> RuntimePack? { runtimePacks.first { $0.id == id } }
    public func pack(for part: Part) -> RuntimePack? { runtimePacks.first { $0.parts.contains(part) } }
    public var rewordingModel: Model { answerModels.first { $0.name == model }! }
    public static let localOverhead: UInt64 = 2 << 30
    func answerCheck(_ model: Model, hardware: Checks.Hardware) -> (Finding, Failure?) {
        model.name == self.model
            ? Checks.hardwareCheck(hardware, model: rewordingModel.memory, cloak: cloakMemory)
            : Checks.hardwareCheck(hardware, model: model.memory, cloak: model.memory + Self.localOverhead)
    }
    func canRunConcurrently(_ model: Model, hardware: Checks.Hardware) -> Bool {
        guard model.name != self.model else { return true }
        return Checks.hardwareCheck(hardware, model: rewordingModel.memory + model.memory, cloak: cloakMemory + model.memory).1 == nil
    }
    public static func bundled() throws -> Manifest {
        guard let resources = Bundle.main.resourceURL else { throw CocoaError(.fileReadNoSuchFile) }
        let url = resources.appending(path: "manifest.json")
        let m = try JSONDecoder.snakeCase.decode(Manifest.self, from: Data(contentsOf: url))
        let hasBundledPPV2 = FileManager.default.isReadableFile(atPath: resources.appending(path: "anon_funds_ppv2/node").path)
        let hasBundledOrbio = FileManager.default.isReadableFile(atPath: resources.appending(path: "orbio_incognito/worker/src/worker.mjs").path)
        let hasBundledAgentWorker = FileManager.default.isReadableFile(atPath: resources.appending(path: "../Helpers/cloak-agent").path)
        let bundledZcash: [Part] = FileManager.default.isReadableFile(atPath: resources.appending(path: "anon_funds_zcash/cloak-zcash-wallet").path) ? ([.zcashWallet] + (FileManager.default.isReadableFile(atPath: resources.appending(path: "anon_funds_zcash/params/sapling-spend.params").path) ? [.zcashSaplingSpend, .zcashSaplingOutput] : [])) : []
        let zamaParts = m.pack(.zama)?.parts ?? []
        var expected = Part.core
        if m.answerModels.contains(where: { $0.engine == .vmlx }) {
            expected += [.vmlxWorker, .vmlxMetallib]
        }
        if m.answerModels.contains(where: { $0.engine == .nano }) {
            expected += [.nanoWorker, .nanoEngine, .nanoPreset]
        }
        if m.pack(.privacyPoolsV2) != nil || hasBundledPPV2 {
            expected += [.privacyPoolsNode, .privacyPoolsWorker]
        }
        if m.pack(.orbioIncognito) != nil || hasBundledOrbio {
            expected += [.orbioNode, .orbioWorker]
        }
        expected += m.pack(.zcash)?.parts ?? bundledZcash
        expected += m.pack(.aztec)?.parts ?? []
        expected += zamaParts
        expected += m.pack(.seal)?.parts ?? []
        expected += m.pack(.mlxServe)?.parts ?? []
        if hasBundledAgentWorker {
            expected.append(.agentWorker)
        }
        let pinned = Set(m.pins.map(\.part))
        guard m.pins.map(\.part).sorted(by: { $0.rawValue < $1.rawValue }) == expected.sorted(by: { $0.rawValue < $1.rawValue }),
              m.answerModels.contains(where: { $0.name == m.model }),
              m.runtimePacks.allSatisfy({ !$0.parts.isEmpty && $0.parts.allSatisfy(pinned.contains) }) else {
            throw CocoaError(.fileReadCorruptFile, userInfo: [NSFilePathErrorKey: url.path])
        }
        return m
    }
}
public struct Layout: Sendable {
    public var bundle, support: URL
    public init(bundle: URL, support: URL) { self.bundle = bundle; self.support = support }
    public var runtimes: URL { support.appending(path: "runtimes") }
    public var runtimePacksRoot: URL { support.appending(path: "runtime-packs") }
    public func bundledURL(_ pin: Manifest.Pin) -> URL { bundle.appending(path: pin.path) }
    public func installedRuntimeURL(_ pin: Manifest.Pin) -> URL {
        switch pin.part {
        case .privacyPoolsNode, .privacyPoolsWorker, .orbioNode, .orbioWorker, .zcashWallet,
             .zcashSaplingSpend, .zcashSaplingOutput, .aztecHelper, .aztecProver, .aztecCrs,
             .zamaNode, .zamaWorker, .sealCli, .mlxServeBinary, .mlxServeMetallib:
            runtimePacksRoot.appending(path: pin.path)
        default: runtimes.appending(path: pin.path)
        }
    }
    public func isBundled(_ pin: Manifest.Pin) -> Bool { FileManager.default.isReadableFile(atPath: bundledURL(pin).path) }
    public func url(_ pin: Manifest.Pin) -> URL { isBundled(pin) ? bundledURL(pin) : installedRuntimeURL(pin) }
    func url(_ part: Manifest.Part, in manifest: Manifest) -> URL { url(manifest.pins.first { $0.part == part }!) }
    public func model(_ model: Manifest.Model) -> URL { support.appending(path: "models").appending(path: model.name) }
    public func adapter(_ adapter: Manifest.Model.Adapter) -> URL { support.appending(path: "models").appending(path: adapter.name) }
    public func adapterFile(_ adapter: Manifest.Model.Adapter) -> URL { self.adapter(adapter).appending(path: adapter.file.path) }
    public func near(_ manifest: Manifest) -> (helper: URL, sha256: String) { let p = manifest.pins.first { $0.part == .near }!; return (url(p), p.sha256) }
    var worker: URL { support.appending(path: "worker/cloak-rewriter-llama") }
    var vmlxWorker: URL { support.appending(path: "worker/cloak-worker-vmlx") }
    var vmlxMetallib: URL { support.appending(path: "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib") }
    var nanoWorker: URL { support.appending(path: "worker/cloak-worker-nano") }
    var nanoEngine: URL { support.appending(path: "worker/nano") }
    var nanoPreset: URL { support.appending(path: "worker/inkling-safe.json") }
    var torData: URL { support.appending(path: "tor") }
    var bootFiles: URL { support.appending(path: "control/boot") }
    var directSenderSocket: URL { support.appending(path: "control/sender.sock") }
    public var conversations: URL { support.appending(path: "conversations") }
    public var wallet: URL { support.appending(path: "wallet") }
    var paymentDisk: URL { support.appending(path: "pay/disk.img") }
    public var agents: URL { support.appending(path: "agents") }
}
extension JSONDecoder {
    static var snakeCase: JSONDecoder { let d = JSONDecoder(); d.keyDecodingStrategy = .convertFromSnakeCase; return d }
}
