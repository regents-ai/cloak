import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation

enum MoneriumWorkspaceTab: String, CaseIterable, Identifiable, Sendable {
    case overview = "Overview & IBAN"
    case send = "Send SEPA"
    case activity = "Activity"
    var id: Self { self }
}

/// `@MainActor` coordinator for `Private -> Monerium`.
///
/// Enforces explicit `isVisible` lifecycle, monotonic `(generation, revision)` tokens,
/// unconditional teardown on `Local only` / `Offline Session`, persisted per-rail Tor
/// opt-out, dual `cloak://` & loopback OAuth PKCE, and 1-click Touch ID + Cloak Wallet signing.
@MainActor @Observable
final class MoneriumStore {
    static let cloakRedirectURI = "cloak://oauth/monerium/callback"
    static let loopbackRedirectURI = "http://127.0.0.1:47814/oauth/monerium/callback"
    static let ownershipMessage = "I hereby declare that I am the address owner."

    private static var _shared: MoneriumStore?
    static var ifInitialized: MoneriumStore? { _shared }
    static var shared: MoneriumStore {
        if let existing = _shared { return existing }
        let created = MoneriumStore()
        _shared = created
        return created
    }

    private(set) var environment: MoneriumEnvironment = .sandbox
    private(set) var preferTor = true
    private(set) var useLoopbackOAuth =
        Bundle.main.bundleIdentifier?.lowercased().contains(".dev") == true
    private(set) var selectedChain: MoneriumChain = .gnosis
    private(set) var selectedAccountKind: MoneriumAccountKind = .selfCustodyEoa
    private(set) var selectedRecipientKind: MoneriumRecipientKind = .company
    private(set) var productionOptedIn = false
    private(set) var status: MoneriumStatusDTO?
    private(set) var pendingOAuth: MoneriumOAuthStartDTO?
    private(set) var pendingSiwe: MoneriumSiweChallengeDTO?
    private(set) var pendingReview: MoneriumPreparedOrderDTO?
    private(set) var linkedAddressInput = ""
    private(set) var activeCloakWalletAddress: String?
    private(set) var busy = false
    private(set) var signing = false
    private(set) var isVisible = false
    private(set) var sessionToken = MoneriumSessionToken()
    var lastError: String?
    var lastAttentionNotice: String?

    @ObservationIgnored private let ownerPrincipalID = UUID()
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var startupReconciled = false
    @ObservationIgnored private lazy var idleMonitor = PrivateWalletIdleSleepMonitor { [weak self] _ in
        self?.forceTeardown(reason: "Monerium review state cleared after idle lock.")
    }

    private init() {}

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    init(breakUIFixture: Bool) { _ = breakUIFixture }

    func applyBreakUIFixture(
        environment: MoneriumEnvironment = .sandbox,
        preferTor: Bool = true,
        status: MoneriumStatusDTO?,
        activeWalletAddress: String? = nil,
        lastAttentionNotice: String? = nil,
        lastError: String? = nil
    ) {
        self.environment = environment
        self.preferTor = preferTor
        self.status = status
        self.activeCloakWalletAddress = activeWalletAddress
        self.linkedAddressInput = activeWalletAddress ?? ""
        self.lastAttentionNotice = lastAttentionNotice
        self.lastError = lastError
    }
    #endif

    var securityProfile: SecurityProfile { AppSettings.standard.effectiveSecurityProfile }
    var offlineSessionEnforced: Bool { AppSettings.standard.offlineSessionEnforced }
    var liveTorSocketPath: String? {
        if let sock = Launch.supervisor.torSocket, !sock.isEmpty { return sock }
        return nil
    }
    var torAvailable: Bool { liveTorSocketPath != nil }
    var routingViaTor: Bool { preferTor && torAvailable }

    func activeWalletMatches(_ addr: String) -> Bool {
        guard let active = activeCloakWalletAddress?.trimmingCharacters(in: .whitespacesAndNewlines),
              !active.isEmpty else { return false }
        let clean = addr.trimmingCharacters(in: .whitespacesAndNewlines)
        return clean.isEmpty || clean.caseInsensitiveCompare(active) == .orderedSame
    }

    var transportDecision: MoneriumTransportDecision {
        MoneriumPolicyEvaluator.decide(
            profile: securityProfile,
            offlineSessionEnforced: offlineSessionEnforced,
            preferTor: preferTor,
            torAvailable: torAvailable,
            environment: environment,
            productionOptedIn: productionOptedIn,
            isConsequentialWrite: false
        )
    }

    var liveAllowed: Bool { transportDecision.isAllowed }
    var pendingDrafts: [MoneriumOrderDraftDTO] {
        (status?.journal.drafts ?? []).filter { $0.status == "pendingOwnerApproval" }
    }
    var ibans: [MoneriumIbanDTO] { status?.journal.ibans ?? [] }
    var balances: [MoneriumBalanceDTO] { status?.journal.balances ?? [] }
    var orders: [MoneriumOrderDTO] { status?.journal.orders ?? [] }
    var intents: [MoneriumOrderIntentDTO] { status?.journal.intents ?? [] }
    var isConnected: Bool { status?.session.connected ?? false }

    func setVisible(_ visible: Bool) {
        guard isVisible != visible else { return }
        isVisible = visible
        if visible {
            idleMonitor.installSleepObservers()
            startVisibilityPolling()
            Task { await reconcileStartupIfNeededAndRefresh() }
        } else {
            pollTask?.cancel()
            pollTask = nil
        }
    }

    func setPreferTor(_ enabled: Bool) {
        guard preferTor != enabled else { return }
        let previous = preferTor
        preferTor = enabled
        lastError = nil
        Task {
            let capturedGen = sessionToken.generation
            let ok: Bool = await runGuarded { captured in
                struct AckR: Decodable, Sendable {}
                let _: AckR = try await CloakFFI.invokeDetached(
                    "monerium.set_use_tor",
                    params: self.opParams(useTor: enabled)
                )
                return self.sessionToken.matches(captured)
            } ?? false
            guard sessionToken.generation == capturedGen else { return }
            if ok {
                lastAttentionNotice = enabled
                    ? "Monerium routing set to Tor."
                    : "Monerium set to Direct HTTPS (shielded pools still require Tor)."
                await refreshStatus()
            } else {
                preferTor = previous
            }
        }
    }

    func setUseLoopbackOAuth(_ enabled: Bool) {
        if useLoopbackOAuth != enabled {
            useLoopbackOAuth = enabled
            pendingOAuth = nil
        }
    }

    func selectEnvironment(_ next: MoneriumEnvironment) {
        guard next != environment else { return }
        _ = sessionToken.bumpGeneration()
        environment = next
        if next == .sandbox { productionOptedIn = false }
        status = nil
        pendingOAuth = nil
        pendingSiwe = nil
        pendingReview = nil
        lastError = nil
        lastAttentionNotice = nil
        if isVisible { startVisibilityPolling() }
        Task { await refreshStatus() }
    }

    func selectChain(_ next: MoneriumChain) { selectedChain = next }
    func selectAccountKind(_ next: MoneriumAccountKind) { selectedAccountKind = next }
    func selectRecipientKind(_ next: MoneriumRecipientKind) { selectedRecipientKind = next }
    func setLinkedAddress(_ raw: String) {
        linkedAddressInput = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func securityProfileChanged() {
        if offlineSessionEnforced || securityProfile == .localOnly || securityProfile == .anonCloud {
            forceTeardown(reason: transportDecision.reasonMessage)
            return
        }
        Task { await refreshStatus() }
    }

    /// Unconditional teardown on `Local only`, `Offline Session`, idle sleep, or quit.
    func forceTeardown(reason: String? = nil) {
        pollTask?.cancel()
        pollTask = nil
        _ = sessionToken.bumpGeneration()
        busy = false
        signing = false
        productionOptedIn = false
        status = nil
        linkedAddressInput = ""
        activeCloakWalletAddress = nil
        pendingOAuth = nil
        pendingSiwe = nil
        pendingReview = nil
        lastError = nil
        if let reason, !reason.isEmpty { lastAttentionNotice = reason }
        Task.detached {
            struct EmptyP: Encodable, Sendable {}
            struct AckR: Decodable, Sendable {}
            let _: AckR? = try? await CloakFFI.invokeDetached("monerium.abort_oauth", params: EmptyP())
        }
    }

    func stopForQuit() { forceTeardown(reason: nil) }
    func cancelPendingReview() { pendingReview = nil }

    func handleOAuthCallback(url: URL) {
        guard let comps = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return }
        let items = comps.queryItems ?? []
        if let err = items.first(where: { $0.name == "error" })?.value {
            let desc = items.first(where: { $0.name == "error_description" })?.value ?? ""
            lastError = "Monerium OAuth returned '\(err)'\(desc.isEmpty ? "" : ": \(desc)")"
            return
        }
        guard let code = items.first(where: { $0.name == "code" })?.value,
              let state = items.first(where: { $0.name == "state" })?.value,
              !code.isEmpty, !state.isEmpty
        else {
            lastError = "Monerium callback URL was missing code or state."
            return
        }
        Task { await completeOAuth(code: code, state: state) }
    }

    private func startVisibilityPolling() {
        pollTask?.cancel()
        let capturedGen = sessionToken.generation
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                let fast = self.map { !$0.isConnected && ($0.status?.loopbackListening == true || $0.pendingOAuth != nil) } ?? false
                try? await Task.sleep(for: .seconds(fast ? 2 : 45))
                guard let self, !Task.isCancelled, self.isVisible else { break }
                guard self.sessionToken.generation == capturedGen else { break }
                if fast && !self.busy {
                    await self.refreshStatus()
                } else if self.liveAllowed && self.isConnected && !self.busy && !self.signing {
                    await self.syncFromMonerium(silent: true)
                }
            }
        }
    }

    private func reconcileStartupIfNeededAndRefresh() async {
        let captured = sessionToken.bumpRevision()
        if !startupReconciled {
            startupReconciled = true
            struct RecR: Decodable, Sendable { let reconciledCount: Int }
            if let res: RecR = try? await CloakFFI.invokeDetached(
                "monerium.reconcile_startup",
                params: opParams()
            ), res.reconciledCount > 0, sessionToken.matchesGeneration(captured) {
                lastAttentionNotice = "Recovered \(res.reconciledCount) in-flight SEPA order(s) "
                    + "into reconciliation so nothing can be sent twice."
            }
        }
        guard sessionToken.matchesGeneration(captured) else { return }
        await refreshStatus()
    }

    private struct OpParams: Encodable, Sendable {
        let dataDir: String
        let environment: String
        let securityProfile: String
        let offlineSessionEnforced: Bool
        let preferTor: Bool
        let torSocksProxy: String?
        var productionOptedIn: Bool
        var useTor: Bool?
        var clientId: String?
        var redirectUri: String?
        var prefillEmail: String?
        var skipKycSandbox: Bool?
        var ownerVerified: Bool?
        var state: String?
        var code: String?
        var chain: String?
        var accountKind: String?
        var profileId: String?
        var address: String?
        var iban: String?
        var signature: String?
        var fallbackAddress: String?
        var sourceAddress: String?
        var recipientName: String?
        var recipientKind: String?
        var recipientCountry: String?
        var recipientIban: String?
        var amountEur: String?
        var memo: String?
        var sourceDraftId: String?
        var approvingPrincipalId: String?
        var approvingDeviceId: String?
        var intentId: String?
        var riskAcknowledged: Bool?
        var submitRemote: Bool?
        var draftId: String?
        var limitEur: String?
    }

    private func opParams(useTor: Bool? = nil) -> OpParams {
        OpParams(
            dataDir: Launch.layout.support.path,
            environment: environment.rawValue,
            securityProfile: securityProfile.rawValue,
            offlineSessionEnforced: offlineSessionEnforced,
            preferTor: preferTor,
            torSocksProxy: preferTor ? liveTorSocketPath : nil,
            productionOptedIn: productionOptedIn,
            useTor: useTor
        )
    }

    @discardableResult
    private func runGuarded<T>(
        signing isSigning: Bool = false,
        silent: Bool = false,
        _ work: (MoneriumSessionToken) async throws -> T
    ) async -> T? {
        let captured = sessionToken.bumpRevision()
        if !silent { lastError = nil }
        if isSigning { signing = true } else { busy = true }
        defer {
            if sessionToken.matchesGeneration(captured) {
                if isSigning { signing = false } else { busy = false }
            }
        }
        do {
            return try await work(captured)
        } catch {
            if sessionToken.matches(captured) && !silent {
                lastError = error.localizedDescription
            }
            return nil
        }
    }

    func refreshStatus() async {
        let captured = sessionToken.bumpRevision()
        do {
            let next: MoneriumStatusDTO = try await CloakFFI.invokeDetached(
                "monerium.status",
                params: opParams()
            )
            guard sessionToken.matches(captured) else { return }
            status = next
            if let persistedTor = next.useTor { preferTor = persistedTor }
            if next.session.connected { pendingOAuth = nil }
            if activeCloakWalletAddress == nil {
                let vaultAddr = await ShieldedWallet.offlineVaultPublicAddress()
                guard sessionToken.matches(captured) else { return }
                activeCloakWalletAddress = vaultAddr
            }
            if linkedAddressInput.isEmpty,
               let fallback = activeCloakWalletAddress ?? next.journal.ibans.first?.address {
                linkedAddressInput = fallback
            }
        } catch {
            guard sessionToken.matches(captured) else { return }
            lastError = error.localizedDescription
        }
    }

    func saveClientId(_ raw: String?) async {
        let clean = raw?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        await runGuarded { captured in
            var p = self.opParams()
            p.clientId = clean
            struct AckR: Decodable, Sendable {}
            let _: AckR = try await CloakFFI.invokeDetached("monerium.save_client_id", params: p)
            guard self.sessionToken.matches(captured) else { return }
            self.lastAttentionNotice = clean == nil
                ? "Cleared saved Monerium OAuth Client ID."
                : "Saved Monerium \(self.environment.displayName) OAuth Client ID."
            await self.refreshStatus()
        }
    }

    func enableProductionWithTouchID() async {
        guard environment == .production, !busy, !signing else { return }
        await runGuarded(signing: true) { captured in
            try await OwnerAuth.authenticateForSigning(
                reason: "unlock Monerium Production (live EUR mainnet)",
                bypassGrace: true
            )
            guard self.sessionToken.matches(captured) else { return }
            self.productionOptedIn = true
            self.lastAttentionNotice = "Production mainnet safety gate unlocked for this session."
            await self.refreshStatus()
        }
    }

    func startOAuthSignIn(clientId: String?, email: String?) async -> URL? {
        await runGuarded { captured in
            if self.environment.isProduction {
                try await OwnerAuth.authenticateForSigning(
                    reason: "connect Monerium Production (live EUR mainnet)",
                    bypassGrace: true
                )
                guard self.sessionToken.matches(captured) else { return nil }
            }
            var p = self.opParams()
            p.clientId = clientId?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            p.prefillEmail = email?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            p.redirectUri = self.useLoopbackOAuth ? Self.loopbackRedirectURI : Self.cloakRedirectURI
            p.skipKycSandbox = self.environment == .sandbox
            p.ownerVerified = self.environment.isProduction
            let started: MoneriumOAuthStartDTO = try await CloakFFI.invokeDetached(
                "monerium.start_oauth",
                params: p
            )
            guard self.sessionToken.matches(captured) else { return nil }
            self.pendingOAuth = started
            if self.isVisible { self.startVisibilityPolling() }
            return URL(string: started.authUrl)
        } ?? nil
    }

    func completeOAuth(code: String, state: String) async {
        await runGuarded { captured in
            var p = self.opParams()
            p.state = state.trimmingCharacters(in: .whitespacesAndNewlines)
            p.code = code.trimmingCharacters(in: .whitespacesAndNewlines)
            let _: MoneriumSessionDTO = try await CloakFFI.invokeDetached(
                "monerium.complete_oauth",
                params: p
            )
            guard self.sessionToken.matches(captured) else { return }
            self.pendingOAuth = nil
            self.lastAttentionNotice = "Connected Monerium \(self.environment.displayName) session (sealed in Keychain)."
            await self.refreshStatus()
        }
    }

    func disconnectSession() async {
        await runGuarded { captured in
            let _: MoneriumSessionDTO = try await CloakFFI.invokeDetached(
                "monerium.disconnect",
                params: self.opParams()
            )
            guard self.sessionToken.matches(captured) else { return }
            self.pendingOAuth = nil
            self.pendingSiwe = nil
            self.pendingReview = nil
            self.lastAttentionNotice = "Disconnected Monerium \(self.environment.displayName) session."
            await self.refreshStatus()
        }
    }

    func buildSiweChallenge(address: String) async {
        await runGuarded { captured in
            var p = self.opParams()
            p.chain = self.selectedChain.rawValue
            p.address = address.trimmingCharacters(in: .whitespacesAndNewlines)
            let challenge: MoneriumSiweChallengeDTO = try await CloakFFI.invokeDetached(
                "monerium.build_siwe_link",
                params: p
            )
            guard self.sessionToken.matches(captured) else { return }
            self.pendingSiwe = challenge
            self.linkedAddressInput = challenge.address
        }
    }

    func submitAddressLink(profileId: String, address: String, signature: String) async {
        await linkAddressCore(profileId: profileId, address: address, signature: signature, signWithWallet: false)
    }

    func signAndLinkWithCloakWallet(profileId: String, address: String) async {
        let target = address.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? activeCloakWalletAddress ?? ""
        guard !target.isEmpty else {
            lastError = "Open your Cloak EVM wallet first."
            return
        }
        await linkAddressCore(profileId: profileId, address: target, signature: "", signWithWallet: true)
    }

    private func linkAddressCore(
        profileId: String,
        address: String,
        signature: String,
        signWithWallet: Bool
    ) async {
        await runGuarded(signing: true) { captured in
            let verb = signWithWallet ? "sign ownership proof with Cloak Wallet and link" : "link"
            try await OwnerAuth.authenticateForSigning(
                reason: "\(verb) wallet \(address.prefix(10))… to Monerium \(self.environment.displayName)",
                bypassGrace: true
            )
            guard self.sessionToken.matches(captured) else { return }
            let finalSig: String
            if signWithWallet {
                finalSig = try await ShieldedWallet.offlinePersonalSignMessage(
                    message: Self.ownershipMessage,
                    expectedAddress: address,
                    purpose: "monerium_link_address"
                )
                guard self.sessionToken.matches(captured) else { return }
            } else {
                finalSig = signature
            }
            var p = self.opParams()
            p.profileId = profileId
            p.address = address
            p.chain = self.selectedChain.rawValue
            p.signature = finalSig
            p.ownerVerified = true
            struct AckR: Decodable, Sendable {}
            let _: AckR = try await CloakFFI.invokeDetached("monerium.link_address", params: p)
            guard self.sessionToken.matches(captured) else { return }
            self.pendingSiwe = nil
            self.linkedAddressInput = address
            self.lastAttentionNotice = "Linked \(self.selectedChain.displayName) address to Monerium profile."
            await self.syncFromMonerium(silent: false)
        }
    }

    func provisionIban(address: String) async {
        await runGuarded(signing: true) { captured in
            let reason = "provision Monerium \(self.environment.displayName) IBAN on "
                + "\(self.selectedChain.displayName) for \(address.prefix(10))…"
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            guard self.sessionToken.matches(captured) else { return }
            var p = self.opParams()
            p.address = address
            p.chain = self.selectedChain.rawValue
            p.ownerVerified = true
            struct AckR: Decodable, Sendable {}
            let _: AckR = try await CloakFFI.invokeDetached("monerium.provision_iban", params: p)
            guard self.sessionToken.matches(captured) else { return }
            self.lastAttentionNotice = "Requested dedicated SEPA Instant IBAN on \(self.selectedChain.displayName)."
            await self.syncFromMonerium(silent: false)
        }
    }

    func moveIban(iban: String, address: String) async {
        await runGuarded(signing: true) { captured in
            let reason = "move Monerium \(self.environment.displayName) IBAN to \(self.selectedChain.displayName)"
            try await OwnerAuth.authenticateForSigning(reason: reason, bypassGrace: true)
            guard self.sessionToken.matches(captured) else { return }
            var p = self.opParams()
            p.iban = iban
            p.address = address
            p.chain = self.selectedChain.rawValue
            p.ownerVerified = true
            struct AckR: Decodable, Sendable {}
            let _: AckR = try await CloakFFI.invokeDetached("monerium.move_iban", params: p)
            guard self.sessionToken.matches(captured) else { return }
            self.lastAttentionNotice = "Moved dedicated SEPA IBAN to \(self.selectedChain.displayName)."
            await self.syncFromMonerium(silent: false)
        }
    }

    func updateDailyLimit(limitEur: String) async {
        await runGuarded(signing: true) { captured in
            try await OwnerAuth.authenticateForSigning(
                reason: "update Monerium \(self.environment.displayName) daily EUR cap to €\(limitEur)",
                bypassGrace: true
            )
            guard self.sessionToken.matches(captured) else { return }
            var p = self.opParams()
            p.limitEur = limitEur.trimmingCharacters(in: .whitespacesAndNewlines)
            p.ownerVerified = true
            let _: MoneriumDailySpendDTO = try await CloakFFI.invokeDetached(
                "monerium.update_daily_limit",
                params: p
            )
            guard self.sessionToken.matches(captured) else { return }
            self.lastAttentionNotice = "Updated Monerium \(self.environment.displayName) durable daily EUR cap."
            await self.refreshStatus()
        }
    }

    func syncFromMonerium(silent: Bool) async {
        await runGuarded(silent: silent) { captured in
            var p = self.opParams()
            p.fallbackAddress = self.linkedAddressInput.nilIfEmpty ?? self.activeCloakWalletAddress
            struct SyncR: Decodable, Sendable { let journal: MoneriumJournalDTO }
            let _: SyncR = try await CloakFFI.invokeDetached("monerium.sync", params: p)
            guard self.sessionToken.matches(captured) else { return }
            await self.refreshStatus()
        }
    }

    func prepareSepaOrder(
        sourceAddress: String,
        recipientName: String,
        recipientKind: MoneriumRecipientKind = .company,
        recipientCountry: String? = nil,
        recipientIban: String,
        amountEur: String,
        memo: String?,
        sourceDraftId: String? = nil
    ) async {
        await runGuarded { captured in
            var p = self.opParams()
            p.chain = self.selectedChain.rawValue
            p.accountKind = self.selectedAccountKind.rawValue
            p.sourceAddress = sourceAddress
            p.recipientName = recipientName
            p.recipientKind = recipientKind.rawValue
            p.recipientCountry = recipientCountry?.trimmingCharacters(in: .whitespacesAndNewlines).uppercased().nilIfEmpty
            p.recipientIban = recipientIban
            p.amountEur = amountEur
            p.memo = memo?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            p.sourceDraftId = sourceDraftId
            p.approvingPrincipalId = self.ownerPrincipalID.uuidString
            p.approvingDeviceId = "mac-local-touchid"
            let prepared: MoneriumPreparedOrderDTO = try await CloakFFI.invokeDetached(
                "monerium.prepare_order",
                params: p
            )
            guard self.sessionToken.matches(captured) else { return }
            self.pendingReview = prepared
            self.idleMonitor.touchActivity()
            await self.refreshStatus()
        }
    }

    func approveAndExecutePendingOrder(
        signatureHex: String,
        riskAcknowledged: Bool,
        productionConfirmed: Bool,
        submitRemote: Bool,
        signWithCloakWallet: Bool = false
    ) async {
        guard let review = pendingReview, !signing else { return }
        await runGuarded(signing: true) { captured in
            self.idleMonitor.touchActivity()
            let verb = signWithCloakWallet ? "sign with Cloak Wallet and send" : "approve"
            let prompt = "\(verb) Monerium \(self.environment.displayName) SEPA transfer "
                + "\(review.intent.preview.amountEurFormatted) to \(review.intent.preview.recipientIbanDisplay)"
            try await OwnerAuth.authenticateForSigning(reason: prompt, bypassGrace: true)
            guard self.sessionToken.matches(captured) else { return }
            let finalSig: String
            if signWithCloakWallet {
                guard review.intent.accountKind == "selfCustodyEoa" else {
                    throw MoneriumStoreError("Cloak Wallet 1-click signing only applies to Self-Custody EOA orders.")
                }
                finalSig = try await ShieldedWallet.offlinePersonalSignMessage(
                    message: review.intent.preview.placeOrderMessage,
                    expectedAddress: review.intent.sourceAddress,
                    purpose: "monerium_redeem_order"
                )
                guard self.sessionToken.matches(captured) else { return }
            } else {
                finalSig = signatureHex
            }
            var p = self.opParams()
            p.intentId = review.intent.intentId
            p.signature = finalSig
            p.productionOptedIn = self.productionOptedIn || productionConfirmed
            p.riskAcknowledged = riskAcknowledged
            p.ownerVerified = true
            p.submitRemote = submitRemote
            struct ExecR: Decodable, Sendable {
                let intent: MoneriumOrderIntentDTO
                let submittedRemote: Bool
            }
            let res: ExecR = try await CloakFFI.invokeDetached("monerium.execute_order", params: p)
            guard self.sessionToken.matches(captured) else { return }
            self.pendingReview = nil
            self.lastAttentionNotice = res.submittedRemote
                ? "Submitted SEPA order \(res.intent.moneriumOrderId ?? String(res.intent.intentId.prefix(8)))."
                : "Verified ApprovalBindingV3 & reserved daily EUR budget locally."
            await self.refreshStatus()
        }
    }

    func dismissDraft(_ draftID: String) async {
        await runGuarded { captured in
            var p = self.opParams()
            p.draftId = draftID
            let _: MoneriumOrderDraftDTO = try await CloakFFI.invokeDetached("monerium.dismiss_draft", params: p)
            guard self.sessionToken.matches(captured) else { return }
            await self.refreshStatus()
        }
    }

    func clearDisplayHistory() async {
        await runGuarded { captured in
            let _: MoneriumJournalDTO = try await CloakFFI.invokeDetached(
                "monerium.clear_history",
                params: self.opParams()
            )
            guard self.sessionToken.matches(captured) else { return }
            self.lastAttentionNotice = "Cleared displayed order list. Durable daily EUR limits remain intact."
            await self.refreshStatus()
        }
    }
}

private struct MoneriumStoreError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
