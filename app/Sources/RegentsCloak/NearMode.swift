import CloakChat
import CloakSupervisor
import Foundation
import Observation
import os

/// NEAR mode: each message goes as written to one model on NEAR AI Cloud,
/// paid by the owner's own NEAR key, once NEAR's hardware check passes
/// (`Near`, the helper's owner). Direct, NEAR and Intel see this Mac's
/// internet address; through Tor, which needs Cloak running, they see a Tor
/// address, NEAR's connections and Intel's each under a name of their own,
/// new at each launch. The key is in the keychain only (`NearKeychain`).
/// Every press of Send reaches the helper, which takes one line at a time;
/// none is refused here for one already under way.
@MainActor
@Observable
final class NearMode {
    let near: Near
    let supervisor: Supervisor
    let settings: AppSettings
    let traces: NearTraces
    /// Whether a NEAR key is kept, as the keychain last answered; nil until
    /// it has. A read, save or remove the keychain refuses leaves it as it
    /// was and throws to whoever asked, which shows the stop where it asked:
    /// Settings' Key row, or the Wallet's.
    private(set) var hasKey: Bool?
    /// Tracks whether the saved NEAR API key has been confirmed by a live reply,
    /// explicitly rejected by NEAR (HTTP 401/403), or not verified yet.
    enum KeyVerification: Equatable, Sendable {
        case unchecked
        case verified
        case rejected
    }
    private(set) var keyVerification = KeyVerification.unchecked
    /// One local-only record of the actual TLS parameters negotiated with NEAR's
    /// gateway. Held strictly in memory on this Mac (zero telemetry, never sent).
    struct CryptoSessionEntry: Identifiable, Sendable, Equatable {
        let id = UUID()
        let recordedAt: Date
        let routeLabel: String
        let tlsProtocol: String
        let tlsKeyExchange: String
        let tlsCipherSuite: String?
        let isHybridPostQuantum: Bool
    }

    private static let maxCryptoSessions = 12

    /// Bounded in-memory log of recent negotiated NEAR TLS sessions (newest first).
    private(set) var cryptoSessions: [CryptoSessionEntry] = []

    /// Plain-text summary of recent negotiated TLS sessions for local diagnostic reports.
    var negotiatedCryptoSummary: String? {
        guard !cryptoSessions.isEmpty else { return nil }
        let fmt = ISO8601DateFormatter()
        return cryptoSessions.map { entry in
            let posture = entry.isHybridPostQuantum ? "hybrid-PQ" : "classical-ECC"
            let suite = entry.tlsCipherSuite.map { " · \($0)" } ?? ""
            return "\(fmt.string(from: entry.recordedAt)) | \(entry.routeLabel) | \(entry.tlsProtocol) · \(entry.tlsKeyExchange)\(suite) [\(posture)]"
        }
        .joined(separator: "\n")
    }

    private func recordCryptoSession(from proof: NearProof, route: NearRoute) {
        guard let kex = proof.tlsKeyExchange else { return }
        let entry = CryptoSessionEntry(
            recordedAt: .now,
            routeLabel: route == .direct ? "Direct" : "Tor",
            tlsProtocol: proof.tlsProtocol ?? "TLS",
            tlsKeyExchange: kex,
            tlsCipherSuite: proof.tlsCipherSuite,
            isHybridPostQuantum: proof.isHybridPostQuantumTLS
        )
        cryptoSessions.insert(entry, at: 0)
        if cryptoSessions.count > Self.maxCryptoSessions {
            cryptoSessions.removeLast(cryptoSessions.count - Self.maxCryptoSessions)
        }
    }

    /// Live Confidential TEE models fetched from NEAR's `/v1/models` (`owned_by == "nearai"`),
    /// pre-seeded with the live-verified pinned default catalog so the picker is never empty.
    private(set) var models: [NearModel] = NearModel.defaultCatalog
    private(set) var loadingModels = false
    private(set) var hasLoadedLiveModels = false
    private(set) var modelsError: String?

    /// The selected NEAR Confidential TEE model ID for new chats.
    var selectedModelID: String { settings.nearModel }

    /// Metadata for the currently selected NEAR Confidential TEE model.
    var selectedModel: NearModel {
        models.first(where: { $0.id == selectedModelID })
            ?? NearModel.defaultCatalog.first(where: { $0.id == selectedModelID })
            ?? NearModel(id: selectedModelID, name: NearModel.displayName(for: selectedModelID))
    }

    /// Standard Confidential TEE models (non-abliterated).
    var standardModels: [NearModel] {
        models.filter { !$0.isRedTeam }
    }

    /// NEAR AI Red (`-abliterated`) Confidential TEE models.
    var redTeamModels: [NearModel] {
        models.filter(\.isRedTeam)
    }

    /// Full allowlist of verified NEAR Confidential TEE model IDs accepted by CloakDoor.
    var allowedModelIDs: Set<String> {
        var ids = Set(NearModel.defaultCatalog.map(\.id))
        for model in models { ids.insert(model.id) }
        ids.insert(selectedModelID)
        return ids
    }

    /// Per-model last passed hardware attestation proof.
    private var proofsByModel: [String: NearProof] = [:]

    /// The last check that passed for the currently selected NEAR model;
    /// nil until checked or once a check stopped.
    var proof: NearProof? { proofsByModel[selectedModelID] }

    /// The last check that passed for a specific NEAR model ID.
    func proof(for modelID: String) -> NearProof? {
        proofsByModel[modelID]
    }
    /// When the checks under way began; nil while none is.
    private(set) var checking: Date?
    /// The last check that stopped, until one passes.
    private(set) var checkStop: NearStop?
    @ObservationIgnored private var checks = 0
    /// Monotonic token so an older or cancelled check never overwrites a newer
    /// proof when the route or selected model changes.
    @ObservationIgnored private var checkGeneration = 0
    private var nearIdentity = Chat.newIdentity()
    private var intelIdentity = Chat.newIdentity()

    private func rotateTorIdentities() {
        nearIdentity = Chat.newIdentity()
        intelIdentity = Chat.newIdentity()
    }
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "near")

    init(near: Near, supervisor: Supervisor, settings: AppSettings) {
        self.near = near
        self.supervisor = supervisor
        self.settings = settings
        self.traces = NearTraces(settings: settings)
        // For Send's block. A refusal here has nowhere to show; Settings and
        // the Wallet each ask again as they appear, and show their own.
        Task { try? await find() }
    }

    /// How the helper goes now: direct, or through Cloak's tor while Cloak
    /// runs; nil while disabled by Security Profile or while Tor is on and Cloak is not running.
    var route: NearRoute? {
        guard settings.securityProfile.allowsNear else { return nil }
        guard settings.nearTor else { return .direct }
        return supervisor.torSocket.map { .tor(socket: $0, near: nearIdentity, intel: intelIdentity) }
    }

    /// Clears live enclave state when switching to a stricter Security Profile.
    func clearSensitiveState() {
        checkGeneration += 1
        proofsByModel = [:]
        checkStop = nil
        checking = nil
        keyVerification = .unchecked
        cryptoSessions = []
    }

    func noteKeyVerified() {
        guard hasKey == true else { return }
        keyVerification = .verified
    }

    func noteKeyRejected() {
        guard hasKey == true else { return }
        keyVerification = .rejected
    }

    /// Refreshes the live NEAR Confidential TEE model catalog (`GET /v1/models`)
    /// through `cloak-near` (respecting Tor for NEAR when enabled).
    func refreshModels(force: Bool = false) async {
        guard let route else { return }
        if loadingModels { return }
        if hasLoadedLiveModels && !force { return }
        loadingModels = true
        modelsError = nil
        defer { loadingModels = false }
        do throws(NearStop) {
            let live = try await near.models(route: route)
            models = live
            hasLoadedLiveModels = true
            modelsError = nil
        } catch {
            logger.error("NEAR model catalog refresh stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            modelsError = "Couldn't refresh live NEAR catalog; showing verified default models."
        }
    }

    /// Why Send is off now, or nil when it is on. Off only where sending is
    /// certain to stop: disabled by Security Profile, no key kept, or Tor on while Cloak is not running.
    var sendBlock: String? {
        if !settings.securityProfile.allowsNear {
            return settings.securityProfile.refusalMessage(for: "NEAR AI")
        }
        if hasKey == nil { return "Checking NEAR key…" }
        if hasKey == false { return "Add your NEAR key to send." }
        if keyVerification == .rejected { return "NEAR rejected your API key. Update it in Settings." }
        if route == nil { return "Start Cloak to send through Tor." }
        return nil
    }

    /// Checks NEAR's hardware for `model` (defaulting to the selected NEAR model)
    /// on the route now, using `settings.proofFreshness` unless `fresh` forces an
    /// immediate live hardware & TLS check. Sends nothing to the model.
    func check(model: String? = nil, fresh: Bool = false) async {
        guard let route else { return }
        let targetModel = model ?? selectedModelID
        let proofAge: ProofFreshness = fresh ? .everyMessage : settings.proofFreshness
        checkGeneration += 1
        let generation = checkGeneration
        if checking == nil { checking = .now }
        checks += 1
        defer {
            checks -= 1
            if checks == 0 { checking = nil }
        }
        do throws(NearStop) {
            let verified = try await near.check(model: targetModel, route: route, proofAge: proofAge)
            guard generation == checkGeneration, !Task.isCancelled else { return }
            proofsByModel[targetModel] = verified
            recordCryptoSession(from: verified, route: route)
            checkStop = nil
        } catch {
            guard generation == checkGeneration, !Task.isCancelled else { return }
            logger.error("a NEAR check stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .private)")
            if settings.nearTor, [.fetch, .connect, .send, .status].contains(error.kind) {
                rotateTorIdentities()
            }
            proofsByModel.removeValue(forKey: targetModel)
            checkStop = error
        }
    }

    /// Sends `turn` as written on `route`, once the check passes; returns
    /// NEAR's answer, token usage, and verified/unavailable Ed25519 response
    /// signature receipt, or throws why it stopped, which Chat keeps with the turn.
    func send(
        _ turn: UUID,
        in conversation: Conversation,
        route: NearRoute,
        model: String? = nil
    ) async throws(NearStop) -> (text: String, tokens: Tokens?, signature: NearResponseSignature?) {
        guard settings.securityProfile.allowsNear else {
            throw NearStop(kind: .request, sent: false, text: settings.securityProfile.refusalMessage(for: "NEAR AI"))
        }
        let targetModel = model ?? conversation.nearModel ?? selectedModelID
        let generation = checkGeneration
        do throws(NearStop) {
            let answer = try await near.ask(
                model: targetModel,
                route: route,
                proofAge: settings.proofFreshness,
                key: { try NearKeychain.key() },
                turn: turn,
                in: conversation,
                requireSignature: settings.nearRequireSignature
            )
            if self.route == route && checkGeneration == generation {
                proofsByModel[targetModel] = answer.proof
                recordCryptoSession(from: answer.proof, route: route)
                checkStop = nil
                keyVerification = .verified
            }
            return (answer.text, answer.tokens, answer.signature)
        } catch {
            // The helper keeps no check after genuine attestation/pin/transport
            // failures; a model content refusal (`.reply`) is NOT a TEE failure,
            // and stale sends from a prior route must not clobber the active route.
            if self.route == route && checkGeneration == generation {
                if settings.nearTor, [.fetch, .connect, .send, .status].contains(error.kind) {
                    rotateTorIdentities()
                }
                switch error.kind {
                case .fetch, .refused, .pin, .helper, .ended:
                    proofsByModel.removeValue(forKey: targetModel)
                    checkStop = error
                case .key:
                    keyVerification = .rejected
                case .reply, .line, .request, .connect, .send, .status: break
                }
            }
            throw error
        }
    }

    /// Asks the keychain whether a key is kept, without reading it.
    func find() async throws(Keychain.Failure) {
        do throws(Keychain.Failure) {
            hasKey = try await NearKeychain.has()
        } catch {
            logger.error("cannot read whether a NEAR key is kept: \(error.description, privacy: .public)")
            throw error
        }
    }

    /// Keeps `key` in place of any before. Invalidates stale verification state and Tor circuits.
    func save(_ key: String) async throws(Keychain.Failure) {
        do throws(Keychain.Failure) {
            try await NearKeychain.store(key)
            checkGeneration += 1
            rotateTorIdentities()
            hasKey = true
            keyVerification = .unchecked
            checkStop = nil
        } catch {
            logger.error("cannot keep the NEAR key: \(error.description, privacy: .public)")
            throw error
        }
    }

    /// Removes the key and clears verification/enclave state.
    func remove() async throws(Keychain.Failure) {
        do throws(Keychain.Failure) {
            try await NearKeychain.remove()
            checkGeneration += 1
            rotateTorIdentities()
            hasKey = false
            keyVerification = .unchecked
            proofsByModel = [:]
            checkStop = nil
        } catch {
            logger.error("cannot remove the NEAR key: \(error.description, privacy: .public)")
            throw error
        }
    }
}

extension ProofFreshness {
    var title: String {
        switch self {
        case .everyMessage: "Every message"
        case .tenMinutes: "10 minutes"
        case .oneHour: "1 hour"
        }
    }
}
