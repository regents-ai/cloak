import CloakChat
import CloakSupervisor
import Foundation
import Observation
import os

/// Phala in Cloud AI: the key, the live model list and the gateway's hardware check, all through the pinned helper NEAR AI uses.
@MainActor
@Observable
final class PhalaMode {
    let near: Near; let supervisor: Supervisor; let settings: AppSettings
    private(set) var hasKey: Bool?
    private(set) var models: [PhalaModel] = []
    private(set) var loadingModels = false
    private(set) var modelsError: String?
    private(set) var proof: PhalaProof?
    private(set) var checking = false
    private(set) var checkStop: NearStop?
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    @ObservationIgnored private var checkGeneration = 0
    private var serviceIdentity = Chat.newIdentity()
    private var intelIdentity = Chat.newIdentity()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "phala")

    init(near: Near, supervisor: Supervisor, settings: AppSettings) {
        self.near = near; self.supervisor = supervisor; self.settings = settings
        Task { try? await find() }
    }

    var selectedModelID: String { settings.compatModel(for: .phala) }
    var selectedModel: PhalaModel { models.first { $0.id == selectedModelID } ?? PhalaModel(id: selectedModelID, name: selectedModelID) }
    var standardModels: [PhalaModel] { models.filter { !$0.isUncensored } }
    var uncensoredModels: [PhalaModel] { models.filter(\.isUncensored) }

    /// Follows the shared "Tor for cloud providers" choice; nil while Tor is meant but not running.
    var route: NearRoute? {
        guard settings.securityProfile.allowsTokenInference else { return nil }
        guard settings.tokenTor else { return .direct }
        return supervisor.torSocket.map { .tor(socket: $0, service: serviceIdentity, intel: intelIdentity) }
    }

    var sendBlock: String? {
        if !settings.securityProfile.allowsTokenInference { return settings.securityProfile.refusalMessage(for: "Phala") }
        if hasKey == nil { return "Checking Phala key…" }
        return hasKey == false ? "Add your Phala key to send." : nil
    }

    func refreshModels(force: Bool = false) async {
        guard let route, !loadingModels, models.isEmpty || force else { return }
        loadingModels = true; modelsError = nil; defer { loadingModels = false }
        do throws(NearStop) {
            let live = try await near.phalaModels(route: route)
            guard !Task.isCancelled else { return }
            models = live
        } catch {
            guard !Task.isCancelled else { return }
            logger.error("Phala model list stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            rotate(after: error); modelsError = "Couldn't load Phala's models."
        }
    }

    /// A fresh hardware check of Phala's gateway, ignoring any kept proof.
    func check() async {
        guard let route, !checking else { return }
        checkGeneration += 1; let gen = checkGeneration
        checking = true; defer { checking = false }
        do throws(NearStop) {
            let passed = try await near.phalaCheck(route: route, proofAge: .everyMessage)
            guard gen == checkGeneration, !Task.isCancelled else { return }
            proof = passed; checkStop = nil
        } catch {
            guard gen == checkGeneration, !Task.isCancelled else { return }
            logger.error("a Phala check stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            rotate(after: error); proof = nil; checkStop = error
        }
    }

    func send(_ body: Data, route: NearRoute) async throws(NearStop) -> (reply: Data, evidence: PhalaEvidence) {
        guard settings.securityProfile.allowsTokenInference else { throw NearStop(kind: .request, sent: false, text: settings.securityProfile.refusalMessage(for: "Phala")) }
        do throws(NearStop) {
            let answer = try await near.phalaAsk(route: route, proofAge: settings.proofFreshness, key: { try ProviderKeychain.phala.key() }, body: body)
            proof = answer.proof; checkStop = nil
            return (answer.reply, PhalaEvidence(proof: answer.proof, receipt: answer.receipt))
        } catch { rotate(after: error); throw error }
    }

    private func rotate(after stop: NearStop) {
        if settings.tokenTor, [.fetch, .connect, .send, .status].contains(stop.kind) { serviceIdentity = Chat.newIdentity(); intelIdentity = Chat.newIdentity() }
    }

    func find() async throws(Keychain.Failure) {
        keyGeneration &+= 1; let gen = keyGeneration
        do throws(Keychain.Failure) { let found = try await ProviderKeychain.phala.has(); if keyGeneration == gen { hasKey = found } }
        catch { logger.error("cannot read whether a Phala key is kept: \(error.description, privacy: .public)"); throw error }
    }

    func save(_ key: String) async throws(Keychain.Failure) {
        do throws(Keychain.Failure) { try await ProviderKeychain.phala.store(key); keyGeneration &+= 1; hasKey = true }
        catch { logger.error("cannot keep the Phala key: \(error.description, privacy: .public)"); throw error }
    }

    func remove() async throws(Keychain.Failure) {
        do throws(Keychain.Failure) { try await ProviderKeychain.phala.remove(); keyGeneration &+= 1; hasKey = false }
        catch { logger.error("cannot remove the Phala key: \(error.description, privacy: .public)"); throw error }
    }

    /// What a stopped Phala send tells the person, including whether the message went out.
    static func words(for stop: NearStop, viaTor: Bool) -> String {
        let why = switch stop.kind {
        case .receipt: "Phala's receipt for this reply didn't check out, so Cloak withheld the reply."
        case .key: "The keychain didn't give Cloak your Phala key."
        case .status where [401, 403].contains(stop.code): "Phala didn't accept your key. Replace it in Cloud AI."
        case .status: "Phala answered with error \(stop.code ?? 0)."
        case .refused, .pin: "Phala's hardware check didn't pass."
        case .fetch, .connect: viaTor ? "Cloak couldn't reach Phala over Tor. Try again for a fresh circuit." : "Cloak couldn't reach Phala."
        case .send: "The connection dropped before Phala's reply came."
        case .reply: "Phala's reply didn't read, so it isn't shown."
        case .line, .request: "Cloak couldn't build this request."
        case .helper, .ended: "The part of Cloak that talks to Phala stopped."
        }
        if stop.kind == .status, [401, 403].contains(stop.code) { return why }
        return why + (stop.sent ? " Your message was sent and may have been charged." : " Nothing was sent.")
    }
}
