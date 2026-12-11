import CloakChat
import CloakControl
import CloakSupervisor
import Foundation
import Observation
import os

/// Boundless / Tempo wallet controller: one local key in Keychain, live balance/deposit look.
@MainActor
@Observable
final class Wallet {
    nonisolated static let defaultModel = "deepseek/deepseek-v4-flash-0731"
    nonisolated static let modelKey = "tokenModel"

    enum Mutation: Equatable { case closing, withdrawing }

    let supervisor: Supervisor
    let settings: AppSettings
    let folder: URL
    var deposits: DepositStore?
    private(set) var presence = WalletPresence.looking
    private(set) var look: Look?
    private(set) var checkedAt: Date?
    var model: String { didSet { UserDefaults.standard.set(model, forKey: Self.modelKey) } }
    private(set) var stop: RemoteStop?
    private(set) var readStop: RemoteStop?
    private(set) var working = 0
    private(set) var mutation: Mutation?
    var mutating: Bool { mutation != nil }
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "wallet")

    init(supervisor: Supervisor, settings: AppSettings, folder: URL) {
        self.supervisor = supervisor; self.settings = settings; self.folder = folder
        self.model = UserDefaults.standard.string(forKey: Self.modelKey) ?? Self.defaultModel
    }

    var canConnect: Bool {
        settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted && (!settings.tokenTor || supervisor.phase == .running)
    }

    func clearSensitiveState() {
        refreshGeneration &+= 1; look = nil; checkedAt = nil; stop = nil; readStop = nil
    }

    var exchange: Exchange {
        let useTor = settings.tokenTor
        return { [supervisor] request, keep in
            useTor ? try await supervisor.exchange(request: request, keep: keep) : try await supervisor.exchangeDirect(request: request, keep: keep)
        }
    }

    var depositUsable: Bool {
        guard let deposit = look?.deposit else { return false }
        return deposit.gone != true && deposit.left.units > 0
    }

    var rootKeyRetired: Bool { look?.accountConfig?.rootKeyRetired == true }

    var lacksFunds: Bool {
        guard let look else { return false }
        return !depositUsable && look.balance < look.least
    }

    func find() async {
        guard presence != .creating else { return }
        if case .held = presence { return }
        presence = .looking
        let read: Result<String?, Keychain.Failure>
        do { read = .success(try await WalletKeychain.address()) }
        catch {
            logger.error("cannot read the wallet: \(error.description, privacy: .public)")
            read = .failure(error)
        }
        guard presence == .looking else { return }
        presence = WalletPresence(read)
        await refresh()
    }

    func create() async {
        guard presence.create() else { return }; stop = nil
        do {
            let address = try await Remote.createOffline { key, address in try await WalletKeychain.store(key: key, address: address) }
            presence = .held(address: address); await refresh()
        } catch { presence = .absent; stop = recorded(error) }
    }
    func importWallet(privateKeyHex: String) async throws(RemoteStop) {
        guard presence.create() else { return }; stop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(privateKeyHex: privateKeyHex) { k, a in try await WalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); await refresh()
        } catch { presence = .absent; stop = recorded(error); throw error }
    }
    func importWallet(keyData: Data) async throws(RemoteStop) {
        guard presence.create() else { return }; stop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(keyData: keyData) { k, a in try await WalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); await refresh()
        } catch { presence = .absent; stop = recorded(error); throw error }
    }

    func ensureLoaded() async {
        if deposits == nil,
           let key = try? await ConversationStore.key(
               for: Launch.layout.conversations,
               alsoSealed: [folder.appending(path: "deposit"), Launch.layout.agents],
               find: Keychain.find, make: Keychain.make) {
            deposits = DepositStore(folder: folder, key: key)
        }
        if presence == .looking { await find() } else { await refresh() }
    }

    func refresh() async {
        guard let address = presence.address, let deposits, canConnect else { return }
        refreshGeneration &+= 1
        let gen = refreshGeneration
        let err = await run { [exchange] () async throws(RemoteStop) in
            let next = try await Remote.look(address: address, deposits: deposits, exchange: exchange)
            guard self.refreshGeneration == gen else { return }
            self.look = next; self.checkedAt = .now
        }
        guard self.refreshGeneration == gen, canConnect, !Task.isCancelled else { return }
        readStop = err
    }

    func close() async {
        guard mutation == nil, let deposits else { return }
        do { try await OwnerAuth.authenticateForSigning(reason: "Authenticate to close your Boundless Tempo deposit channel.") }
        catch { if error != .cancelled { stop = RemoteStop(code: .failed, detail: error.localizedDescription) }; return }
        mutation = .closing; defer { mutation = nil }; stop = nil
        stop = await run { [exchange, model] () async throws(RemoteStop) in
            try await Remote.close(model: model, key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange)
        }
        await refresh()
    }

    func withdraw() async {
        guard mutation == nil, let deposits else { return }
        do { try await OwnerAuth.authenticateForSigning(reason: "Authenticate to withdraw your Boundless Tempo deposit.") }
        catch { if error != .cancelled { stop = RemoteStop(code: .failed, detail: error.localizedDescription) }; return }
        mutation = .withdrawing; defer { mutation = nil }; stop = nil
        let failed = await run { [exchange] () async throws(RemoteStop) in
            try await Remote.withdraw(key: { try WalletKeychain.key() }, deposits: deposits, exchange: exchange)
        }
        stop = failed
        await refresh()
        if failed == nil {
            Task { [weak self] in try? await Task.sleep(for: .seconds(5)); await self?.refresh() }
        }
    }

    func dismiss() { stop = nil; readStop = nil }

    private func run(_ request: () async throws(RemoteStop) -> Void) async -> RemoteStop? {
        working += 1; defer { working -= 1 }
        do { try await request(); return nil }
        catch { return recorded(error) }
    }

    private func recorded(_ stop: RemoteStop) -> RemoteStop {
        logger.error("wallet request stopped: \(stop.code.rawValue, privacy: .public) \(stop.detail, privacy: .public)")
        return stop
    }
}
