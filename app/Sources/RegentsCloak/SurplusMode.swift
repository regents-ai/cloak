import CloakChat
import CloakDoor
import CloakSupervisor
import Foundation
import Observation
import os

/// Surplus Intelligence (`surplusintelligence.ai` / `@AskSurplus`) controller inside
/// Cloak's Private Cloud mode:
/// - Dedicated Base USDC Keychain wallet (`SurplusWalletKeychain`, isolated from Venice
///   and Boundless Tempo wallets so on-chain x402 payments cannot be correlated across providers).
/// - Optional Surplus buyer API key (`ProviderKeychain.surplus`, `inf_...`).
/// - Live model catalog + market discounts + live `zdr_routing_available` / `min_privacy_available`
///   checks (fail-closed when a strict privacy level or ZDR is requested but unavailable upstream).
/// - Persisted `SurplusPaymentGuard` blocking duplicate x402 EIP-3009 signatures after an
///   ambiguous Tor/network failure until settlement is proven or the authorization expires.
@MainActor
@Observable
final class SurplusMode {
    struct Partial {
        let press: Int
        var text: String
    }

    let supervisor: Supervisor
    let settings: AppSettings

    /// Dedicated Base USDC wallet presence (`SurplusWalletKeychain`).
    private(set) var presence = WalletPresence.looking
    /// Whether an optional Surplus buyer API key (`inf_...`) is saved in Keychain.
    private(set) var hasKey: Bool?
    /// Live text models from `GET /v1/models` enriched with `GET /api/markets` discounts.
    private(set) var models: [SurplusModel]?
    @ObservationIgnored private var modelsFetchedAt: Date?
    /// Live upstream provider & ZDR/privacy capability snapshot (`GET /api/providers`).
    private(set) var providerCatalog: SurplusProviderCatalog?
    /// Last catalog error.
    private(set) var listStop: SurplusStop?
    /// Buyer balance for API-key billing (`GET /v1/buyer/me`).
    private(set) var keyAccount: SurplusAccount?
    /// Last API-key account read stop.
    private(set) var keyAccountStop: SurplusStop?
    /// On-chain Base USDC balance for this dedicated Surplus wallet.
    private(set) var funds: Amount?
    /// On-chain Base USDC Permit2 allowance for x402 `upto` exact-usage billing.
    private(set) var permit2Allowance: Amount?
    /// Native Base ETH balance in wei (needed once to broadcast `approve(Permit2)`).
    private(set) var baseEthBalanceWei: String?
    /// True when wallet has enough Base ETH (>= 0.00001 ETH) to pay one-time Permit2 approval gas.
    private(set) var hasPermit2Gas = false
    /// True while broadcasting an explicit `BASE_USDC.approve(PERMIT2, cap)` transaction.
    private(set) var approvingPermit2 = false
    /// Last confirmed Permit2 approval transaction hash.
    private(set) var permit2ApprovalTx: String?
    /// Last Permit2 approval error.
    private(set) var permit2Stop: RemoteStop?
    /// True if reading on-chain Base USDC failed.
    private(set) var fundsFailed = false
    /// Non-nil after an x402 payment failed ambiguously after signing; blocks signing
    /// another nonce until Base USDC balance proves settlement or `expiresAt` passes.
    private(set) var uncertainPayment: SurplusPaymentGuard?
    var paymentUncertain: Bool { uncertainPayment != nil }
    private(set) var paymentSettledNotice: String?
    /// Last wallet creation error.
    private(set) var walletStop: RemoteStop?
    /// Diagnostic route & model-integrity probe state.
    private(set) var probing = false
    private(set) var probeResult: SurplusProbeResult?
    private(set) var probeStop: SurplusStop?
    /// Reads in flight for toolbar/settings spinners.
    private(set) var reading = 0

    @ObservationIgnored private var modelsGeneration: UInt64 = 0
    @ObservationIgnored private var balancesGeneration: UInt64 = 0
    @ObservationIgnored private var keyGeneration: UInt64 = 0
    /// Serializes wallet-backed x402 chat turns, route probes, and Connected Apps
    /// completions so two concurrent calls can never both pass `uncertainPayment == nil`
    /// and sign two Base USDC authorizations simultaneously.
    @ObservationIgnored private var walletSendInFlight = false
    /// Live streaming partial answers, by turn.
    private(set) var partial: [UUID: Partial] = [:]
    /// Last send stop per turn (in memory only).
    private(set) var stops: [UUID: SurplusStop] = [:]

    @ObservationIgnored private var tasks: [UUID: [Int: Task<Void, Never>]] = [:]
    @ObservationIgnored private var presses = 0
    private var listIdentity = Chat.newIdentity()
    private var keyIdentity = Chat.newIdentity()
    private var probeIdentity = Chat.newIdentity()
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "surplus")

    private static let modelCacheTTL: TimeInterval = 60

    init(supervisor: Supervisor, settings: AppSettings) {
        self.supervisor = supervisor
        self.settings = settings
        if let saved = settings.surplusUncertainPayment, saved.expiresAt > .now {
            self.uncertainPayment = saved
        } else if settings.surplusUncertainPayment != nil {
            settings.surplusUncertainPayment = nil
        }
        Task {
            await findWallet()
            await findKey()
        }
    }

    private func setUncertainPayment(_ value: SurplusPaymentGuard?) {
        uncertainPayment = value
        settings.surplusUncertainPayment = value
    }

    var running: Bool {
        settings.securityProfile.allowsTokenInference
            && settings.walletTermsAccepted
            && (!settings.tokenTor || supervisor.phase == .running)
    }

    var working: Int {
        reading + (probing ? 1 : 0) + (approvingPermit2 ? 1 : 0) + (presence == .creating ? 1 : 0)
    }

    var exactUsageActive: Bool {
        settings.surplusPreferExactUsage && (permit2Allowance?.units ?? 0) > 0
    }

    func clearSensitiveState() {
        modelsGeneration &+= 1
        balancesGeneration &+= 1
        models = nil
        modelsFetchedAt = nil
        providerCatalog = nil
        keyAccount = nil
        funds = nil
        permit2Allowance = nil
        baseEthBalanceWei = nil
        hasPermit2Gas = false
        permit2ApprovalTx = nil
        permit2Stop = nil
        listStop = nil
        keyAccountStop = nil
        probeResult = nil
        probeStop = nil
    }

    private var exchange: Exchange {
        let useTor = settings.tokenTor
        return { [supervisor] request, keep in
            if useTor {
                try await supervisor.exchange(request: request, keep: keep)
            } else {
                try await supervisor.exchangeDirect(request: request, keep: keep)
            }
        }
    }

    func transport(_ identity: String) -> SurplusTransport {
        let useTor = settings.tokenTor
        return Remote.surplusTransport(identity: identity) { [supervisor] in
            if useTor {
                try await supervisor.surplus($0)
            } else {
                try await supervisor.surplusDirect($0)
            }
        }
    }

    private func signer(_ address: String) -> VeniceSigner {
        Remote.veniceSigner(address: address, key: { try SurplusWalletKeychain.key() }, exchange: exchange)
    }

    private func walletAuth(_ address: String) -> SurplusAuth {
        let currentExchange = exchange
        return .wallet(
            signer(address),
            permit2Typed: { typed in
                try await Remote.surplusPermit2Typed(
                    typed,
                    key: { try SurplusWalletKeychain.key() },
                    exchange: currentExchange
                )
            }
        )
    }

    /// Broadcasts an explicit one-time bounded `BASE_USDC.approve(PERMIT2, cap)` transaction
    /// (or revokes when `capMicroUSD == 0`) to enable x402 `upto` exact-usage billing.
    func approvePermit2(capMicroUSD: UInt64) async {
        guard running, !approvingPermit2, !paymentUncertain, presence.address != nil else { return }
        approvingPermit2 = true
        permit2Stop = nil
        permit2ApprovalTx = nil
        defer { approvingPermit2 = false }

        do throws(RemoteStop) {
            let result = try await Remote.surplusPermit2Approve(
                amount: Amount(units: capMicroUSD),
                key: { try SurplusWalletKeychain.key() },
                exchange: exchange
            )
            permit2ApprovalTx = result.txHash
            permit2Allowance = result.approvedAmount
            await refreshBalances()
        } catch {
            permit2Stop = error
        }
    }

    /// Offered models sorted by best live discount then alphabetical name.
    var offered: [SurplusModel] {
        (models ?? []).sorted { lhs, rhs in
            let lDisc = lhs.bestDiscountPct ?? -1
            let rDisc = rhs.bestDiscountPct ?? -1
            if abs(lDisc - rDisc) > 0.5 { return lDisc > rDisc }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    var effectiveChoice: SurplusChoice? {
        if let chosen = settings.surplusModel {
            if let live = models {
                if let match = live.first(where: { $0.id == chosen.id }) {
                    return SurplusChoice(id: match.id, name: match.name)
                }
            } else {
                return chosen
            }
        }
        if let preferred = offered.first(where: { $0.id == Surplus.defaultModelID }) ?? offered.first {
            return SurplusChoice(id: preferred.id, name: preferred.name)
        }
        return SurplusChoice(id: Surplus.defaultModelID, name: "Claude Sonnet 4.5")
    }

    /// Pinned configuration for starting a new Surplus conversation.
    var newChat: SurplusChat {
        SurplusChat(
            model: effectiveChoice?.id ?? Surplus.defaultModelID,
            pays: settings.surplusPays,
            privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR,
            trustedOnly: settings.surplusTrustedOnly,
            routeObjective: settings.surplusRouteObjective
        )
    }

    var isReadyForSending: Bool {
        guard settings.securityProfile.allowsTokenInference else { return false }
        switch settings.surplusPays {
        case .key:
            return hasKey == true && (keyAccount?.canSpend ?? true)
        case .wallet:
            return presence.address != nil && (funds?.units ?? 0) > 0 && !paymentUncertain
        }
    }

    /// Reason Send is blocked for a Surplus turn, or `nil` when ready to send.
    func sendBlock(for conversation: Conversation) -> String? {
        guard settings.securityProfile.allowsTokenInference else {
            return settings.securityProfile.refusalMessage(for: "Surplus")
        }
        guard settings.walletTermsAccepted else {
            return "Accept wallet terms in Settings → Cloud to use Surplus."
        }
        let chatConfig = conversation.surplus ?? newChat
        if chatConfig.requireZDR, let catalog = providerCatalog, !catalog.zdrRoutingAvailable {
            return "Surplus Zero Data Retention is currently unavailable upstream (Cloak refuses to downgrade)."
        }
        if chatConfig.privacyLevel != .default, let catalog = providerCatalog, !catalog.minPrivacyAvailable {
            return "Surplus privacy level enforcement is currently unavailable upstream (Cloak refuses to downgrade)."
        }
        switch chatConfig.pays {
        case .key:
            if hasKey != true { return "Add your Surplus buyer API key (inf_…) in Settings → Cloud → Surplus." }
            if keyAccount?.canSpend == false { return "Your Surplus account balance is empty." }
            return nil
        case .wallet:
            if paymentUncertain {
                return "Waiting for an earlier signed Base USDC payment to clear before signing another."
            }
            switch presence {
            case .looking: return "Checking Surplus Base wallet…"
            case .unreadable: return "Could not read Surplus Base wallet from Keychain."
            case .absent, .creating: return "Create a Surplus Base USDC wallet in Settings → Cloud → Surplus."
            case .held:
                if let funds, funds.units == 0 {
                    return "Add Base USDC to your Surplus wallet in Settings → Cloud → Surplus."
                }
                return nil
            }
        }
    }

    // MARK: - Keychain & Wallet Lifecycle

    func findWallet() async {
        do {
            let address = try await SurplusWalletKeychain.address()
            presence = WalletPresence(.success(address))
        } catch {
            presence = .unreadable
        }
    }

    func createWallet() async {
        guard running, presence.create() else { return }
        walletStop = nil
        do throws(RemoteStop) {
            let address = try await Remote.create(exchange: exchange) { key, address in
                try await SurplusWalletKeychain.store(key: key, address: address)
            }
            presence = .held(address: address)
            await refreshBalances()
        } catch {
            presence = .absent
            walletStop = error
        }
    }

    func findKey() async {
        keyGeneration &+= 1
        let gen = keyGeneration
        do {
            let exists = try await ProviderKeychain.surplus.has()
            guard gen == keyGeneration else { return }
            hasKey = exists
        } catch {
            guard gen == keyGeneration else { return }
            hasKey = false
        }
    }

    func saveKey(_ raw: String) async -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        do {
            try await ProviderKeychain.surplus.store(trimmed)
            hasKey = true
            keyAccountStop = nil
            if running { await refreshBalances() }
            return true
        } catch {
            logger.error("saving Surplus key failed")
            return false
        }
    }

    func removeKey() async {
        do {
            try await ProviderKeychain.surplus.remove()
            hasKey = false
            keyAccount = nil
            keyAccountStop = nil
        } catch {
            logger.error("removing Surplus key failed")
        }
    }

    // MARK: - Live Catalog & Balance Refreshes

    func refresh() async {
        guard running else { return }
        await refreshModels()
        await refreshBalances()
    }

    func refreshModels(force: Bool = false) async {
        guard running else { return }
        if !force, let fetched = modelsFetchedAt, Date.now.timeIntervalSince(fetched) < Self.modelCacheTTL, models != nil {
            return
        }
        modelsGeneration &+= 1
        let gen = modelsGeneration
        reading += 1
        defer { reading = max(0, reading - 1) }

        let transport = transport(listIdentity)
        do {
            async let catalogTask = Surplus.providers(transport: transport)
            async let modelsTask = Surplus.models(transport: transport)
            let (catalog, fetchedModels) = try await (catalogTask, modelsTask)
            guard gen == modelsGeneration else { return }
            providerCatalog = catalog
            models = fetchedModels
            modelsFetchedAt = .now
            listStop = nil
        } catch let stop as SurplusStop {
            guard gen == modelsGeneration else { return }
            if stop.kind == .torExitBlocked || stop.kind == .unreachable {
                listIdentity = Chat.newIdentity()
            }
            listStop = stop
        } catch {
            guard gen == modelsGeneration else { return }
            listStop = SurplusStop(.failed, sent: false, error.localizedDescription)
        }
    }

    func refreshBalances() async {
        guard running else { return }
        balancesGeneration &+= 1
        let gen = balancesGeneration
        reading += 1
        defer { reading = max(0, reading - 1) }

        if let address = presence.address {
            do throws(RemoteStop) {
                let status = try await Remote.surplusPermit2Status(address: address, exchange: exchange)
                guard gen == balancesGeneration else { return }
                funds = status.usdcBalance
                permit2Allowance = status.permit2Allowance
                baseEthBalanceWei = status.ethBalanceWei
                hasPermit2Gas = status.hasMinimumGas
                fundsFailed = false
                await resolveUncertainPaymentIfNeeded(currentUsdc: status.usdcBalance)
            } catch {
                // Backward-compatible fallback if an older bundled cloak-sender binary does not
                // yet support `surplus_permit2_status`: read Base USDC via `venice_funds`.
                do throws(RemoteStop) {
                    let balance = try await Remote.veniceFunds(address: address, exchange: exchange)
                    guard gen == balancesGeneration else { return }
                    funds = balance
                    fundsFailed = false
                    await resolveUncertainPaymentIfNeeded(currentUsdc: balance)
                } catch {
                    guard gen == balancesGeneration else { return }
                    fundsFailed = true
                }
            }
        }

        if hasKey == true, let key = try? ProviderKeychain.surplus.key() {
            let client = Surplus(auth: .key(key), transport: transport(keyIdentity))
            do throws(SurplusStop) {
                let acct = try await client.account()
                guard gen == balancesGeneration else { return }
                keyAccount = acct
                keyAccountStop = nil
                if let existing = providerCatalog {
                    providerCatalog = SurplusProviderCatalog(
                        zdrRoutingAvailable: existing.zdrRoutingAvailable || acct.zdrRoutingAvailable,
                        minPrivacyAvailable: existing.minPrivacyAvailable || acct.minPrivacyAvailable,
                        providers: existing.providers
                    )
                }
            } catch {
                guard gen == balancesGeneration else { return }
                if error.kind == .torExitBlocked || error.kind == .unreachable {
                    keyIdentity = Chat.newIdentity()
                }
                keyAccountStop = error
            }
        }
    }

    private func resolveUncertainPaymentIfNeeded(currentUsdc: Amount) async {
        guard let guardState = uncertainPayment else { return }
        var nonceSettled: Bool?
        if let address = guardState.address ?? presence.address,
           let scheme = guardState.scheme,
           let nonce = guardState.nonce,
           !nonce.isEmpty
        {
            nonceSettled = try? await Remote.surplusPaymentNonceSettled(
                address: address,
                scheme: scheme,
                nonce: nonce,
                exchange: exchange)
        }
        guard let latest = uncertainPayment, latest == guardState else { return }
        switch latest.evaluate(usdc: currentUsdc, nonceSettled: nonceSettled, now: .now) {
        case .settled:
            setUncertainPayment(nil)
            paymentSettledNotice = "Previous Base USDC payment confirmed on-chain."
        case .expiredUnchanged:
            setUncertainPayment(nil)
            paymentSettledNotice = nil
        case .stillPending:
            break
        }
    }

    private static func isDefinitivePreSettlementRejection(_ kind: SurplusStop.Kind) -> Bool {
        switch kind {
        case .badKey, .noFunds, .zdrUnavailable, .privacyLevelUnavailable, .modelGone, .notUSDC, .exceedsTurnSpendCap, .permit2AllowanceRequired:
            return true
        default:
            return false
        }
    }

    // MARK: - Streaming Chat Dispatch & Route Integrity Probe

    func send(
        _ turn: UUID,
        in conversation: Conversation,
        chat config: SurplusChat,
        identity: String,
        onPartial: @escaping @MainActor (String) -> Void = { _ in }
    ) async throws(SurplusStop) -> SurplusAnswer {
        guard settings.securityProfile.allowsTokenInference else {
            throw SurplusStop(.failed, sent: false, settings.securityProfile.refusalMessage(for: "Surplus"))
        }
        let auth: SurplusAuth
        var acquiredWalletLock = false
        switch config.pays {
        case .key:
            guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else {
                throw SurplusStop(.badKey, sent: false, "Surplus API key not saved in Keychain")
            }
            auth = .key(key)
        case .wallet:
            guard !walletSendInFlight else {
                throw SurplusStop(.uncertainPaymentPending, sent: false, "another Surplus wallet payment is already in progress")
            }
            if let existing = uncertainPayment {
                if existing.expiresAt > .now {
                    throw SurplusStop(.uncertainPaymentPending, sent: false, "earlier signed x402 authorization still pending")
                }
                setUncertainPayment(nil)
            }
            guard let address = presence.address else {
                throw SurplusStop(.noFunds, sent: false, "Surplus Base USDC wallet not created")
            }
            walletSendInFlight = true
            acquiredWalletLock = true
            auth = walletAuth(address)
        }
        defer {
            if acquiredWalletLock {
                walletSendInFlight = false
            }
        }

        presses += 1
        let press = presses
        stops[turn] = nil
        partial[turn] = Partial(press: press, text: "")

        let beforeFunds = funds
        let walletAddr = presence.address
        let capMicro = effectiveTurnCapMicroUSD()
        let preferUpto = exactUsageActive
        let allowanceMicro = permit2Allowance?.units ?? 0
        let client = Surplus(auth: auth, transport: transport(identity))

        var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let answer = try await client.ask(
                config,
                turn: turn,
                in: conversation,
                cachedModels: models,
                providers: providerCatalog,
                maxTurnCapMicroUSD: capMicro,
                preferPermit2Upto: preferUpto,
                permit2AllowanceMicroUSD: allowanceMicro,
                onSigning: { [weak self] terms in
                    await MainActor.run {
                        signedTerms = terms
                        self?.setUncertainPayment(SurplusPaymentGuard(
                            address: walletAddr,
                            amount: terms.amount,
                            beforeUsdc: beforeFunds,
                            submittedAt: .now,
                            timeoutSeconds: terms.maxTimeoutSeconds,
                            scheme: terms.scheme,
                            nonce: terms.signedNonce
                        ))
                    }
                },
                partial: { [weak self] text in
                    Task { @MainActor [weak self] in
                        guard let self, self.partial[turn]?.press == press else { return }
                        self.partial[turn] = Partial(press: press, text: text)
                        onPartial(text)
                    }
                }
            )
            // Definitive success: clear uncertain-payment lock and refresh balances asynchronously.
            if signedTerms != nil {
                setUncertainPayment(nil)
            }
            if partial[turn]?.press == press { partial[turn] = nil }
            SmartRouterHealthTracker.shared.recordSuccess(for: .surplus)
            Task { await refreshBalances() }
            return answer
        } catch {
            if partial[turn]?.press == press { partial[turn] = nil }
            // Keep uncertainPayment lock if we signed a Base USDC x402 transfer and the outcome
            // is ambiguous (transport dropped / timeout / 5xx). Clear on definitive client rejections (400/401/402).
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) {
                setUncertainPayment(nil)
                if error.kind == .permit2AllowanceRequired {
                    Task { await refreshBalances() }
                }
            }
            if let failureKind = SmartRouterFailureKind.classify(errorCode: error.kind.rawValue) {
                SmartRouterHealthTracker.shared.recordFailure(for: .surplus, kind: failureKind)
            }
            stops[turn] = error
            throw error
        }
    }

    /// Runs the opt-in zero-PII "Test route & model integrity" diagnostic check in Settings.
    func runRouteProbe() async {
        guard running, !probing else { return }
        probing = true
        probeStop = nil
        defer { probing = false }

        let config = newChat
        let auth: SurplusAuth
        var acquiredWalletLock = false
        switch config.pays {
        case .key:
            guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else {
                probeStop = SurplusStop(.badKey, sent: false, "add your Surplus API key first")
                return
            }
            auth = .key(key)
        case .wallet:
            guard !walletSendInFlight else {
                probeStop = SurplusStop(.uncertainPaymentPending, sent: false, "another Surplus wallet payment is already in progress")
                return
            }
            if let existing = uncertainPayment {
                if existing.expiresAt > .now {
                    probeStop = SurplusStop(.uncertainPaymentPending, sent: false, "previous payment still settling")
                    return
                }
                setUncertainPayment(nil)
            }
            guard let address = presence.address else {
                probeStop = SurplusStop(.noFunds, sent: false, "create and fund your Surplus Base USDC wallet first")
                return
            }
            walletSendInFlight = true
            acquiredWalletLock = true
            auth = walletAuth(address)
        }
        defer {
            if acquiredWalletLock {
                walletSendInFlight = false
            }
        }

        let beforeFunds = funds
        let walletAddr = presence.address
        let preferUpto = exactUsageActive
        let allowanceMicro = permit2Allowance?.units ?? 0
        let client = Surplus(auth: auth, transport: transport(probeIdentity))
        var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let result = try await client.probeRoute(
                chat: config,
                providers: providerCatalog,
                maxTurnCapMicroUSD: min(effectiveTurnCapMicroUSD(), 50_000), // cap diagnostic probe at $0.05
                preferPermit2Upto: preferUpto,
                permit2AllowanceMicroUSD: allowanceMicro,
                onSigning: { [weak self] terms in
                    await MainActor.run {
                        signedTerms = terms
                        self?.setUncertainPayment(SurplusPaymentGuard(
                            address: walletAddr,
                            amount: terms.amount,
                            beforeUsdc: beforeFunds,
                            submittedAt: .now,
                            timeoutSeconds: terms.maxTimeoutSeconds,
                            scheme: terms.scheme,
                            nonce: terms.signedNonce
                        ))
                    }
                }
            )
            if signedTerms != nil {
                setUncertainPayment(nil)
            }
            probeResult = result
            probeStop = nil
            Task { await refreshBalances() }
        } catch {
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) {
                setUncertainPayment(nil)
                if error.kind == .permit2AllowanceRequired {
                    Task { await refreshBalances() }
                }
            }
            if error.kind == .torExitBlocked || error.kind == .unreachable {
                probeIdentity = Chat.newIdentity()
            }
            probeStop = error
        }
    }

    /// Executes a Connected Apps (`CloakDoor`) Surplus completion through the exact same
    /// `SurplusPaymentGuard`, in-flight wallet mutex, and `effectiveTurnCapMicroUSD()` ceiling
    /// used by Chat.
    func completeForDoor(body: Data, identity: String) async throws(SurplusStop) -> Data {
        guard settings.securityProfile.allowsTokenInference else {
            throw SurplusStop(.failed, sent: false, settings.securityProfile.refusalMessage(for: "Surplus"))
        }
        let pays = settings.surplusPays
        let auth: SurplusAuth
        var acquiredWalletLock = false
        var allowanceMicro = permit2Allowance?.units ?? 0
        let walletAddr = presence.address
        switch pays {
        case .key:
            guard let key = try? ProviderKeychain.surplus.key(), !key.isEmpty else {
                throw SurplusStop(.badKey, sent: false, "Surplus API key not saved in Keychain")
            }
            auth = .key(key)
        case .wallet:
            guard !walletSendInFlight else {
                throw SurplusStop(.uncertainPaymentPending, sent: false, "another Surplus wallet payment is already in progress")
            }
            if let existing = uncertainPayment {
                if existing.expiresAt > .now {
                    throw SurplusStop(.uncertainPaymentPending, sent: false, "earlier signed x402 authorization still pending")
                }
                setUncertainPayment(nil)
            }
            let resolvedAddress: String?
            if let walletAddr {
                resolvedAddress = walletAddr
            } else {
                resolvedAddress = try? await SurplusWalletKeychain.address()
            }
            guard let address = resolvedAddress else {
                throw SurplusStop(.noFunds, sent: false, "Create and fund your Surplus Base USDC wallet in Settings → Cloud → Surplus first.")
            }
            if settings.surplusPreferExactUsage, allowanceMicro == 0,
               let status = try? await Remote.surplusPermit2Status(address: address, exchange: exchange) {
                allowanceMicro = status.permit2Allowance.units
                permit2Allowance = status.permit2Allowance
                funds = status.usdcBalance
                baseEthBalanceWei = status.ethBalanceWei
                hasPermit2Gas = status.hasMinimumGas
            }
            walletSendInFlight = true
            acquiredWalletLock = true
            auth = walletAuth(address)
        }
        defer {
            if acquiredWalletLock {
                walletSendInFlight = false
            }
        }

        let beforeFunds = funds
        let capMicro = effectiveTurnCapMicroUSD()
        let preferUpto = settings.surplusPreferExactUsage && allowanceMicro > 0
        let clientTransport = transport(identity)
        let catalog: SurplusProviderCatalog?
        if let existingCatalog = providerCatalog {
            catalog = existingCatalog
        } else {
            catalog = try? await Surplus.providers(transport: clientTransport)
        }
        let chatConfig = SurplusChat(
            model: Surplus.defaultModelID,
            pays: pays,
            privacyLevel: settings.surplusPrivacyLevel,
            requireZDR: settings.surplusRequireZDR,
            trustedOnly: settings.surplusTrustedOnly,
            routeObjective: settings.surplusRouteObjective
        )
        var signedTerms: SurplusX402Terms?
        do throws(SurplusStop) {
            let result = try await Surplus(auth: auth, transport: clientTransport).complete(
                body: body,
                chat: chatConfig,
                providers: catalog,
                maxTurnCapMicroUSD: capMicro,
                preferPermit2Upto: preferUpto,
                permit2AllowanceMicroUSD: allowanceMicro,
                onSigning: { [weak self] terms in
                    await MainActor.run {
                        signedTerms = terms
                        self?.setUncertainPayment(SurplusPaymentGuard(
                            address: walletAddr,
                            amount: terms.amount,
                            beforeUsdc: beforeFunds,
                            submittedAt: .now,
                            timeoutSeconds: terms.maxTimeoutSeconds,
                            scheme: terms.scheme,
                            nonce: terms.signedNonce
                        ))
                    }
                }
            )
            if signedTerms != nil {
                setUncertainPayment(nil)
                Task { await refreshBalances() }
            }
            return result.data
        } catch {
            if signedTerms != nil, Self.isDefinitivePreSettlementRejection(error.kind) {
                setUncertainPayment(nil)
            }
            throw error
        }
    }

    /// Combines Surplus's dedicated per-turn ceiling with global `SpendGuard` per-call cap when enabled.
    func effectiveTurnCapMicroUSD() -> UInt64 {
        let localCap = settings.surplusMaxTurnMicroUSD
        let globalPolicy = AppSettings.spendPolicy(in: .standard)
        if globalPolicy.enabled {
            return min(localCap, globalPolicy.perCallLimitMicroUSD)
        }
        return localCap
    }
}
