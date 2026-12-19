import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

@MainActor
@Observable
final class SurplusMode: EVMWalletMode {
    typealias WalletNS = SurplusWalletKeychain
    struct Partial { let press: Int; var text: String }
    let supervisor: Supervisor; let settings: AppSettings

    var presence = WalletPresence.looking
    private(set) var hasKey: Bool?
    private(set) var models: [SurplusModel]? {
        didSet {
            offered = SurplusModel.sortByBestDiscount(models ?? [])
        }
    }
    private(set) var offered: [SurplusModel] = []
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
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var breakUIFrozen = false
    #endif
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
        uncertainPayment = settings.surplusUncertainPayment
        Task { await findWallet(); await findKey() }
    }

    private func setUncertainPayment(_ value: SurplusPaymentGuard?) { uncertainPayment = value; settings.surplusUncertainPayment = value }
    var running: Bool { settings.effectiveSecurityProfile.allowsTokenInference && (settings.surplusPays == .key || settings.walletTermsAccepted) && (!settings.tokenTor || supervisor.phase == .running) }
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

    private var exchange: Exchange { supervisor.tokenExchange(useTor: settings.tokenTor) }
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
        let authReason = capMicroUSD == 0 ? "Authenticate to revoke Surplus Base USDC Permit2 allowance." : "Authenticate to approve a \(UnifiedBalanceSummary.formatUSD(capMicroUSD)) Base USDC Permit2 cap for Surplus."
        do throws(OwnerAuth.Failure) { try await OwnerAuth.authenticateForSigning(reason: authReason, bypassGrace: true) }
        catch { if error != .cancelled { permit2Stop = RemoteStop(code: .failed, detail: error.localizedDescription) }; return }
        guard running, !approvingPermit2, !paymentUncertain, settings.walletTermsAccepted, presence.address != nil else { return }
        if isBaseNetworkBlocked { permit2Stop = RemoteStop(code: .walletRefused, detail: Self.baseBlockedMessage); return }
        approvingPermit2 = true; permit2Stop = nil; permit2ApprovalTx = nil; defer { approvingPermit2 = false }
        do throws(RemoteStop) {
            let r = try await Remote.surplusPermit2Approve(amount: Amount(units: capMicroUSD), key: { try SurplusWalletKeychain.key() }, exchange: exchange)
            permit2ApprovalTx = r.txHash; permit2Allowance = r.approvedAmount; await refreshBalances()
        } catch { permit2Stop = error }
    }

    var effectiveChoice: SurplusChoice? {
        if let chosen = settings.surplusModel {
            guard let live = models else { return chosen }
            if let m = live.first(where: { $0.id == chosen.id }) { return SurplusChoice(id: m.id, name: m.name) }
            return chosen
        }
        if let p = offered.first(where: { $0.id == Surplus.defaultModelID }) ?? offered.first { return SurplusChoice(id: p.id, name: p.name) }
        return SurplusChoice(id: Surplus.defaultModelID, name: "Claude Sonnet 4.5")
    }

    var newChat: SurplusChat {
        SurplusChat(model: effectiveChoice?.id ?? Surplus.defaultModelID, pays: settings.surplusPays, privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR, trustedOnly: settings.surplusTrustedOnly, routeObjective: settings.surplusRouteObjective)
    }

    var isReadyForSending: Bool {
        guard settings.effectiveSecurityProfile.allowsTokenInference else { return false }
        switch settings.surplusPays {
        case .key: return hasKey == true && (keyAccount?.canSpend ?? true)
        case .wallet: return !isBaseNetworkBlocked && presence.address != nil && (funds?.units ?? 0) > 0 && !paymentUncertain
        }
    }

    func sendBlock(for conversation: Conversation) -> String? {
        guard settings.effectiveSecurityProfile.allowsTokenInference else { return settings.effectiveSecurityProfile.refusalMessage(for: "Surplus") }
        let cfg = conversation.surplus ?? newChat
        if let models, !models.contains(where: { $0.id == cfg.model }) {
            return "The selected Surplus model is unavailable. Choose another model."
        }
        if cfg.requireZDR, let c = providerCatalog, !c.zdrRoutingAvailable { return "Surplus Zero Data Retention is currently unavailable upstream (Cloak refuses to downgrade)." }
        if cfg.privacyLevel != .default, let c = providerCatalog, !c.minPrivacyAvailable { return "Surplus privacy level enforcement is currently unavailable upstream (Cloak refuses to downgrade)." }
        switch cfg.pays {
        case .key:
            if hasKey != true { return "Add your Surplus buyer API key (inf_…) in Settings → Cloud → Surplus." }
            return keyAccount?.canSpend == false ? "Your Surplus account balance is empty." : nil
        case .wallet:
            guard settings.walletTermsAccepted else { return "Accept wallet terms in Settings → Cloud to use Surplus." }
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

    func willProvisionWallet() { walletStop = nil }
    func didProvisionWallet() async { if running { await refreshBalances() } }
    func didFailProvisionWallet(_ error: RemoteStop) { walletStop = error }
    func findKey() async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if breakUIFrozen { return }
        #endif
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
            CloudModelFreshnessStore.shared.observe(
                provider: "surplus",
                items: fetched.map { CloudModelFreshness.Item(id: $0.id, createdAt: $0.createdAt) }
            )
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
        if settings.walletTermsAccepted, let address = presence.address {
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
        case .settled:
            setUncertainPayment(nil)
            paymentSettledNotice = "The previous authorization was used. The final amount is unverified."
        case .expiredUnchanged:
            setUncertainPayment(nil)
            paymentSettledNotice = "The previous authorization expired unused."
        case .stillPending: break
        }
    }

    private func paymentStop(_ stop: SurplusStop, pays: SurplusChat.Pays, submitted: Bool) -> SurplusStop {
        guard pays == .wallet else { return stop }
        if stop.kind == .permit2AllowanceRequired { Task { await refreshBalances() } }
        var result = SurplusStop(stop.kind, sent: submitted || stop.sent, stop.text)
        result.walletPayment = submitted ? .submitted : .unsigned
        return result
    }

    private func acquirePaymentAuth(pays: SurplusChat.Pays, resolveFromKeychain: Bool = false, missingWalletDetail: String, missingKeyDetail: String = "Surplus API key not saved in Keychain") async throws(SurplusStop) -> (auth: SurplusAuth, walletLocked: Bool, allowanceMicro: UInt64, walletAddress: String?) {
        var allowance = permit2Allowance?.units ?? 0
        switch pays {
        case .key:
            guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else { throw SurplusStop(.badKey, sent: false, missingKeyDetail) }
            return (.key(key), false, allowance, nil)
        case .wallet:
            guard settings.walletTermsAccepted else { throw SurplusStop(.failed, sent: false, "Accept wallet terms in Settings → Cloud to use Surplus.") }
            if isBaseNetworkBlocked { throw SurplusStop(.networkNotAllowed, sent: false, Self.baseBlockedMessage) }
            guard !walletSendInFlight else { throw SurplusStop(.uncertainPaymentPending, sent: false, "another Surplus wallet payment is already in progress") }
            guard !paymentUncertain else {
                throw SurplusStop(.uncertainPaymentPending, sent: false, "Refresh the wallet to check the previous authorization.")
            }
            walletSendInFlight = true
            var acquired = false
            defer { if !acquired { walletSendInFlight = false } }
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
            guard !Task.isCancelled, presence.address == address, settings.walletTermsAccepted,
                  settings.effectiveSecurityProfile.allowsTokenInference, !isBaseNetworkBlocked,
                  !resolveFromKeychain || settings.surplusPays == pays else {
                throw SurplusStop(.cancelled, sent: false, "Wallet or payment settings changed.")
            }
            acquired = true
            return (walletAuth(address), true, allowance, address)
        }
    }

    private func recordSignedPayment(address: String?, beforeFunds: Amount?, terms: SurplusX402Terms) {
        paymentSettledNotice = nil
        setUncertainPayment(SurplusPaymentGuard(address: address, amount: terms.amount, beforeUsdc: beforeFunds, submittedAt: .now, timeoutSeconds: terms.maxTimeoutSeconds, scheme: terms.scheme, nonce: terms.signedNonce))
    }

    func send(_ turn: UUID, in conversation: Conversation, chat config: SurplusChat, identity: String, onPartial: @escaping @MainActor (String) -> Void = { _ in }) async throws(SurplusStop) -> SurplusAnswer {
        guard settings.effectiveSecurityProfile.allowsTokenInference else { throw SurplusStop(.failed, sent: false, settings.effectiveSecurityProfile.refusalMessage(for: "Surplus")) }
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
            let stop = paymentStop(error, pays: config.pays, submitted: signedTerms != nil)
            let uncertain = stop.walletPayment == .submitted
            let outcome = SmartPrivateRouter.classifyOutcome(rail: .surplus, errorCode: error.kind.rawValue, acceptedPaidWork: uncertain)
            SmartRouterHealthTracker.shared.recordOutcome(for: .surplus, modelID: config.model, outcome: outcome)
            stops[turn] = stop
            throw stop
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
            if error.kind == .torExitBlocked || error.kind == .unreachable { probeIdentity = Chat.newIdentity() }
            probeStop = paymentStop(error, pays: config.pays, submitted: signedTerms != nil)
        }
    }

    func completeForDoor(body: Data, identity: String, reserved: UInt64) async throws(SurplusStop) -> Data {
        guard settings.effectiveSecurityProfile.allowsTokenInference else { throw SurplusStop(.failed, sent: false, settings.effectiveSecurityProfile.refusalMessage(for: "Surplus")) }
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
                body: body, chat: chatConfig, providers: catalog, maxTurnCapMicroUSD: min(reserved, effectiveTurnCapMicroUSD()),
                spendPolicy: AppSettings.spendPolicy(in: .standard), preferPermit2Upto: settings.surplusPreferExactUsage && allowance > 0, permit2AllowanceMicroUSD: allowance,
                onSigning: { [weak self] terms in await MainActor.run { signedTerms = terms; self?.recordSignedPayment(address: walletAddr, beforeFunds: beforeFunds, terms: terms) } })
            if signedTerms != nil { setUncertainPayment(nil); Task { await refreshBalances() } }
            return res.data
        } catch {
            throw paymentStop(error, pays: pays, submitted: signedTerms != nil)
        }
    }

    func streamForDoor(
        body: Data,
        identity: String,
        reserved: UInt64,
        onHeaders: @escaping @Sendable (SurplusTurnReceipt, Bool) async -> Void,
        onChunk: @escaping @Sendable (Data) async throws -> Void,
        onEOF: @escaping @Sendable () async throws -> Void
    ) async throws -> SurplusTurnReceipt {
        guard settings.effectiveSecurityProfile.allowsTokenInference else { throw SurplusStop(.failed, sent: false, settings.effectiveSecurityProfile.refusalMessage(for: "Surplus")) }
        let pays = settings.surplusPays
        let (auth, locked, allowance, resolvedAddress) = try await acquirePaymentAuth(pays: pays, resolveFromKeychain: true, missingWalletDetail: "Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
        defer { if locked { walletSendInFlight = false } }
        let beforeFunds = funds, walletAddr = resolvedAddress ?? presence.address, clientTransport = transport(identity)
        let catalog: SurplusProviderCatalog? = if let existing = providerCatalog { existing } else { try? await Surplus.providers(transport: clientTransport) }
        let chatConfig = SurplusChat(model: Surplus.defaultModelID, pays: pays, privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR, trustedOnly: settings.surplusTrustedOnly, routeObjective: settings.surplusRouteObjective)
        var signedTerms: SurplusX402Terms?
        do {
            let (res, receipt) = try await Surplus(auth: auth, transport: clientTransport).openStream(
                body: body, chat: chatConfig, providers: catalog, maxTurnCapMicroUSD: min(reserved, effectiveTurnCapMicroUSD()),
                spendPolicy: AppSettings.spendPolicy(in: .standard), preferPermit2Upto: settings.surplusPreferExactUsage && allowance > 0, permit2AllowanceMicroUSD: allowance,
                onSigning: { [weak self] terms in await MainActor.run { signedTerms = terms; self?.recordSignedPayment(address: walletAddr, beforeFunds: beforeFunds, terms: terms) } })
            let isJSON = res.headers.first { $0.key.lowercased() == "content-type" }?.value.lowercased().hasPrefix("application/json") == true
            await onHeaders(receipt, isJSON)
            do {
                for try await piece in res.body { try await onChunk(piece) }
            } catch let stop as SurplusStop {
                throw stop
            } catch let f as CloakDoor.Failure {
                throw f
            } catch {
                throw Task.isCancelled ? SurplusStop(.cancelled, sent: true, "cancelled while reading") : SurplusStop(.unreachable, sent: true, "the stream broke off")
            }
            try await onEOF()
            if signedTerms != nil { setUncertainPayment(nil); Task { await refreshBalances() } }
            return receipt
        } catch let stop as SurplusStop {
            throw paymentStop(stop, pays: pays, submitted: signedTerms != nil)
        } catch {
            if signedTerms != nil {
                throw paymentStop(SurplusStop(.failed, sent: true, "Stream interrupted."), pays: pays, submitted: true)
            }
            throw error
        }
    }

    nonisolated static func effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: UInt64, spendPolicy: SpendPolicy) -> UInt64 {
        spendPolicy.enabled ? min(surplusMaxTurnMicroUSD, spendPolicy.perCallLimitMicroUSD) : surplusMaxTurnMicroUSD
    }
    func effectiveTurnCapMicroUSD() -> UInt64 { Self.effectiveTurnCapMicroUSD(surplusMaxTurnMicroUSD: settings.surplusMaxTurnMicroUSD, spendPolicy: AppSettings.spendPolicy(in: .standard)) }
    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    func applyBreakUIFixture(presence: WalletPresence, hasKey: Bool?, models: [SurplusModel]?, providerCatalog: SurplusProviderCatalog?, keyAccount: SurplusAccount?, funds: Amount?, permit2Allowance: Amount?, hasPermit2Gas: Bool, probeResult: SurplusProbeResult?, uncertain: SurplusPaymentGuard?, walletStop: RemoteStop?) {
        breakUIFrozen = true; keyGeneration &+= 1; balancesGeneration &+= 1; modelsGeneration &+= 1
        self.presence = presence; self.hasKey = hasKey; self.models = models; self.providerCatalog = providerCatalog; self.keyAccount = keyAccount
        self.funds = funds; self.permit2Allowance = permit2Allowance; self.hasPermit2Gas = hasPermit2Gas; self.probeResult = probeResult
        self.uncertainPayment = uncertain; self.walletStop = walletStop
    }
    #endif
}
