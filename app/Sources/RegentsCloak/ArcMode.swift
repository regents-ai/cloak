import CloakChat
import CloakSupervisor
import Foundation
import Observation
import os

/// Live Arc Mainnet (`chainID: 5042`, Circle domain `26`) & Circle CCTP V2 /
/// Circle Gateway wallet controller.
///
/// Design invariants:
/// - Dedicated self-custodial Keychain key (`ArcWalletKeychain`, isolated from Tempo,
///   Base/Venice, and zkAPI keys; never synced to iCloud).
/// - Uses Cloak's pinned host `cloak-sender` (`supervisor.exchangeDirect`) so Arc RPC
///   balance reads, USDC transfers, Circle Gateway deposits/intents, and CCTP V2 burns
///   work immediately without booting the Linux VM.
/// - Explicitly enforces `SecurityProfile` (blocked in `Local Only` and `Anon Cloud`)
///   and surfaces Arc's public-ledger boundary (`supportsOnChainPrivacy == false`).
@MainActor
@Observable
final class ArcMode {
    enum ActionKind: Equatable {
        case transferring
        case depositingGateway
        case estimatingGateway
        case bridgingGateway
        case checkingGatewayStatus
        case bridgingCCTP
        case pollingAttestation
        case mintingCCTP
    }

    struct PendingCCTPBurn: Equatable {
        let burnTxHash: String
        let recipient: String
        let amount: ArcUSDC
        var attestation: CircleCCTPAttestation?
    }

    let supervisor: Supervisor
    let settings: AppSettings

    private(set) var presence = WalletPresence.looking
    private(set) var status: ArcStatus?
    private(set) var reading = false
    private(set) var activeAction: ActionKind?
    private(set) var lastNotice: String?
    private(set) var stop: RemoteStop?
    private(set) var pendingCCTPBurn: PendingCCTPBurn?
    private(set) var queuedCCTPBurns: [ArcBridgeJournal.PendingCCTPBurn] = []
    private(set) var recentGatewayTransfers: [ArcBridgeJournal.GatewayTransferRecord] = []
    private(set) var recentTransfers: [ArcTransferReceipt] = []

    @ObservationIgnored private let journal: ArcBridgeJournal?
    @ObservationIgnored private var deduplicator = ArcTransferDeduplicator()
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "arc")

    init(supervisor: Supervisor, settings: AppSettings, walletFolder: URL? = nil) {
        self.supervisor = supervisor
        self.settings = settings
        self.journal = walletFolder.map { ArcBridgeJournal(file: $0.appending(path: "arc-bridge-journal.json")) }
        if let saved = journal?.load() {
            self.queuedCCTPBurns = saved.pendingCCTPBurns
            if let firstBurn = saved.pendingCCTPBurns.first {
                self.pendingCCTPBurn = PendingCCTPBurn(
                    burnTxHash: firstBurn.burnTxHash,
                    recipient: firstBurn.recipient,
                    amount: firstBurn.amount,
                    attestation: nil)
            }
            self.recentGatewayTransfers = saved.recentGatewayTransfers
        }
        Task { await findWallet() }
    }

    var isAllowedByProfile: Bool {
        settings.securityProfile == .privateCloud
    }

    var canUseNetwork: Bool {
        isAllowedByProfile && settings.walletTermsAccepted
    }

    var working: Bool {
        reading || activeAction != nil || presence == .creating
    }

    private var directExchange: Exchange {
        { [supervisor] request, keep in
            try await supervisor.exchangeDirect(request: request, keep: keep)
        }
    }

    func dismissStop() {
        stop = nil
    }

    /// Clears live network state when switching to a stricter Security Profile
    /// (`Local Only` or `Anon Cloud`) and discards any in-flight RPC refresh.
    /// Persisted bridge recovery records remain safely on disk for when Private Cloud resumes.
    func clearSensitiveState() {
        refreshGeneration &+= 1
        reading = false
        status = nil
        stop = nil
        lastNotice = nil
    }

    private func persistJournal() {
        guard let journal else { return }
        journal.save(ArcBridgeJournal.Snapshot(
            pendingCCTPBurns: queuedCCTPBurns,
            recentGatewayTransfers: recentGatewayTransfers))
    }

    private func recordPendingCCTPBurn(_ burn: PendingCCTPBurn) {
        pendingCCTPBurn = burn
        let record = ArcBridgeJournal.PendingCCTPBurn(
            burnTxHash: burn.burnTxHash,
            recipient: burn.recipient,
            amountMicroUnits: burn.amount.microUnits)
        queuedCCTPBurns.removeAll { $0.burnTxHash.lowercased() == record.burnTxHash.lowercased() }
        queuedCCTPBurns.insert(record, at: 0)
        if queuedCCTPBurns.count > 10 {
            queuedCCTPBurns = Array(queuedCCTPBurns.prefix(10))
        }
        persistJournal()
    }

    private func removeActivePendingCCTPBurn() {
        if let active = pendingCCTPBurn {
            queuedCCTPBurns.removeAll { $0.burnTxHash.lowercased() == active.burnTxHash.lowercased() }
        }
        if let next = queuedCCTPBurns.first {
            pendingCCTPBurn = PendingCCTPBurn(
                burnTxHash: next.burnTxHash,
                recipient: next.recipient,
                amount: next.amount,
                attestation: nil)
        } else {
            pendingCCTPBurn = nil
        }
        persistJournal()
    }

    /// Enforces Cloak's Spend Guardrails network allowlist (`Allowed networks`)
    /// whenever Spend Guardrails are enabled.
    private func checkSpendNetworks(_ required: [PaymentNetwork.ID]) -> Bool {
        guard settings.spendGuardEnabled else { return true }
        let allowed = settings.spendAllowedNetworks
        for network in required where !allowed.contains(network) {
            let name = PaymentNetwork.network(for: network).name
            stop = RemoteStop(
                code: .walletRefused,
                detail: "Blocked by Spend Guardrails: \(name) is disabled under Settings → Connected Apps → Allowed networks.")
            return false
        }
        return true
    }

    func findWallet() async {
        guard presence != .creating else { return }
        if case .held = presence { return }
        presence = .looking
        do throws(Keychain.Failure) {
            let address = try await ArcWalletKeychain.address()
            guard presence == .looking else { return }
            presence = WalletPresence(.success(address))
            // Never leak RPC or Circle API calls before wallet terms are accepted.
            if canUseNetwork, presence.address != nil {
                await refresh()
            }
        } catch {
            logger.error("cannot read Arc wallet from keychain: \(error.description, privacy: .public)")
            guard presence == .looking else { return }
            presence = .unreadable
        }
    }

    func createWallet() async {
        guard canUseNetwork, presence.create() else { return }
        stop = nil
        lastNotice = nil
        do throws(RemoteStop) {
            let address = try await Remote.create(exchange: directExchange) { key, address in
                try await ArcWalletKeychain.store(key: key, address: address)
            }
            presence = .held(address: address)
            await refresh()
        } catch {
            presence = .absent
            stop = error
            logger.error("Arc wallet create stopped: \(error.code.rawValue, privacy: .public) \(error.detail, privacy: .public)")
        }
    }

    func refresh() async {
        guard canUseNetwork, let address = presence.address else { return }
        refreshGeneration &+= 1
        let gen = refreshGeneration
        reading = true
        defer { if refreshGeneration == gen { reading = false } }
        do throws(RemoteStop) {
            let live = try await ArcClient.status(address: address, exchange: directExchange)
            guard refreshGeneration == gen, canUseNetwork else { return }
            status = live
            stop = nil
        } catch {
            guard refreshGeneration == gen, canUseNetwork else { return }
            stop = error
            logger.error("Arc status read stopped: \(error.detail, privacy: .public)")
        }
    }

    func transferUSDC(to recipient: String, amount: ArcUSDC) async {
        guard canUseNetwork, activeAction == nil, presence.address != nil else { return }
        guard checkSpendNetworks([.arc]) else { return }
        stop = nil
        lastNotice = nil
        activeAction = .transferring
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let receipt = try await ArcClient.transfer(
                to: recipient,
                amount: amount,
                key: { try ArcWalletKeychain.key() },
                exchange: directExchange)
            if deduplicator.recordIfNew(receipt.deduplicationKey) {
                recentTransfers.insert(receipt, at: 0)
                if recentTransfers.count > 10 { recentTransfers.removeLast() }
            }
            lastNotice = "Sent \(amount.formattedUSD) USDC on Arc · tx \(Self.shortHash(receipt.txHash))"
            await refresh()
        } catch {
            stop = error
        }
    }

    func depositToGateway(amount: ArcUSDC) async {
        guard canUseNetwork, activeAction == nil, presence.address != nil else { return }
        guard checkSpendNetworks([.arc]) else { return }
        stop = nil
        lastNotice = nil
        activeAction = .depositingGateway
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let receipt = try await ArcClient.gatewayDeposit(
                source: .arc,
                amount: amount,
                key: { try ArcWalletKeychain.key() },
                exchange: directExchange)
            lastNotice = "Deposited \(amount.formattedUSD) USDC into Circle Gateway (~0.5s Arc finality) · tx \(Self.shortHash(receipt.depositTxHash))"
            await refresh()
        } catch {
            stop = error
        }
    }

    /// Quotes live Circle Gateway base + forwarding fees via `POST /v1/estimate?enableForwarder=true`
    /// before showing the user confirmation dialog (zero private-key access).
    func estimateGatewayBridge(recipient: String, amount: ArcUSDC) async -> CircleGatewayEstimate? {
        guard canUseNetwork, activeAction == nil, let depositor = presence.address else { return nil }
        stop = nil
        activeAction = .estimatingGateway
        defer { activeAction = nil }
        do throws(RemoteStop) {
            return try await ArcClient.gatewayEstimate(
                source: .arc,
                destination: .base,
                depositor: depositor,
                recipient: recipient,
                amount: amount,
                enableForwarder: true,
                exchange: directExchange)
        } catch {
            stop = error
            return nil
        }
    }

    /// Bridges unified Circle Gateway balance from Arc (domain 26) → Base (domain 6)
    /// using an EIP-712 signed `BurnIntent` and Circle's Forwarding Service.
    func bridgeArcToBaseViaGateway(
        recipient: String,
        amount: ArcUSDC,
        maxFee: ArcUSDC = ArcUSDC(microUnits: 250_000)
    ) async {
        guard canUseNetwork, activeAction == nil, presence.address != nil else { return }
        guard checkSpendNetworks([.arc, .base]) else { return }
        stop = nil
        lastNotice = nil
        activeAction = .bridgingGateway
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let receipt = try await ArcClient.gatewayTransfer(
                source: .arc,
                destination: .base,
                recipient: recipient,
                amount: amount,
                maxFee: maxFee,
                enableForwarder: true,
                executeMint: false,
                key: { try ArcWalletKeychain.key() },
                exchange: directExchange)
            if let transferId = receipt.transferId, !transferId.isEmpty {
                let record = ArcBridgeJournal.GatewayTransferRecord(
                    transferId: transferId,
                    recipient: recipient,
                    amountMicroUnits: amount.microUnits,
                    feeUSDC: receipt.totalFeeUSDC,
                    status: receipt.mintTxHash != nil ? "completed" : "forwarding",
                    mintTxHash: receipt.mintTxHash)
                recentGatewayTransfers.removeAll { $0.transferId == transferId }
                recentGatewayTransfers.insert(record, at: 0)
                if recentGatewayTransfers.count > 10 { recentGatewayTransfers.removeLast() }
                persistJournal()
            }
            let ref = receipt.mintTxHash.map(Self.shortHash) ?? receipt.transferId ?? "attested"
            let feePart = receipt.totalFeeUSDC.map { " · fee \($0) USDC" } ?? ""
            lastNotice = "Circle Gateway forwarding \(amount.formattedUSD) USDC Arc → Base (\(ref)\(feePart))."
            await refresh()
        } catch {
            stop = error
        }
    }

    /// Polls `GET /v1/transfer/{id}` for a persisted Circle Gateway forwarder transfer.
    func checkGatewayTransferStatus(transferId: String) async {
        guard canUseNetwork, activeAction == nil else { return }
        stop = nil
        activeAction = .checkingGatewayStatus
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let live = try await ArcClient.gatewayStatus(transferId: transferId, exchange: directExchange)
            if let idx = recentGatewayTransfers.firstIndex(where: { $0.transferId == transferId }) {
                recentGatewayTransfers[idx].status = live.status
                if let mint = live.mintTxHash {
                    recentGatewayTransfers[idx].mintTxHash = mint
                }
                persistJournal()
            }
            let mintPart = live.mintTxHash.map { " · Base mint \(Self.shortHash($0))" } ?? ""
            lastNotice = "Circle Gateway transfer \(Self.shortHash(transferId)): \(live.status)\(mintPart)."
            await refresh()
        } catch {
            stop = error
        }
    }

    /// Initiates a Circle CCTP V2 burn on Arc (`26`) → Base (`6`), persisting the burn
    /// hash to `ArcBridgeJournal` so the user can poll IRIS v2 and mint even after restart.
    func bridgeArcToBaseViaCCTP(recipient: String, amount: ArcUSDC) async {
        guard canUseNetwork, activeAction == nil, presence.address != nil else { return }
        guard checkSpendNetworks([.arc, .base]) else { return }
        stop = nil
        lastNotice = nil
        activeAction = .bridgingCCTP
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let burn = try await ArcClient.cctpBurn(
                source: .arc,
                destination: .base,
                recipient: recipient,
                amount: amount,
                fastTransfer: true,
                key: { try ArcWalletKeychain.key() },
                exchange: directExchange)
            recordPendingCCTPBurn(PendingCCTPBurn(burnTxHash: burn.burnTxHash, recipient: burn.recipient, amount: amount))
            lastNotice = "CCTP V2 burn confirmed on Arc · tx \(Self.shortHash(burn.burnTxHash)). Poll IRIS v2 attestation to mint on Base."
            await refresh()
        } catch {
            stop = error
        }
    }

    /// Manually attaches a prior Arc CCTP V2 burn transaction hash for crash/fresh-Mac recovery
    /// and immediately checks Circle IRIS v2 for its attestation.
    func recoverCCTPBurn(txHash: String) async {
        guard canUseNetwork, activeAction == nil else { return }
        let cleaned = txHash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ArcClient.isValidTxHash(cleaned) else {
            stop = RemoteStop(code: .failed, detail: "Enter a valid 32-byte 0x Arc burn transaction hash (66 characters).")
            return
        }
        recordPendingCCTPBurn(PendingCCTPBurn(
            burnTxHash: cleaned,
            recipient: presence.address ?? "",
            amount: .zero,
            attestation: nil))
        await pollPendingCCTPAttestation()
    }

    func dismissPendingCCTPBurn() {
        removeActivePendingCCTPBurn()
    }

    func pollPendingCCTPAttestation() async {
        guard canUseNetwork, activeAction == nil, var pending = pendingCCTPBurn else { return }
        stop = nil
        activeAction = .pollingAttestation
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let att = try await ArcClient.cctpAttestation(
                source: .arc,
                burnTxHash: pending.burnTxHash,
                exchange: directExchange)
            pending.attestation = att
            pendingCCTPBurn = pending
            if att.isReady {
                lastNotice = "Circle IRIS v2 attestation ready — press Complete Base Mint (requires Base ETH gas)."
            } else {
                lastNotice = "IRIS v2 status: \(att.status). Try again in a few seconds."
            }
        } catch {
            stop = error
        }
    }

    func completePendingCCTPMint() async {
        guard canUseNetwork, activeAction == nil,
            let pending = pendingCCTPBurn,
            let message = pending.attestation?.message,
            let attestation = pending.attestation?.attestation
        else { return }
        guard checkSpendNetworks([.base]) else { return }
        stop = nil
        activeAction = .mintingCCTP
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let receipt = try await ArcClient.cctpMint(
                destination: .base,
                message: message,
                attestation: attestation,
                key: { try ArcWalletKeychain.key() },
                exchange: directExchange)
            removeActivePendingCCTPBurn()
            let amountLabel = pending.amount.microUnits > 0 ? "\(pending.amount.formattedUSD) " : ""
            lastNotice = "Minted \(amountLabel)USDC on Base · tx \(Self.shortHash(receipt.mintTxHash))"
            await refresh()
        } catch {
            stop = error
        }
    }

    private static func shortHash(_ hash: String) -> String {
        guard hash.count > 14 else { return hash }
        return "\(hash.prefix(10))…\(hash.suffix(4))"
    }
}
