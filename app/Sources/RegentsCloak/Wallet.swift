import CloakChat
import CloakControl
import CloakSupervisor
import Foundation
import Observation
import os

/// Boundless / Tempo wallet controller: one local key in Keychain, live balance/deposit look.
@MainActor
@Observable
final class Wallet: EVMWalletMode {
    typealias WalletNS = WalletKeychain
    nonisolated static let defaultModel = "deepseek/deepseek-v4-flash-0731"
    nonisolated static let modelKey = "tokenModel"

    enum Mutation: Equatable { case closing, withdrawing }

    let supervisor: Supervisor
    let settings: AppSettings
    let folder: URL
    var deposits: DepositStore?
    var presence = WalletPresence.looking
    private(set) var look: Look?
    private(set) var checkedAt: Date?
    var model: String { didSet { UserDefaults.standard.set(model, forKey: Self.modelKey) } }
    private(set) var stop: RemoteStop?
    private(set) var readStop: RemoteStop?
    private(set) var working = 0
    private(set) var mutation: Mutation?
    var mutating: Bool { mutation != nil }
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private var delayedRefreshTask: Task<Void, Never>?
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "wallet")

    init(supervisor: Supervisor, settings: AppSettings, folder: URL) {
        self.supervisor = supervisor; self.settings = settings; self.folder = folder
        self.model = UserDefaults.standard.string(forKey: Self.modelKey) ?? Self.defaultModel
    }

    var canConnect: Bool {
        settings.effectiveSecurityProfile.allowsTokenInference && settings.walletTermsAccepted && (!settings.tokenTor || supervisor.phase == .running)
    }

    func clearSensitiveState() {
        refreshGeneration &+= 1
        delayedRefreshTask?.cancel()
        delayedRefreshTask = nil
        look = nil
        checkedAt = nil
        stop = nil
        readStop = nil
    }

    var exchange: Exchange { supervisor.tokenExchange(useTor: settings.tokenTor) }

    var depositUsable: Bool {
        guard let deposit = look?.deposit else { return false }
        return deposit.gone != true && deposit.left.units > 0
    }

    var rootKeyRetired: Bool { look?.accountConfig?.rootKeyRetired == true }

    var lacksFunds: Bool {
        guard let look else { return false }
        return !depositUsable && look.balance < look.least
    }

    func find() async { await findWallet() }
    func create() async { await createWallet() }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(presence: WalletPresence, look: Look?, checkedAt: Date?, stop: RemoteStop?, readStop: RemoteStop?) {
        self.presence = presence; self.look = look; self.checkedAt = checkedAt; self.stop = stop; self.readStop = readStop
    }
    #endif

    func ensureLoaded() async {
        if deposits == nil,
           let key = try? await ConversationStore.key(
               for: Launch.layout.conversations,
                alsoSealed: [
                    folder.appending(path: "deposit"), Launch.layout.wallet.appending(path: "boundless-payments.sealed"),
                    Launch.layout.agents,
                ],
               find: Keychain.find, make: Keychain.make) {
            deposits = DepositStore(folder: folder, key: key)
        }
        if presence == .looking { await find() } else { await refresh() }
    }

    func refresh() async {
        guard settings.boundlessRail == .tempo, let address = presence.address, let deposits, canConnect else { return }
        refreshGeneration &+= 1
        let gen = refreshGeneration, tor = settings.tokenTor
        var next: Look?
        let err = await run { [exchange] () async throws(RemoteStop) in
            next = try await Remote.look(address: address, deposits: deposits, exchange: exchange)
        }
        guard refreshGeneration == gen, !Task.isCancelled, canConnect, presence.address == address,
              settings.boundlessRail == .tempo, settings.tokenTor == tor else { return }
        readStop = err
        if let next {
            CloudModelFreshnessStore.shared.observe(
                provider: "boundless",
                items: next.models.map { CloudModelFreshness.Item(id: $0.id, createdAt: $0.createdAt) }
            )
            look = next
            checkedAt = .now
        }
    }

    func close() async {
        guard canConnect, mutation == nil, deposits != nil,
              settings.boundlessRail == .tempo, let address = presence.address else { return }
        let gen = refreshGeneration
        let tor = settings.tokenTor
        do {
            try await OwnerAuth.authenticateForSigning(
                reason: "Authenticate to close your Boundless Tempo deposit channel.",
                bypassGrace: true
            )
        } catch {
            if error != .cancelled, refreshGeneration == gen, !Task.isCancelled {
                stop = RemoteStop(code: .failed, detail: error.localizedDescription)
            }
            return
        }
        guard refreshGeneration == gen, !Task.isCancelled, canConnect, mutation == nil,
              settings.boundlessRail == .tempo, settings.tokenTor == tor, presence.address == address,
              let liveDeposits = deposits else { return }
        mutation = .closing
        defer { mutation = nil }
        stop = nil
        let liveExchange = exchange
        let failed = await run { [liveExchange, model] () async throws(RemoteStop) in
            try await Remote.close(
                model: model,
                key: { try WalletKeychain.key() },
                deposits: liveDeposits,
                exchange: liveExchange
            )
        }
        guard refreshGeneration == gen, !Task.isCancelled,
              settings.boundlessRail == .tempo, presence.address == address else { return }
        stop = failed
        await refresh()
    }

    func withdraw() async {
        guard canConnect, mutation == nil, deposits != nil,
              settings.boundlessRail == .tempo, let address = presence.address else { return }
        let gen = refreshGeneration
        let tor = settings.tokenTor
        do {
            try await OwnerAuth.authenticateForSigning(
                reason: "Authenticate to withdraw your Boundless Tempo deposit.",
                bypassGrace: true
            )
        } catch {
            if error != .cancelled, refreshGeneration == gen, !Task.isCancelled {
                stop = RemoteStop(code: .failed, detail: error.localizedDescription)
            }
            return
        }
        guard refreshGeneration == gen, !Task.isCancelled, canConnect, mutation == nil,
              settings.boundlessRail == .tempo, settings.tokenTor == tor, presence.address == address,
              let liveDeposits = deposits else { return }
        mutation = .withdrawing
        defer { mutation = nil }
        stop = nil
        let liveExchange = exchange
        let failed = await run { [liveExchange] () async throws(RemoteStop) in
            try await Remote.withdraw(
                key: { try WalletKeychain.key() },
                deposits: liveDeposits,
                exchange: liveExchange
            )
        }
        guard refreshGeneration == gen, !Task.isCancelled,
              settings.boundlessRail == .tempo, presence.address == address else { return }
        stop = failed
        await refresh()
        if failed == nil {
            delayedRefreshTask?.cancel()
            let scheduledGen = refreshGeneration
            delayedRefreshTask = Task { [weak self] in
                for delay in [5, 15] {
                    try? await Task.sleep(for: .seconds(delay))
                    guard let self, !Task.isCancelled, self.refreshGeneration == scheduledGen,
                          self.settings.boundlessRail == .tempo, self.presence.address == address else { return }
                    await self.refresh()
                }
            }
        }
    }

    func dismiss() { stop = nil; readStop = nil }

    private func run(_ request: () async throws(RemoteStop) -> Void) async -> RemoteStop? {
        working += 1; defer { working -= 1 }
        do { try await request(); return nil }
        catch { return recorded(error) }
    }

    func willProvisionWallet() { stop = nil }
    func didFindWallet() async { await refresh() }
    func didFailFindWallet(_ error: Keychain.Failure) { logger.error("cannot read the wallet: \(error.description, privacy: .public)") }
    func didProvisionWallet() async { await refresh() }
    func didFailProvisionWallet(_ error: RemoteStop) { stop = recorded(error) }

    private func recorded(_ stop: RemoteStop) -> RemoteStop {
        logger.error("wallet request stopped: \(stop.code.rawValue, privacy: .public) \(stop.detail, privacy: .public)")
        return stop
    }
}

extension Supervisor {
    nonisolated func tokenExchange(useTor: Bool) -> Exchange {
        { [self] req, keep in useTor ? try await self.exchange(request: req, keep: keep) : try await self.exchangeDirect(request: req, keep: keep) }
    }
    func torProxyURL(enabled: Bool) -> String? {
        guard enabled, let sock = torSocket else { return nil }
        return (sock.hasPrefix("/") || sock.hasPrefix("socks") || sock.hasPrefix("unix://")) ? sock : "socks5h://\(sock)"
    }
}

@MainActor
protocol EVMWalletMode: AnyObject {
    associatedtype WalletNS: EVMWalletKeychainNamespace
    var presence: WalletPresence { get set }
    func willProvisionWallet()
    func didFindWallet() async
    func didFailFindWallet(_ error: Keychain.Failure)
    func didProvisionWallet() async
    func didFailProvisionWallet(_ error: RemoteStop)
}

extension EVMWalletMode {
    func willProvisionWallet() {}
    func didFindWallet() async {}
    func didFailFindWallet(_ error: Keychain.Failure) {}
    func didProvisionWallet() async {}
    func didFailProvisionWallet(_ error: RemoteStop) {}

    func findWallet() async {
        guard presence != .creating, presence.address == nil else { return }
        presence = .looking
        do throws(Keychain.Failure) {
            let addr = try await WalletNS.address()
            guard presence == .looking else { return }
            presence = WalletPresence(.success(addr))
            await didFindWallet()
        } catch {
            didFailFindWallet(error)
            if presence == .looking { presence = .unreadable }
        }
    }

    func provisionWallet(_ kind: OfflineWalletProvision) async throws(RemoteStop) {
        guard presence.create() else { return }
        willProvisionWallet()
        do throws(RemoteStop) {
            presence = .held(address: try await WalletNS.provision(kind))
            await didProvisionWallet()
        } catch {
            presence = .absent
            didFailProvisionWallet(error)
            throw error
        }
    }

    func createWallet() async { try? await provisionWallet(.create) }
    func importWallet(privateKeyHex: String) async throws(RemoteStop) { try await provisionWallet(.importHex(privateKeyHex)) }
    func importWallet(keyData: Data) async throws(RemoteStop) { try await provisionWallet(.importData(keyData)) }
}
