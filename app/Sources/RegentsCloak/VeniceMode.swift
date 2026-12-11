import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os
import Synchronization

@MainActor
@Observable
final class VeniceMode {
    struct Partial { let press: Int; var text: String }
    enum AccountReadiness: Equatable {
        case noKey, keychainUnreadable, uncheckedSaved, checkFailed(VeniceStop), expired(VeniceAccount), accessDenied(VeniceAccount), zeroCredit(VeniceAccount), ready(VeniceAccount)
        var isVerifiedReady: Bool { if case .ready = self { true } else { false } }
    }

    let supervisor: Supervisor; let settings: AppSettings
    private(set) var presence = WalletPresence.looking
    private(set) var hasKey: Bool?
    private(set) var models: [VeniceModel]?
    @ObservationIgnored private var modelsFetchedAt: Date?
    private(set) var listStop: VeniceStop?
    private(set) var keyAccount: VeniceAccount?
    private(set) var keyAccountStop: VeniceStop?
    private(set) var checkingKeyAccount = false
    private(set) var onChainHoldings: VeniceOnChainHoldings?
    private(set) var checkingHoldings = false
    private(set) var holdingsError: String?
    @ObservationIgnored private var holdingsGeneration: UInt64 = 0
    private(set) var credit: VeniceAccount?
    private(set) var accountStop: VeniceStop?
    private(set) var funds: Amount?
    private(set) var fundsFailed = false
    private(set) var terms: VeniceTopUpTerms?
    private(set) var adding = false
    private(set) var uncertainTopUp: VeniceTopUpGuard?
    var topUpUncertain: Bool { uncertainTopUp != nil }
    private(set) var topUpSettledNotice: String?
    private(set) var topUpStop: VeniceStop?
    private(set) var added: VeniceTopUp?
    private(set) var walletStop: RemoteStop?
    private(set) var reading = 0
    @ObservationIgnored private var modelsGeneration: UInt64 = 0
    @ObservationIgnored private var balancesGeneration: UInt64 = 0
    @ObservationIgnored private var keyAccountGeneration: UInt64 = 0
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    private(set) var partial: [UUID: Partial] = [:]
    private(set) var stops: [UUID: VeniceStop] = [:]
    private(set) var retired: Set<UUID> = []
    @ObservationIgnored private var tasks: [UUID: [Int: Task<Void, Never>]] = [:]
    @ObservationIgnored private var presses = 0
    private var listIdentity = Chat.newIdentity()
    private var keyIdentity = Chat.newIdentity()
    private var walletIdentity = Chat.newIdentity()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "venice")
    private static let modelCacheTTL: TimeInterval = 60

    private static func shouldRotateCircuit(for kind: VeniceStop.Kind) -> Bool { kind == .unreachable || kind == .failed || kind == .torExitBlocked }

    init(supervisor: Supervisor, settings: AppSettings) {
        self.supervisor = supervisor; self.settings = settings
        if let saved = settings.veniceUncertainTopUp, saved.expiresAt > .now { self.uncertainTopUp = saved }
        else if settings.veniceUncertainTopUp != nil { settings.veniceUncertainTopUp = nil }
        Task { await findWallet(); await findKey() }
    }

    private func setUncertainTopUp(_ value: VeniceTopUpGuard?) { uncertainTopUp = value; settings.veniceUncertainTopUp = value }

    var running: Bool { settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted && (!settings.tokenTor || supervisor.phase == .running) }
    var working: Int { reading + (adding ? 1 : 0) + (presence == .creating ? 1 : 0) }

    func accountReadiness(at now: Date = .now) -> AccountReadiness {
        switch hasKey {
        case false: return .noKey
        case nil: return .keychainUnreadable
        case true?: break
        }
        if let a = keyAccount {
            if a.isExpired(at: now) { return .expired(a) }
            if !a.canSpend { return .accessDenied(a) }
            if a.allReportedBalancesZero { return .zeroCredit(a) }
            return .ready(a)
        }
        return keyAccountStop.map(AccountReadiness.checkFailed) ?? .uncheckedSaved
    }

    func isKeyRouteAvailable(at now: Date = .now) -> Bool {
        switch accountReadiness(at: now) {
        case .ready, .uncheckedSaved: true
        case .checkFailed(let s): s.kind != .key
        case .noKey, .keychainUnreadable, .expired, .accessDenied, .zeroCredit: false
        }
    }

    func clearSensitiveState() {
        modelsGeneration &+= 1; balancesGeneration &+= 1; keyAccountGeneration &+= 1; holdingsGeneration &+= 1
        for byPress in tasks.values { for t in byPress.values { t.cancel() } }
        tasks.removeAll(); partial.removeAll(); stops.removeAll()
        models = nil; modelsFetchedAt = nil; keyAccount = nil; keyAccountStop = nil; checkingKeyAccount = false
        onChainHoldings = nil; checkingHoldings = false; holdingsError = nil
        VeniceKeyExpiryReminders.sync(expiration: nil)
        credit = nil; funds = nil; terms = nil; listStop = nil; accountStop = nil; topUpStop = nil
    }

    private var exchange: Exchange {
        let useTor = settings.tokenTor
        return { [supervisor] req, keep in useTor ? try await supervisor.exchange(request: req, keep: keep) : try await supervisor.exchangeDirect(request: req, keep: keep) }
    }
    private func transport(_ id: String) -> VeniceTransport {
        let useTor = settings.tokenTor
        return Remote.veniceTransport(identity: id) { [supervisor] in useTor ? try await supervisor.venice($0) : try await supervisor.veniceDirect($0) }
    }
    private func signer(_ address: String) -> VeniceSigner { Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange) }

    var offered: [VeniceModel] { (models ?? []).filter { !$0.remapped && ($0.tier.isVenicePrivate || settings.veniceAllTiers) } }
    var effectiveChoice: VeniceChoice? {
        if let chosen = settings.veniceModel, chosen.tier.isVenicePrivate || settings.veniceAllTiers {
            if models == nil { return chosen }
            if let live = offered.first(where: { $0.id == chosen.id && $0.tier == chosen.tier }) { return VeniceChoice(id: live.id, name: live.name, tier: live.tier) }
        }
        return (offered.first(where: { !$0.offline }) ?? offered.first).map { VeniceChoice(id: $0.id, name: $0.name, tier: $0.tier) }
    }
    var newChat: VeniceChat? { effectiveChoice.map { VeniceChat(model: $0.id, tier: $0.tier, pays: settings.venicePays) } }

    func sendBlock(for conversation: Conversation?, canAutoStart: Bool) -> String? {
        if let conversation, retired.contains(conversation.id) { return "Model unavailable. Start a new chat." }
        if !running && !canAutoStart { return "Start Tor to send." }
        switch conversation?.venice?.pays ?? settings.venicePays {
        case .wallet:
            switch presence {
            case .held: break
            case .looking: return "Reading Venice wallet…"
            case .unreadable: return "Couldn't read Venice wallet in Funds."
            case .absent, .creating: return "Create a Venice wallet in Funds."
            }
        case .key:
            switch accountReadiness() {
            case .noKey: return "Add your Venice key in Funds."
            case .keychainUnreadable: return "Couldn't verify Venice key. Check Funds."
            case .expired: return "Your Venice API key expired. Replace it in Funds."
            case .accessDenied: return "Venice key access is disabled. Check venice.ai or Funds."
            case .checkFailed(let s) where s.kind == .key: return "Venice rejected your API key. Update it in Funds."
            case .uncheckedSaved, .checkFailed, .zeroCredit, .ready: break
            }
        }
        if conversation?.venice == nil && effectiveChoice == nil && running { return listStop != nil ? "Couldn't load Venice models. Refresh in Funds." : "Loading Venice models…" }
        return nil
    }

    func walletBlocks(for conversation: Conversation?) -> Bool {
        switch conversation?.venice?.pays ?? settings.venicePays { case .wallet: presence.address == nil; case .key: hasKey != true }
    }

    func findWallet() async {
        guard presence != .creating else { return }
        if case .held = presence { return }
        presence = .looking
        do throws(Keychain.Failure) {
            let addr = try await VeniceWalletKeychain.address(); guard presence == .looking else { return }
            presence = WalletPresence(.success(addr)); if running, presence.address != nil { await refreshBalances() }
        } catch {
            logger.error("cannot read Venice wallet from keychain: \(error.description, privacy: .public)")
            if presence == .looking { presence = .unreadable }
        }
    }

    func createWallet() async {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.createOffline { k, a in try await VeniceWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refresh() }
        } catch {
            presence = .absent; walletStop = error
            logger.error("Venice wallet create stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
        }
    }
    func importWallet(privateKeyHex: String) async throws(RemoteStop) {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(privateKeyHex: privateKeyHex) { k, a in try await VeniceWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refresh() }
        } catch { presence = .absent; walletStop = error; throw error }
    }
    func importWallet(keyData: Data) async throws(RemoteStop) {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(keyData: keyData) { k, a in try await VeniceWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refresh() }
        } catch { presence = .absent; walletStop = error; throw error }
    }

    func findKey() async {
        keyGeneration &+= 1; let gen = keyGeneration
        do throws(Keychain.Failure) {
            let found = try await ProviderKeychain.venice.has(); guard keyGeneration == gen else { return }
            hasKey = found; if running, found { await refreshBalances() }
        } catch {
            logger.error("cannot check Venice API key: \(error.description, privacy: .public)")
            if keyGeneration == gen { hasKey = nil }
        }
    }

    func saveKey(_ key: String) async throws(Keychain.Failure) {
        try await ProviderKeychain.venice.store(key); resetKeyState(hasKey: true); await refresh()
    }
    func removeKey() async throws(Keychain.Failure) {
        try await ProviderKeychain.venice.remove(); resetKeyState(hasKey: false); checkingKeyAccount = false
    }
    private func resetKeyState(hasKey: Bool) {
        keyGeneration &+= 1; balancesGeneration &+= 1; keyAccountGeneration &+= 1
        keyIdentity = Chat.newIdentity(); self.hasKey = hasKey; keyAccount = nil; keyAccountStop = nil
        VeniceKeyExpiryReminders.sync(expiration: nil)
    }

    func refresh() async { guard running else { return }; async let m: Void = refreshModels(); async let a: Void = refreshBalances(); _ = await (m, a) }

    func refreshModels() async {
        guard running else { return }
        modelsGeneration &+= 1; let gen = modelsGeneration
        do throws(VeniceStop) {
            let list = try await read { () async throws(VeniceStop) in try await Venice.models(transport: self.transport(self.listIdentity)) }
            guard modelsGeneration == gen, !Task.isCancelled else { return }
            models = list; modelsFetchedAt = .now; listStop = nil
            if let pick = offered.first(where: { !$0.offline }) ?? offered.first,
               !(settings.veniceModel.map { s in offered.contains { $0.id == s.id && $0.tier == s.tier } } ?? false) {
                settings.veniceModel = VeniceChoice(id: pick.id, name: pick.name, tier: pick.tier)
            }
        } catch {
            guard modelsGeneration == gen, !Task.isCancelled, error.kind != .cancelled, running else { return }
            if Self.shouldRotateCircuit(for: error.kind) { listIdentity = Chat.newIdentity() }
            listStop = error
        }
    }

    func refreshKeyAccount() async {
        guard running, hasKey == true else { return }
        keyAccountGeneration &+= 1; let gen = keyAccountGeneration; checkingKeyAccount = true
        defer { if keyAccountGeneration == gen { checkingKeyAccount = false } }
        do {
            let key = try await Task.detached(priority: .userInitiated) { try ProviderKeychain.venice.key() }.value
            guard keyAccountGeneration == gen, !Task.isCancelled, hasKey == true, running else { return }
            let acct = try await read { () async throws(VeniceStop) in try await Venice(auth: .key(key), transport: self.transport(self.keyIdentity)).account() }
            guard keyAccountGeneration == gen, !Task.isCancelled, hasKey == true else { return }
            keyAccount = acct; keyAccountStop = nil; VeniceKeyExpiryReminders.sync(expiration: acct.keyExpiration)
        } catch let stop as VeniceStop {
            guard keyAccountGeneration == gen, !Task.isCancelled, stop.kind != .cancelled, running else { return }
            if Self.shouldRotateCircuit(for: stop.kind) { keyIdentity = Chat.newIdentity() }
            if stop.kind == .key { keyAccount = nil; VeniceKeyExpiryReminders.sync(expiration: nil) }
            keyAccountStop = stop
        } catch {
            if keyAccountGeneration == gen, !Task.isCancelled, running { keyAccountStop = VeniceStop(.keychain, sent: false, "could not read Venice API key") }
        }
    }

    func refreshOnChainHoldings(address: String) async {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { holdingsGeneration &+= 1; onChainHoldings = nil; holdingsError = nil; checkingHoldings = false; return }
        guard settings.securityProfile.allowsTokenInference else { holdingsError = "Cloud wallet reads are disabled in the '\(settings.securityProfile.title)' security profile."; return }
        guard settings.walletTermsAccepted else { holdingsError = "Accept Wallet Terms & Privacy before reading on-chain balances."; return }
        holdingsGeneration &+= 1; let gen = holdingsGeneration; checkingHoldings = true; holdingsError = nil
        defer { if holdingsGeneration == gen { checkingHoldings = false } }
        let reqTor = settings.tokenTor
        do throws(VeniceTokenHoldingsError) {
            let result = try await VeniceTokenHoldingsClient.fetch(address: trimmed, torSocket: reqTor ? supervisor.torSocket : nil, requireTor: reqTor)
            guard holdingsGeneration == gen, !Task.isCancelled else { return }
            onChainHoldings = result; holdingsError = nil
        } catch { if holdingsGeneration == gen, !Task.isCancelled { holdingsError = error.localizedDescription } }
    }

    func refreshBalances() async {
        guard running else { return }
        balancesGeneration &+= 1; let gen = balancesGeneration
        if hasKey == true { await refreshKeyAccount() }
        guard balancesGeneration == gen, !Task.isCancelled, running, let address = presence.address else { return }
        let venice = Venice(auth: .wallet(signer(address)), transport: transport(walletIdentity))
        do throws(RemoteStop) {
            reading += 1; defer { reading -= 1 }
            let nextFunds = try await Remote.veniceFunds(address: address, exchange: exchange)
            guard balancesGeneration == gen, !Task.isCancelled else { return }
            funds = nextFunds; fundsFailed = false
            evaluateUncertainTopUp(address: address, usdc: nextFunds, creditUSD: credit?.usd)
        } catch {
            guard balancesGeneration == gen, !Task.isCancelled, running else { return }
            logger.error("Venice Base USDC balance read failed: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
            fundsFailed = true
        }
        guard balancesGeneration == gen, !Task.isCancelled, running else { return }
        do throws(VeniceStop) {
            let nextCredit = try await read { () async throws(VeniceStop) in try await venice.account() }
            guard balancesGeneration == gen, !Task.isCancelled else { return }
            credit = nextCredit; accountStop = nil
            if !fundsFailed, let liveFunds = funds { evaluateUncertainTopUp(address: address, usdc: liveFunds, creditUSD: nextCredit.usd) }
        } catch {
            guard balancesGeneration == gen, !Task.isCancelled, error.kind != .cancelled, running else { return }
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            accountStop = error
        }
        guard balancesGeneration == gen, !Task.isCancelled, running else { return }
        if let nextTerms = try? await read({ () async throws(VeniceStop) in try await venice.topUpTerms() }), balancesGeneration == gen, !Task.isCancelled { terms = nextTerms }
    }

    private func evaluateUncertainTopUp(address: String, usdc: Amount, creditUSD: Decimal?) {
        guard var pending = uncertainTopUp else { return }
        if let savedAddr = pending.address, savedAddr.lowercased() != address.lowercased() { setUncertainTopUp(nil); return }
        switch pending.evaluate(usdc: usdc, credit: creditUSD, now: .now) {
        case .settled:
            setUncertainTopUp(nil); topUpStop = nil
            topUpSettledNotice = "Earlier \(pending.amount.dollars.formatted(.currency(code: "USD"))) top-up settled — balances updated."
        case .expiredUnchanged: setUncertainTopUp(nil); topUpStop = nil; topUpSettledNotice = nil
        case .stillPending: pending.checkedUnchanged = true; setUncertainTopUp(pending)
        }
    }

    func topUp(_ amount: Amount) async {
        guard running, !adding, !topUpUncertain, let address = presence.address else { return }
        do { try await OwnerAuth.authenticateForSigning(reason: "Authenticate to top up \(amount.dollars.formatted(.currency(code: "USD"))) to Venice Credit.") }
        catch { if error != .cancelled { topUpStop = VeniceStop(.signing, sent: false, error.localizedDescription) }; return }
        adding = true; topUpStop = nil; topUpSettledNotice = nil; added = nil; defer { adding = false }
        let beforeUsdc = funds, beforeCredit = credit?.usd, walletSigner = signer(address)
        let venice = Venice(auth: .wallet(walletSigner), transport: transport(walletIdentity))
        let liveTerms: VeniceTopUpTerms
        do throws(VeniceStop) { liveTerms = try await venice.topUpTerms(); terms = liveTerms }
        catch {
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            topUpStop = VeniceStop(error.kind, sent: false, "the terms stopped: \(error.text)")
            logger.error("Venice top-up terms stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .public)"); return
        }
        let submittedAt = Date.now; var signed = false
        let topUpGuard = VeniceTopUpGuard(address: address, amount: amount, beforeUsdc: beforeUsdc, beforeCredit: beforeCredit, submittedAt: submittedAt, timeoutSeconds: liveTerms.timeout)
        do throws(VeniceStop) {
            let result = try await venice.topUp(amount, on: liveTerms, by: walletSigner) { [weak self] in
                await MainActor.run { signed = true; self?.setUncertainTopUp(topUpGuard) }
            }
            added = result; setUncertainTopUp(nil)
            credit = VeniceAccount(usd: result.balance, diem: credit?.diem, canSpend: true); accountStop = nil
            await refreshBalances()
        } catch {
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            topUpStop = error
            if !error.sent || error.kind == .paymentRefused { if signed { setUncertainTopUp(nil) } }
            else if !signed { setUncertainTopUp(topUpGuard) }
            logger.error("Venice top-up stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .public)")
            if error.sent { await refreshBalances() }
        }
    }

    private func read<T>(_ request: () async throws(VeniceStop) -> T) async throws(VeniceStop) -> T {
        reading += 1; defer { reading -= 1 }
        do { return try await request() } catch { logger.error("a Venice read stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .public)"); throw error }
    }

    func recordStop(_ stop: VeniceStop, for turn: UUID) { stops[turn] = stop }

    func send(_ turn: UUID, in conversation: Conversation, identity: String, restoreMap: RedactionMap? = nil, answered: @escaping (Result<VeniceAnswer, VeniceStop>) -> Void) {
        guard running, let chat = conversation.venice else {
            let stop = VeniceStop(.failed, sent: false, !running ? "Venice is not ready right now." : "No Venice model is configured for this chat.")
            stops[turn] = stop; answered(.failure(stop)); return
        }
        presses += 1; let press = presses; stops[turn] = nil; partial[turn] = Partial(press: press, text: "")
        let (texts, feed) = AsyncStream.makeStream(of: String.self, bufferingPolicy: .bufferingNewest(1))
        let transport = transport(identity), signer = presence.address.map(signer)
        let freshCache: [VeniceModel]? = if let models, let f = modelsFetchedAt, Date.now.timeIntervalSince(f) < Self.modelCacheTTL { models } else { nil }
        tasks[turn, default: [:]][press] = Task {
            let shown = Task { for await text in texts { show(text, for: turn, press: press) } }
            let result: Result<VeniceAnswer, VeniceStop>
            do throws(VeniceStop) {
                let auth: VeniceAuth
                switch chat.pays {
                case .key:
                    do throws(Keychain.Failure) { auth = .key(try ProviderKeychain.venice.key()) }
                    catch { throw VeniceStop(.keychain, sent: false, "the key did not read: \(error.description)") }
                case .wallet:
                    guard let signer else { throw VeniceStop(.keychain, sent: false, "the Venice wallet address did not read") }
                    auth = .wallet(signer)
                }
                struct StreamState { var unscrubber: StreamingUnscrubber; var consumedUTF8Bytes = 0; var emitted = "" }
                let streamState = Mutex<StreamState?>(restoreMap.flatMap { $0.isEmpty ? nil : StreamState(unscrubber: StreamingUnscrubber(map: $0)) })
                let answer = try await Venice(auth: auth, transport: transport).ask(chat, turn: turn, in: conversation, cachedModels: freshCache) { raw in
                    if let next: String = streamState.withLock({ slot in
                        guard var s = slot else { return raw }
                        let n = raw.utf8.count; guard n >= s.consumedUTF8Bytes else { return nil }
                        let delta = String(raw[raw.utf8.index(raw.utf8.startIndex, offsetBy: s.consumedUTF8Bytes)...])
                        s.consumedUTF8Bytes = n; let chunk = s.unscrubber.push(delta)
                        if !chunk.isEmpty { s.emitted += chunk; slot = s; return s.emitted }
                        slot = s; return nil
                    }) { feed.yield(next) }
                }
                if let finalText: String = streamState.withLock({ slot in
                    guard var s = slot else { return nil }; let tail = s.unscrubber.finish()
                    guard !tail.isEmpty else { return nil }; s.emitted += tail; slot = s; return s.emitted
                }) { feed.yield(finalText) }
                result = .success(answer)
            } catch { result = .failure(error) }
            feed.finish(); await shown.value; finish(turn, press: press, in: conversation.id, result); answered(result)
            if case .success = result { Task { await refreshBalances() } }
        }
    }

    func dismissWalletStop() { walletStop = nil }
    func dismissStop(of turn: UUID) { stops[turn] = nil }
    func stop(_ turn: UUID) { tasks[turn]?.values.forEach { $0.cancel() } }
    func stop(in conversation: Conversation) { conversation.turns.forEach { stop($0.id) } }

    private func show(_ text: String, for turn: UUID, press: Int) {
        guard let shown = partial[turn], shown.press <= press else { return }
        partial[turn] = Partial(press: press, text: text)
    }

    private func finish(_ turn: UUID, press: Int, in conversation: UUID, _ result: Result<VeniceAnswer, VeniceStop>) {
        tasks[turn]?[press] = nil; if tasks[turn]?.isEmpty == true { tasks[turn] = nil }
        if partial[turn]?.press == press { partial[turn] = nil }
        switch result {
        case .success: stops[turn] = nil
        case .failure(let stop):
            logger.error("a Venice message stopped: \(stop.kind.rawValue, privacy: .public) \(stop.text, privacy: .public)")
            stops[turn] = stop
            if stop.kind == .gone || stop.kind == .tierChanged { retired.insert(conversation) }
        }
    }
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(presence: WalletPresence, hasKey: Bool?, keyAccount: VeniceAccount?, keyAccountStop: VeniceStop?, credit: VeniceAccount?, funds: Amount?, onChainHoldings: VeniceOnChainHoldings?) {
        self.presence = presence; self.hasKey = hasKey; self.keyAccount = keyAccount; self.keyAccountStop = keyAccountStop
        self.credit = credit; self.funds = funds; self.onChainHoldings = onChainHoldings
    }
    #endif
}
