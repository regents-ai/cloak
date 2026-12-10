import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

@MainActor
@Observable
final class SurplusMode {
    struct Partial { let press: Int; var text: String }
    let supervisor: Supervisor; let settings: AppSettings

    private(set) var presence = WalletPresence.looking
    private(set) var hasKey: Bool?
    private(set) var models: [SurplusModel]?
    @ObservationIgnored private var modelsFetchedAt: Date?
    private(set) var providerCatalog: SurplusProviderCatalog?
    private(set) var listStop: SurplusStop?
    private(set) var keyAccount: SurplusAccount?
    private(set) var keyAccountStop: SurplusStop?
    private(set) var funds: Amount?
    private(set) var permit2Allowance: Amount?
    private(set) var baseEthBalanceWei: String?
    private(set) var hasPermit2Gas = false
    private(set) var approvingPermit2 = false
    private(set) var permit2ApprovalTx: String?
    private(set) var permit2Stop: RemoteStop?
    private(set) var fundsFailed = false
    private(set) var uncertainPayment: SurplusPaymentGuard?
    var paymentUncertain: Bool { uncertainPayment != nil }
    private(set) var paymentSettledNotice: String?
    private(set) var walletStop: RemoteStop?
    private(set) var probing = false
    private(set) var probeResult: SurplusProbeResult?
    private(set) var probeStop: SurplusStop?
    private(set) var reading = 0

    @ObservationIgnored private var modelsGeneration: UInt64 = 0
    @ObservationIgnored private var balancesGeneration: UInt64 = 0
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    @ObservationIgnored private var walletSendInFlight = false
    private(set) var partial: [UUID: Partial] = [:]
    private(set) var stops: [UUID: SurplusStop] = [:]
    @ObservationIgnored private var tasks: [UUID: [Int: Task<Void, Never>]] = [:]
    @ObservationIgnored private var presses = 0
    private var listIdentity = Chat.newIdentity()
    private var keyIdentity = Chat.newIdentity()
    private var probeIdentity = Chat.newIdentity()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "surplus")
    private static let modelCacheTTL: TimeInterval = 60

    init(supervisor: Supervisor, settings: AppSettings) {
        self.supervisor = supervisor; self.settings = settings
        if let saved = settings.surplusUncertainPayment, saved.expiresAt > .now { self.uncertainPayment = saved }
        else if settings.surplusUncertainPayment != nil { settings.surplusUncertainPayment = nil }
        Task { await findWallet(); await findKey() }
    }

    private func setUncertainPayment(_ value: SurplusPaymentGuard?) { uncertainPayment = value; settings.surplusUncertainPayment = value }
    var running: Bool { settings.securityProfile.allowsTokenInference && settings.walletTermsAccepted && (!settings.tokenTor || supervisor.phase == .running) }
    var isBaseNetworkBlocked: Bool { let p = AppSettings.spendPolicy(in: .standard); return p.enabled && !p.allowedNetworks.contains(.base) }
    private static let baseBlockedMessage = "Blocked by Spend Guardrails: Base is disabled under Settings → Connected Apps → Allowed networks."
    var working: Int { reading + (probing ? 1 : 0) + (approvingPermit2 ? 1 : 0) + (presence == .creating ? 1 : 0) }
    var exactUsageActive: Bool { settings.surplusPreferExactUsage && (permit2Allowance?.units ?? 0) > 0 }

    func clearSensitiveState() {
        modelsGeneration &+= 1; balancesGeneration &+= 1
        models = nil; modelsFetchedAt = nil; providerCatalog = nil; keyAccount = nil; funds = nil
        permit2Allowance = nil; baseEthBalanceWei = nil; hasPermit2Gas = false; permit2ApprovalTx = nil
        permit2Stop = nil; listStop = nil; keyAccountStop = nil; probeResult = nil; probeStop = nil
    }

    private var exchange: Exchange {
        let useTor = settings.tokenTor
        return { [supervisor] req, keep in useTor ? try await supervisor.exchange(request: req, keep: keep) : try await supervisor.exchangeDirect(request: req, keep: keep) }
    }
    func transport(_ identity: String) -> SurplusTransport {
        let useTor = settings.tokenTor
        return Remote.surplusTransport(identity: identity) { [supervisor] in useTor ? try await supervisor.surplus($0) : try await supervisor.surplusDirect($0) }
    }
    private func walletAuth(_ address: String) -> SurplusAuth {
        let ex = exchange
        return .wallet(Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: ex)) { typed in
            try await Remote.surplusPermit2Typed(typed, key: { try SurplusWalletKeychain.key() }, exchange: ex)
        }
    }

    func approvePermit2(capMicroUSD: UInt64) async {
        guard running, !approvingPermit2, !paymentUncertain, presence.address != nil else { return }
        if isBaseNetworkBlocked { permit2Stop = RemoteStop(code: .walletRefused, detail: Self.baseBlockedMessage); return }
        approvingPermit2 = true; permit2Stop = nil; permit2ApprovalTx = nil; defer { approvingPermit2 = false }
        do throws(RemoteStop) {
            let r = try await Remote.surplusPermit2Approve(amount: Amount(units: capMicroUSD), key: { try SurplusWalletKeychain.key() }, exchange: exchange)
            permit2ApprovalTx = r.txHash; permit2Allowance = r.approvedAmount; await refreshBalances()
        } catch { permit2Stop = error }
    }

    var offered: [SurplusModel] {
        (models ?? []).sorted { l, r in
            let ld = l.bestDiscountPct ?? -1, rd = r.bestDiscountPct ?? -1
            return abs(ld - rd) > 0.5 ? ld > rd : l.name.localizedCaseInsensitiveCompare(r.name) == .orderedAscending
        }
    }

    var effectiveChoice: SurplusChoice? {
        if let chosen = settings.surplusModel {
            guard let live = models else { return chosen }
            if let m = live.first(where: { $0.id == chosen.id }) { return SurplusChoice(id: m.id, name: m.name) }
        }
        if let p = offered.first(where: { $0.id == Surplus.defaultModelID }) ?? offered.first { return SurplusChoice(id: p.id, name: p.name) }
        return SurplusChoice(id: Surplus.defaultModelID, name: "Claude Sonnet 4.5")
    }

    var newChat: SurplusChat {
        SurplusChat(model: effectiveChoice?.id ?? Surplus.defaultModelID, pays: settings.surplusPays, privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR, trustedOnly: settings.surplusTrustedOnly, routeObjective: settings.surplusRouteObjective)
    }

    var isReadyForSending: Bool {
        guard settings.securityProfile.allowsTokenInference else { return false }
        switch settings.surplusPays {
        case .key: return hasKey == true && (keyAccount?.canSpend ?? true)
        case .wallet: return !isBaseNetworkBlocked && presence.address != nil && (funds?.units ?? 0) > 0 && !paymentUncertain
        }
    }

    func sendBlock(for conversation: Conversation) -> String? {
        guard settings.securityProfile.allowsTokenInference else { return settings.securityProfile.refusalMessage(for: "Surplus") }
        guard settings.walletTermsAccepted else { return "Accept wallet terms in Settings → Cloud to use Surplus." }
        let cfg = conversation.surplus ?? newChat
        if cfg.requireZDR, let c = providerCatalog, !c.zdrRoutingAvailable { return "Surplus Zero Data Retention is currently unavailable upstream (Cloak refuses to downgrade)." }
        if cfg.privacyLevel != .default, let c = providerCatalog, !c.minPrivacyAvailable { return "Surplus privacy level enforcement is currently unavailable upstream (Cloak refuses to downgrade)." }
        switch cfg.pays {
        case .key:
            if hasKey != true { return "Add your Surplus buyer API key (inf_…) in Settings → Cloud → Surplus." }
            return keyAccount?.canSpend == false ? "Your Surplus account balance is empty." : nil
        case .wallet:
            if isBaseNetworkBlocked { return Self.baseBlockedMessage }
            if paymentUncertain { return "Waiting for an earlier signed Base USDC payment to clear before signing another." }
            switch presence {
            case .looking: return "Checking Surplus Base wallet…"
            case .unreadable: return "Could not read Surplus Base wallet from Keychain."
            case .absent, .creating: return "Create a Surplus Base USDC wallet in Settings → Cloud → Surplus."
            case .held: return funds?.units == 0 ? "Add Base USDC to your Surplus wallet in Settings → Cloud → Surplus." : nil
            }
        }
    }

    func findWallet() async {
        guard presence != .creating else { return }
        if case .held = presence { return }
        presence = .looking
        do throws(Keychain.Failure) {
            let addr = try await SurplusWalletKeychain.address()
            guard presence == .looking else { return }
            presence = WalletPresence(.success(addr))
        } catch {
            if presence == .looking { presence = .unreadable }
        }
    }
    func createWallet() async {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.createOffline { k, a in try await SurplusWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refreshBalances() }
        } catch { presence = .absent; walletStop = error }
    }
    func importWallet(privateKeyHex: String) async throws(RemoteStop) {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(privateKeyHex: privateKeyHex) { k, a in try await SurplusWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refreshBalances() }
        } catch { presence = .absent; walletStop = error; throw error }
    }
    func importWallet(keyData: Data) async throws(RemoteStop) {
        guard presence.create() else { return }; walletStop = nil
        do throws(RemoteStop) {
            let addr = try await Remote.importOffline(keyData: keyData) { k, a in try await SurplusWalletKeychain.store(key: k, address: a) }
            presence = .held(address: addr); if running { await refreshBalances() }
        } catch { presence = .absent; walletStop = error; throw error }
    }
    func findKey() async {
        keyGeneration &+= 1; let gen = keyGeneration
        do { let ok = try await ProviderKeychain.surplus.has(); if gen == keyGeneration { hasKey = ok } }
        catch { if gen == keyGeneration { hasKey = false } }
    }
    func saveKey(_ raw: String) async -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !trimmed.isEmpty else { return false }
        do {
            try await ProviderKeychain.surplus.store(trimmed)
            keyGeneration &+= 1; balancesGeneration &+= 1; keyIdentity = Chat.newIdentity()
            hasKey = true; keyAccountStop = nil
            if running { await refreshBalances() }
            return true
        } catch { logger.error("saving Surplus key failed"); return false }
    }
    func removeKey() async {
        do {
            try await ProviderKeychain.surplus.remove()
            keyGeneration &+= 1; balancesGeneration &+= 1; keyIdentity = Chat.newIdentity()
            hasKey = false; keyAccount = nil; keyAccountStop = nil
        } catch { logger.error("removing Surplus key failed") }
    }

    func refresh() async { guard running else { return }; await refreshModels(); await refreshBalances() }

    func refreshModels(force: Bool = false) async {
        guard running else { return }
        if !force, let f = modelsFetchedAt, Date.now.timeIntervalSince(f) < Self.modelCacheTTL, models != nil { return }
        modelsGeneration &+= 1; let gen = modelsGeneration; reading += 1; defer { reading = max(0, reading - 1) }
        let t = transport(listIdentity)
        do {
            async let c = Surplus.providers(transport: t); async let m = Surplus.models(transport: t)
            let (catalog, fetched) = try await (c, m); guard gen == modelsGeneration else { return }
            providerCatalog = catalog; models = fetched; modelsFetchedAt = .now; listStop = nil
        } catch let stop as SurplusStop {
            guard gen == modelsGeneration else { return }
            if stop.kind == .torExitBlocked || stop.kind == .unreachable { listIdentity = Chat.newIdentity() }
            listStop = stop
        } catch { if gen == modelsGeneration { listStop = SurplusStop(.failed, sent: false, error.localizedDescription) } }
    }

    func refreshBalances() async {
        guard running else { return }
        balancesGeneration &+= 1; let gen = balancesGeneration; reading += 1; defer { reading = max(0, reading - 1) }
        if let address = presence.address {
            do throws(RemoteStop) {
                let s = try await Remote.surplusPermit2Status(address: address, exchange: exchange); guard gen == balancesGeneration else { return }
                funds = s.usdcBalance; permit2Allowance = s.permit2Allowance; baseEthBalanceWei = s.ethBalanceWei; hasPermit2Gas = s.hasMinimumGas; fundsFailed = false
                await resolveUncertainPaymentIfNeeded(currentUsdc: s.usdcBalance)
            } catch {
                do throws(RemoteStop) {
                    let b = try await Remote.veniceFunds(address: address, exchange: exchange); guard gen == balancesGeneration else { return }
                    funds = b; fundsFailed = false; await resolveUncertainPaymentIfNeeded(currentUsdc: b)
                } catch { if gen == balancesGeneration { fundsFailed = true } }
            }
        }
        if hasKey == true, let key = try? ProviderKeychain.surplus.key() {
            do throws(SurplusStop) {
                let acct = try await Surplus(auth: .key(key), transport: transport(keyIdentity)).account(); guard gen == balancesGeneration else { return }
                keyAccount = acct; keyAccountStop = nil
                if let e = providerCatalog { providerCatalog = SurplusProviderCatalog(zdrRoutingAvailable: e.zdrRoutingAvailable || acct.zdrRoutingAvailable, minPrivacyAvailable: e.minPrivacyAvailable || acct.minPrivacyAvailable, providers: e.providers) }
            } catch {
                guard gen == balancesGeneration else { return }
                if error.kind == .torExitBlocked || error.kind == .unreachable { keyIdentity = Chat.newIdentity() }
                keyAccountStop = error
            }
        }
    }

    private func resolveUncertainPaymentIfNeeded(currentUsdc: Amount) async {
        guard let g = uncertainPayment else { return }
        var settled: Bool?
        if let addr = g.address ?? presence.address, let scheme = g.scheme, let nonce = g.nonce, !nonce.isEmpty {
            settled = try? await Remote.surplusPaymentNonceSettled(address: addr, scheme: scheme, nonce: nonce, exchange: exchange)
        }
        guard let latest = uncertainPayment, latest == g else { return }
        switch latest.evaluate(usdc: currentUsdc, nonceSettled: settled, now: .now) {
        case .settled: setUncertainPayment(nil); paymentSettledNotice = "Previous Base USDC payment confirmed on-chain."
        case .expiredUnchanged: setUncertainPayment(nil); paymentSettledNotice = nil
        case .stillPending: break
        }
    }

    private static func isDefinitivePreSettlementRejection(_ kind: SurplusStop.Kind) -> Bool {
        switch kind {
        case .badKey, .noFunds, .zdrUnavailable, .privacyLevelUnavailable, .modelGone, .notUSDC, .exceedsTurnSpendCap, .networkNotAllowed, .permit2AllowanceRequired: true
        default: false
        }
    }

    private func acquirePaymentAuth(pays: SurplusChat.Pays, resolveFromKeychain: Bool = false, missingWalletDetail: String, missingKeyDetail: String = "Surplus API key not saved in Keychain") async throws(SurplusStop) -> (auth: SurplusAuth, walletLocked: Bool, allowanceMicro: UInt64, walletAddress: String?) {
        var allowance = permit2Allowance?.units ?? 0
        switch pays {
        case .key:
            guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else { throw SurplusStop(.badKey, sent: false, missingKeyDetail) }
            return (.key(key), false, allowance, nil)
        case .wallet:
            if isBaseNetworkBlocked { throw SurplusStop(.networkNotAllowed, sent: false, Self.baseBlockedMessage) }
            guard !walletSendInFlight else { throw SurplusStop(.uncertainPaymentPending, sent: false, "another Surplus wallet payment is already in progress") }
            if let existing = uncertainPayment {
                if existing.expiresAt > .now { throw SurplusStop(.uncertainPaymentPending, sent: false, "earlier signed x402 authorization still pending") }
                setUncertainPayment(nil)
            }
            var addr = presence.address
            if addr == nil && resolveFromKeychain {
                addr = try? await SurplusWalletKeychain.address()
                if let resolved = addr, presence != .creating { presence = .held(address: resolved) }
            }
            guard let address = addr else { throw SurplusStop(.noFunds, sent: false, missingWalletDetail) }
            if resolveFromKeychain && settings.surplusPreferExactUsage && allowance == 0,
               let st = try? await Remote.surplusPermit2Status(address: address, exchange: exchange) {
                allowance = st.permit2Allowance.units; permit2Allowance = st.permit2Allowance; funds = st.usdcBalance
                baseEthBalanceWei = st.ethBalanceWei; hasPermit2Gas = st.hasMinimumGas
            }
            walletSendInFlight = true
            return (walletAuth(address), true, allowance, address)
        }
    }

    private func recordSignedPayment(address: String?, beforeFunds: Amount?, terms: SurplusX402Terms) {
        setUncertainPayment(SurplusPaymentGuard(address: address, amount: terms.amount, beforeUsdc: beforeFunds, submittedAt: .now, timeoutSeconds: terms.maxTimeoutSeconds, scheme: terms.scheme, nonce: terms.signedNonce))
    }

    func send(_ turn: UUID, in conversation: Conversation, chat config: SurplusChat, identity: String, onPartial: @escaping @MainActor (String) -> Void = { _ in }) async throws(SurplusStop) -> SurplusAnswer {
        guard settings.securityProfile.allowsTokenInference else { throw SurplusStop(.failed, sent: false, settings.securityProfile.refusalMessage(for: "Surplus")) }
        let (auth, locked, allowance, resolvedAddress) = try await acquirePaymentAuth(pays: config.pays, missingWalletDetail: "Surplus Base USDC wallet not created")
        defer { if locked { walletSendInFlight = false } }
        presses += 1; let press = presses; stops[turn] = nil; partial[turn] = Partial(press: press, text: "")
        let beforeFunds = funds, walletAddr = resolvedAddress ?? presence.address
        var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let answer = try await Surplus(auth: auth, transport: transport(identity)).ask(
                config, turn: turn, in: conversation, cachedModels: models, providers: providerCatalog,
                maxTurnCapMicroUSD: effectiveTurnCapMicroUSD(), spendPolicy: AppSettings.spendPolicy(in: .standard), preferPermit2Upto: exactUsageActive, permit2AllowanceMicroUSD: allowance,
                onSigning: { [weak self] terms in await MainActor.run { signedTerms = terms; self?.recordSignedPayment(address: walletAddr, beforeFunds: beforeFunds, terms: terms) } },
                partial: { [weak self] text in Task { @MainActor [weak self] in guard let self, self.partial[turn]?.press == press else { return }; self.partial[turn] = Partial(press: press, text: text); onPartial(text) } }
            )
            if signedTerms != nil { setUncertainPayment(nil) }
            if partial[turn]?.press == press { partial[turn] = nil }
            SmartRouterHealthTracker.shared.recordSuccess(for: .surplus, modelID: config.model); Task { await refreshBalances() }
            return answer
        } catch {
            if partial[turn]?.press == press { partial[turn] = nil }
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) {
                setUncertainPayment(nil); if error.kind == .permit2AllowanceRequired { Task { await refreshBalances() } }
            }
            let uncertain = signedTerms != nil && !Self.isDefinitivePreSettlementRejection(error.kind)
            let outcome = SmartPrivateRouter.classifyOutcome(rail: .surplus, errorCode: error.kind.rawValue, acceptedPaidWork: uncertain)
            SmartRouterHealthTracker.shared.recordOutcome(for: .surplus, modelID: config.model, outcome: outcome)
            stops[turn] = error; throw error
        }
    }

    func runRouteProbe() async {
        guard running, !probing else { return }
        probing = true; probeStop = nil; defer { probing = false }
        let config = newChat
        let acquired: (auth: SurplusAuth, walletLocked: Bool, allowanceMicro: UInt64, walletAddress: String?)
        do throws(SurplusStop) {
            acquired = try await acquirePaymentAuth(pays: config.pays, missingWalletDetail: "create and fund your Surplus Base USDC wallet first", missingKeyDetail: "add your Surplus API key first")
        } catch { probeStop = error; return }
        defer { if acquired.walletLocked { walletSendInFlight = false } }
        let beforeFunds = funds, walletAddr = acquired.walletAddress ?? presence.address; var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let result = try await Surplus(auth: acquired.auth, transport: transport(probeIdentity)).probeRoute(
                chat: config, providers: providerCatalog, maxTurnCapMicroUSD: min(effectiveTurnCapMicroUSD(), 50_000),
                spendPolicy: AppSettings.spendPolicy(in: .standard), preferPermit2Upto: exactUsageActive, permit2AllowanceMicroUSD: acquired.allowanceMicro,
                onSigning: { [weak self] terms in await MainActor.run { signedTerms = terms; self?.recordSignedPayment(address: walletAddr, beforeFunds: beforeFunds, terms: terms) } })
            if signedTerms != nil { setUncertainPayment(nil) }
            probeResult = result; probeStop = nil; Task { await refreshBalances() }
        } catch {
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) {
                setUncertainPayment(nil); if error.kind == .permit2AllowanceRequired { Task { await refreshBalances() } }
            }
            if error.kind == .torExitBlocked || error.kind == .unreachable { probeIdentity = Chat.newIdentity() }
            probeStop = error
        }
    }

    func completeForDoor(body: Data, identity: String) async throws(SurplusStop) -> Data {
        guard settings.securityProfile.allowsTokenInference else { throw SurplusStop(.failed, sent: false, settings.securityProfile.refusalMessage(for: "Surplus")) }
        let pays = settings.surplusPays
        let (auth, locked, allowance, resolvedAddress) = try await acquirePaymentAuth(pays: pays, resolveFromKeychain: true, missingWalletDetail: "Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
        defer { if locked { walletSendInFlight = false } }
        let beforeFunds = funds, walletAddr = resolvedAddress ?? presence.address, clientTransport = transport(identity)
        let catalog: SurplusProviderCatalog? = if let existing = providerCatalog { existing } else { try? await Surplus.providers(transport: clientTransport) }
        let chatConfig = SurplusChat(model: Surplus.defaultModelID, pays: pays, privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR, trustedOnly: settings.surplusTrustedOnly, routeObjective: settings.surplusRouteObjective)
        var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let res = try await Surplus(auth: auth, transport: clientTransport).complete(
                body: body, chat: chatConfig, providers: catalog, maxTurnCapMicroUSD: effectiveTurnCapMicroUSD(),
                spendPolicy: AppSettings.spendPolicy(in: .standard), preferPermit2Upto: settings.surplusPreferExactUsage && allowance > 0, permit2AllowanceMicroUSD: allowance,
                onSigning: { [weak self] terms in await MainActor.run { signedTerms = terms; self?.recordSignedPayment(address: walletAddr, beforeFunds: beforeFunds, terms: terms) } })
            if signedTerms != nil { setUncertainPayment(nil); Task { await refreshBalances() } }
            return res.data
        } catch {
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) { setUncertainPayment(nil) }
            throw error
        }
    }

    nonisolated static func effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: UInt64, spendPolicy: SpendPolicy) -> UInt64 {
        spendPolicy.enabled ? min(surplusMaxTurnMicroUSD, spendPolicy.perCallLimitMicroUSD) : surplusMaxTurnMicroUSD
    }
    func effectiveTurnCapMicroUSD() -> UInt64 { Self.effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: settings.surplusMaxTurnMicroUSD, spendPolicy: AppSettings.spendPolicy(in: .standard)) }
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(presence: WalletPresence, hasKey: Bool?, models: [SurplusModel]?, providerCatalog: SurplusProviderCatalog?, keyAccount: SurplusAccount?, funds: Amount?, permit2Allowance: Amount?, hasPermit2Gas: Bool, probeResult: SurplusProbeResult?, uncertain: SurplusPaymentGuard?, walletStop: RemoteStop?) {
        self.presence = presence; self.hasKey = hasKey; self.models = models; self.providerCatalog = providerCatalog; self.keyAccount = keyAccount
        self.funds = funds; self.permit2Allowance = permit2Allowance; self.hasPermit2Gas = hasPermit2Gas; self.probeResult = probeResult
        self.uncertainPayment = uncertain; self.walletStop = walletStop
    }
    #endif
}
