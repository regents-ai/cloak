import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Security

enum ZamaWorkspaceTab: String, CaseIterable, Identifiable, Sendable {
    case assets = "Assets"
    case access = "Access"
    case activity = "Activity"
    var id: Self { self }
}

struct ZamaEgressDTO: Codable, Equatable, Sendable {
    let allowed: Bool
    let useTor: Bool
    let code: String
    let reason: String?
    let identityPrivacyCaveat: String
    let telemetryDisabled: Bool
}

struct ZamaCuratedAssetDTO: Codable, Equatable, Identifiable, Sendable {
    let assetId: String
    let displayName: String
    let confidentialSymbol: String
    let underlyingSymbol: String
    let underlyingAddress: String
    let decimals: UInt8
    let network: String
    let verifiedWrapperAddress: String?
    let verificationStatus: String
    var id: String { assetId }
}

struct ZamaDeploymentDTO: Codable, Equatable, Sendable {
    let network: String
    let chainId: UInt64
    let registrySource: String
    let wrapperRegistryAddress: String?
    let aclContractAddress: String?
    let decryptionVerifyingContract: String?
    let defaultChainRpcUrl: String
    let defaultFheRpcUrl: String
    let defaultRelayerUrl: String
    let requiresRelayerApiKey: Bool
    let telemetryMode: String
    let curatedAssets: [ZamaCuratedAssetDTO]
}

struct ZamaObserverPolicyDTO: Codable, Equatable, Sendable {
    let state: String
    let observerAddress: String?
    let checkedAtBlock: UInt64?
    let checkedAtRfc3339: String?
    let reason: String?
    let holderRevocable: Bool

    var summaryText: String {
        switch state {
        case "noneDetected":
            if let blk = checkedAtBlock {
                return "No wrapper observer detected (block \(blk))"
            }
            return "No wrapper observer detected"
        case "appointed":
            return "Wrapper-appointed observer \(observerAddress ?? "unknown") (managed by token owner)"
        default:
            return "Unknown (\(reason ?? "onchain observer check unavailable"))"
        }
    }
}

struct ZamaVerifiedWrapperDTO: Codable, Equatable, Identifiable, Sendable {
    let network: String
    let underlyingAddress: String
    let wrapperAddress: String
    let verificationStatus: String
    let observerPolicy: ZamaObserverPolicyDTO
    let checkedAt: String
    var id: String { "\(network):\(underlyingAddress.lowercased())" }
}

struct ZamaDecryptionScopeDTO: Codable, Equatable, Sendable {
    let kind: String
    let wrapperAddress: String?
    var displayLabel: String {
        kind == "wildcardAllContracts"
            ? "All confidential token contracts (wildcard)"
            : (wrapperAddress ?? "Specific token wrapper")
    }
}

struct ZamaDecryptionGrantDTO: Codable, Equatable, Identifiable, Sendable {
    let grantId: String
    let delegateAddress: String
    let label: String
    let scope: ZamaDecryptionScopeDTO
    let expiresAtUnix: Int64?
    let status: String
    let holderRevocable: Bool
    var id: String { grantId }
}

struct ZamaOperatorGrantDTO: Codable, Equatable, Identifiable, Sendable {
    let grantId: String
    let operatorAddress: String
    let label: String
    let wrapperAddress: String
    let validUntilUnix: Int64
    let status: String
    let holderRevocable: Bool
    let budgetCapCaveat: String
    var id: String { grantId }
}

struct ZamaAgentBalanceGrantDTO: Codable, Equatable, Identifiable, Sendable {
    let grantId: String
    let callerLabel: String
    let network: String
    let wrapperAddress: String
    let grantedAt: String
    let expiresAt: String
    let revoked: Bool
    var id: String { grantId }
}

struct ZamaDisclosureDTO: Codable, Equatable, Sendable {
    let amountVisibility: String
    let tokenObservers: String
    let publicInformation: String
    let encryptedAmountSigningCaveat: String
}

struct ZamaOperationDTO: Codable, Equatable, Identifiable, Sendable {
    let opId: String
    let network: String
    let kind: String
    let phase: String
    let assetSymbol: String
    let wrapperAddress: String
    let underlyingToken: String?
    let recipient: String?
    let publicTransitionAmountAtomic: String?
    let txHash: String?
    let unwrapRequestId: String?
    let burntAmountHandle: String?
    let finalizeTxHash: String?
    let approvalBindingDigest: String?
    let needsReconcileOnReopen: Bool
    let note: String?
    let errorMessage: String?
    let createdAt: String
    let updatedAt: String
    var id: String { opId }

    var kindTitle: String {
        switch kind {
        case "makeConfidential": "Make confidential (Shield)"
        case "confidentialTransfer": "Send confidentially"
        case "convertToPublic": "Convert to public (Unshield)"
        case "grantDecryption": "Allow viewer"
        case "revokeDecryption": "Revoke viewer"
        case "setOperator": "Allow spender"
        case "revokeOperator": "Revoke spender"
        default: kind
        }
    }

    var phaseTitle: String {
        switch phase {
        case "preparing": "Preparing"
        case "awaitingApproval": "Awaiting approval"
        case "submitted": "Submitted"
        case "confirming": "Confirming"
        case "waitingForFinalization": "Waiting for finalization"
        case "readyToFinish": "Ready to finish"
        case "complete": "Complete"
        case "failed": "Failed"
        case "cancelled": "Cancelled"
        case "expired": "Expired"
        default: phase
        }
    }
}

struct ZamaAgentProposalDTO: Codable, Equatable, Identifiable, Sendable {
    let proposalId: String
    let batchId: String?
    let batchLabel: String?
    let network: String
    let assetSymbol: String
    let wrapperAddress: String
    let recipient: String
    let amountAtomic: String
    let maxFeeWei: String
    let maxCostMicroUsd: UInt64
    let proposedBy: String
    let rationale: String
    let status: String
    let policyEpoch: UInt64
    let postureHash: String
    let stepADigest: String
    let stepBDigest: String
    let disclosure: ZamaDisclosureDTO
    let createdAt: String
    let expiresAt: String
    var id: String { proposalId }
}

struct ZamaJournalDTO: Codable, Equatable, Sendable {
    let schemaVersion: UInt32
    let verifiedWrappers: [ZamaVerifiedWrapperDTO]
    let decryptionGrants: [ZamaDecryptionGrantDTO]
    let operatorGrants: [ZamaOperatorGrantDTO]
    let agentBalanceGrants: [ZamaAgentBalanceGrantDTO]
    let operations: [ZamaOperationDTO]
    let proposals: [ZamaAgentProposalDTO]
}

struct ZamaStatusDTO: Codable, Equatable, Sendable {
    let egress: ZamaEgressDTO
    let deployment: ZamaDeploymentDTO
    let journal: ZamaJournalDTO
    let mainnetAudited: Bool
}

struct ZamaApprovalBindingDTO: Codable, Equatable, Sendable {
    let schemaVersion: UInt32
    let approvalId: String
    let operationKind: String
    let stage: String
    let destination: String
    let artifactOrArgsSha256: String
    let maxCostMicroUsd: UInt64
    let currency: String
    let expiresAtRfc3339: String
    let policyEpoch: UInt64
    let postureHash: String
    let challengeNonce: String
    let approvingPrincipalId: String
    let approvingDeviceId: String
}

struct ZamaRevealedBalance: Equatable, Sendable {
    let wrapperAddress: String
    let clearAmountAtomic: String
    let ciphertextHandle: String
    let revealedAt: String
}

struct ZamaPreparedTxDTO: Codable, Equatable, Sendable {
    let to: String
    let data: String
    let value: String
    let chainId: UInt64
    let step: String
}

struct ZamaPendingApprovalReview: Equatable, Identifiable, Sendable {
    let id = UUID()
    let title: String
    let kind: String
    let stage: String
    let assetSymbol: String
    let decimals: UInt8
    let wrapperAddress: String
    let underlyingToken: String?
    let recipient: String
    let amountAtomic: String
    let maxFeeWei: String
    let preparedTxDigest: String
    let preparedTxs: [ZamaPreparedTxDTO]
    let binding: ZamaApprovalBindingDTO
    let unwrapRequestId: String?
    let burntAmountHandle: String?
    let existingOpId: String?
    let sourceProposalId: String?
    let operatorLabel: String?
    let operatorValidUntilUnix: Int64?
    let operatorGrantId: String?
    let disclosure: ZamaDisclosureDTO
}

enum ZamaAmountFormatter {
    static func format(atomic: String, decimals: UInt8, symbol: String) -> String {
        let digits = atomic.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !digits.isEmpty, digits.allSatisfy(\.isNumber) else { return "\(atomic) \(symbol)" }
        let d = Int(decimals)
        if d == 0 { return "\(digits) \(symbol)" }
        let padded = digits.count <= d ? String(repeating: "0", count: d - digits.count + 1) + digits : digits
        let splitIdx = padded.index(padded.endIndex, offsetBy: -d)
        let whole = String(padded[..<splitIdx]).drop(while: { $0 == "0" })
        let wholeStr = whole.isEmpty ? "0" : String(whole)
        let frac = String(padded[splitIdx...]).replacingOccurrences(of: "0+$", with: "", options: .regularExpression)
        return frac.isEmpty ? "\(wholeStr) \(symbol)" : "\(wholeStr).\(frac) \(symbol)"
    }

    static func parseDecimalToAtomic(_ input: String, decimals: UInt8) -> String? {
        AztecAmountFormatter.parseDecimalToAtomic(input, decimals: Int(decimals))
    }
}

/// Dev-gated `@MainActor` coordinator for `Private → Zama` (Sepolia preview, non-eager `ifInitialized`).
@MainActor @Observable
final class ZamaWallet {
    private static var _shared: ZamaWallet?
    static var ifInitialized: ZamaWallet? { _shared }
    static var shared: ZamaWallet {
        if let existing = _shared { return existing }
        let created = ZamaWallet()
        _shared = created
        return created
    }

    private(set) var network: ZamaNetwork = .sepolia
    private(set) var preferTor = true
    private(set) var accountAddress: String?
    private(set) var keychainSignerAddress: String?
    private(set) var hasRelayerApiKey = false
    private(set) var status: ZamaStatusDTO?
    /// Strictly volatile in-memory revealed balances (NEVER persisted to disk).
    private(set) var revealedBalances: [String: ZamaRevealedBalance] = [:]
    private(set) var pendingReview: ZamaPendingApprovalReview?
    private(set) var busy = false
    private(set) var signing = false
    private(set) var torBootstrapping = false
    private(set) var cachedDebugWorkerReady = false
    private(set) var lockGeneration: UInt64 = 0
    var lastError: String?
    var lastAttentionNotice: String?

    @ObservationIgnored private let keychain = ZamaKeychainVault()
    @ObservationIgnored private let torLauncher = SingleFlightTorLauncher()
    @ObservationIgnored private let ownerPrincipalID = UUID()
    @ObservationIgnored private var engine: ZamaWalletEngine?
    @ObservationIgnored private var sessionGen: UInt64 = 0
    @ObservationIgnored private var decryptAuthorizedSession: (gen: UInt64, wrapper: String)?
    @ObservationIgnored private var activeOpID: UUID?
    @ObservationIgnored private lazy var idleMonitor = PrivateWalletIdleSleepMonitor { [weak self] _ in
        self?.lock()
    }

    private init() {
        refreshLocalPresence()
    }

    var securityProfile: SecurityProfile { AppSettings.standard.effectiveSecurityProfile }
    var offlineSessionEnforced: Bool { AppSettings.standard.offlineSessionEnforced }
    var torPID: pid_t? { torLauncher.pid }

    var liveTorSocketPath: String? {
        if let s = Launch.supervisor.torSocket, !s.isEmpty { return s }
        return torLauncher.isRunning ? torLauncher.running?.socketPath : nil
    }

    var torAvailable: Bool {
        !preferTor || liveTorSocketPath != nil
    }

    var transportDecision: ZamaTransportDecision {
        ZamaBrokerPolicy.decide(
            profile: securityProfile,
            offlineSessionEnforced: offlineSessionEnforced,
            preferTor: preferTor,
            torAvailable: torAvailable,
            network: network,
            hasRelayerApiKey: hasRelayerApiKey
        )
    }

    var liveAllowed: Bool { transportDecision.isAllowed }
    var hasKeychainSigner: Bool { keychainSignerAddress != nil }
    var activeAccountUsesKeychainSigner: Bool {
        guard let signerAddr = keychainSignerAddress, let active = accountAddress else { return false }
        return signerAddr.caseInsensitiveCompare(active) == .orderedSame
    }

    var hasLocalWorkerRuntime: Bool {
        if Launch.supervisor.manifest.pack(.zama) != nil {
            return Launch.supervisor.runtimePacks.state(for: .zama).isReady
        }
        return cachedDebugWorkerReady
    }

    var pendingProposals: [ZamaAgentProposalDTO] {
        (status?.journal.proposals ?? []).filter {
            $0.network == network.rawValue && $0.status == "pendingOwnerApproval"
        }
    }

    var operations: [ZamaOperationDTO] {
        (status?.journal.operations ?? []).filter { $0.network == network.rawValue }
    }

    func verifiedWrapper(for underlyingAddress: String) -> ZamaVerifiedWrapperDTO? {
        status?.journal.verifiedWrappers.first {
            $0.network == network.rawValue
                && $0.underlyingAddress.caseInsensitiveCompare(underlyingAddress) == .orderedSame
        }
    }

    func activeDecryptionGrants() -> [ZamaDecryptionGrantDTO] {
        let nowUnix = Int64(Date().timeIntervalSince1970)
        return (status?.journal.decryptionGrants ?? []).filter {
            $0.status == "active" && ($0.expiresAtUnix ?? Int64.max) > nowUnix
        }
    }

    func activeOperatorGrants() -> [ZamaOperatorGrantDTO] {
        let nowUnix = Int64(Date().timeIntervalSince1970)
        return (status?.journal.operatorGrants ?? []).filter {
            $0.status == "active" && $0.validUntilUnix > nowUnix
        }
    }

    func activeAgentBalanceGrants() -> [ZamaAgentBalanceGrantDTO] {
        (status?.journal.agentBalanceGrants ?? []).filter { $0.network == network.rawValue && !$0.revoked }
    }

    func refreshLocalPresence() {
        hasRelayerApiKey = (try? keychain.hasRelayerApiKey(network: network)) ?? false
        cachedDebugWorkerReady = (try? resolvedWorkerBinaries()) != nil
    }

    func selectNetwork(_ next: ZamaNetwork) {
        guard next != network, ZamaNetwork.availableNetworks.contains(next) else { return }
        network = next
        lock()
        lastError = nil
        lastAttentionNotice = nil
        refreshLocalPresence()
        Task { await refreshStatus() }
    }

    func setPreferTor(_ enabled: Bool) {
        guard enabled != preferTor else { return }
        preferTor = enabled
        lock()
        Task { await refreshStatus() }
    }

    func clearPendingReview() {
        guard !signing else { return }
        pendingReview = nil
    }

    func hideRevealedBalances() {
        revealedBalances.removeAll()
        ShieldedWalletClipboard.shared.clearNowIfOwned()
    }

    func securityProfileChanged() {
        lock()
        Task { await refreshStatus() }
    }

    func stopForQuit() { lock() }

    func lock() {
        sessionGen += 1
        lockGeneration += 1
        decryptAuthorizedSession = nil
        activeOpID = nil
        idleMonitor.cancelTimer()
        torBootstrapping = false
        signing = false
        busy = false
        pendingReview = nil
        revealedBalances.removeAll()
        ShieldedWalletClipboard.shared.clearNowIfOwned()
        if let eng = engine {
            engine = nil
            struct LockAck: Decodable, Sendable {
                let locked: Bool
                let cachedEntries: Int
            }
            Task {
                let _: LockAck? = try? await eng.call("lock_session", params: ZamaWalletEngine.EmptyParams())
                await eng.stop()
            }
        }
        torLauncher.stop()
    }

    func saveRelayerApiKey(_ rawKey: String) {
        do {
            try keychain.saveRelayerApiKey(rawKey, network: network)
            refreshLocalPresence()
            lastError = nil
            lastAttentionNotice = hasRelayerApiKey
                ? "Saved relayer API key in macOS Keychain (host-injected only for verified relayer requests)."
                : "Removed stored relayer API key."
            Task { await refreshStatus() }
        } catch {
            lastError = error.localizedDescription
        }
    }

    func setAccountAddress(_ raw: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x"),
              trimmed.count == 42,
              trimmed.dropFirst(2).allSatisfy({ $0.isASCII && $0.isHexDigit }),
              trimmed.dropFirst(2).contains(where: { $0 != "0" }) else {
            lastError = "Enter a valid non-zero EVM account address (0x + 40 hex chars)."
            return
        }
        accountAddress = trimmed
        lastError = nil
        idleMonitor.touchActivity()
    }

    func createCloakSignerWallet() async {
        await runBusy { _ in
            let addr = try await ZamaWalletKeychain.provision(.create)
            keychainSignerAddress = addr
            accountAddress = addr
            lastAttentionNotice = "Created local Cloak Zama EVM signing wallet in macOS Keychain."
            idleMonitor.touchActivity()
        }
    }

    func importCloakSignerWallet(_ rawPrivateKeyHex: String) async {
        await runBusy { _ in
            let addr = try await ZamaWalletKeychain.provision(.importHex(rawPrivateKeyHex))
            keychainSignerAddress = addr
            accountAddress = addr
            lastAttentionNotice = "Imported local Cloak Zama EVM signing wallet in macOS Keychain."
            idleMonitor.touchActivity()
        }
    }

    func useKeychainSignerAccount() {
        guard let addr = keychainSignerAddress else { return }
        accountAddress = addr
        lastError = nil
        idleMonitor.touchActivity()
    }

    func startTorIfNeeded() async {
        await runBusy { _ in
            guard securityProfile == .privateCloud, !offlineSessionEnforced else {
                throw ZamaWalletError.policyBlocked(
                    transportDecision.reasonMessage ?? "Switch Connections to All modes to start Tor for Zama."
                )
            }
            _ = try await runtimePackTransport()
            await refreshStatus()
        }
    }

    func runtimePackTransport() async throws -> PackDownloadTransport {
        guard securityProfile == .privateCloud, !offlineSessionEnforced else { return .offline }
        if !preferTor { return .direct }
        if let existing = Launch.supervisor.torSocket, !existing.isEmpty {
            return .torUnixSocket(path: existing)
        }
        let gen = sessionGen
        let tor = try await torLauncher.ensureRunning(
            dataDirectory: Places.support.appending(path: "Zama Wallet/tor"),
            onStart: { [weak self] in self?.torBootstrapping = true },
            stillValid: { [weak self] in
                guard let self else { return false }
                return self.securityProfile == .privateCloud
                    && !self.offlineSessionEnforced
                    && self.preferTor
                    && self.sessionGen == gen
            },
            onConnected: { [weak self] in self?.torBootstrapping = false },
            onError: { [weak self] _ in self?.torBootstrapping = false }
        )
        return .torUnixSocket(path: tor.socketPath)
    }

    func installRuntimePack() async {
        await runBusy { _ in
            let route = try await runtimePackTransport()
            guard route != .offline else {
                throw ZamaWalletError.policyBlocked(
                    transportDecision.reasonMessage ?? "Zama downloads are blocked under the current security posture."
                )
            }
            try await Launch.supervisor.runtimePacks.ensureInstalled(.zama, transport: route)
            refreshLocalPresence()
            await refreshStatus()
        }
    }

    func refreshStatus() async {
        struct StatusParams: Encodable, Sendable {
            let dataDir: String
            let network: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let preferTor: Bool
            let torSocksProxy: String?
            let hasUserRelayerApiKey: Bool
        }
        refreshLocalPresence()
        if let storedSigner = try? await ZamaWalletKeychain.address() {
            keychainSignerAddress = storedSigner
            if accountAddress == nil { accountAddress = storedSigner }
        }
        let params = StatusParams(
            dataDir: Launch.layout.support.path,
            network: network.rawValue,
            securityProfile: securityProfile.rawValue,
            offlineSessionEnforced: offlineSessionEnforced,
            preferTor: preferTor,
            torSocksProxy: preferTor ? liveTorSocketPath : nil,
            hasUserRelayerApiKey: hasRelayerApiKey
        )
        do {
            status = try await CloakFFI.invokeDetached("zama.status", params: params)
        } catch {
            lastError = error.localizedDescription
        }
    }

    private func verifiedAssetContext(
        for asset: ZamaCuratedAssetDTO
    ) throws -> (holder: String, verified: ZamaVerifiedWrapperDTO) {
        guard let holder = accountAddress else {
            throw ZamaWalletError.policyBlocked("Set your Cloak EVM account address first.")
        }
        guard let verified = verifiedWrapper(for: asset.underlyingAddress),
              verified.verificationStatus == "verifiedValid" else {
            throw ZamaWalletError.policyBlocked("Check this token in the official Zama registry first.")
        }
        return (holder, verified)
    }

    private func pinnedEndpoints() -> [String: String] {
        guard let dep = status?.deployment else { return network.defaultPinnedEndpoints }
        return [
            "zama_chain_rpc": dep.defaultChainRpcUrl,
            "zama_fhe_rpc": dep.defaultFheRpcUrl,
            "zama_relayer": dep.defaultRelayerUrl,
        ]
    }

    func verifyWrapper(for asset: ZamaCuratedAssetDTO) async {
        struct VerifyP: Encodable, Sendable {
            let network: String
            let underlyingToken: String
            let accountAddress: String?
            let chainRpcUrl: String
            let fheRpcUrl: String
            let wrapperRegistryAddress: String?
        }
        struct VerifyR: Decodable, Sendable {
            let wrapperAddress: String?
            let isValid: Bool
            let verificationStatus: String
            let observerPolicy: ZamaObserverPolicyDTO
        }
        struct PersistP: Encodable, Sendable {
            let dataDir: String
            let network: String
            let underlyingToken: String
            let registryIsValid: Bool
            let returnedWrapper: String?
            let observerPolicy: ZamaObserverPolicyDTO
        }
        struct PersistR: Decodable, Sendable { let verificationStatus: String }
        await runBusy { opID in
            try ensureLiveAllowed()
            let eng = try await startEngine()
            let eps = pinnedEndpoints()
            let reply: VerifyR = try await eng.call(
                "verify_wrapper",
                params: VerifyP(
                    network: network.rawValue,
                    underlyingToken: asset.underlyingAddress,
                    accountAddress: accountAddress,
                    chainRpcUrl: eps["zama_chain_rpc"] ?? network.defaultChainRpcURL,
                    fheRpcUrl: eps["zama_fhe_rpc"] ?? network.defaultFheRpcURL,
                    wrapperRegistryAddress: status?.deployment.wrapperRegistryAddress ?? network.wrapperRegistryAddress
                )
            )
            guard activeOpID == opID else { return }
            let _: PersistR = try await CloakFFI.invokeDetached(
                "zama.verify_wrapper_result",
                params: PersistP(
                    dataDir: Launch.layout.support.path,
                    network: network.rawValue,
                    underlyingToken: asset.underlyingAddress,
                    registryIsValid: reply.isValid,
                    returnedWrapper: reply.wrapperAddress,
                    observerPolicy: reply.observerPolicy
                )
            )
            await refreshStatus()
            if reply.verificationStatus == "revoked" {
                lastError = "Registry reports wrapper for \(asset.underlyingSymbol) is revoked — action blocked."
            } else {
                lastAttentionNotice = "Checked \(asset.confidentialSymbol) wrapper against official Zama registry."
            }
            idleMonitor.touchActivity()
        }
    }

    func revealBalance(for asset: ZamaCuratedAssetDTO) async {
        struct RevealP: Encodable, Sendable {
            let network: String
            let wrapperAddress: String
            let fheRpcUrl: String
            let relayerUrl: String
        }
        struct RevealR: Decodable, Sendable {
            let wrapperAddress: String
            let ciphertextHandle: String
            let clearAmountAtomic: String
            let revealedAt: String
        }
        await runBusy { opID in
            try ensureLiveAllowed()
            let (_, verified) = try verifiedAssetContext(for: asset)
            try await OwnerAuth.authenticateForSigning(
                reason: "authorize Zama confidential balance decryption session",
                bypassGrace: true
            )
            guard activeOpID == opID else { return }
            let eng = try await startEngine()
            let eps = pinnedEndpoints()
            decryptAuthorizedSession = (sessionGen, verified.wrapperAddress)
            defer { decryptAuthorizedSession = nil }
            let revealed: RevealR = try await eng.call(
                "reveal_balance",
                params: RevealP(
                    network: network.rawValue,
                    wrapperAddress: verified.wrapperAddress,
                    fheRpcUrl: eps["zama_fhe_rpc"] ?? network.defaultFheRpcURL,
                    relayerUrl: eps["zama_relayer"] ?? network.defaultRelayerURL
                )
            )
            guard activeOpID == opID else { return }
            revealedBalances[verified.wrapperAddress.lowercased()] = ZamaRevealedBalance(
                wrapperAddress: revealed.wrapperAddress,
                clearAmountAtomic: revealed.clearAmountAtomic,
                ciphertextHandle: revealed.ciphertextHandle,
                revealedAt: revealed.revealedAt
            )
            idleMonitor.touchActivity()
        }
    }

    private struct WorkerTransferP: Encodable, Sendable {
        let network: String
        let wrapperAddress: String
        let sender: String
        let recipient: String
        let amountAtomic: String
        let relayerUrl: String
        let fheRpcUrl: String
        let wrapperVerificationStatus: String
    }

    private struct ZamaIntentPayload: Encodable, Sendable {
        let network: String
        let kind: String
        let stage: String
        let wrapperAddress: String
        let recipientOrTarget: String
        let plaintextAmountAtomic: String
        let maxFeeWei: String
        let maxCostMicroUsd: UInt64
        let currency: String
        let preparedTxDigest: String
    }

    private struct ZamaGrantParams: Encodable, Sendable {
        let dataDir: String
        let action: String
        let network: String
        let targetAddress: String?
        let wrapperAddress: String?
        let label: String?
        let grantId: String?
        let expiresAtUnix: Int64?
        let broadcastTxHash: String?
    }

    private struct ZamaEmptyReply: Decodable, Sendable {}

    private func mintReviewBinding(
        kind: String,
        stage: String,
        assetSymbol: String,
        wrapperAddress: String,
        recipient: String,
        amountAtomic: String,
        maxFeeWei: String,
        preparedTxDigest: String,
        sourceProposalId: String?
    ) async throws -> ZamaApprovalBindingDTO {
        struct PrepP: Encodable, Sendable {
            let dataDir: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let preferTor: Bool
            let torSocksProxy: String?
            let hasUserRelayerApiKey: Bool
            let intent: ZamaIntentPayload
            let sourceProposalId: String?
            let approvingPrincipalId: String
            let approvingDeviceId: String
            let ttlSeconds: Int64
        }
        return try await CloakFFI.invokeDetached(
            "zama.prepare_approval_review",
            params: PrepP(
                dataDir: Launch.layout.support.path,
                securityProfile: securityProfile.rawValue,
                offlineSessionEnforced: offlineSessionEnforced,
                preferTor: preferTor,
                torSocksProxy: preferTor ? liveTorSocketPath : nil,
                hasUserRelayerApiKey: hasRelayerApiKey,
                intent: ZamaIntentPayload(
                    network: network.rawValue,
                    kind: kind,
                    stage: stage,
                    wrapperAddress: wrapperAddress,
                    recipientOrTarget: recipient,
                    plaintextAmountAtomic: amountAtomic,
                    maxFeeWei: maxFeeWei,
                    maxCostMicroUsd: 0,
                    currency: assetSymbol.uppercased(),
                    preparedTxDigest: preparedTxDigest
                ),
                sourceProposalId: sourceProposalId,
                approvingPrincipalId: ownerPrincipalID.uuidString,
                approvingDeviceId: "mac-local-touchid",
                ttlSeconds: 300
            )
        )
    }

    private func openPreparedReview(
        opID: UUID,
        title: String,
        kind: String,
        stage: String,
        assetSymbol: String,
        decimals: UInt8,
        wrapperAddress: String,
        underlyingToken: String?,
        recipient: String,
        amountAtomic: String,
        maxFeeWei: String = "5000000000000000",
        preparedTxDigest: String,
        preparedTxs: [ZamaPreparedTxDTO],
        unwrapRequestId: String? = nil,
        burntAmountHandle: String? = nil,
        existingOpId: String? = nil,
        sourceProposalId: String? = nil,
        operatorLabel: String? = nil,
        operatorValidUntilUnix: Int64? = nil,
        operatorGrantId: String? = nil,
        observer: ZamaObserverPolicyDTO,
        publicTransition: Bool
    ) async throws {
        guard let hostDigest = ZamaFeeBudget.computePreparedTxBundleDigest(
            preparedTxs.map { ($0.chainId, $0.to, $0.data, $0.value) }
        ) else {
            throw ZamaWalletError.unreadable
        }
        let binding = try await mintReviewBinding(
            kind: kind,
            stage: stage,
            assetSymbol: assetSymbol,
            wrapperAddress: wrapperAddress,
            recipient: recipient,
            amountAtomic: amountAtomic,
            maxFeeWei: maxFeeWei,
            preparedTxDigest: hostDigest,
            sourceProposalId: sourceProposalId
        )
        guard activeOpID == opID else { return }
        pendingReview = ZamaPendingApprovalReview(
            title: title,
            kind: kind,
            stage: stage,
            assetSymbol: assetSymbol,
            decimals: decimals,
            wrapperAddress: wrapperAddress,
            underlyingToken: underlyingToken,
            recipient: recipient,
            amountAtomic: amountAtomic,
            maxFeeWei: maxFeeWei,
            preparedTxDigest: hostDigest,
            preparedTxs: preparedTxs,
            binding: binding,
            unwrapRequestId: unwrapRequestId,
            burntAmountHandle: burntAmountHandle,
            existingOpId: existingOpId,
            sourceProposalId: sourceProposalId,
            operatorLabel: operatorLabel,
            operatorValidUntilUnix: operatorValidUntilUnix,
            operatorGrantId: operatorGrantId,
            disclosure: disclosureSummary(observer: observer, publicTransition: publicTransition)
        )
        idleMonitor.touchActivity()
    }

    private struct EmptyR: Decodable, Sendable {}

    private func runVerifiedAssetEngineOp(
        for asset: ZamaCuratedAssetDTO,
        _ work: (UUID, String, ZamaVerifiedWrapperDTO, ZamaWalletEngine, [String: String]) async throws -> Void
    ) async {
        await runBusy { opID in
            try ensureLiveAllowed()
            let (holder, verified) = try verifiedAssetContext(for: asset)
            let eng = try await startEngine()
            try await work(opID, holder, verified, eng, pinnedEndpoints())
        }
    }

    func prepareMakeConfidential(asset: ZamaCuratedAssetDTO, amountAtomic: String) async {
        struct WrapP: Encodable, Sendable {
            let network, underlyingToken, wrapperAddress, recipient, amountAtomic, wrapperVerificationStatus: String
        }
        struct WrapR: Decodable, Sendable {
            let transactions: [ZamaPreparedTxDTO]
            let preparedTxDigest: String
        }
        await runVerifiedAssetEngineOp(for: asset) { opID, holder, verified, eng, _ in
            let reply: WrapR = try await eng.call(
                "prepare_wrap",
                params: WrapP(
                    network: network.rawValue,
                    underlyingToken: asset.underlyingAddress,
                    wrapperAddress: verified.wrapperAddress,
                    recipient: holder,
                    amountAtomic: amountAtomic,
                    wrapperVerificationStatus: verified.verificationStatus
                )
            )
            try await openPreparedReview(
                opID: opID,
                title: "Make \(asset.underlyingSymbol) confidential",
                kind: "makeConfidential",
                stage: "execute",
                assetSymbol: asset.confidentialSymbol,
                decimals: asset.decimals,
                wrapperAddress: verified.wrapperAddress,
                underlyingToken: asset.underlyingAddress,
                recipient: holder,
                amountAtomic: amountAtomic,
                preparedTxDigest: reply.preparedTxDigest,
                preparedTxs: reply.transactions,
                observer: verified.observerPolicy,
                publicTransition: true
            )
        }
    }

    func prepareSend(
        asset: ZamaCuratedAssetDTO,
        recipient: String,
        amountAtomic: String,
        maxFeeWei: String,
        sourceProposalId: String? = nil
    ) async {
        struct SendR: Decodable, Sendable {
            let transaction: ZamaPreparedTxDTO
            let preparedTxDigest: String
        }
        await runVerifiedAssetEngineOp(for: asset) { opID, holder, verified, eng, eps in
            let reply: SendR = try await eng.call(
                "prepare_confidential_transfer",
                params: WorkerTransferP(
                    network: network.rawValue,
                    wrapperAddress: verified.wrapperAddress,
                    sender: holder,
                    recipient: recipient,
                    amountAtomic: amountAtomic,
                    relayerUrl: eps["zama_relayer"] ?? network.defaultRelayerURL,
                    fheRpcUrl: eps["zama_fhe_rpc"] ?? network.defaultFheRpcURL,
                    wrapperVerificationStatus: verified.verificationStatus
                )
            )
            try await openPreparedReview(
                opID: opID,
                title: "Send \(asset.confidentialSymbol) confidentially",
                kind: "confidentialTransfer",
                stage: "execute",
                assetSymbol: asset.confidentialSymbol,
                decimals: asset.decimals,
                wrapperAddress: verified.wrapperAddress,
                underlyingToken: asset.underlyingAddress,
                recipient: recipient,
                amountAtomic: amountAtomic,
                maxFeeWei: maxFeeWei,
                preparedTxDigest: reply.preparedTxDigest,
                preparedTxs: [reply.transaction],
                sourceProposalId: sourceProposalId,
                observer: verified.observerPolicy,
                publicTransition: false
            )
        }
    }

    func prepareConvertToPublic(asset: ZamaCuratedAssetDTO, amountAtomic: String) async {
        struct UnwrapR: Decodable, Sendable {
            let unwrapRequestId, burntAmountHandle, preparedTxDigest: String
            let transaction: ZamaPreparedTxDTO
        }
        await runVerifiedAssetEngineOp(for: asset) { opID, holder, verified, eng, eps in
            let reply: UnwrapR = try await eng.call(
                "prepare_unwrap",
                params: WorkerTransferP(
                    network: network.rawValue,
                    wrapperAddress: verified.wrapperAddress,
                    sender: holder,
                    recipient: holder,
                    amountAtomic: amountAtomic,
                    relayerUrl: eps["zama_relayer"] ?? network.defaultRelayerURL,
                    fheRpcUrl: eps["zama_fhe_rpc"] ?? network.defaultFheRpcURL,
                    wrapperVerificationStatus: verified.verificationStatus
                )
            )
            try await openPreparedReview(
                opID: opID,
                title: "Convert \(asset.confidentialSymbol) to public \(asset.underlyingSymbol)",
                kind: "convertToPublic",
                stage: "claimOrFund",
                assetSymbol: asset.confidentialSymbol,
                decimals: asset.decimals,
                wrapperAddress: verified.wrapperAddress,
                underlyingToken: asset.underlyingAddress,
                recipient: holder,
                amountAtomic: amountAtomic,
                preparedTxDigest: reply.preparedTxDigest,
                preparedTxs: [reply.transaction],
                unwrapRequestId: reply.unwrapRequestId,
                burntAmountHandle: reply.burntAmountHandle,
                observer: verified.observerPolicy,
                publicTransition: true
            )
        }
    }

    func prepareOperatorChange(
        wrapperAddress: String,
        operatorAddress: String,
        label: String,
        validUntilUnix: Int64,
        grantId: String? = nil
    ) async {
        await preparePermissionChange(
            isViewer: false,
            wrapperAddress: wrapperAddress,
            targetAddress: operatorAddress,
            label: label,
            expiresAtUnix: validUntilUnix,
            revoke: validUntilUnix == 0,
            grantId: grantId
        )
    }

    func prepareViewerChange(
        wrapperAddress: String,
        delegateAddress: String,
        label: String,
        expiresAtUnix: Int64,
        revoke: Bool,
        grantId: String? = nil
    ) async {
        await preparePermissionChange(
            isViewer: true,
            wrapperAddress: wrapperAddress,
            targetAddress: delegateAddress,
            label: label,
            expiresAtUnix: revoke ? 0 : expiresAtUnix,
            revoke: revoke,
            grantId: grantId
        )
    }

    private func preparePermissionChange(
        isViewer: Bool,
        wrapperAddress: String,
        targetAddress: String,
        label: String,
        expiresAtUnix: Int64,
        revoke: Bool,
        grantId: String?
    ) async {
        struct SetOpP: Encodable, Sendable {
            let network: String
            let wrapperAddress: String
            let operatorAddress: String
            let validUntilUnix: Int64
        }
        struct ViewerP: Encodable, Sendable {
            let network: String
            let wrapperAddress: String
            let delegateAddress: String
            let expirationDateUnix: Int64
            let revoke: Bool
            let aclContractAddress: String?
        }
        struct PermR: Decodable, Sendable {
            let kind: String
            let transaction: ZamaPreparedTxDTO
            let preparedTxDigest: String
        }
        await runBusy { opID in
            try ensureLiveAllowed()
            guard let verified = status?.journal.verifiedWrappers.first(where: {
                $0.network == network.rawValue
                    && $0.wrapperAddress.caseInsensitiveCompare(wrapperAddress) == .orderedSame
                    && $0.verificationStatus == "verifiedValid"
            }) else {
                let roleWord = isViewer ? "viewers" : "spenders"
                throw ZamaWalletError.policyBlocked("Check this token wrapper in Assets first before changing \(roleWord).")
            }
            let asset = status?.deployment.curatedAssets.first {
                $0.underlyingAddress.caseInsensitiveCompare(verified.underlyingAddress) == .orderedSame
            }
            let eng = try await startEngine()
            let reply: PermR
            if isViewer {
                reply = try await eng.call(
                    "prepare_delegated_decryption",
                    params: ViewerP(
                        network: network.rawValue,
                        wrapperAddress: verified.wrapperAddress,
                        delegateAddress: targetAddress,
                        expirationDateUnix: expiresAtUnix,
                        revoke: revoke,
                        aclContractAddress: status?.deployment.aclContractAddress
                    )
                )
            } else {
                reply = try await eng.call(
                    "prepare_set_operator",
                    params: SetOpP(
                        network: network.rawValue,
                        wrapperAddress: verified.wrapperAddress,
                        operatorAddress: targetAddress,
                        validUntilUnix: expiresAtUnix
                    )
                )
            }
            let roleTitle = isViewer ? "viewer" : "spender"
            try await openPreparedReview(
                opID: opID,
                title: revoke ? "Revoke \(roleTitle) (\(label))" : "Allow \(roleTitle) (\(label))",
                kind: reply.kind,
                stage: "execute",
                assetSymbol: asset?.confidentialSymbol ?? "cTOKEN",
                decimals: asset?.decimals ?? 6,
                wrapperAddress: verified.wrapperAddress,
                underlyingToken: verified.underlyingAddress,
                recipient: targetAddress,
                amountAtomic: "0",
                preparedTxDigest: reply.preparedTxDigest,
                preparedTxs: [reply.transaction],
                operatorLabel: label,
                operatorValidUntilUnix: expiresAtUnix,
                operatorGrantId: grantId,
                observer: verified.observerPolicy,
                publicTransition: false
            )
        }
    }

    /// Prepares an agent payment proposal through the verified wrapper & worker before opening review
    /// (NEVER treats `proposal.stepBDigest` as a prepared tx digest or skips wrapper verification).
    func reviewAgentProposal(_ proposal: ZamaAgentProposalDTO) async {
        guard let asset = status?.deployment.curatedAssets.first(where: {
            $0.confidentialSymbol.caseInsensitiveCompare(proposal.assetSymbol) == .orderedSame
        }) else {
            lastError = "Proposal asset \(proposal.assetSymbol) is not in the reviewed deployment list."
            return
        }
        await prepareSend(
            asset: asset,
            recipient: proposal.recipient,
            amountAtomic: proposal.amountAtomic,
            maxFeeWei: proposal.maxFeeWei,
            sourceProposalId: proposal.proposalId
        )
    }

    /// Authenticates with Touch ID, then signs & broadcasts on Sepolia through Cloak's host custody
    /// boundary + pinned broker when a Cloak Keychain signer is active (or stays honestly watch-only).
    func approvePendingReview() async {
        struct PreparedTxSpecP: Encodable, Sendable {
            let chainId: UInt64
            let to: String
            let data: String
            let value: String
        }
        struct SignP: Encodable, Sendable {
            let dataDir: String
            let securityProfile: String
            let offlineSessionEnforced: Bool
            let preferTor: Bool
            let torSocksProxy: String?
            let hasUserRelayerApiKey: Bool
            let binding: ZamaApprovalBindingDTO
            let intent: ZamaIntentPayload
            let sourceProposalId: String?
            let privateKeyHex: String
            let to: String
            let dataHex: String
            let valueWei: String
            let nonce: UInt64
            let gasLimit: UInt64
            let maxPriorityFeePerGasWei: String
            let maxFeePerGasWei: String
            let priorStepMaxFeeWei: String
            let allowedApproveToken: String?
            let preparedTxs: [PreparedTxSpecP]
            let txIndex: Int
            let expectedBurntAmountHandle: String?
            let actualCostMicroUsd: UInt64
        }
        struct SignR: Decodable, Sendable {
            let signedRawTxHex: String
            let txHash: String
            let signerAddress: String
            let maxPossibleFeeWei: String
            let approvalBindingDigest: String
        }
        struct StageOpP: Encodable, Sendable {
            let dataDir: String
            let network: String
            let kind: String
            let stage: String
            let assetSymbol: String
            let wrapperAddress: String
            let underlyingToken: String?
            let recipient: String
            let plaintextAmountAtomic: String
            let txHash: String
            let unwrapRequestId: String?
            let burntAmountHandle: String?
            let existingOpId: String?
            let approvalBindingDigest: String
            let note: String?
        }
        struct BroadcastOpP: Encodable, Sendable {
            let dataDir: String
            let opId: String
            let txHash: String
            let stage: String
            let sourceProposalId: String?
        }

        guard liveAllowed, !busy, !signing, let review = pendingReview else { return }
        let gen = sessionGen
        let opID = UUID()
        activeOpID = opID
        lastError = nil
        signing = true
        defer {
            if activeOpID == opID {
                activeOpID = nil
                signing = false
            }
        }
        do {
            idleMonitor.touchActivity()
            let authReason = activeAccountUsesKeychainSigner
                ? "sign and broadcast Zama action (\(review.title))"
                : "verify Zama intent locally (\(review.title))"
            try await OwnerAuth.authenticateForSigning(reason: authReason, bypassGrace: true)
            guard sessionGen == gen, liveAllowed else { throw ZamaWalletError.stopped }

            guard activeAccountUsesKeychainSigner, let holder = accountAddress else {
                pendingReview = nil
                lastAttentionNotice =
                    "Verified ApprovalBindingV3 locally (\(review.binding.artifactOrArgsSha256.prefix(18))…) — "
                    + "watch-only account cannot broadcast. Create or import a Cloak Zama signing wallet "
                    + "in Assets to sign and send on \(network.title)."
                return
            }
            guard !review.preparedTxs.isEmpty else {
                throw ZamaWalletError.unreadable
            }

            var keyData = try ZamaWalletKeychain.key()
            defer { Places.zeroize(&keyData) }
            let privateKeyHex = keyData.cloakHexString

            var nextNonce = try await fetchPendingNonce(holder: holder, expectedGen: gen)
            let (baseFee, priorityFee) = try await fetchEip1559Fees(expectedGen: gen)
            guard let maxFeePerGas = ZamaFeeBudget.computeMaxFeePerGas(baseFee: baseFee, priorityFee: priorityFee) else {
                throw ZamaWalletError.policyBlocked("Network gas fee overflowed safe bounds; refusing to sign.")
            }
            guard let approvedFeeCap = UInt128(review.maxFeeWei) else {
                throw ZamaWalletError.policyBlocked("Invalid approved maxFeeWei ceiling.")
            }

            let intentPayload = ZamaIntentPayload(
                network: network.rawValue,
                kind: review.kind,
                stage: review.stage,
                wrapperAddress: review.wrapperAddress,
                recipientOrTarget: review.recipient,
                plaintextAmountAtomic: review.amountAtomic,
                maxFeeWei: review.maxFeeWei,
                maxCostMicroUsd: 0,
                currency: review.assetSymbol.uppercased(),
                preparedTxDigest: review.preparedTxDigest
            )

            let preparedSpecs = review.preparedTxs.map {
                PreparedTxSpecP(chainId: $0.chainId, to: $0.to, data: $0.data, value: $0.value)
            }
            var cumulativeMaxFeeWei: UInt128 = 0
            var stagedOpId: String? = review.existingOpId
            var finalTxHash: String?
            for (idx, tx) in review.preparedTxs.enumerated() {
                guard sessionGen == gen, liveAllowed else { throw ZamaWalletError.stopped }
                if tx.step == "approve_exact_erc20",
                   let token = review.underlyingToken,
                   try await erc20AllowanceCovers(
                       holder: holder,
                       token: token,
                       spender: review.wrapperAddress,
                       requiredAtomic: review.amountAtomic,
                       expectedGen: gen
                   ) {
                    continue
                }
                let lightSteps: Set<String> = [
                    "approve_exact_erc20", "set_operator", "revoke_operator",
                    "grant_decryption", "revoke_decryption",
                ]
                let defaultGas: UInt64 = lightSteps.contains(tx.step) ? 150_000 : 650_000
                let gasLimit = await estimateGasLimit(
                    from: holder,
                    to: tx.to,
                    data: tx.data,
                    fallback: defaultGas,
                    expectedGen: gen
                )
                guard let nextCumulativeFee = ZamaFeeBudget.checkCumulativeMaxFee(
                    priorCumulativeWei: cumulativeMaxFeeWei,
                    gasLimit: gasLimit,
                    maxFeePerGas: maxFeePerGas,
                    approvedCapWei: approvedFeeCap
                ) else {
                    throw ZamaWalletError.policyBlocked(
                        "Combined maximum gas fee across transactions exceeds approved ceiling (\(review.maxFeeWei) wei)."
                    )
                }
                let signed: SignR = try await CloakFFI.invokeDetached(
                    "zama.sign_eip1559_tx",
                    params: SignP(
                        dataDir: Launch.layout.support.path,
                        securityProfile: securityProfile.rawValue,
                        offlineSessionEnforced: offlineSessionEnforced,
                        preferTor: preferTor,
                        torSocksProxy: preferTor ? liveTorSocketPath : nil,
                        hasUserRelayerApiKey: hasRelayerApiKey,
                        binding: review.binding,
                        intent: intentPayload,
                        sourceProposalId: review.sourceProposalId,
                        privateKeyHex: privateKeyHex,
                        to: tx.to,
                        dataHex: tx.data,
                        valueWei: tx.value,
                        nonce: nextNonce,
                        gasLimit: gasLimit,
                        maxPriorityFeePerGasWei: String(priorityFee),
                        maxFeePerGasWei: String(maxFeePerGas),
                        priorStepMaxFeeWei: String(cumulativeMaxFeeWei),
                        allowedApproveToken: tx.step == "approve_exact_erc20" ? review.underlyingToken : nil,
                        preparedTxs: preparedSpecs,
                        txIndex: idx,
                        expectedBurntAmountHandle: review.burntAmountHandle,
                        actualCostMicroUsd: 0
                    )
                )
                // Crash-safe journal persistence BEFORE broadcast with deterministic txHash.
                let staged: ZamaOperationDTO = try await CloakFFI.invokeDetached(
                    "zama.stage_signed_operation",
                    params: StageOpP(
                        dataDir: Launch.layout.support.path,
                        network: network.rawValue,
                        kind: review.kind,
                        stage: review.stage,
                        assetSymbol: review.assetSymbol,
                        wrapperAddress: review.wrapperAddress,
                        underlyingToken: review.underlyingToken,
                        recipient: review.recipient,
                        plaintextAmountAtomic: review.amountAtomic,
                        txHash: signed.txHash,
                        unwrapRequestId: review.unwrapRequestId,
                        burntAmountHandle: review.burntAmountHandle,
                        existingOpId: stagedOpId,
                        approvalBindingDigest: signed.approvalBindingDigest,
                        note: tx.step == "approve_exact_erc20"
                            ? "Signed ERC-20 approval staged before broadcast."
                            : "Signed transaction staged before broadcast."
                    )
                )
                stagedOpId = staged.opId

                let sentHash = try await broadcastRawTransaction(signed.signedRawTxHex, expectedGen: gen)
                guard sentHash.caseInsensitiveCompare(signed.txHash) == .orderedSame else {
                    throw ZamaWalletError.policyBlocked("RPC returned an unexpected transaction hash after broadcast.")
                }
                cumulativeMaxFeeWei = nextCumulativeFee
                nextNonce += 1
                finalTxHash = sentHash

                if tx.step == "approve_exact_erc20", idx + 1 < review.preparedTxs.count {
                    try await waitForApprovalConfirmation(txHash: sentHash, expectedGen: gen)
                }
            }

            guard let broadcastHash = finalTxHash, let finalOpId = stagedOpId else {
                throw ZamaWalletError.policyBlocked("No transaction was broadcast.")
            }

            let _: ZamaOperationDTO = try await CloakFFI.invokeDetached(
                "zama.mark_operation_broadcast",
                params: BroadcastOpP(
                    dataDir: Launch.layout.support.path,
                    opId: finalOpId,
                    txHash: broadcastHash,
                    stage: review.stage,
                    sourceProposalId: review.sourceProposalId
                )
            )
            let grantAction: String? = switch review.kind {
            case "setOperator": "grant_operator"
            case "revokeOperator": "revoke_operator"
            case "grantDecryption": "grant_decryption"
            case "revokeDecryption": "revoke_decryption"
            default: nil
            }
            if let grantAction {
                let _: ZamaEmptyReply = try await CloakFFI.invokeDetached(
                    "zama.manage_access_grant",
                    params: ZamaGrantParams(
                        dataDir: Launch.layout.support.path,
                        action: grantAction,
                        network: network.rawValue,
                        targetAddress: review.recipient,
                        wrapperAddress: review.wrapperAddress,
                        label: review.operatorLabel,
                        grantId: review.operatorGrantId,
                        expiresAtUnix: review.operatorValidUntilUnix,
                        broadcastTxHash: broadcastHash
                    )
                )
            }
            pendingReview = nil
            await refreshStatus()
            lastAttentionNotice = "Signed and broadcast on \(network.title): \(broadcastHash.prefix(18))…"
        } catch {
            if sessionGen == gen { lastError = error.localizedDescription }
        }
    }

    func checkAndPrepareFinishConversion(_ op: ZamaOperationDTO) async {
        struct CheckP: Encodable, Sendable {
            let network: String
            let wrapperAddress: String
            let burntAmountHandle: String
            let relayerUrl: String
        }
        struct CheckR: Decodable, Sendable {
            let phase: String
            let alreadyFinalized: Bool
            let burntAmountHandle: String
            let cleartextAmountAtomic: String?
            let transaction: ZamaPreparedTxDTO?
            let preparedTxDigest: String?
        }
        struct AdvanceP: Encodable, Sendable {
            let dataDir: String
            let opId: String
            let burntAmountHandle: String
        }
        struct CompleteP: Encodable, Sendable {
            let dataDir: String
            let opId: String
            let finalizeTxHash: String?
            let alreadyFinalizedOnchain: Bool
        }
        await runBusy { opID in
            try ensureLiveAllowed()
            guard let handle = op.burntAmountHandle, !handle.isEmpty else {
                throw ZamaWalletError.policyBlocked("Operation is missing its burntAmountHandle for finalization.")
            }
            let eng = try await startEngine()
            let eps = pinnedEndpoints()
            let reply: CheckR = try await eng.call(
                "check_and_prepare_finalize_unwrap",
                params: CheckP(
                    network: network.rawValue,
                    wrapperAddress: op.wrapperAddress,
                    burntAmountHandle: handle,
                    relayerUrl: eps["zama_relayer"] ?? network.defaultRelayerURL
                )
            )
            guard activeOpID == opID else { return }
            if reply.alreadyFinalized {
                let _: ZamaOperationDTO = try await CloakFFI.invokeDetached(
                    "zama.complete_unwrap",
                    params: CompleteP(
                        dataDir: Launch.layout.support.path,
                        opId: op.opId,
                        finalizeTxHash: nil,
                        alreadyFinalizedOnchain: true
                    )
                )
                await refreshStatus()
                lastAttentionNotice = "Relayer confirmed conversion was already finalized onchain; Activity updated."
                return
            }
            guard reply.phase == "readyToFinish",
                  let digest = reply.preparedTxDigest,
                  let finalizeTx = reply.transaction else {
                lastAttentionNotice = "Finalization proof is still pending from Zama relayer."
                return
            }
            let _: ZamaOperationDTO = try await CloakFFI.invokeDetached(
                "zama.advance_unwrap_ready",
                params: AdvanceP(dataDir: Launch.layout.support.path, opId: op.opId, burntAmountHandle: handle)
            )
            let recipient = op.recipient ?? accountAddress ?? op.wrapperAddress
            let amountAtomic = reply.cleartextAmountAtomic ?? op.publicTransitionAmountAtomic ?? "1"
            await refreshStatus()
            let observer = status?.journal.verifiedWrappers.first {
                $0.wrapperAddress.caseInsensitiveCompare(op.wrapperAddress) == .orderedSame
            }?.observerPolicy ?? ZamaObserverPolicyDTO(
                state: "unknown",
                observerAddress: nil,
                checkedAtBlock: nil,
                checkedAtRfc3339: nil,
                reason: "Not checked yet",
                holderRevocable: false
            )
            let decimals = status?.deployment.curatedAssets.first {
                $0.confidentialSymbol.caseInsensitiveCompare(op.assetSymbol) == .orderedSame
            }?.decimals ?? 6
            try await openPreparedReview(
                opID: opID,
                title: "Finish public conversion (\(op.assetSymbol))",
                kind: "convertToPublic",
                stage: "finalPublish",
                assetSymbol: op.assetSymbol,
                decimals: decimals,
                wrapperAddress: op.wrapperAddress,
                underlyingToken: op.underlyingToken,
                recipient: recipient,
                amountAtomic: amountAtomic,
                preparedTxDigest: digest,
                preparedTxs: [finalizeTx],
                unwrapRequestId: op.unwrapRequestId,
                burntAmountHandle: handle,
                existingOpId: op.opId,
                observer: observer,
                publicTransition: true
            )
        }
    }

    func dismissAgentProposal(_ proposal: ZamaAgentProposalDTO) async {
        struct UpdateP: Encodable, Sendable {
            let dataDir: String
            let proposalId: String
            let status: String
        }
        await runBusy { _ in
            let _: ZamaAgentProposalDTO = try await CloakFFI.invokeDetached(
                "zama.update_proposal_status",
                params: UpdateP(
                    dataDir: Launch.layout.support.path,
                    proposalId: proposal.proposalId,
                    status: "dismissed"
                )
            )
            await refreshStatus()
        }
    }

    func dismissProposalBatch(_ batchId: String) async {
        struct DismissP: Encodable, Sendable {
            let dataDir: String
            let batchId: String
        }
        struct DismissR: Decodable, Sendable { let dismissedCount: Int }
        await runBusy { _ in
            let res: DismissR = try await CloakFFI.invokeDetached(
                "zama.dismiss_proposal_batch",
                params: DismissP(dataDir: Launch.layout.support.path, batchId: batchId)
            )
            await refreshStatus()
            lastAttentionNotice = "Dismissed \(res.dismissedCount) pending batch payment proposal(s)."
        }
    }

    func reconcileInterruptedOperations() async {
        struct MarkR: Decodable, Sendable { let markedCount: Int }
        struct ReconcileP: Encodable, Sendable {
            let dataDir: String
            let opId: String
            let txHash: String
            let receiptSucceeded: Bool?
            let blockNumber: UInt64?
        }
        await runBusy { opID in
            let gen = sessionGen
            let reply: MarkR = try await CloakFFI.invokeDetached(
                "zama.mark_interrupted_reconcile",
                params: CloakFFIDataDirParams(dataDir: Launch.layout.support.path)
            )
            await refreshStatus()
            var checkedOnchain = 0
            if liveAllowed {
                let pendingOps = operations.filter { op in
                    op.phase != "complete" && op.phase != "failed" && op.phase != "cancelled" && op.phase != "expired"
                }
                for op in pendingOps {
                    guard activeOpID == opID, sessionGen == gen, liveAllowed else { break }
                    guard let hash = op.finalizeTxHash ?? op.txHash, !hash.isEmpty else { continue }
                    if let receipt = try? await fetchTransactionReceipt(txHash: hash, expectedGen: gen) {
                        let _: ZamaOperationDTO = try await CloakFFI.invokeDetached(
                            "zama.reconcile_operation_receipt",
                            params: ReconcileP(
                                dataDir: Launch.layout.support.path,
                                opId: op.opId,
                                txHash: hash,
                                receiptSucceeded: receipt.succeeded,
                                blockNumber: receipt.blockNumber
                            )
                        )
                        checkedOnchain += 1
                    }
                }
                await refreshStatus()
            }
            if checkedOnchain > 0 {
                lastAttentionNotice = "Reconciled \(checkedOnchain) operation(s) against live \(network.title) receipts."
            } else {
                lastAttentionNotice = reply.markedCount == 0
                    ? "No in-flight Zama operations require reconciliation."
                    : "Marked \(reply.markedCount) in-flight operation(s) for reconciliation."
            }
        }
    }

    /// Manages local Connected Agent balance disclosure grants (enforced directly by local MCP).
    func manageAgentBalanceGrant(
        action: String,
        wrapperAddress: String? = nil,
        label: String? = nil,
        grantId: String? = nil,
        expiresAtUnix: Int64? = nil
    ) async {
        await runBusy { opID in
            try await OwnerAuth.authenticateForSigning(
                reason: "update local Zama agent balance disclosure grant",
                bypassGrace: true
            )
            guard activeOpID == opID else { return }
            let _: ZamaEmptyReply = try await CloakFFI.invokeDetached(
                "zama.manage_access_grant",
                params: ZamaGrantParams(
                    dataDir: Launch.layout.support.path,
                    action: action,
                    network: network.rawValue,
                    targetAddress: nil,
                    wrapperAddress: wrapperAddress,
                    label: label,
                    grantId: grantId,
                    expiresAtUnix: expiresAtUnix,
                    broadcastTxHash: nil
                )
            )
            await refreshStatus()
            idleMonitor.touchActivity()
        }
    }

    private func disclosureSummary(observer: ZamaObserverPolicyDTO, publicTransition: Bool) -> ZamaDisclosureDTO {
        let viewers = activeDecryptionGrants().count
        let amountLine = publicTransition
            ? "Public conversion amount: entering or exiting a confidential wrapper reveals the converted amount onchain."
            : (viewers == 0
                ? "Only you can see confidential amounts (no delegated viewers active)."
                : "You and \(viewers) authorized viewer(s) can see confidential amounts.")
        return ZamaDisclosureDTO(
            amountVisibility: amountLine,
            tokenObservers: "Token observers: \(observer.summaryText)",
            publicInformation: "Public information: sender/recipient addresses, wrapper contract, and transaction activity remain visible onchain.",
            encryptedAmountSigningCaveat: "Confidential amounts are encrypted inside the payload; hardware-wallet screens alone cannot verify the encrypted amount — review intent in Cloak."
        )
    }

    private func ensureLiveAllowed() throws {
        guard liveAllowed else {
            throw ZamaWalletError.policyBlocked(
                transportDecision.reasonMessage ?? "Zama network requests are blocked under the current posture."
            )
        }
    }

    private func runBusy(_ work: (UUID) async throws -> Void) async {
        guard !busy, !signing else { return }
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

    private func resolvedWorkerBinaries() throws -> (nodeURL: URL, nodeSHA: String, workerURL: URL, workerSHA: String) {
        if let nodePin = Launch.supervisor.manifest.pin(for: .zamaNode),
           let workerPin = Launch.supervisor.manifest.pin(for: .zamaWorker) {
            let nodeURL = Launch.layout.url(nodePin)
            let workerURL = Launch.layout.url(workerPin)
            if FileManager.default.isReadableFile(atPath: nodeURL.path),
               FileManager.default.isReadableFile(atPath: workerURL.path) {
                return (nodeURL, nodePin.sha256, workerURL, workerPin.sha256)
            }
        }
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        if let nodeRaw = env["CLOAK_ZAMA_NODE_BIN"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           let workerRaw = env["CLOAK_ZAMA_WORKER_SCRIPT"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !nodeRaw.isEmpty, !workerRaw.isEmpty {
            let nodeSHA = env["CLOAK_ZAMA_NODE_SHA256"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            let workerSHA = env["CLOAK_ZAMA_WORKER_SHA256"]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            let validHex: (String) -> Bool = { s in
                s.count == 64 && s.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
            }
            guard validHex(nodeSHA), validHex(workerSHA) else {
                throw ZamaWalletError.pinVerificationFailed("64-char hex CLOAK_ZAMA_NODE_SHA256 & CLOAK_ZAMA_WORKER_SHA256 required")
            }
            return (URL(filePath: nodeRaw), nodeSHA, URL(filePath: workerRaw), workerSHA)
        }
        #endif
        throw ZamaWalletError.packNotInstalled
    }

    private func startEngine() async throws -> ZamaWalletEngine {
        if let existing = engine, await existing.isRunning { return existing }
        let bins = try resolvedWorkerBinaries()
        let transport = try ZamaTransport.sandboxedNodeWorker(
            nodeBinaryURL: bins.nodeURL,
            expectedNodeSHA256: bins.nodeSHA,
            workerScriptURL: bins.workerURL,
            expectedWorkerSHA256: bins.workerSHA
        )
        sessionGen += 1
        let expectedGen = sessionGen
        let eng = ZamaWalletEngine(
            transport: transport,
            broker: { [weak self] req in
                await Self.executeBrokerRequest(req, wallet: self, expectedGen: expectedGen)
            },
            signer: { [weak self] req in
                await Self.executeSignerRequest(req, wallet: self, expectedGen: expectedGen)
            }
        )
        engine = eng
        return eng
    }

    private struct HostBrokerContext: Sendable {
        let decision: ZamaTransportDecision
        let preferTor: Bool
        let network: ZamaNetwork
        let pinnedEndpoints: [String: String]
        let relayerApiKey: String?
    }

    private func brokerContext(expectedGen: UInt64) -> HostBrokerContext? {
        guard sessionGen == expectedGen else { return nil }
        let key = network.requiresRelayerApiKey ? (try? keychain.readRelayerApiKey(network: network)) : nil
        return HostBrokerContext(
            decision: transportDecision,
            preferTor: preferTor,
            network: network,
            pinnedEndpoints: pinnedEndpoints(),
            relayerApiKey: key
        )
    }

    private func brokerPackTransport(expectedGen: UInt64) async throws -> PackDownloadTransport? {
        guard sessionGen == expectedGen else { return nil }
        return try await runtimePackTransport()
    }

    private struct SignerAuthContext: Sendable {
        let dataDir: String
        let address: String
        let network: ZamaNetwork
        let securityProfile: SecurityProfile
        let offlineSessionEnforced: Bool
        let preferTor: Bool
        let torSocksProxy: String?
        let hasRelayerApiKey: Bool
        let authorizedDecryptWrapper: String?
        let expectedDecryptionVerifyingContract: String?
    }

    private func signerAuthContext(expectedGen: UInt64) -> SignerAuthContext? {
        guard sessionGen == expectedGen, let addr = accountAddress else { return nil }
        let authorizedWrapper: String? = if let sess = decryptAuthorizedSession,
                                            sess.gen == expectedGen,
                                            liveAllowed,
                                            activeAccountUsesKeychainSigner {
            sess.wrapper
        } else {
            nil
        }
        return SignerAuthContext(
            dataDir: Launch.layout.support.path,
            address: addr,
            network: network,
            securityProfile: securityProfile,
            offlineSessionEnforced: offlineSessionEnforced,
            preferTor: preferTor,
            torSocksProxy: preferTor ? liveTorSocketPath : nil,
            hasRelayerApiKey: hasRelayerApiKey,
            authorizedDecryptWrapper: authorizedWrapper,
            expectedDecryptionVerifyingContract: status?.deployment.decryptionVerifyingContract
        )
    }

    private struct ReceiptStatus: Sendable {
        let succeeded: Bool?
        let blockNumber: UInt64?
    }

    private func performHostChainRpc(
        method: String,
        paramsJSON: Data,
        expectedGen: UInt64
    ) async throws -> Data {
        guard let ctx = brokerContext(expectedGen: expectedGen),
              let rpcURL = ctx.pinnedEndpoints["zama_chain_rpc"] else {
            throw ZamaWalletError.stopped
        }
        guard let paramsObj = try? JSONSerialization.jsonObject(with: paramsJSON) else {
            throw ZamaWalletError.unreadable
        }
        let bodyData = try JSONSerialization.data(
            withJSONObject: ["jsonrpc": "2.0", "id": 1, "method": method, "params": paramsObj]
        )
        let req = ZamaBrokerRequest(
            id: 0,
            opId: "host_chain_rpc",
            role: "zama_chain_rpc",
            method: "POST",
            url: rpcURL,
            headers: ["content-type": "application/json", "accept": "application/json"],
            bodyBase64: bodyData.base64EncodedString()
        )
        let reply = await Self.executeBrokerRequest(req, wallet: self, expectedGen: expectedGen)
        if let err = reply.error {
            throw ZamaWalletError.worker(code: err.code, message: err.message)
        }
        guard let b64 = reply.ok?.bodyBase64, let raw = Data(base64Encoded: b64) else {
            throw ZamaWalletError.unreadable
        }
        return raw
    }

    private static func parseHexUInt64(_ raw: String?) -> UInt64? {
        guard let raw else { return nil }
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let body = s.hasPrefix("0x") || s.hasPrefix("0X") ? String(s.dropFirst(2)) : s
        guard !body.isEmpty else { return nil }
        return UInt64(body, radix: 16)
    }

    private static func decodeRpcStringResult(_ data: Data) throws -> String {
        struct RpcErr: Decodable, Sendable {
            let message: String?
        }
        struct RpcResp: Decodable, Sendable {
            let result: String?
            let error: RpcErr?
        }
        let parsed = try JSONDecoder().decode(RpcResp.self, from: data)
        if let msg = parsed.error?.message {
            throw ZamaWalletError.worker(code: "rpc_error", message: msg)
        }
        guard let result = parsed.result else { throw ZamaWalletError.unreadable }
        return result
    }

    private func fetchPendingNonce(holder: String, expectedGen: UInt64) async throws -> UInt64 {
        let p = try JSONEncoder().encode([holder, "pending"])
        let data = try await performHostChainRpc(method: "eth_getTransactionCount", paramsJSON: p, expectedGen: expectedGen)
        let hexStr = try Self.decodeRpcStringResult(data)
        guard let nonce = Self.parseHexUInt64(hexStr) else { throw ZamaWalletError.unreadable }
        return nonce
    }

    private func fetchEip1559Fees(expectedGen: UInt64) async throws -> (baseFee: UInt64, priorityFee: UInt64) {
        struct BlockResult: Decodable, Sendable {
            let baseFeePerGas: String?
        }
        struct BlockResp: Decodable, Sendable {
            let result: BlockResult?
        }
        let blockParams = Data(#"["latest",false]"#.utf8)
        let blockData = try await performHostChainRpc(method: "eth_getBlockByNumber", paramsJSON: blockParams, expectedGen: expectedGen)
        let block = try JSONDecoder().decode(BlockResp.self, from: blockData)
        let baseFee = Self.parseHexUInt64(block.result?.baseFeePerGas) ?? 1_500_000_000
        let tipData = try? await performHostChainRpc(
            method: "eth_maxPriorityFeePerGas",
            paramsJSON: Data("[]".utf8),
            expectedGen: expectedGen
        )
        let rpcTip = tipData.flatMap { try? Self.decodeRpcStringResult($0) }.flatMap(Self.parseHexUInt64) ?? 1_000_000_000
        return (baseFee, max(rpcTip, 1_000_000_000))
    }

    private func estimateGasLimit(
        from: String,
        to: String,
        data: String,
        fallback: UInt64,
        expectedGen: UInt64
    ) async -> UInt64 {
        let callObj = [["from": from, "to": to, "data": data]]
        guard let p = try? JSONSerialization.data(withJSONObject: callObj),
              let raw = try? await performHostChainRpc(method: "eth_estimateGas", paramsJSON: p, expectedGen: expectedGen),
              let hex = try? Self.decodeRpcStringResult(raw),
              let est = Self.parseHexUInt64(hex) else {
            return fallback
        }
        let (buffered, overflow) = est.addingReportingOverflow(est / 4)
        return overflow ? 5_000_000 : min(max(buffered, 21_000), 5_000_000)
    }

    private func erc20AllowanceCovers(
        holder: String,
        token: String,
        spender: String,
        requiredAtomic: String,
        expectedGen: UInt64
    ) async throws -> Bool {
        let pad: (String) -> String = { addr in
            let body = addr.lowercased().hasPrefix("0x") ? String(addr.dropFirst(2)) : addr.lowercased()
            return String(repeating: "0", count: max(0, 64 - body.count)) + body
        }
        let callData = "0xdd62ed3e" + pad(holder) + pad(spender)
        let params = try JSONSerialization.data(withJSONObject: [["to": token, "data": callData], "latest"])
        let raw = try await performHostChainRpc(method: "eth_call", paramsJSON: params, expectedGen: expectedGen)
        let resultHex = try Self.decodeRpcStringResult(raw)
        let clean = resultHex.hasPrefix("0x") ? String(resultHex.dropFirst(2)) : resultHex
        guard !clean.isEmpty, clean.allSatisfy({ $0.isASCII && $0.isHexDigit }) else {
            return false
        }
        let padded = String(repeating: "0", count: max(0, 64 - clean.count)) + clean.suffix(64)
        let upperHex = String(padded.prefix(48))
        if upperHex.contains(where: { $0 != "0" }) { return true }
        guard let lowAllowance = UInt64(padded.suffix(16), radix: 16),
              let required = UInt64(requiredAtomic) else {
            return false
        }
        return lowAllowance >= required
    }

    private func broadcastRawTransaction(_ rawTxHex: String, expectedGen: UInt64) async throws -> String {
        let params = try JSONEncoder().encode([rawTxHex])
        let data = try await performHostChainRpc(method: "eth_sendRawTransaction", paramsJSON: params, expectedGen: expectedGen)
        return try Self.decodeRpcStringResult(data)
    }

    private func fetchTransactionReceipt(txHash: String, expectedGen: UInt64) async throws -> ReceiptStatus {
        struct ReceiptObj: Decodable, Sendable {
            let status: String?
            let blockNumber: String?
        }
        struct RpcErr: Decodable, Sendable {
            let message: String?
        }
        struct ReceiptResp: Decodable, Sendable {
            let result: ReceiptObj?
            let error: RpcErr?
        }
        let params = try JSONEncoder().encode([txHash])
        let data = try await performHostChainRpc(method: "eth_getTransactionReceipt", paramsJSON: params, expectedGen: expectedGen)
        let decoded = try JSONDecoder().decode(ReceiptResp.self, from: data)
        if let msg = decoded.error?.message {
            throw ZamaWalletError.worker(code: "rpc_error", message: msg)
        }
        guard let receipt = decoded.result else {
            return ReceiptStatus(succeeded: nil, blockNumber: nil)
        }
        let succeeded = Self.parseHexUInt64(receipt.status).map { $0 != 0 }
        return ReceiptStatus(succeeded: succeeded, blockNumber: Self.parseHexUInt64(receipt.blockNumber))
    }

    private func waitForApprovalConfirmation(txHash: String, expectedGen: UInt64) async throws {
        for _ in 0..<10 {
            guard sessionGen == expectedGen, liveAllowed else { throw ZamaWalletError.stopped }
            if let status = try? await fetchTransactionReceipt(txHash: txHash, expectedGen: expectedGen) {
                if status.succeeded == true { return }
                if status.succeeded == false {
                    throw ZamaWalletError.policyBlocked("ERC-20 token approval reverted onchain (\(txHash.prefix(18))…).")
                }
            }
            try await Task.sleep(for: .seconds(2))
        }
        throw ZamaWalletError.policyBlocked(
            "ERC-20 approval \(txHash.prefix(18))… is still pending confirmation; "
                + "reconcile and retry Make confidential once confirmed."
        )
    }

    private nonisolated static func executeBrokerRequest(
        _ req: ZamaBrokerRequest,
        wallet: ZamaWallet?,
        expectedGen: UInt64
    ) async -> ZamaBrokerReply {
        do {
            guard let ctx = await wallet?.brokerContext(expectedGen: expectedGen) else {
                return .failure(id: req.id, code: "stopped", message: "Zama session locked.")
            }
            guard ctx.decision.isAllowed else {
                return .failure(
                    id: req.id,
                    code: "policy_blocked",
                    message: ctx.decision.reasonMessage ?? "Zama network request blocked by Cloak posture."
                )
            }
            guard let url = ZamaBrokerPolicy.allowsBrokerURL(
                req.url,
                role: req.role,
                pinnedEndpoints: ctx.pinnedEndpoints,
                decision: ctx.decision
            ) else {
                return .failure(id: req.id, code: "unpinned_broker_origin", message: "Blocked unpinned or disallowed Zama endpoint URL.")
            }
            var injected: [String: String] = [:]
            if req.role == "zama_relayer", ctx.network.requiresRelayerApiKey, let key = ctx.relayerApiKey {
                injected["x-api-key"] = key
            }
            let session: URLSession
            let cleanup: @Sendable () -> Void
            if ctx.preferTor {
                guard let route = try await wallet?.brokerPackTransport(expectedGen: expectedGen) else {
                    return .failure(id: req.id, code: "stopped", message: "Zama session locked.")
                }
                guard case .torUnixSocket = route else {
                    return .failure(id: req.id, code: "tor_unavailable", message: "Tor circuit unavailable for Zama.")
                }
                let built = try await RuntimePackManager.makeSessionAsync(
                    for: route,
                    delegate: CloakNoRedirectDelegate.shared
                )
                session = built.session
                cleanup = built.cleanup
            } else {
                let directSession = ZamaBrokerHTTP.makeDirectNoRedirectSession()
                session = directSession
                cleanup = { directSession.invalidateAndCancel() }
            }
            defer { cleanup() }
            return await ZamaBrokerHTTP.perform(req, url: url, session: session, injectedHeaders: injected)
        } catch {
            return .failure(id: req.id, code: "broker_http_error", message: error.localizedDescription)
        }
    }

    private nonisolated static func executeSignerRequest(
        _ req: ZamaSignerRequest,
        wallet: ZamaWallet?,
        expectedGen: UInt64
    ) async -> ZamaSignerReply {
        guard let ctx = await wallet?.signerAuthContext(expectedGen: expectedGen) else {
            return .failure(id: req.id, code: "account_not_set", message: "Configure your Cloak EVM account address first.")
        }
        switch req.action {
        case "get_address":
            return .success(id: req.id, fields: ["address": ctx.address])
        case "sign_typed_data":
            guard let authorizedWrapper = ctx.authorizedDecryptWrapper else {
                return .failure(
                    id: req.id,
                    code: "native_signer_required",
                    message: "Create or import a Cloak Zama signing wallet in Assets and authorize with Touch ID to decrypt balances."
                )
            }
            guard let expectedVerifying = ctx.expectedDecryptionVerifyingContract,
                  let domain = req.payload?.domain,
                  let msg = req.payload?.message,
                  domain.name == "Decryption",
                  domain.version == "1",
                  domain.chainId == ctx.network.chainId,
                  let verifyingContract = domain.verifyingContract,
                  verifyingContract.caseInsensitiveCompare(expectedVerifying) == .orderedSame,
                  let publicKey = msg.publicKey,
                  let contracts = msg.contractAddresses,
                  contracts.count == 1,
                  contracts[0].caseInsensitiveCompare(authorizedWrapper) == .orderedSame,
                  let startTs = msg.startTimestamp.flatMap(UInt64.init),
                  let durDays = msg.durationDays.flatMap(UInt64.init),
                  durDays == 1 else {
                return .failure(
                    id: req.id,
                    code: "invalid_typed_data_payload",
                    message: "Unsupported, unpinned, or out-of-scope Zama EIP-712 decryption request."
                )
            }
            struct DecryptSignP: Encodable, Sendable {
                let dataDir: String
                let network: String
                let securityProfile: String
                let offlineSessionEnforced: Bool
                let preferTor: Bool
                let torSocksProxy: String?
                let hasUserRelayerApiKey: Bool
                let privateKeyHex: String
                let authorizedWrapper: String
                let verifyingContract: String
                let publicKeyHex: String
                let contractAddresses: [String]
                let startTimestamp: UInt64
                let durationDays: UInt64
            }
            struct DecryptSignR: Decodable, Sendable { let signature: String }
            do {
                var keyData = try ZamaWalletKeychain.key()
                defer { Places.zeroize(&keyData) }
                let signed: DecryptSignR = try await CloakFFI.invokeDetached(
                    "zama.sign_user_decrypt_eip712",
                    params: DecryptSignP(
                        dataDir: ctx.dataDir,
                        network: ctx.network.rawValue,
                        securityProfile: ctx.securityProfile.rawValue,
                        offlineSessionEnforced: ctx.offlineSessionEnforced,
                        preferTor: ctx.preferTor,
                        torSocksProxy: ctx.torSocksProxy,
                        hasUserRelayerApiKey: ctx.hasRelayerApiKey,
                        privateKeyHex: keyData.cloakHexString,
                        authorizedWrapper: authorizedWrapper,
                        verifyingContract: verifyingContract,
                        publicKeyHex: publicKey,
                        contractAddresses: contracts,
                        startTimestamp: startTs,
                        durationDays: durDays
                    )
                )
                return .success(id: req.id, fields: ["signature": signed.signature])
            } catch {
                return .failure(id: req.id, code: "eip712_sign_failed", message: error.localizedDescription)
            }
        default:
            return .failure(id: req.id, code: "unsupported_signer_action", message: "Unsupported Zama GenericSigner action.")
        }
    }
}
