import CloakChat
import CloakControl
import CloakSupervisor
import Foundation

extension AztecNetwork {
    var title: String {
        switch self {
        case .sandbox: "Local Sandbox"
        case .testnet: "Testnet Alpha"
        case .mainnet: "Mainnet"
        }
    }

    var defaultNodeURL: String {
        self == .sandbox ? "http://127.0.0.1:8080" : "https://testnet-node.aztec.network"
    }

    var defaultL1RpcURL: String {
        self == .sandbox ? "http://127.0.0.1:8545" : "https://ethereum-sepolia-rpc.publicnode.com"
    }
}

struct AztecCuratedToken: Codable, Equatable, Identifiable, Sendable {
    let symbol, name, network, l2TokenAddress, l1TokenAddress, l1PortalAddress, defaultMaxFeeAtomic: String
    let decimals: Int
    let l1ChainId: UInt64
    let verified: Bool
    let isLocalSandboxFixture: Bool?
    var id: String { l2TokenAddress }
}

struct AztecAuthWitGrant: Codable, Equatable, Identifiable, Sendable {
    let authwitId, callerLabel, scopeSummary, visibility, status: String
    let expiresAtUnix: Int64
    var id: String { authwitId }
}

private struct AztecAuthWitListResult: Decodable {
    let authWits: [AztecAuthWitGrant]
}

struct AztecBalancesSnapshot: Codable, Equatable, Sendable {
    struct PrivateBalance: Codable, Equatable, Identifiable, Sendable {
        let tokenAddress, amountAtomic: String
        let symbol: String?
        var id: String { tokenAddress }
    }

    struct PendingBridgeClaim: Codable, Equatable, Identifiable, Sendable {
        let claimId, tokenAddress, amountAtomic, secretHashHex, status: String
        let depositNonce: UInt64
        var id: String { claimId }
    }

    struct FeeCredit: Codable, Equatable, Sendable {
        let asset, amountAtomic: String
    }

    struct TxItem: Codable, Equatable, Identifiable, Sendable {
        let txHash, actionKind, status: String
        let tokenAddress, amountAtomic, proverEngine: String?
        let provingDurationMs: UInt64?
        var id: String { txHash }
    }

    let accountAddress, status: String
    let accountType, accountContractName, p256PublicKeyHex: String?
    let syncedBlock: UInt64
    let proverActive: Bool?
    let curatedTokens: [AztecCuratedToken]?
    let spendablePrivate: [PrivateBalance]?
    let pendingBridgeClaims: [PendingBridgeClaim]?
    let feeCredit: FeeCredit
    let recentTransactions: [TxItem]
}

struct AztecPaymentRequestResult: Codable, Equatable, Sendable {
    let paymentRequestUri: String
}

struct AztecInspectedRequest: Codable, Equatable, Sendable {
    let valid, requiresPublicHandshake: Bool
    let kind: String
    let recipient, tokenAddress, amountAtomic, memoSanitizedPlainText, warning: String?
    let expired, networkMismatch: Bool?

    static func localNotice(
        kind: String, recipient: String? = nil, tokenAddress: String? = ZkMoneyProfile.daiL2Address,
        amountAtomic: String? = nil, memo: String? = nil, warning: String, networkMismatch: Bool
    ) -> Self {
        Self(
            valid: true, requiresPublicHandshake: false, kind: kind, recipient: recipient,
            tokenAddress: tokenAddress, amountAtomic: amountAtomic,
            memoSanitizedPlainText: memo, warning: warning, expired: false, networkMismatch: networkMismatch
        )
    }
}

struct AztecPreparedAction: Codable, Equatable, Sendable {
    struct WhoCanSeeThis: Codable, Equatable, Sendable {
        let recipient, publicNetwork, outsideServices: String
    }

    let reviewId, proposalDigest, feeRail: String
    let isSelfPayment: Bool?
    let whoCanSeeThis: WhoCanSeeThis
}

struct AztecPreparedBridgeDeposit: Codable, Equatable, Sendable {
    let depositNonce: UInt64
    let portalAddress, tokenAddress, exactErc20ApproveAmountAtomic, secretHashHex: String
    let secretHashAlgorithm: String?
}

struct AztecPreparedWithdrawal: Codable, Equatable, Sendable {
    let disclosure: String
}

struct AztecExportedBackup: Codable, Equatable, Sendable {
    let format, envelopeBase64: String
    let version: UInt32
}

private struct AztecRecoveryEnvelopeHeader: Decodable {
    struct Metadata: Decodable { let network: String }
    let format: String
    let version: UInt32
    let metadata: Metadata
}

/// `@MainActor` coordinator for sandboxed Aztec Private (Testnet Alpha & Local Sandbox; Mainnet compile-locked off).
@MainActor @Observable
final class AztecWallet {
    private nonisolated static let maxInspectRequestBytes = 16_384
    private nonisolated static let maxBackupEnvelopeBytes = 65_536
    private nonisolated static let minBackupPassphraseLength = 12
    private nonisolated static let expectedRecoveryFormat = "regents-cloak-aztec-recovery"
    private nonisolated static let expectedRecoveryVersion: UInt32 = 1

    private static var _shared: AztecWallet?
    static var ifInitialized: AztecWallet? { _shared }
    static var shared: AztecWallet {
        if let existing = _shared { return existing }
        let created = AztecWallet()
        _shared = created
        return created
    }

    static let handoffUpdatedNotification = Notification.Name("sh.regents.cloak.aztec.handoffUpdated")
    static let sharedHandoffStore = AztecZkTlsHandoffStore(
        fileURL: Places.support.appending(path: "Aztec Wallet/revolut-zktls-handoffs.json")
    )

    private(set) var network: AztecNetwork = .testnet
    private(set) var hasWallet = false
    private(set) var account: AztecAccountSummary?
    private(set) var balances: AztecBalancesSnapshot?
    private(set) var authWits: [AztecAuthWitGrant] = []
    private(set) var paymentRequest: AztecPaymentRequestResult?
    private(set) var inspectedRequest: AztecInspectedRequest?
    private(set) var pendingReview: AztecPreparedAction?
    private(set) var preparedBridgeDeposit: AztecPreparedBridgeDeposit?
    private(set) var preparedWithdrawal: AztecPreparedWithdrawal?
    private(set) var exportedBackup: AztecExportedBackup?
    private(set) var busy = false
    private(set) var proving = false
    private(set) var provingStageLabel: String?
    private(set) var lastProvingSummary: String?
    private(set) var p256HardwareBacked = false
    private(set) var p256LocalKeyMissing = false
    private(set) var torBootstrapping = false
    private(set) var cachedDebugHelperReady = false
    private(set) var zkMoneyHandleBusy = false
    private(set) var zkMoneyOxideBusy = false
    var zkMoneyBusy: Bool { zkMoneyHandleBusy || zkMoneyOxideBusy }
    private(set) var zkMoneyHandleLookup: ZkMoneyHandleLookup?
    private(set) var zkMoneyOxideStatus: ZkMoneyOxideVerification?
    private(set) var zkMoneyInspectedLink: ZkMoneyInspectedLink?
    private(set) var zkMoneyRequestLink: String?
    private(set) var revolutHandoffs: [AztecZkTlsHandoffSession] = []
    private(set) var handoffRevision: UInt64 = 0
    private(set) var isVisible = false
    var revolutHandoffError: String?
    var zkMoneyError: String?
    var lastError: String?

    @ObservationIgnored private let vault = AztecWalletVault()
    @ObservationIgnored private let torLauncher = SingleFlightTorLauncher()
    @ObservationIgnored private var engine: AztecWalletEngine?
    @ObservationIgnored private var sessionGen: UInt64 = 0
    @ObservationIgnored private var lockGen: UInt64 = 0
    @ObservationIgnored private var routeEpoch = UUID().uuidString
    @ObservationIgnored private var activeOpID: UUID?
    @ObservationIgnored private var zkMoneyHandleOpID: UUID?
    @ObservationIgnored private var zkMoneyOxideOpID: UUID?
    @ObservationIgnored private var zkMoneyHandleTask: Task<Void, Never>?
    @ObservationIgnored private var zkMoneyOxideTask: Task<Void, Never>?
    @ObservationIgnored private var activeSessionCleanups: [UUID: @Sendable () -> Void] = [:]
    @ObservationIgnored private lazy var idleMonitor = PrivateWalletIdleSleepMonitor { [weak self] _ in
        self?.lock()
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    @ObservationIgnored private var isBreakUIFixture = false
    private var breakUIOnlineOverride: Bool?
    private var breakUIOfflineEnforcedOverride: Bool?
    private var breakUIPackStagedOverride: Bool?
    private var breakUIPackInstalledOverride: Bool?
    private var breakUIPackBusyOverride: Bool?
    private var breakUIHasHelperOverride: Bool?
    #endif

    private init() {
        refreshLocalPresence()
    }

    #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
    init(breakUIFixture: Bool) {
        self.isBreakUIFixture = breakUIFixture
    }

    func applyBreakUIFixture(
        network: AztecNetwork = .testnet,
        online: Bool = true,
        offlineSessionEnforced: Bool = false,
        packStaged: Bool = true,
        packInstalled: Bool = true,
        packBusy: Bool = false,
        hasLocalHelper: Bool = true,
        hasWallet: Bool = true,
        account: AztecAccountSummary? = nil,
        balances: AztecBalancesSnapshot? = nil,
        authWits: [AztecAuthWitGrant] = [],
        p256HardwareBacked: Bool = false,
        p256LocalKeyMissing: Bool = false,
        torBootstrapping: Bool = false,
        proving: Bool = false,
        provingStageLabel: String? = nil,
        lastProvingSummary: String? = nil,
        zkMoneyHandleLookup: ZkMoneyHandleLookup? = nil,
        zkMoneyOxideStatus: ZkMoneyOxideVerification? = nil,
        zkMoneyInspectedLink: ZkMoneyInspectedLink? = nil,
        zkMoneyRequestLink: String? = nil,
        revolutHandoffs: [AztecZkTlsHandoffSession] = [],
        zkMoneyError: String? = nil,
        lastError: String? = nil
    ) {
        self.network = network
        self.breakUIOnlineOverride = online
        self.breakUIOfflineEnforcedOverride = offlineSessionEnforced
        self.breakUIPackStagedOverride = packStaged
        self.breakUIPackInstalledOverride = packInstalled
        self.breakUIPackBusyOverride = packBusy
        self.breakUIHasHelperOverride = hasLocalHelper
        self.hasWallet = hasWallet
        self.account = account
        self.balances = balances
        self.authWits = authWits
        self.p256HardwareBacked = p256HardwareBacked
        self.p256LocalKeyMissing = p256LocalKeyMissing
        self.torBootstrapping = torBootstrapping
        self.proving = proving
        self.provingStageLabel = provingStageLabel
        self.lastProvingSummary = lastProvingSummary
        self.zkMoneyHandleLookup = zkMoneyHandleLookup
        self.zkMoneyOxideStatus = zkMoneyOxideStatus
        self.zkMoneyInspectedLink = zkMoneyInspectedLink
        self.zkMoneyRequestLink = zkMoneyRequestLink
        self.revolutHandoffs = revolutHandoffs
        self.zkMoneyError = zkMoneyError
        self.lastError = lastError
    }
    #endif

    var securityProfile: SecurityProfile { AppSettings.standard.effectiveSecurityProfile }
    var offlineSessionEnforced: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUIOfflineEnforcedOverride { return ov }
        #endif
        return AppSettings.standard.offlineSessionEnforced
    }
    var transportDecision: ShieldedWalletTransportDecision {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUIOnlineOverride { return ov ? .torRequired : .offline }
        #endif
        return AztecBrokerPolicy.decide(profile: securityProfile, offlineSessionEnforced: offlineSessionEnforced)
    }
    var online: Bool { transportDecision != .offline }
    var torPID: pid_t? { torLauncher.pid }
    var dataDirectory: URL { Places.support.appending(path: "Aztec Wallet/\(network.rawValue)") }
    var custodyDatabaseURL: URL { dataDirectory.appending(path: "custody.sqlite") }

    static var currentTransportDecision: ShieldedWalletTransportDecision {
        if let existing = _shared { return existing.transportDecision }
        return AztecBrokerPolicy.decide(
            profile: AppSettings.standard.effectiveSecurityProfile,
            offlineSessionEnforced: AppSettings.standard.offlineSessionEnforced
        )
    }

    var hasLocalHelperBinary: Bool {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if let ov = breakUIHasHelperOverride { return ov }
        #endif
        if Launch.supervisor.runtimePacks.state(for: .aztec).isReady { return true }
        return cachedDebugHelperReady
    }

    var fundedTokenCount: Int {
        (balances?.spendablePrivate ?? []).filter { bal in
            bal.amountAtomic.contains { $0.isASCII && $0.isNumber && $0 != "0" }
        }.count
    }

    var pendingBridgeClaimCount: Int {
        (balances?.pendingBridgeClaims ?? []).filter { $0.status != "claimed" }.count
    }

    var claimingBridgeCount: Int {
        (balances?.pendingBridgeClaims ?? []).filter { $0.status == "claiming" }.count
    }

    var actionGraphInput: AztecActionGraphInput {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        let packStaged = breakUIPackStagedOverride ?? (Launch.supervisor.manifest.pack(.aztec) != nil)
        let packInstalled = breakUIPackInstalledOverride ?? Launch.supervisor.runtimePacks.state(for: .aztec).isReady
        let packBusy = breakUIPackBusyOverride ?? Launch.supervisor.runtimePacks.state(for: .aztec).isBusy
        #else
        let packStaged = Launch.supervisor.manifest.pack(.aztec) != nil
        let packInstalled = Launch.supervisor.runtimePacks.state(for: .aztec).isReady
        let packBusy = Launch.supervisor.runtimePacks.state(for: .aztec).isBusy
        #endif
        return AztecActionGraphInput(
            network: network,
            online: online,
            offlineSessionEnforced: offlineSessionEnforced,
            packStaged: packStaged,
            packInstalled: packInstalled,
            packBusy: packBusy,
            hasLocalHelperBinary: hasLocalHelperBinary,
            hasWallet: hasWallet,
            accountOpen: account != nil,
            needsReconcile: needsReconcile,
            p256LocalKeyMissing: p256LocalKeyMissing,
            proverActive: balances?.proverActive == true,
            hasVerifiedBridgeTokens: hasVerifiedBridgeTokens,
            fundedTokenCount: fundedTokenCount,
            pendingClaimCount: pendingBridgeClaimCount,
            claimingBridgeCount: claimingBridgeCount,
            activeAuthWitCount: activeAuthWitCount,
            recentTxCount: balances?.recentTransactions.count ?? 0,
            busy: busy,
            proving: proving,
            oxideVerified: zkMoneyOxideStatus?.pcr0MatchesOnChain == true,
            pendingHandoffCount: revolutHandoffs.filter { !$0.status.isTerminal }.count
        )
    }

    /// Side-effect-free companion summary for paired Regents Mobile (`GET /v1/wallets/summary`).
    static func readOnlyCompanionSummary() -> AztecCompanionSummary {
        let pending = sharedHandoffStore.pendingCount()
        if let existing = _shared {
            let status: String = if !existing.online { "offline" }
                else if existing.account != nil { "ready" }
                else if !existing.hasLocalHelperBinary { "pack_pending" }
                else if existing.hasWallet { "locked" }
                else { "not_configured" }
            let torConnected = !(Launch.supervisor.torSocket ?? "").isEmpty
            let tor: String = if !existing.online { "offline" }
                else if existing.torBootstrapping { "bootstrapping" }
                else if existing.network == .sandbox { "direct" }
                else if torConnected { "connected" }
                else { "offline" }
            let firstToken = existing.balances?.spendablePrivate?.first?.symbol ?? "OXDAI"
            return AztecCompanionSummary(
                status: status,
                network: AztecZkTlsPrivacyGuard.wireNetwork(for: existing.network),
                isPreviewNetwork: existing.network != .mainnet,
                pxeReady: existing.balances?.proverActive == true,
                torPosture: tor,
                noteCount: existing.balances?.spendablePrivate?.count ?? 0,
                shieldedBalanceText: existing.fundedTokenCount > 0 ? "\(firstToken) shielded" : nil,
                assetSymbol: firstToken,
                aztecAddressShort: AztecZkTlsPrivacyGuard.shortAztecAddress(existing.account?.accountAddress),
                revolutRailEnabled: AztecZkTlsPrivacyGuard.isPreviewStubEnabled && existing.online,
                pendingHandoffCount: AztecZkTlsPrivacyGuard.isPreviewStubEnabled ? pending : 0
            )
        }
        let settings = AppSettings.standard
        let decision = AztecBrokerPolicy.decide(
            profile: settings.effectiveSecurityProfile,
            offlineSessionEnforced: settings.offlineSessionEnforced
        )
        let online = decision != .offline
        let packReady = Launch.supervisor.runtimePacks.state(for: .aztec).isReady
        let dbPath = Places.support.appending(path: "Aztec Wallet/testnet/custody.sqlite").path
        let hasWallet = FileManager.default.fileExists(atPath: dbPath)
            && ((try? AztecWalletVault().exists(network: .testnet)) ?? false)
        let status: String = if !online { "offline" }
            else if !packReady { "pack_pending" }
            else if hasWallet { "locked" }
            else { "not_configured" }
        return AztecCompanionSummary(
            status: status,
            network: "aztec-testnet",
            isPreviewNetwork: true,
            pxeReady: false,
            torPosture: (online && !(Launch.supervisor.torSocket ?? "").isEmpty) ? "connected" : "offline",
            noteCount: 0,
            shieldedBalanceText: nil,
            assetSymbol: "OXDAI",
            aztecAddressShort: nil,
            revolutRailEnabled: AztecZkTlsPrivacyGuard.isPreviewStubEnabled && online,
            pendingHandoffCount: AztecZkTlsPrivacyGuard.isPreviewStubEnabled ? pending : 0
        )
    }

    func setVisible(_ visible: Bool) {
        isVisible = visible
        if visible {
            refreshLocalPresence()
            reloadRevolutHandoffs()
        } else {
            cancelActiveNetworkWork()
            stopTemporaryPackTorIfIdle()
        }
    }

    func reloadRevolutHandoffs() {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        revolutHandoffs = Self.sharedHandoffStore.listSessions()
        handoffRevision &+= 1
    }

    func createRevolutHandoff(
        action: AztecZkTlsAction = .fund,
        currency: AztecFiatCurrency,
        amountDecimal: String,
        targetAsset: AztecTargetAsset,
        scheme: AztecZkTlsScheme,
        revtag: String,
        memo: String
    ) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard AztecZkTlsPrivacyGuard.isPreviewStubEnabled else { return }
        revolutHandoffError = nil
        guard let minorStr = AztecAmountFormatter.parseDecimalToAtomic(amountDecimal, decimals: 2),
              let minor = Int(minorStr) else {
            revolutHandoffError = "Enter a valid positive fiat amount (e.g. 40.00)."
            return
        }
        guard let fp = AppDelegate.current?.conversations.phone.currentFingerprint,
              AztecZkTlsPrivacyGuard.isValidNonZeroFingerprint(fp) else {
            revolutHandoffError = "Pair Regents Mobile in Settings before creating a handoff QR."
            return
        }
        let wireNet = AztecZkTlsPrivacyGuard.wireNetwork(for: network)
        let desktopTorRouted = online && !(Launch.supervisor.torSocket ?? "").isEmpty
        let req = AztecZkTlsCreateRequest(
            action: action,
            fiatCurrency: currency,
            fiatAmountMinor: minor,
            targetAsset: targetAsset,
            network: wireNet,
            zkTlsScheme: scheme,
            revolutRevtag: revtag.isEmpty ? nil : revtag,
            memoTag: memo.isEmpty ? nil : memo
        )
        do {
            _ = try Self.sharedHandoffStore.createSession(
                req,
                recipientAddress: account?.accountAddress,
                desktopFingerprint: fp,
                torRouted: desktopTorRouted
            )
            reloadRevolutHandoffs()
        } catch {
            revolutHandoffError = error.localizedDescription
        }
    }

    func approveRevolutHandoffLocally(sessionId: String) async {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard AztecZkTlsPrivacyGuard.isPreviewStubEnabled else { return }
        revolutHandoffError = nil
        let expectedLock = lockGen
        let expectedSession = sessionGen
        let expectedRoute = routeEpoch
        let expectedRev = handoffRevision
        guard let target = revolutHandoffs.first(where: { $0.sessionId == sessionId }),
              target.status == .awaitingDesktopApproval || target.status == .provingAztecNote,
              let approvalId = target.approvalId else { return }
        guard target.localProofVerified else {
            revolutHandoffError = "Proof has not passed desktop cryptographic zkTLS verification."
            return
        }
        let targetRev = target.revision
        let targetNetwork = target.network
        guard let livePolicy = AgentHomeStore.shared.livePolicy,
              livePolicy.policyEpoch > 0,
              let authHash = livePolicy.authoritativeHash else {
            revolutHandoffError = "Live policy snapshot unavailable; refresh policy and try again."
            return
        }
        if targetNetwork == "aztec-testnet", !(online && !(Launch.supervisor.torSocket ?? "").isEmpty) {
            revolutHandoffError = "Aztec Testnet approval requires an active Tor connection."
            return
        }
        do {
            try await OwnerAuth.authenticateForSigning(
                reason: "approve verified Revolut zkTLS -> Private Aztec settlement",
                bypassGrace: true
            )
            guard lockGen == expectedLock,
                  sessionGen == expectedSession,
                  routeEpoch == expectedRoute,
                  handoffRevision == expectedRev else {
                if lockGen == expectedLock {
                    revolutHandoffError = "Wallet state changed during authentication; review and retry."
                }
                return
            }
            guard let postPolicy = AgentHomeStore.shared.livePolicy,
                  postPolicy.policyEpoch == livePolicy.policyEpoch,
                  postPolicy.authoritativeHash == authHash else {
                revolutHandoffError = "Security policy changed during authentication; review and retry."
                return
            }
            if targetNetwork == "aztec-testnet", !(online && !(Launch.supervisor.torSocket ?? "").isEmpty) {
                revolutHandoffError = "Tor connection changed during authentication; reconnect Tor and retry."
                return
            }
            guard let liveSession = Self.sharedHandoffStore.session(id: sessionId),
                  liveSession.revision == targetRev,
                  liveSession.localProofVerified,
                  liveSession.status == .awaitingDesktopApproval || liveSession.status == .provingAztecNote else {
                revolutHandoffError = "Handoff session changed during authentication; review and retry."
                reloadRevolutHandoffs()
                return
            }
            let prepared = await settleVerifiedRevolutHandoff(liveSession)
            guard lockGen == expectedLock, sessionGen == expectedSession else { return }
            _ = try Self.sharedHandoffStore.reconcileApproval(
                approvalId: approvalId,
                approved: true,
                note: prepared?.statusNote
                    ?? "Verified proof approved; awaiting matching token & confirmed onchain L1/L2 settlement tx.",
                noteCommitment: prepared?.noteCommitment,
                txHash: nil
            )
            if let uuid = UUID(uuidString: approvalId) {
                try? await AppDelegate.current?.conversations.phone.cancelRemoteApproval(id: uuid)
            }
            guard lockGen == expectedLock else { return }
            reloadRevolutHandoffs()
        } catch {
            if lockGen == expectedLock { revolutHandoffError = error.localizedDescription }
        }
    }

    /// Prepares a deterministic local Aztec bridge note commitment for a cryptographically verified
    /// Revolut zkTLS handoff. Does NOT claim `.settledShielded` (`txHash` remains `nil` until a
    /// real confirmed L1/L2 settlement tx exists) and refuses missing target tokens or non-USD FX.
    func settleVerifiedRevolutHandoff(
        _ session: AztecZkTlsHandoffSession
    ) async -> (noteCommitment: String, statusNote: String)? {
        guard AztecZkTlsPrivacyGuard.isPreviewStubEnabled,
              session.localProofVerified,
              AztecZkTlsPrivacyGuard.wireNetwork(for: network) == session.network,
              account != nil,
              !needsReconcile,
              let eng = engine else { return nil }
        guard session.fiatCurrency == .usd else {
            revolutHandoffError = "Direct \(session.targetAsset.rawValue) note preparation requires USD fiat input "
                + "(no implicit 1:1 \(session.fiatCurrency.rawValue)/USD conversion)."
            return nil
        }
        let wantedSymbol = session.targetAsset == .oxdai ? "DAI" : session.targetAsset.rawValue
        let eligible = availableTokens.filter {
            $0.verified || (network == .sandbox && $0.isLocalSandboxFixture == true)
        }
        guard let token = eligible.first(where: {
            $0.symbol.caseInsensitiveCompare(session.targetAsset.rawValue) == .orderedSame
                || $0.symbol.caseInsensitiveCompare(wantedSymbol) == .orderedSame
        }) else {
            revolutHandoffError = "No verified \(session.targetAsset.rawValue) bridge token is available on \(network.title)."
            return nil
        }
        let major = session.fiatAmountMinor / 100
        let minor = abs(session.fiatAmountMinor % 100)
        let decimalText = "\(major).\(String(format: "%02d", minor))"
        guard let amountAtomic = AztecAmountFormatter.parseDecimalToAtomic(decimalText, decimals: token.decimals) else {
            return nil
        }
        struct BridgeDepP: Encodable {
            let l1ChainId: UInt64
            let portalAddress, tokenAddress, amountAtomic: String
        }
        let expectedLock = lockGen
        let expectedSession = sessionGen
        do {
            let res: AztecPreparedBridgeDeposit = try await eng.call(
                .PrepareBridgeDeposit,
                params: BridgeDepP(
                    l1ChainId: token.l1ChainId,
                    portalAddress: token.l1PortalAddress,
                    tokenAddress: token.l1TokenAddress,
                    amountAtomic: amountAtomic
                )
            )
            guard lockGen == expectedLock, sessionGen == expectedSession else { return nil }
            let cleanHex = res.secretHashHex.lowercased().hasPrefix("0x")
                ? String(res.secretHashHex.lowercased().dropFirst(2))
                : res.secretHashHex.lowercased()
            let digest = "sha256:\(cleanHex)"
            guard AztecZkTlsPrivacyGuard.isValidSha256Digest(digest) else { return nil }
            preparedBridgeDeposit = res
            let opID = UUID()
            activeOpID = opID
            try? await refreshSnapshot(using: eng, opID: opID)
            let note = "Prepared local bridge note (nonce \(res.depositNonce)); "
                + "awaiting confirmed onchain L1/L2 settlement tx."
            return (noteCommitment: digest, statusNote: note)
        } catch {
            if lockGen == expectedLock { revolutHandoffError = error.localizedDescription }
            return nil
        }
    }

    func cancelRevolutHandoff(sessionId: String) {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        guard AztecZkTlsPrivacyGuard.isPreviewStubEnabled else { return }
        revolutHandoffError = nil
        let approvalId = revolutHandoffs.first(where: { $0.sessionId == sessionId })?.approvalId
        do {
            _ = try Self.sharedHandoffStore.cancelSession(sessionId: sessionId)
            reloadRevolutHandoffs()
            if let approvalId, let uuid = UUID(uuidString: approvalId) {
                Task { try? await AppDelegate.current?.conversations.phone.cancelRemoteApproval(id: uuid) }
            }
        } catch {
            revolutHandoffError = error.localizedDescription
        }
    }

    var actionGraph: AztecActionGraph {
        AztecActionGraph.evaluate(actionGraphInput)
    }

    /// Side-effect-free read-only Action Graph JSON for local agent MCP (`cloak_aztec_status`).
    static func readOnlyAgentActionGraphJSON(
        inspectUrl: String? = nil,
        fundingAsset: String? = nil,
        fundingAmountDecimal: String? = nil
    ) -> [String: Any] {
        let input: AztecActionGraphInput
        if let existing = _shared {
            input = existing.actionGraphInput
        } else {
            let settings = AppSettings.standard
            let decision = AztecBrokerPolicy.decide(
                profile: settings.effectiveSecurityProfile,
                offlineSessionEnforced: settings.offlineSessionEnforced
            )
            let packStaged = Launch.supervisor.manifest.pack(.aztec) != nil
            let packState = Launch.supervisor.runtimePacks.state(for: .aztec)
            let defaultNetwork: AztecNetwork = .testnet
            let dbPath = Places.support.appending(path: "Aztec Wallet/\(defaultNetwork.rawValue)/custody.sqlite").path
            let hasDB = FileManager.default.fileExists(atPath: dbPath)
            let hasKey = (try? AztecWalletVault().exists(network: defaultNetwork)) ?? false
            input = AztecActionGraphInput(
                network: defaultNetwork,
                online: decision != .offline,
                offlineSessionEnforced: settings.offlineSessionEnforced,
                packStaged: packStaged,
                packInstalled: packState.isReady,
                packBusy: packState.isBusy,
                hasLocalHelperBinary: packState.isReady,
                hasWallet: hasKey && hasDB,
                accountOpen: false,
                pendingHandoffCount: sharedHandoffStore.pendingCount()
            )
        }
        return AztecActionGraph.evaluate(input).toAgentJSON(
            input: input,
            inspectUrl: inspectUrl,
            fundingAsset: fundingAsset,
            fundingAmountDecimal: fundingAmountDecimal
        )
    }

    var availableTokens: [AztecCuratedToken] {
        balances?.curatedTokens ?? []
    }

    var activeAccountType: AztecAccountType {
        let raw = balances?.accountType ?? account?.accountType ?? AztecAccountType.schnorr.rawValue
        return AztecAccountType(rawValue: raw) ?? .schnorr
    }

    var signingProtectionLabel: String {
        switch activeAccountType {
        case .schnorr:
            return "Schnorr (Portable)"
        case .ecdsaR1SecureEnclave:
            if p256LocalKeyMissing { return "Secure Enclave P-256 (Key Missing on This Mac)" }
            return p256HardwareBacked
                ? "Secure Enclave P-256 (Hardware · Preview)"
                : "P-256 Key (Non-Hardware · Preview)"
        }
    }

    var hasVerifiedBridgeTokens: Bool {
        availableTokens.contains { $0.verified || (network == .sandbox && $0.isLocalSandboxFixture == true) }
    }

    var proverStatusLabel: String {
        balances?.proverActive == true ? "Active (local ZK prover)" : "Not installed (custody shell only)"
    }

    var activeAuthWitCount: Int {
        authWits.filter { $0.status == "active" }.count
    }

    var needsReconcile: Bool {
        let currentStatus = balances?.status ?? account?.status
        if currentStatus == "reconciling" || currentStatus == "outcome_unknown" { return true }
        if let snap = balances {
            if snap.pendingBridgeClaims?.contains(where: { $0.status == "claiming" }) == true {
                return true
            }
            return snap.recentTransactions.contains {
                $0.status == "persisted" || $0.status == "submitted" || $0.status == "outcome_unknown"
            }
        }
        return !(account?.pendingTxHashes ?? []).isEmpty
    }

    func token(forL2 address: String) -> AztecCuratedToken? {
        availableTokens.first { $0.l2TokenAddress.caseInsensitiveCompare(address) == .orderedSame }
    }

    func token(forL1 address: String) -> AztecCuratedToken? {
        availableTokens.first { $0.l1TokenAddress.caseInsensitiveCompare(address) == .orderedSame }
    }

    func formatAmount(atomic: String, tokenAddress: String, isL1: Bool = false) -> String {
        if let tok = isL1 ? token(forL1: tokenAddress) : token(forL2: tokenAddress) {
            return AztecAmountFormatter.format(atomic: atomic, decimals: tok.decimals, symbol: tok.symbol)
        }
        return "\(atomic) units"
    }

    func refreshLocalPresence() {
        #if DEBUG || CLOAK_SHIELDED_WALLET_DEV
        if isBreakUIFixture { return }
        #endif
        let hasKey = (try? vault.exists(network: network)) ?? false
        let hasDB = FileManager.default.fileExists(atPath: custodyDatabaseURL.path)
        hasWallet = hasKey && hasDB
        cachedDebugHelperReady = (try? resolvedHelperBinary()) != nil
    }

    func selectNetwork(_ next: AztecNetwork) {
        guard next != network, !busy, !proving else { return }
        if next == .mainnet && !AztecNetwork.isMainnetEnabled {
            lastError = AztecWalletError.mainnetDisabled.localizedDescription
            return
        }
        network = next
        lock()
        lastError = nil
        refreshLocalPresence()
    }

    func clearPendingReview() {
        guard !proving else { return }
        pendingReview = nil
    }

    func clearInspectedRequest() { inspectedRequest = nil }
    func clearPaymentRequest() { paymentRequest = nil }
    func clearExportedBackup() { exportedBackup = nil }
    func clearBridgeDrafts() {
        preparedBridgeDeposit = nil
        preparedWithdrawal = nil
    }

    func securityProfileChanged() {
        routeEpoch = UUID().uuidString
        lock()
    }

    func stopForQuit() { lock() }

    func lock() {
        sessionGen += 1
        lockGen += 1
        activeOpID = nil
        zkMoneyHandleOpID = nil
        zkMoneyOxideOpID = nil
        idleMonitor.cancelTimer()
        torBootstrapping = false
        proving = false
        provingStageLabel = nil
        lastProvingSummary = nil
        p256HardwareBacked = false
        p256LocalKeyMissing = false
        busy = false
        pendingReview = nil
        inspectedRequest = nil
        clearBridgeDrafts()
        exportedBackup = nil
        account = nil
        balances = nil
        authWits = []
        paymentRequest = nil
        zkMoneyHandleBusy = false
        zkMoneyOxideBusy = false
        zkMoneyHandleLookup = nil
        zkMoneyOxideStatus = nil
        zkMoneyInspectedLink = nil
        zkMoneyRequestLink = nil
        zkMoneyError = nil
        revolutHandoffError = nil
        cancelActiveNetworkWork()
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        if let eng = engine {
            engine = nil
            Task { await eng.stop() }
        }
        torLauncher.stop()
    }

    private func cancelActiveNetworkWork() {
        zkMoneyHandleTask?.cancel()
        zkMoneyHandleTask = nil
        zkMoneyOxideTask?.cancel()
        zkMoneyOxideTask = nil
        let cleanups = Array(activeSessionCleanups.values)
        activeSessionCleanups.removeAll()
        for cleanup in cleanups { cleanup() }
    }

    private func registerActiveSessionCleanup(_ cleanup: @escaping @Sendable () -> Void) -> @Sendable () -> Void {
        let token = UUID()
        activeSessionCleanups[token] = cleanup
        return { [weak self] in
            Task { @MainActor in
                if let self {
                    if let fn = self.activeSessionCleanups.removeValue(forKey: token) {
                        fn()
                    }
                } else {
                    cleanup()
                }
            }
        }
    }

    func runtimePackTransport(allowTorAutoStart: Bool = true) async throws -> PackDownloadTransport {
        guard transportDecision == .torRequired else { return .offline }
        if let sock = Launch.supervisor.torSocket, !sock.isEmpty { return .torUnixSocket(path: sock) }
        guard allowTorAutoStart else {
            return .torRequiredUnavailable("Downloads over Tor so GitHub and your ISP don’t log Private Money opt-in.")
        }
        let expectedLock = lockGen
        let tor = try await torLauncher.ensureRunning(
            dataDirectory: Places.support.appending(path: "Aztec Wallet/tor"),
            onStart: { [weak self] in self?.torBootstrapping = true },
            stillValid: { [weak self] in
                guard let self else { return false }
                return self.transportDecision == .torRequired && self.lockGen == expectedLock
                    && (self.busy || self.zkMoneyBusy || self.engine != nil || Launch.supervisor.runtimePacks.state(for: .aztec).isBusy)
            },
            onConnected: { [weak self] in self?.torBootstrapping = false },
            onError: { [weak self] _ in self?.torBootstrapping = false }
        )
        return .torUnixSocket(path: tor.socketPath)
    }

    func stopTemporaryPackTorIfIdle() {
        guard engine == nil, !busy, !zkMoneyBusy, !Launch.supervisor.runtimePacks.state(for: .aztec).isBusy else { return }
        torLauncher.stop()
        torBootstrapping = false
    }

    func clearZkMoneyInspectedLink() {
        zkMoneyInspectedLink = nil
        zkMoneyError = nil
    }

    func clearZkMoneyRequestLink() { zkMoneyRequestLink = nil }

    func inspectZkMoneyLink(_ raw: String) {
        zkMoneyError = nil
        zkMoneyInspectedLink = nil
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            zkMoneyError = "Paste a https://wallet.zk.money/request#… or /paylink#… link."
            return
        }
        guard let parsed = ZkMoneyLinkCodec.inspect(urlString: trimmed) else {
            zkMoneyError = "Not a valid zk.money payment request or paylink URL."
            return
        }
        zkMoneyInspectedLink = parsed
    }

    func generateZkMoneyRequestLink(handle: String, amountDecimal: String, note: String) {
        zkMoneyError = nil
        zkMoneyRequestLink = nil
        guard let cleanTag = ZkMoneyTagCodec.normalize(handle) else {
            zkMoneyError = "Enter a valid zk.money handle (e.g. alice.zk.money)."
            return
        }
        guard let atomic = AztecAmountFormatter.parseDecimalToAtomic(amountDecimal, decimals: 18) else {
            zkMoneyError = "Enter a valid positive DAI amount."
            return
        }
        let safeRequester = ZkMoneyLinkCodec.safeMainnetRequesterAddress(
            accountAddress: account?.accountAddress,
            activeNetwork: network
        )
        guard let link = ZkMoneyLinkCodec.encodeV3RequestLink(
            requesterTag: cleanTag,
            amountAtomic: atomic,
            tokenDecimals: 18,
            tokenSymbol: "DAI",
            tokenAddress: ZkMoneyProfile.daiL2Address,
            networkId: "mainnet",
            requesterAddress: safeRequester,
            note: note
        ) else {
            zkMoneyError = "Could not encode zk.money payment request link."
            return
        }
        zkMoneyRequestLink = link
    }

    private func runZkMoneyTorOp<Result: Sendable>(
        busyKeyPath: ReferenceWritableKeyPath<AztecWallet, Bool>,
        opKeyPath: ReferenceWritableKeyPath<AztecWallet, UUID?>,
        taskKeyPath: ReferenceWritableKeyPath<AztecWallet, Task<Void, Never>?>,
        clearBefore: () -> Void = {},
        fetch: @escaping @Sendable (URL, URLSession) async throws -> Result,
        apply: @escaping @MainActor (AztecWallet, Result) -> Void
    ) async {
        guard !self[keyPath: busyKeyPath] else { return }
        zkMoneyError = nil
        clearBefore()
        guard online else {
            zkMoneyError = AztecWalletError.offline.localizedDescription
            return
        }
        let expectedLock = lockGen
        let opID = UUID()
        self[keyPath: opKeyPath] = opID
        self[keyPath: busyKeyPath] = true
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            defer {
                if self[keyPath: opKeyPath] == opID {
                    self[keyPath: opKeyPath] = nil
                    self[keyPath: busyKeyPath] = false
                    self[keyPath: taskKeyPath] = nil
                }
                self.stopTemporaryPackTorIfIdle()
            }
            do {
                let (session, cleanup, rpcURL) = try await self.makeZkMoneyTorL1Session()
                defer { cleanup() }
                try Task.checkCancellation()
                let value = try await fetch(rpcURL, session)
                guard self.lockGen == expectedLock, self[keyPath: opKeyPath] == opID, !Task.isCancelled else { return }
                apply(self, value)
            } catch is CancellationError {
                return
            } catch {
                if self.lockGen == expectedLock, self[keyPath: opKeyPath] == opID, !Task.isCancelled {
                    self.zkMoneyError = error.localizedDescription
                }
            }
        }
        self[keyPath: taskKeyPath] = task
        await task.value
    }

    func resolveZkMoneyHandle(_ raw: String) async {
        await runZkMoneyTorOp(
            busyKeyPath: \.zkMoneyHandleBusy,
            opKeyPath: \.zkMoneyHandleOpID,
            taskKeyPath: \.zkMoneyHandleTask,
            clearBefore: { zkMoneyHandleLookup = nil },
            fetch: { rpcURL, session in try await ZkMoneyL1Client.resolveHandle(raw, rpcURL: rpcURL, session: session) },
            apply: { wallet, lookup in wallet.zkMoneyHandleLookup = lookup }
        )
    }

    func verifyOxideEnclaveAndPortal() async {
        await runZkMoneyTorOp(
            busyKeyPath: \.zkMoneyOxideBusy,
            opKeyPath: \.zkMoneyOxideOpID,
            taskKeyPath: \.zkMoneyOxideTask,
            fetch: { rpcURL, session in try await ZkMoneyL1Client.verifyOxideEnclaveAndPortal(rpcURL: rpcURL, session: session) },
            apply: { wallet, status in wallet.zkMoneyOxideStatus = status }
        )
    }

    private func makeZkMoneyTorL1Session() async throws -> (URLSession, @Sendable () -> Void, URL) {
        let expectedLock = lockGen
        guard let rpcURL = AztecBrokerPolicy.allowsBrokerURL(
            ZkMoneyProfile.defaultMainnetL1RpcURL, network: .testnet, decision: transportDecision
        ) else {
            throw AztecWalletError.offline
        }
        let torRoute = try await runtimePackTransport()
        guard lockGen == expectedLock, !Task.isCancelled else { throw CancellationError() }
        guard case .torUnixSocket = torRoute else { throw AztecWalletError.offline }
        let built = try await RuntimePackManager.makeSessionAsync(for: torRoute, delegate: CloakNoRedirectDelegate.shared)
        if lockGen != expectedLock || Task.isCancelled {
            built.cleanup()
            throw CancellationError()
        }
        let trackedCleanup = registerActiveSessionCleanup(built.cleanup)
        return (built.session, trackedCleanup, rpcURL)
    }

    func installRuntimePack() async {
        await runBusy { _ in
            try await Launch.supervisor.runtimePacks.ensureInstalled(.aztec, transport: try await runtimePackTransport())
            refreshLocalPresence()
        }
    }

    func openOrCreateAccount(
        create: Bool,
        accountType: AztecAccountType = .schnorr
    ) async {
        await runBusy { opID in
            try await OwnerAuth.authenticateForSigning(
                reason: create ? "create Aztec Private account" : "unlock Aztec Private account",
                bypassGrace: true
            )
            let createdWalletId = create
                ? "azw_\(UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased())"
                : nil
            try await establishAccountSession(opID: opID, cleanupIfNew: create, createdWalletId: createdWalletId) { eng, dbPath, dbKey in
                var p256Hex: String?
                if create && accountType == .ecdsaR1SecureEnclave {
                    guard let wid = createdWalletId else { throw AztecWalletError.keychain }
                    let mat = try vault.ensureP256Key(network: network, walletId: wid, requireHardware: true)
                    p256Hex = mat.publicKeyHex
                }
                return try await eng.openOrCreate(
                    create: create,
                    dbPath: dbPath,
                    dbKeyHex: dbKey,
                    walletId: createdWalletId,
                    accountType: accountType,
                    p256PublicKeyHex: p256Hex
                )
            }
        }
    }

    private nonisolated static func fail(_ code: String, _ message: String) -> AztecWalletError {
        .worker(code: code, message: message)
    }

    private func runAccountOp(_ work: (AztecWalletEngine, UUID) async throws -> Void) async {
        await runBusy { opID in
            guard let eng = engine else { return }
            idleMonitor.touchActivity()
            try await work(eng, opID)
        }
    }

    func syncAndReconcile() async {
        struct SyncP: Encodable { let nodeRpcUrl: String }
        struct RecP: Encodable { let l1RpcUrl, nodeRpcUrl: String? }
        await runAccountOp { eng, opID in
            guard online else { throw AztecWalletError.offline }
            if needsReconcile {
                let _: AztecAck = try await eng.call(.Reconcile, params: RecP(l1RpcUrl: network.defaultL1RpcURL, nodeRpcUrl: network.defaultNodeURL))
            } else {
                let _: AztecAck = try await eng.call(.SyncState, params: SyncP(nodeRpcUrl: network.defaultNodeURL))
            }
            try await refreshSnapshot(using: eng, opID: opID)
        }
    }

    func generatePaymentRequest(tokenAddress: String, amountAtomic: String, memo: String? = nil) async {
        struct ReqP: Encodable {
            let tokenAddress, amountAtomic: String
            let memo: String?
        }
        await runAccountOp { eng, opID in
            let trimmedMemo = memo?.trimmingCharacters(in: .whitespacesAndNewlines)
            let req: AztecPaymentRequestResult = try await eng.call(
                .CreatePaymentRequest,
                params: ReqP(tokenAddress: tokenAddress, amountAtomic: amountAtomic, memo: (trimmedMemo?.isEmpty == false) ? trimmedMemo : nil)
            )
            guard activeOpID == opID else { return }
            paymentRequest = req
        }
    }

    private func resolveZkMoneyL2Address(for handleInput: String) async throws -> String {
        guard online else { throw AztecWalletError.offline }
        let (session, cleanup, rpcURL) = try await makeZkMoneyTorL1Session()
        defer { cleanup() }
        switch try await ZkMoneyL1Client.resolveHandle(handleInput, rpcURL: rpcURL, session: session) {
        case .resolved(_, _, _, let l2, _, _, true):
            return l2
        case .resolved(_, let handle, _, _, _, _, false):
            throw Self.fail("stale_rollup", "\(handle) is registered on an older Aztec rollup.")
        case .registeredPendingMetadata(_, let handle, _, _):
            throw Self.fail("handle_pending_metadata", "\(handle) has not published an Aztec L2 address yet.")
        case .available(_, let handle, _):
            throw Self.fail("handle_not_found", "\(handle) is not registered on zk.money yet.")
        }
    }

    func inspectPaymentRequest(_ raw: String) async {
        struct InspectP: Encodable { let raw: String }
        await runAccountOp { eng, opID in
            inspectedRequest = nil
            var candidate = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !candidate.isEmpty else { throw Self.fail("invalid_params", "Paste a payment link, zk.money handle, or Aztec address.") }
            guard candidate.utf8.count <= Self.maxInspectRequestBytes else {
                throw Self.fail("invalid_params", "Payment link exceeds the 16 KiB limit.")
            }
            if let zkLink = ZkMoneyLinkCodec.inspect(urlString: candidate) {
                switch zkLink {
                case .paylink(let pl):
                    guard activeOpID == opID else { return }
                    inspectedRequest = .localNotice(
                        kind: "zkmoney_bearer_claim_link",
                        warning: "Decoded zk.money \(pl.paylinkType) bearer escrow (rollup \(pl.rollupVersion), \(pl.rollupMatchesV6 ? "matches v6" : "different rollup")). Raw claim secret stays unstored; claiming requires the active Aztec prover pack.",
                        networkMismatch: !pl.rollupMatchesV6
                    )
                    return
                case .request(let req):
                    guard ZkMoneyLinkCodec.isTargetNetworkCompatible(
                        requestNetworkId: req.networkId,
                        activeNetwork: network
                    ) else {
                        guard activeOpID == opID else { return }
                        inspectedRequest = .localNotice(
                            kind: "zkmoney_request_network_mismatch",
                            recipient: req.requesterAddress, tokenAddress: req.tokenAddress,
                            amountAtomic: req.amountAtomic, memo: req.sanitizedNote,
                            warning: "This zk.money request targets Aztec \(req.networkId), while your active wallet is \(network.title). Cross-network sending is blocked to protect funds.",
                            networkMismatch: true
                        )
                        return
                    }
                    candidate = (req.requesterAddress?.count == 66)
                        ? req.requesterAddress!
                        : try await resolveZkMoneyL2Address(for: req.requesterTag)
                }
            } else if candidate.lowercased().hasSuffix(".zk.money") || candidate.hasPrefix("@") {
                guard ZkMoneyLinkCodec.isHandleSendCompatible(activeNetwork: network) else {
                    guard activeOpID == opID else { return }
                    inspectedRequest = .localNotice(
                        kind: "zkmoney_handle_network_mismatch",
                        warning: "zk.money handles target Aztec v6 Mainnet, while your active wallet is \(network.title). Cross-network sending is blocked until Mainnet is enabled.",
                        networkMismatch: true
                    )
                    return
                }
                candidate = try await resolveZkMoneyL2Address(for: candidate)
            }
            let inspected: AztecInspectedRequest = try await eng.call(.InspectRequest, params: InspectP(raw: candidate))
            guard activeOpID == opID else { return }
            inspectedRequest = inspected
        }
    }

    func preparePrivateTransfer(
        paymentRequestUri: String?,
        recipient: String?,
        tokenAddress: String?,
        amountAtomic: String?,
        feeRail: String,
        maxFeeAtomic: String,
        allowPublicHandshake: Bool,
        allowPublicFeeJuice: Bool
    ) async {
        struct PrepareP: Encodable {
            let paymentRequestUri, recipient, tokenAddress, amountAtomic: String?
            let hasArbitrarySecret: Bool?
            let feeRail, maxFeeAtomic: String
            let allowPublicHandshake, allowPublicFeeJuice: Bool
        }
        await runAccountOp { eng, opID in
            guard !needsReconcile else { throw Self.fail("reconcile_required", "Finish reconciliation before sending.") }
            let cleanURI = paymentRequestUri?.trimmingCharacters(in: .whitespacesAndNewlines)
            let isURI = (cleanURI?.isEmpty == false)
            let params = PrepareP(
                paymentRequestUri: isURI ? cleanURI : nil,
                recipient: isURI ? nil : (recipient?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""),
                tokenAddress: isURI ? nil : (tokenAddress?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""),
                amountAtomic: isURI ? nil : (amountAtomic?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""),
                hasArbitrarySecret: isURI ? nil : false,
                feeRail: feeRail,
                maxFeeAtomic: maxFeeAtomic,
                allowPublicHandshake: allowPublicHandshake,
                allowPublicFeeJuice: allowPublicFeeJuice
            )
            let prepared: AztecPreparedAction = try await eng.call(.PrepareAction, params: params)
            guard activeOpID == opID else { return }
            pendingReview = prepared
        }
    }

    func prepareBridgeDeposit(token: AztecCuratedToken, amountAtomic: String) async {
        struct BridgeDepP: Encodable {
            let l1ChainId: UInt64
            let portalAddress, tokenAddress, amountAtomic: String
        }
        await runAccountOp { eng, opID in
            guard !needsReconcile else { throw Self.fail("reconcile_required", "Finish reconciliation before bridging.") }
            let res: AztecPreparedBridgeDeposit = try await eng.call(
                .PrepareBridgeDeposit,
                params: BridgeDepP(
                    l1ChainId: token.l1ChainId,
                    portalAddress: token.l1PortalAddress,
                    tokenAddress: token.l1TokenAddress,
                    amountAtomic: amountAtomic
                )
            )
            guard activeOpID == opID else { return }
            preparedBridgeDeposit = res
            try await refreshSnapshot(using: eng, opID: opID)
        }
    }

    func claimBridgeDeposit(
        claimId: String,
        l1Finalized: Bool,
        l2MessageTreeIncluded: Bool,
        finalizeL2: Bool = false
    ) async {
        struct ClaimP: Encodable {
            let claimId: String
            let l1Finalized, l2MessageTreeIncluded, l2ClaimFinalized: Bool
        }
        await runAccountOp { eng, opID in
            try await OwnerAuth.authenticateForSigning(reason: "claim private Aztec bridge notes", bypassGrace: true)
            guard activeOpID == opID else { return }
            let _: AztecAck = try await eng.call(
                .ClaimBridgeDeposit,
                params: ClaimP(claimId: claimId, l1Finalized: l1Finalized, l2MessageTreeIncluded: l2MessageTreeIncluded, l2ClaimFinalized: finalizeL2)
            )
            guard activeOpID == opID else { return }
            try await refreshSnapshot(using: eng, opID: opID)
        }
    }

    func prepareWithdrawal(l1Recipient: String, amountAtomic: String, callerOnL1: String?) async {
        struct WithdrawP: Encodable {
            let l1Recipient, amountAtomic: String
            let callerOnL1: String?
        }
        await runAccountOp { eng, opID in
            guard !needsReconcile else { throw Self.fail("reconcile_required", "Finish reconciliation before withdrawing.") }
            let cleanedCaller = callerOnL1?.trimmingCharacters(in: .whitespacesAndNewlines)
            let res: AztecPreparedWithdrawal = try await eng.call(
                .PrepareWithdrawal,
                params: WithdrawP(
                    l1Recipient: l1Recipient.trimmingCharacters(in: .whitespacesAndNewlines),
                    amountAtomic: amountAtomic,
                    callerOnL1: (cleanedCaller?.isEmpty == false) ? cleanedCaller : nil
                )
            )
            guard activeOpID == opID else { return }
            preparedWithdrawal = res
        }
    }

    func revokeAuthWit(_ authwitId: String) async {
        struct RevokeP: Encodable { let authwitId: String }
        await runAccountOp { eng, opID in
            try await OwnerAuth.authenticateForSigning(reason: "revoke Aztec app permission", bypassGrace: true)
            guard activeOpID == opID else { return }
            let _: AztecAuthWitGrant = try await eng.call(.RevokeAuthWit, params: RevokeP(authwitId: authwitId))
            try await refreshSnapshot(using: eng, opID: opID)
        }
    }

    func exportEncryptedBackup(passphrase: String) async {
        struct ExportP: Encodable { let passphrase: String }
        await runAccountOp { eng, opID in
            guard account != nil else { return }
            guard passphrase.count >= Self.minBackupPassphraseLength else {
                throw Self.fail("recovery_error", "Backup passphrase must be at least \(Self.minBackupPassphraseLength) characters.")
            }
            try await OwnerAuth.authenticateForSigning(reason: "export encrypted Aztec recovery backup", bypassGrace: true)
            guard activeOpID == opID else { return }
            let backup: AztecExportedBackup = try await eng.call(.ExportBackup, params: ExportP(passphrase: passphrase))
            guard activeOpID == opID else { return }
            exportedBackup = backup
        }
    }

    func restoreEncryptedBackup(envelopeBase64: String, passphrase: String) async {
        await runBusy { opID in
            let dbURL = custodyDatabaseURL
            let activeNet = network
            guard account == nil, !hasWallet, !FileManager.default.fileExists(atPath: dbURL.path) else {
                throw Self.fail("account_already_open", "An Aztec account already exists on \(activeNet.title).")
            }
            let cleanedEnvelope = envelopeBase64.components(separatedBy: .whitespacesAndNewlines).joined()
            guard !cleanedEnvelope.isEmpty else { throw Self.fail("recovery_error", "Paste an encrypted .cloakaztec backup.") }
            guard cleanedEnvelope.utf8.count <= Self.maxBackupEnvelopeBytes else {
                throw Self.fail("recovery_error", "Backup exceeds the 64 KiB limit.")
            }
            guard passphrase.count >= Self.minBackupPassphraseLength else {
                throw Self.fail("recovery_error", "Backup passphrase must be at least \(Self.minBackupPassphraseLength) characters.")
            }
            try Self.validateRestoreEnvelopeHeader(cleanedEnvelope, expectedNetwork: activeNet)
            try await OwnerAuth.authenticateForSigning(reason: "restore Aztec Private recovery backup", bypassGrace: true)
            try await establishAccountSession(opID: opID, cleanupIfNew: true, createdWalletId: nil) { eng, dbPath, dbKey in
                try await eng.restoreBackup(dbPath: dbPath, dbKeyHex: dbKey, envelopeBase64: cleanedEnvelope, passphrase: passphrase)
            }
        }
    }

    private func establishAccountSession(
        opID: UUID,
        cleanupIfNew: Bool,
        createdWalletId: String?,
        _ open: (AztecWalletEngine, String, String) async throws -> AztecAccountSummary
    ) async throws {
        guard activeOpID == opID else { return }
        let dbURL = custodyDatabaseURL
        let activeNet = network
        let keyExistedBefore = (try? vault.exists(network: activeNet)) ?? false
        let eng = try await startEngine(opID: opID)
        do {
            let dbKey = try vault.ensureDBKeyHex(network: activeNet)
            let summary = try await open(eng, dbURL.path, dbKey)
            guard activeOpID == opID else { return }
            account = summary
            hasWallet = true
            verifyLocalP256Key(for: summary, network: activeNet)
            try await refreshSnapshot(using: eng, opID: opID)
            idleMonitor.touchActivity()
        } catch {
            let dbSize = (try? FileManager.default.attributesOfItem(atPath: dbURL.path)[.size] as? Int64) ?? 0
            if cleanupIfNew && !keyExistedBefore && dbSize == 0 {
                try? FileManager.default.removeItem(at: dbURL)
                try? vault.delete(network: activeNet, walletId: createdWalletId)
            }
            if engine === eng { engine = nil }
            await eng.stop()
            refreshLocalPresence()
            throw error
        }
    }

    private func verifyLocalP256Key(for summary: AztecAccountSummary, network activeNet: AztecNetwork) {
        guard summary.accountType == AztecAccountType.ecdsaR1SecureEnclave.rawValue else {
            p256HardwareBacked = false
            p256LocalKeyMissing = false
            return
        }
        let check = vault.inspectP256Key(
            network: activeNet,
            walletId: summary.walletId,
            expectedPublicKeyHex: summary.p256PublicKeyHex
        )
        p256HardwareBacked = check.present && check.matches && check.hardwareBacked
        p256LocalKeyMissing = !(check.present && check.matches)
    }

    func approveAndSendPending() async {
        struct SubP: Encodable { let txHash, nodeRpcUrl: String }
        guard online, !busy, !proving, let eng = engine, let prepared = pendingReview else { return }
        if p256LocalKeyMissing {
            lastError = "Hardware P-256 signing key is not on this Mac. This restored account is read-only."
            return
        }
        let gen = sessionGen
        let epoch = routeEpoch
        let opID = UUID()
        activeOpID = opID
        lastError = nil
        proving = true
        provingStageLabel = "Verifying Touch ID…"
        defer {
            if activeOpID == opID {
                activeOpID = nil
                proving = false
                provingStageLabel = nil
            }
        }
        var signedPersisted = false
        do {
            idleMonitor.touchActivity()
            try await OwnerAuth.authenticateForSigning(reason: "authorize Aztec private transfer", bypassGrace: true)
            guard sessionGen == gen, routeEpoch == epoch, online else { throw AztecWalletError.stopped }
            provingStageLabel = balances?.proverActive == true
                ? "Simulating & generating Apple Silicon proof…"
                : "Checking local Aztec prover runtime…"
            let signed = try await eng.authorizeAndSign(
                reviewId: prepared.reviewId,
                proposalDigest: prepared.proposalDigest,
                requireLiveProof: true
            )
            guard sessionGen == gen else { return }
            signedPersisted = true
            if let ms = signed.provingDurationMs, ms > 0 {
                let secs = String(format: "%.1fs", Double(ms) / 1_000.0)
                lastProvingSummary = "Proved locally in \(secs) · \(signed.proverEngine ?? "native_bb")"
            } else {
                lastProvingSummary = nil
            }
            pendingReview = nil
            inspectedRequest = nil
            provingStageLabel = "Sending over Tor…"
            let submitted: AztecSubmitResult = try await eng.call(
                .Submit,
                params: SubP(txHash: signed.txHash, nodeRpcUrl: network.defaultNodeURL)
            )
            try await refreshSnapshot(using: eng, opID: opID)
            guard sessionGen == gen else { return }
            if !submitted.outcomeUnknown.isEmpty {
                lastError = "Transfer status could not be confirmed; reconcile before sending again."
            }
        } catch {
            if signedPersisted && sessionGen == gen {
                try? await refreshSnapshot(using: eng, opID: opID)
            }
            if sessionGen == gen {
                if case .worker(let code, _) = error as? AztecWalletError,
                   code == "StaleReview" || code == "AuthorizationFailed" || code == "PersistenceFailed" {
                    pendingReview = nil
                }
                lastError = error.localizedDescription
            }
        }
    }

    private func refreshSnapshot(using eng: AztecWalletEngine, opID: UUID) async throws {
        let snap: AztecBalancesSnapshot = try await eng.call(.Balances, params: AztecWalletEngine.EmptyParams())
        let grants = try? await eng.call(.ListAuthWits, params: AztecWalletEngine.EmptyParams()) as AztecAuthWitListResult
        guard activeOpID == opID else { return }
        balances = snap
        if let grants { authWits = grants.authWits }
    }

    private nonisolated static func validateRestoreEnvelopeHeader(_ base64: String, expectedNetwork: AztecNetwork) throws {
        guard let decoded = Data(base64Encoded: base64) else {
            throw AztecWalletError.worker(code: "recovery_error", message: "Backup is not valid base64.")
        }
        let header: AztecRecoveryEnvelopeHeader
        do {
            header = try JSONDecoder().decode(AztecRecoveryEnvelopeHeader.self, from: decoded)
        } catch {
            throw AztecWalletError.worker(code: "recovery_error", message: "Backup is not a valid .cloakaztec file.")
        }
        guard header.format == expectedRecoveryFormat else {
            throw AztecWalletError.worker(code: "recovery_error", message: "Unexpected recovery format '\(header.format)'.")
        }
        guard header.version == expectedRecoveryVersion else {
            throw AztecWalletError.worker(code: "recovery_error", message: "Unsupported recovery version \(header.version).")
        }
        let envNetwork = header.metadata.network.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if envNetwork == "mainnet" && !AztecNetwork.isMainnetEnabled { throw AztecWalletError.mainnetDisabled }
        guard envNetwork == expectedNetwork.rawValue else {
            throw AztecWalletError.worker(
                code: "network_mismatch",
                message: "Backup targets Aztec '\(envNetwork)'. Switch network first before restoring."
            )
        }
    }

    private func runBusy(_ work: (UUID) async throws -> Void) async {
        guard !busy, !proving else { return }
        let opID = UUID()
        activeOpID = opID
        lastError = nil
        busy = true
        defer {
            if activeOpID == opID {
                activeOpID = nil
                busy = false
            }
        }
        do {
            try await work(opID)
        } catch {
            if activeOpID == opID { lastError = error.localizedDescription }
        }
    }

    private func resolvedHelperBinary() throws -> (url: URL, sha256: String) {
        if let pin = Launch.supervisor.manifest.pin(for: .aztecHelper) {
            let url = Launch.layout.url(pin)
            if FileManager.default.isReadableFile(atPath: url.path) { return (url, pin.sha256) }
        }
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        if let raw = env["CLOAK_AZTEC_HELPER_BIN"]?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
            let url = URL(filePath: raw)
            let pin = env["CLOAK_AZTEC_HELPER_SHA256"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            guard FileManager.default.isReadableFile(atPath: url.path) else { throw AztecWalletError.packNotInstalled }
            guard pin.count == 64, pin.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
                throw AztecWalletError.pinVerificationFailed("64-char hex CLOAK_AZTEC_HELPER_SHA256 required")
            }
            return (url, pin)
        }
        #endif
        throw AztecWalletError.packNotInstalled
    }

    private func startEngine(opID: UUID) async throws -> AztecWalletEngine {
        if let existing = engine, await existing.isRunning {
            guard activeOpID == opID else { throw AztecWalletError.stopped }
            return existing
        }
        guard activeOpID == opID else { throw AztecWalletError.stopped }
        let (binURL, sha256) = try resolvedHelperBinary()
        let transport = try AztecTransport.sandboxed(
            binaryURL: binURL, expectedSHA256: sha256, dataDirectory: dataDirectory
        )
        guard activeOpID == opID else {
            await transport.stop()
            throw AztecWalletError.stopped
        }
        sessionGen += 1
        let expectedGen = sessionGen
        let activeNet = network
        let eng = try AztecWalletEngine(
            transport: transport, network: activeNet,
            sessionGeneration: expectedGen, routeEpoch: routeEpoch,
            broker: { [weak self] req in
                await Self.executeBrokerRequest(req, wallet: self, network: activeNet, expectedGen: expectedGen)
            },
            beforeProving: {
                await MainActor.run {
                    if Launch.supervisor.loadedLocalModel != nil { Launch.supervisor.unloadLocalModels() }
                }
            }
        )
        engine = eng
        return eng
    }

    private func brokerDecision(expectedGen: UInt64) -> ShieldedWalletTransportDecision? {
        guard sessionGen == expectedGen else { return nil }
        return transportDecision
    }

    private func brokerTorTransport(expectedGen: UInt64) async throws -> PackDownloadTransport? {
        guard sessionGen == expectedGen else { return nil }
        return try await runtimePackTransport()
    }

    private func registerBrokerSessionCleanup(
        expectedGen: UInt64,
        cleanup: @escaping @Sendable () -> Void
    ) -> (@Sendable () -> Void)? {
        guard sessionGen == expectedGen else {
            cleanup()
            return nil
        }
        return registerActiveSessionCleanup(cleanup)
    }

    private nonisolated static func executeBrokerRequest(
        _ req: AztecBrokerRequest,
        wallet: AztecWallet?,
        network: AztecNetwork,
        expectedGen: UInt64
    ) async -> AztecBrokerReply {
        guard AztecBrokerRequest.allowedMethods.contains(req.method.uppercased()) else {
            return .failure(id: req.id, code: "disallowed_method", message: "Disallowed broker HTTP method.")
        }
        do {
            guard let decision = await wallet?.brokerDecision(expectedGen: expectedGen) else {
                return .failure(id: req.id, code: "stopped", message: "Aztec wallet locked.")
            }
            guard decision != .offline else {
                return .failure(id: req.id, code: "offline", message: AztecWalletError.offline.localizedDescription)
            }
            guard let url = AztecBrokerPolicy.allowsBrokerURL(req.url, network: network, decision: decision) else {
                return .failure(id: req.id, code: "invalid_url", message: "Blocked disallowed Aztec broker URL.")
            }
            let session: URLSession
            let rawCleanup: @Sendable () -> Void
            if network == .sandbox && url.scheme?.lowercased() == "http" && url.host?.lowercased() == "127.0.0.1" {
                let localSession = AztecBrokerHTTP.makeSandboxLoopbackSession()
                session = localSession
                rawCleanup = { localSession.invalidateAndCancel() }
            } else {
                guard let torRoute = try await wallet?.brokerTorTransport(expectedGen: expectedGen) else {
                    return .failure(id: req.id, code: "stopped", message: "Aztec wallet locked.")
                }
                guard case .torUnixSocket = torRoute else {
                    return .failure(id: req.id, code: "offline", message: AztecWalletError.offline.localizedDescription)
                }
                let built = try await RuntimePackManager.makeSessionAsync(
                    for: torRoute, delegate: CloakNoRedirectDelegate.shared
                )
                session = built.session
                rawCleanup = built.cleanup
            }
            guard let cleanup = await wallet?.registerBrokerSessionCleanup(
                expectedGen: expectedGen,
                cleanup: rawCleanup
            ) else {
                return .failure(id: req.id, code: "stopped", message: "Aztec wallet locked.")
            }
            defer { cleanup() }
            return await AztecBrokerHTTP.perform(req, url: url, session: session)
        } catch {
            return .failure(id: req.id, code: "broker_http_error", message: error.localizedDescription)
        }
    }
}
