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
final class VeniceMode: EVMWalletMode {
    typealias WalletNS = VeniceWalletKeychain
    struct Partial { let press: Int; var text: String }
    enum AccountReadiness: Equatable {
        case noKey, keychainUnreadable, uncheckedSaved, checkFailed(VeniceStop), expired(VeniceAccount), accessDenied(VeniceAccount), zeroCredit(VeniceAccount), ready(VeniceAccount)
    }

    let supervisor: Supervisor; let settings: AppSettings
    var presence = WalletPresence.looking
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
    private(set) var stateRevision: UInt64 = 0
    @ObservationIgnored private var modelsGeneration: UInt64 = 0
    @ObservationIgnored private var balancesGeneration: UInt64 = 0
    @ObservationIgnored private var keyAccountGeneration: UInt64 = 0
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    @ObservationIgnored private var topUpGeneration: UInt64 = 0
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var breakUIFrozen = false
    #endif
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
        uncertainTopUp = settings.veniceUncertainTopUp
        Task { await findWallet(); await findKey() }
    }

    private func setUncertainTopUp(_ value: VeniceTopUpGuard?) { uncertainTopUp = value; settings.veniceUncertainTopUp = value }

    private func matchesUncertainTopUp(_ target: VeniceTopUpGuard) -> Bool {
        guard let cur = uncertainTopUp else { return false }
        return cur.address == target.address && cur.amount == target.amount && cur.expiresAt == target.expiresAt
    }

    var running: Bool { settings.effectiveSecurityProfile.allowsTokenInference && (settings.venicePays == .key || settings.walletTermsAccepted) && (!settings.tokenTor || supervisor.phase == .running) }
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
        modelsGeneration &+= 1
        balancesGeneration &+= 1
        keyAccountGeneration &+= 1
        holdingsGeneration &+= 1
        topUpGeneration &+= 1
        adding = false
        stateRevision &+= 1
        for byPress in tasks.values { for t in byPress.values { t.cancel() } }
        tasks.removeAll()
        partial.removeAll()
        stops.removeAll()
        models = nil
        modelsFetchedAt = nil
        keyAccount = nil
        keyAccountStop = nil
        checkingKeyAccount = false
        onChainHoldings = nil
        checkingHoldings = false
        holdingsError = nil
        VeniceKeyExpiryReminders.sync(expiration: nil)
        credit = nil
        funds = nil
        terms = nil
        added = nil
        topUpSettledNotice = nil
        listStop = nil
        accountStop = nil
        topUpStop = nil
    }

    private var exchange: Exchange { supervisor.tokenExchange(useTor: settings.tokenTor) }
    private func transport(_ id: String) -> VeniceTransport {
        let useTor = settings.tokenTor
        return Remote.veniceTransport(identity: id) { [supervisor] in useTor ? try await supervisor.venice($0) : try await supervisor.veniceDirect($0) }
    }
    private func signer(_ address: String) -> VeniceSigner { Remote.veniceSigner(address: address, key: { try VeniceWalletKeychain.key() }, exchange: exchange) }

    var offered: [VeniceModel] { (models ?? []).filter { !$0.remapped && ($0.tier.isVenicePrivate || settings.veniceAllTiers) } }
    var effectiveChoice: VeniceChoice? {
        if let chosen = settings.veniceModel {
            guard chosen.tier.isVenicePrivate || settings.veniceAllTiers else { return nil }
            if let live = offered.first(where: { $0.id == chosen.id && $0.tier == chosen.tier }) { return VeniceChoice(id: live.id, name: live.name, tier: live.tier) }
            return chosen
        }
        return (offered.first(where: { !$0.offline }) ?? offered.first).map { VeniceChoice(id: $0.id, name: $0.name, tier: $0.tier) }
    }
    var newChat: VeniceChat? { effectiveChoice.map { VeniceChat(model: $0.id, tier: $0.tier, pays: settings.venicePays) } }

    func sendBlock(for conversation: Conversation?, canAutoStart: Bool) -> String? {
        if let conversation, retired.contains(conversation.id) { return "Model unavailable. Start a new chat." }
        if !running && !canAutoStart { return "Start Tor to send." }
        if let choice = conversation?.venice ?? newChat {
            if !choice.tier.isVenicePrivate && !settings.veniceAllTiers { return "This Venice model’s privacy tier is disabled." }
            if models != nil, !offered.contains(where: { $0.id == choice.model && $0.tier == choice.tier && !$0.offline }) {
                return "The selected Venice model is unavailable. Choose another model."
            }
        } else if settings.veniceModel != nil { return "Choose a Venice model in an allowed privacy tier." }
        switch conversation?.venice?.pays ?? settings.venicePays {
        case .wallet:
            guard settings.walletTermsAccepted else { return "Accept Beta Wallet Terms in Settings → Cloud to use Venice Base USDC." }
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

    func willProvisionWallet() { walletStop = nil }
    func didFindWallet() async { if running, presence.address != nil { await refreshBalances() } }
    func didFailFindWallet(_ error: Keychain.Failure) { logger.error("cannot read Venice wallet from keychain: \(error.description, privacy: .public)") }
    func didProvisionWallet() async { if running { await refresh() } }
    func didFailProvisionWallet(_ error: RemoteStop) { walletStop = error; logger.error("Venice wallet provision stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)") }

    func findKey() async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIFrozen { return }
        #endif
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
            CloudModelFreshnessStore.shared.observe(
                provider: "venice",
                items: list.map { CloudModelFreshness.Item(id: $0.id, createdAt: $0.createdAt) }
            )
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
        guard settings.effectiveSecurityProfile.allowsTokenInference else { holdingsError = "Cloud wallet reads are disabled in the '\(settings.effectiveSecurityProfile.title)' security profile."; return }
        guard settings.walletTermsAccepted else { holdingsError = "Accept Wallet Terms & Privacy before reading on-chain balances."; return }
        holdingsGeneration &+= 1; let gen = holdingsGeneration; checkingHoldings = true; holdingsError = nil
        defer { if holdingsGeneration == gen { checkingHoldings = false } }
        let reqTor = settings.tokenTor
        if reqTor && (supervisor.phase != .running || supervisor.torSocket == nil) {
            holdingsError = VeniceTokenHoldingsError.torUnavailable.localizedDescription
            return
        }
        do throws(VeniceTokenHoldingsError) {
            let result = try await VeniceTokenHoldingsClient.fetch(
                address: trimmed,
                torSocket: reqTor ? supervisor.torSocket : nil,
                requireTor: reqTor
            )
            guard holdingsGeneration == gen, !Task.isCancelled else { return }
            onChainHoldings = result
            holdingsError = nil
            stateRevision &+= 1
        } catch {
            if holdingsGeneration == gen, !Task.isCancelled { holdingsError = error.localizedDescription }
        }
    }

    func refreshBalances() async {
        guard running else { return }
        balancesGeneration &+= 1; let gen = balancesGeneration
        if hasKey == true { await refreshKeyAccount() }
        guard balancesGeneration == gen, !Task.isCancelled, running, settings.walletTermsAccepted, let address = presence.address else { return }
        let venice = Venice(auth: .wallet(signer(address)), transport: transport(walletIdentity))
        do throws(RemoteStop) {
            reading += 1; defer { reading -= 1 }
            let nextFunds = try await Remote.veniceFunds(address: address, exchange: exchange)
            guard balancesGeneration == gen, !Task.isCancelled else { return }
            funds = nextFunds; fundsFailed = false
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
        } catch {
            guard balancesGeneration == gen, !Task.isCancelled, error.kind != .cancelled, running else { return }
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            accountStop = error
        }
        guard balancesGeneration == gen, !Task.isCancelled, running else { return }
        if !fundsFailed, let funds {
            await evaluateUncertainTopUp(address: address, usdc: funds, creditUSD: credit?.usd, generation: gen)
        }
        guard balancesGeneration == gen, !Task.isCancelled, running else { return }
        if let nextTerms = try? await read({ () async throws(VeniceStop) in try await venice.topUpTerms() }), balancesGeneration == gen, !Task.isCancelled { terms = nextTerms }
    }

    private func evaluateUncertainTopUp(address: String, usdc: Amount, creditUSD: Decimal?, generation: UInt64) async {
        guard var pending = uncertainTopUp, !adding else { return }
        if let saved = pending.address, saved.caseInsensitiveCompare(address) != .orderedSame { return }
        var used: Bool?
        if let nonce = pending.nonce {
            used = try? await Remote.surplusPaymentNonceSettled(address: address, scheme: "exact", nonce: nonce, exchange: exchange)
        }
        guard generation == balancesGeneration, !Task.isCancelled, matchesUncertainTopUp(pending) else { return }
        switch pending.evaluate(usdc: usdc, credit: creditUSD, nonceUsed: used, now: .now) {
        case .settled:
            topUpSettledNotice = "The previous authorization was used. Check Venice for the credited amount."
        case .expiredUnchanged:
            topUpSettledNotice = "The previous authorization expired unused."
        case .stillPending:
            pending.checkedUnchanged = true
            setUncertainTopUp(pending)
            return
        }
        setUncertainTopUp(nil)
        topUpStop = nil
    }

    private func checkTopUpPolicy(_ policy: SpendPolicy, payTo: String? = nil) -> VeniceStop? {
        guard policy.enabled else { return nil }
        if !policy.allowedNetworks.contains(.base) {
            return VeniceStop(
                .paymentRefused, sent: false,
                "Blocked by Spend Guardrails: Base is disabled under Settings → Connected Apps → Allowed networks."
            )
        }
        if let payTo, !policy.allowedRecipients.isEmpty,
           !policy.allowedRecipients.contains(where: { $0.caseInsensitiveCompare(payTo) == .orderedSame }) {
            return VeniceStop(
                .paymentRefused, sent: false,
                "Blocked by Spend Guardrails: Venice recipient \(payTo) is not in Allowed recipients."
            )
        }
        return nil
    }

    func topUp(_ amount: Amount) async {
        guard running, settings.walletTermsAccepted, !adding, !topUpUncertain, let address = presence.address else { return }
        if let blocked = checkTopUpPolicy(AppSettings.spendPolicy(in: .standard)) {
            topUpStop = blocked
            return
        }
        if let liveFunds = funds, amount > liveFunds {
            topUpStop = VeniceStop(
                .paymentRefused, sent: false,
                "Not enough Base USDC in your Venice wallet (\(liveFunds.usdcText) available for \(amount.usdcText) top-up)."
            )
            return
        }
        topUpGeneration &+= 1
        let gen = topUpGeneration
        adding = true
        topUpStop = nil
        topUpSettledNotice = nil
        added = nil
        defer { if topUpGeneration == gen { adding = false } }
        let beforeUsdc = funds
        let beforeCredit = credit?.usd
        let walletSigner = signer(address)
        let venice = Venice(auth: .wallet(walletSigner), transport: transport(walletIdentity))
        let liveTerms: VeniceTopUpTerms
        do throws(VeniceStop) {
            liveTerms = try await venice.topUpTerms()
            guard topUpGeneration == gen, !Task.isCancelled else { return }
            terms = liveTerms
        } catch {
            guard topUpGeneration == gen, !Task.isCancelled else { return }
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            topUpStop = VeniceStop(error.kind, sent: false, "the terms stopped: \(error.text)")
            logger.error("Venice top-up terms stopped: \(error.kind.rawValue, privacy: .public) \(error.text, privacy: .public)")
            return
        }
        if amount < liveTerms.least {
            topUpStop = VeniceStop(.belowLeast, sent: false, "below Venice's minimum top-up (\(liveTerms.least.usdcText))")
            return
        }
        if let blocked = checkTopUpPolicy(AppSettings.spendPolicy(in: .standard), payTo: liveTerms.payTo) {
            topUpStop = blocked
            return
        }
        do {
            let usdText = amount.dollars.formatted(.currency(code: "USD"))
            let reason = "Authenticate to top up \(usdText) Base USDC to Venice (\(liveTerms.payTo.prefix(10))…)."
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
        } catch {
            if topUpGeneration == gen, error != .cancelled { topUpStop = VeniceStop(.signing, sent: false, error.localizedDescription) }
            return
        }
        guard topUpGeneration == gen, !Task.isCancelled, running, !topUpUncertain,
              settings.walletTermsAccepted, presence.address == address else { return }
        let postPolicy = AppSettings.spendPolicy(in: .standard)
        if let blocked = checkTopUpPolicy(postPolicy, payTo: liveTerms.payTo) {
            topUpStop = blocked
            return
        }
        let liveWalletSigner = signer(address)
        let liveVenice = Venice(auth: .wallet(liveWalletSigner), transport: transport(walletIdentity))
        let topUpGuard = VeniceTopUpGuard(
            address: address, amount: amount, beforeUsdc: beforeUsdc, beforeCredit: beforeCredit,
            submittedAt: .now, timeoutSeconds: liveTerms.timeout
        )
        do throws(VeniceStop) {
            let result = try await liveVenice.topUp(amount, on: liveTerms, by: liveWalletSigner, recordAuthorization: { [weak self] nonce in
                await MainActor.run {
                    guard let self, self.topUpGeneration == gen || self.uncertainTopUp == nil else { return }
                    var pending = topUpGuard
                    pending.nonce = nonce
                    self.setUncertainTopUp(pending)
                }
            })
            guard topUpGeneration == gen, !Task.isCancelled else {
                if matchesUncertainTopUp(topUpGuard) { setUncertainTopUp(nil) }
                return
            }
            added = result
            if matchesUncertainTopUp(topUpGuard) { setUncertainTopUp(nil) }
            credit = VeniceAccount(usd: result.balance, diem: credit?.diem, canSpend: true, checkedAt: .now)
            accountStop = nil
            stateRevision &+= 1
            await refreshBalances()
        } catch {
            // After signing, an HTTP refusal does not establish that the transfer went unused.
            guard topUpGeneration == gen, !Task.isCancelled else { return }
            if Self.shouldRotateCircuit(for: error.kind) { walletIdentity = Chat.newIdentity() }
            topUpStop = matchesUncertainTopUp(topUpGuard) ? nil : error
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
            feed.finish()
            await shown.value
            finish(turn, press: press, in: conversation.id, result)
            answered(result)
            let reconcile: Bool = switch result {
            case .success: true
            case .failure(let stop): stop.sent
            }
            if reconcile { Task { await refreshBalances() } }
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
        breakUIFrozen = true; keyGeneration &+= 1; balancesGeneration &+= 1; keyAccountGeneration &+= 1
        self.presence = presence; self.hasKey = hasKey; self.keyAccount = keyAccount; self.keyAccountStop = keyAccountStop
        self.credit = credit; self.funds = funds; self.onChainHoldings = onChainHoldings
    }
    #endif
}
