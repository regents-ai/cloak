import CloakChat
import CloakSupervisor
import Foundation
import Observation
import os

@MainActor
@Observable
final class NearMode {
    enum KeyVerification: Equatable, Sendable { case unchecked, verified, rejected }
    struct CryptoSessionEntry: Identifiable, Sendable, Equatable {
        let id = UUID(); let recordedAt: Date; let routeLabel, tlsProtocol, tlsKeyExchange: String
        let tlsCipherSuite: String?; let isHybridPostQuantum: Bool
    }

    let near: Near; let supervisor: Supervisor; let settings: AppSettings; let traces: NearTraces
    private(set) var hasKey: Bool?
    private(set) var keyVerification = KeyVerification.unchecked
    private(set) var cryptoSessions: [CryptoSessionEntry] = []
    private(set) var models: [NearModel] = NearModel.defaultCatalog
    private(set) var loadingModels = false
    private(set) var hasLoadedLiveModels = false
    private(set) var modelsError: String?
    private var proofsByModel: [String: NearProof] = [:]
    private(set) var checking: Date?
    private(set) var checkStop: NearStop?
    @ObservationIgnored private var checks = 0
    @ObservationIgnored private var checkGeneration = 0
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    private var nearIdentity = Chat.newIdentity()
    private var intelIdentity = Chat.newIdentity()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "near")
    private static let maxCryptoSessions = 12

    init(near: Near, supervisor: Supervisor, settings: AppSettings) {
        self.near = near; self.supervisor = supervisor; self.settings = settings; self.traces = NearTraces(settings: settings)
        Task { try? await find() }
    }

    var negotiatedCryptoSummary: String? {
        guard !cryptoSessions.isEmpty else { return nil }
        let fmt = ISO8601DateFormatter()
        return cryptoSessions.map { e in
            "\(fmt.string(from: e.recordedAt)) | \(e.routeLabel) | \(e.tlsProtocol) · \(e.tlsKeyExchange)\(e.tlsCipherSuite.map { " · \($0)" } ?? "") [\(e.isHybridPostQuantum ? "hybrid-PQ" : "classical-ECC")]"
        }.joined(separator: "\n")
    }

    private func recordCryptoSession(from proof: NearProof, route: NearRoute) {
        guard let kex = proof.tlsKeyExchange else { return }
        cryptoSessions.insert(CryptoSessionEntry(recordedAt: .now, routeLabel: route == .direct ? "Direct" : "Tor",
            tlsProtocol: proof.tlsProtocol ?? "TLS", tlsKeyExchange: kex, tlsCipherSuite: proof.tlsCipherSuite,
            isHybridPostQuantum: proof.isHybridPostQuantumTLS), at: 0)
        if cryptoSessions.count > Self.maxCryptoSessions { cryptoSessions.removeLast(cryptoSessions.count - Self.maxCryptoSessions) }
    }

    var selectedModelID: String { settings.nearModel }
    var selectedModel: NearModel {
        models.first { $0.id == selectedModelID } ?? NearModel.defaultCatalog.first { $0.id == selectedModelID } ?? NearModel(id: selectedModelID, name: NearModel.displayName(for: selectedModelID))
    }
    var standardModels: [NearModel] { models.filter { !$0.isRedTeam } }
    var redTeamModels: [NearModel] { models.filter(\.isRedTeam) }
    var allowedModelIDs: Set<String> { Set(NearModel.defaultCatalog.map(\.id)).union(models.map(\.id)).union([selectedModelID]) }
    var proof: NearProof? { proofsByModel[selectedModelID] }
    func proof(for modelID: String) -> NearProof? { proofsByModel[modelID] }

    private func rotateTorIdentities() { nearIdentity = Chat.newIdentity(); intelIdentity = Chat.newIdentity() }

    var route: NearRoute? {
        guard settings.securityProfile.allowsNear else { return nil }
        guard settings.nearTor else { return .direct }
        return supervisor.torSocket.map { .tor(socket: $0, service: nearIdentity, intel: intelIdentity) }
    }

    func clearSensitiveState() { checkGeneration += 1; checks = 0; proofsByModel = [:]; checkStop = nil; checking = nil; keyVerification = .unchecked; cryptoSessions = []; modelsError = nil; hasLoadedLiveModels = false; models = NearModel.defaultCatalog }
    func noteKeyVerified() { if hasKey == true { keyVerification = .verified } }
    func noteKeyRejected() { if hasKey == true { keyVerification = .rejected } }

    func refreshModels(force: Bool = false) async {
        guard let route, !loadingModels, (!hasLoadedLiveModels || force) else { return }
        let gen = checkGeneration
        loadingModels = true; modelsError = nil; defer { loadingModels = false }
        do throws(NearStop) {
            let live = try await near.models(route: route)
            guard gen == checkGeneration, self.route != nil, !Task.isCancelled else { return }
            models = live; hasLoadedLiveModels = true; modelsError = nil
        } catch {
            guard gen == checkGeneration, self.route != nil, !Task.isCancelled else { return }
            logger.error("NEAR model catalog refresh stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            modelsError = "Couldn't refresh live NEAR catalog; showing verified default models."
        }
    }

    var sendBlock: String? {
        if !settings.securityProfile.allowsNear { return settings.securityProfile.refusalMessage(for: "NEAR AI") }
        if hasKey == nil { return "Checking NEAR key…" }
        if hasKey == false { return "Add your NEAR key to send." }
        if keyVerification == .rejected { return "NEAR rejected your API key. Update it in Settings." }
        return route == nil ? "Start Tor to send through Tor." : nil
    }

    func check(model: String? = nil, fresh: Bool = false) async {
        guard let route else { return }
        let target = model ?? selectedModelID, proofAge: ProofFreshness = fresh ? .everyMessage : settings.proofFreshness
        checkGeneration += 1; let gen = checkGeneration
        if checking == nil { checking = .now }; checks += 1
        defer { if checks > 0 { checks -= 1 }; if checks == 0 { checking = nil } }
        do throws(NearStop) {
            let verified = try await near.check(model: target, route: route, proofAge: proofAge)
            guard gen == checkGeneration, !Task.isCancelled else { return }
            proofsByModel[target] = verified; recordCryptoSession(from: verified, route: route); checkStop = nil
        } catch {
            guard gen == checkGeneration, !Task.isCancelled else { return }
            logger.error("a NEAR check stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            if settings.nearTor, [.fetch, .connect, .send, .status].contains(error.kind) { rotateTorIdentities() }
            proofsByModel.removeValue(forKey: target); checkStop = error
        }
    }

    func send(_ turn: UUID, in conversation: Conversation, route: NearRoute, model: String? = nil) async throws(NearStop) -> (text: String, tokens: Tokens?, signature: NearResponseSignature?) {
        guard settings.securityProfile.allowsNear else { throw NearStop(kind: .request, sent: false, text: settings.securityProfile.refusalMessage(for: "NEAR AI")) }
        let target = model ?? conversation.nearModel ?? selectedModelID, gen = checkGeneration
        do throws(NearStop) {
            let answer = try await near.ask(model: target, route: route, proofAge: settings.proofFreshness, key: { try NearKeychain.key() }, turn: turn, in: conversation, requireSignature: settings.nearRequireSignature)
            if self.route == route && checkGeneration == gen {
                proofsByModel[target] = answer.proof; recordCryptoSession(from: answer.proof, route: route); checkStop = nil; keyVerification = .verified
            }
            return (answer.text, answer.tokens, answer.signature)
        } catch {
            if self.route == route && checkGeneration == gen {
                if settings.nearTor, [.fetch, .connect, .send, .status].contains(error.kind) { rotateTorIdentities() }
                switch error.kind {
                case .fetch, .refused, .pin, .helper, .ended: proofsByModel.removeValue(forKey: target); checkStop = error
                case .key: keyVerification = .rejected
                case .reply, .receipt, .line, .request, .connect, .send, .status: break
                }
            }
            throw error
        }
    }

    func find() async throws(Keychain.Failure) {
        keyGeneration &+= 1; let gen = keyGeneration
        do throws(Keychain.Failure) {
            let found = try await NearKeychain.has()
            if keyGeneration == gen { hasKey = found }
        } catch { logger.error("cannot read whether a NEAR key is kept: \(error.description, privacy: .public)"); throw error }
    }

    func save(_ key: String) async throws(Keychain.Failure) {
        do throws(Keychain.Failure) {
            try await NearKeychain.store(key); keyGeneration &+= 1; checkGeneration += 1; rotateTorIdentities(); hasKey = true; keyVerification = .unchecked; checkStop = nil
        } catch { logger.error("cannot keep the NEAR key: \(error.description, privacy: .public)"); throw error }
    }

    func remove() async throws(Keychain.Failure) {
        do throws(Keychain.Failure) {
            try await NearKeychain.remove(); keyGeneration &+= 1; checkGeneration += 1; rotateTorIdentities(); hasKey = false; keyVerification = .unchecked; proofsByModel = [:]; checkStop = nil
        } catch { logger.error("cannot remove the NEAR key: \(error.description, privacy: .public)"); throw error }
    }
}

extension ProofFreshness {
    var title: String { switch self { case .everyMessage: "Every message"; case .tenMinutes: "10 minutes"; case .oneHour: "1 hour" } }
}
