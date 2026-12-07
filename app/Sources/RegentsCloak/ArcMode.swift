import CloakChat
import CloakControl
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
/// - Explicitly enforces `SecurityProfile` (blocked in `Local only` and `Anon only`)
///   and surfaces Arc's public-ledger boundary (`supportsOnChainPrivacy == false`).
@MainActor
@Observable
final class ArcMode {
    /// Which local self-custodial wallet pays native ETH gas on Base when calling
    /// `MessageTransmitterV2.receiveMessage` (permissionless caller — USDC always
    /// mints to the burn's original `recipient`).
    enum MintGasWallet: String, CaseIterable, Identifiable {
        case veniceBase
        case surplusBase
        case arc

        var id: Self { self }

        var title: String {
            switch self {
            case .veniceBase: "Venice Base Wallet"
            case .surplusBase: "Surplus Base Wallet"
            case .arc: "Arc Wallet"
            }
        }

        nonisolated func loadKey() throws -> Data {
            switch self {
            case .veniceBase: try VeniceWalletKeychain.key()
            case .surplusBase: try SurplusWalletKeychain.key()
            case .arc: try ArcWalletKeychain.key()
            }
        }
    }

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
        let sourceDomain: UInt32
        let destinationDomain: UInt32
        let recipient: String
        let amount: ArcUSDC
        var attestation: CircleCCTPAttestation?

        init(
            burnTxHash: String,
            sourceDomain: UInt32 = PaymentNetwork.arc.circleDomain ?? 26,
            destinationDomain: UInt32 = PaymentNetwork.base.circleDomain ?? 6,
            recipient: String,
            amount: ArcUSDC,
            attestation: CircleCCTPAttestation? = nil
        ) {
            self.burnTxHash = burnTxHash
            self.sourceDomain = sourceDomain
            self.destinationDomain = destinationDomain
            self.recipient = recipient
            self.amount = amount
            self.attestation = attestation
        }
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
    private(set) var attestationsByBurnHash: [String: CircleCCTPAttestation] = [:]
    private(set) var recentGatewayTransfers: [ArcBridgeJournal.GatewayTransferRecord] = []
    private(set) var recentTransfers: [ArcTransferReceipt] = []
    private(set) var journalCorruption: CorruptLedgerState?

    @ObservationIgnored private let journal: ArcBridgeJournal?
    @ObservationIgnored private let claimedBurnsFile: URL?
    @ObservationIgnored private var claimedCCTPBurnHashes: Set<String> = []
    @ObservationIgnored private var deduplicator = ArcTransferDeduplicator()
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private let logger = Logger(subsystem: "sh.regents.cloak.app", category: "arc")

    init(supervisor: Supervisor, settings: AppSettings, walletFolder: URL? = nil) {
        self.supervisor = supervisor
        self.settings = settings
        self.journal = walletFolder.map { ArcBridgeJournal(file: $0.appending(path: "arc-bridge-journal.json")) }
        self.claimedBurnsFile = walletFolder.map { $0.appending(path: "arc-claimed-burns.json") }
        if let claimedFile = self.claimedBurnsFile,
            let data = try? Data(contentsOf: claimedFile),
            let savedClaimed = try? JSONDecoder().decode([String].self, from: data)
        {
            self.claimedCCTPBurnHashes = Set(savedClaimed.map { $0.lowercased() })
        }
        if let loaded = journal?.loadChecked() {
            self.journalCorruption = loaded.corruption
            let saved = loaded.snapshot
            self.queuedCCTPBurns = saved.pendingCCTPBurns.filter {
                !self.claimedCCTPBurnHashes.contains($0.burnTxHash.lowercased())
            }
            if let firstBurn = self.queuedCCTPBurns.first {
                self.pendingCCTPBurn = PendingCCTPBurn(
                    burnTxHash: firstBurn.burnTxHash,
                    sourceDomain: firstBurn.sourceDomain,
                    destinationDomain: firstBurn.destinationDomain,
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

    var transportReady: Bool {
        !settings.tokenTor || supervisor.phase == .running
    }

    var canUseNetwork: Bool {
        isAllowedByProfile && settings.walletTermsAccepted && transportReady
    }

    var working: Bool {
        reading || activeAction != nil || presence == .creating
    }

    /// Respects `settings.tokenTor`: routes through Tor-isolated guest `cloak-sender`
    /// whenever Tor is enabled, and only uses host direct HTTPS when Tor is off.
    private var activeExchange: Exchange {
        let useTor = settings.tokenTor
        return { [supervisor] request, keep in
            if useTor {
                try await supervisor.exchange(request: request, keep: keep)
            } else {
                try await supervisor.exchangeDirect(request: request, keep: keep)
            }
        }
    }

    func dismissStop() {
        stop = nil
    }

    /// Clears live network state when switching to a stricter Security Profile
    /// (`Local only` or `Anon only`) and discards any in-flight RPC refresh.
    /// Persisted bridge recovery records remain safely on disk for when All modes resumes.
    func clearSensitiveState() {
        refreshGeneration &+= 1
        reading = false
        status = nil
        stop = nil
        lastNotice = nil
    }

    /// Explicit user recovery after a corrupt Arc bridge journal has been quarantined.
    /// Keeps the `0o600` `.corrupt-*` backup on disk and writes a fresh valid journal.
    func acknowledgeAndResetCorruptJournal() {
        guard let journal else { return }
        _ = journal.acknowledgeAndResetCorruptJournal()
        let reloaded = journal.loadChecked()
        journalCorruption = reloaded.corruption
        queuedCCTPBurns = reloaded.snapshot.pendingCCTPBurns
        recentGatewayTransfers = reloaded.snapshot.recentGatewayTransfers
        if let firstBurn = queuedCCTPBurns.first {
            pendingCCTPBurn = PendingCCTPBurn(
                burnTxHash: firstBurn.burnTxHash,
                sourceDomain: firstBurn.sourceDomain,
                destinationDomain: firstBurn.destinationDomain,
                recipient: firstBurn.recipient,
                amount: firstBurn.amount,
                attestation: nil)
        } else {
            pendingCCTPBurn = nil
        }
        stop = nil
        lastNotice = "Arc bridge journal reset. The quarantined backup remains on disk."
    }

    private func persistJournal() {
        guard let journal, journalCorruption == nil else { return }
        journal.save(ArcBridgeJournal.Snapshot(
            pendingCCTPBurns: queuedCCTPBurns,
            recentGatewayTransfers: recentGatewayTransfers))
    }

    private func persistClaimedBurns() {
        guard let claimedBurnsFile else { return }
        try? Places.makeOwnerOnly(claimedBurnsFile.deletingLastPathComponent())
        guard let data = try? JSONEncoder().encode(Array(claimedCCTPBurnHashes).sorted()) else { return }
        try? Places.writeOwnerOnlyAtomically(data, to: claimedBurnsFile)
    }

    private func recordPendingCCTPBurn(_ burn: PendingCCTPBurn) {
        pendingCCTPBurn = burn
        let record = ArcBridgeJournal.PendingCCTPBurn(
            burnTxHash: burn.burnTxHash,
            sourceDomain: burn.sourceDomain,
            destinationDomain: burn.destinationDomain,
            recipient: burn.recipient,
            amountMicroUnits: burn.amount.microUnits)
        queuedCCTPBurns.removeAll { $0.burnTxHash.lowercased() == record.burnTxHash.lowercased() }
        queuedCCTPBurns.insert(record, at: 0)
        // Never truncate active unminted burns: each entry represents real burned
        // USDC on the source chain awaiting destination minting.
        persistJournal()
    }

    private func removePendingCCTPBurn(txHash: String) {
        let normalized = txHash.lowercased()
        queuedCCTPBurns.removeAll { $0.burnTxHash.lowercased() == normalized }
        attestationsByBurnHash.removeValue(forKey: normalized)
        if pendingCCTPBurn?.burnTxHash.lowercased() == normalized {
            if let next = queuedCCTPBurns.first {
                pendingCCTPBurn = PendingCCTPBurn(
                    burnTxHash: next.burnTxHash,
                    sourceDomain: next.sourceDomain,
                    destinationDomain: next.destinationDomain,
                    recipient: next.recipient,
                    amount: next.amount,
                    attestation: attestationsByBurnHash[next.burnTxHash.lowercased()])
            } else {
                pendingCCTPBurn = nil
            }
        }
        persistJournal()
    }

    private func removeActivePendingCCTPBurn() {
        if let active = pendingCCTPBurn {
            removePendingCCTPBurn(txHash: active.burnTxHash)
        }
    }

    func attestation(for burnTxHash: String) -> CircleCCTPAttestation? {
        attestationsByBurnHash[burnTxHash.lowercased()]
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
            let address = try await Remote.create(exchange: activeExchange) { key, address in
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
            let live = try await ArcClient.status(address: address, exchange: activeExchange)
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
                exchange: activeExchange)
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
                exchange: activeExchange)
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
                exchange: activeExchange)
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
        guard journalCorruption == nil else {
            stop = RemoteStop(
                code: .failed,
                detail: "Arc bridge journal is quarantined. Reset the corrupt journal before starting a new bridge.")
            return
        }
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
                exchange: activeExchange)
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
            let live = try await ArcClient.gatewayStatus(transferId: transferId, exchange: activeExchange)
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
        guard journalCorruption == nil else {
            stop = RemoteStop(
                code: .failed,
                detail: "Arc bridge journal is quarantined. Reset the corrupt journal before starting a new bridge.")
            return
        }
        guard checkSpendNetworks([.arc, .base]) else { return }
        stop = nil
        lastNotice = nil
        activeAction = .bridgingCCTP
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let dynamicMaxFee = ArcClient.recommendedCCTPMaxFee(
                amount: amount,
                fastFeeBps: status?.cctpArcToBaseFastFeeBps,
                fastTransfer: true)
            let burn = try await ArcClient.cctpBurn(
                source: .arc,
                destination: .base,
                recipient: recipient,
                amount: amount,
                maxFee: dynamicMaxFee,
                fastFeeBps: status?.cctpArcToBaseFastFeeBps,
                fastTransfer: true,
                key: { try ArcWalletKeychain.key() },
                exchange: activeExchange)
            recordPendingCCTPBurn(PendingCCTPBurn(
                burnTxHash: burn.burnTxHash,
                sourceDomain: burn.sourceDomain,
                destinationDomain: burn.destinationDomain,
                recipient: burn.recipient,
                amount: amount))
            if burn.confirmed == false {
                lastNotice = "CCTP V2 burn broadcast on Arc · tx \(Self.shortHash(burn.burnTxHash)) (confirmation timed out; saved to journal). Poll IRIS v2 attestation to mint on Base."
            } else {
                lastNotice = "CCTP V2 burn confirmed on Arc · tx \(Self.shortHash(burn.burnTxHash)). Poll IRIS v2 attestation to mint on Base."
            }
            await refresh()
        } catch {
            stop = error
        }
    }

    /// Manually attaches a prior Arc CCTP V2 burn transaction hash for crash/fresh-Mac recovery
    /// and immediately checks Circle IRIS v2 for its attestation.
    func recoverCCTPBurn(txHash: String) async {
        guard canUseNetwork, activeAction == nil else { return }
        guard journalCorruption == nil else {
            stop = RemoteStop(
                code: .failed,
                detail: "Arc bridge journal is quarantined. Reset the corrupt journal before recovering a burn.")
            return
        }
        let cleaned = txHash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ArcClient.isValidTxHash(cleaned) else {
            stop = RemoteStop(code: .failed, detail: "Enter a valid 32-byte 0x Arc burn transaction hash (66 characters).")
            return
        }
        guard !claimedCCTPBurnHashes.contains(cleaned.lowercased()) else {
            stop = RemoteStop(code: .failed, detail: "This CCTP burn has already been minted.")
            return
        }
        recordPendingCCTPBurn(PendingCCTPBurn(
            burnTxHash: cleaned,
            recipient: presence.address ?? "",
            amount: .zero,
            attestation: nil))
        await pollCCTPAttestation(for: cleaned)
    }

    func dismissPendingCCTPBurn() {
        removeActivePendingCCTPBurn()
    }

    func dismissCCTPBurn(txHash: String) {
        removePendingCCTPBurn(txHash: txHash)
    }

    func pollPendingCCTPAttestation() async {
        guard let active = pendingCCTPBurn else { return }
        await pollCCTPAttestation(for: active.burnTxHash)
    }

    func pollCCTPAttestation(for burnTxHash: String) async {
        guard canUseNetwork, activeAction == nil,
            let record = queuedCCTPBurns.first(where: { $0.burnTxHash.lowercased() == burnTxHash.lowercased() })
        else { return }
        let sourceNetwork = PaymentNetwork.network(circleDomain: record.sourceDomain) ?? .arc
        stop = nil
        activeAction = .pollingAttestation
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let att = try await ArcClient.cctpAttestation(
                source: sourceNetwork,
                burnTxHash: record.burnTxHash,
                exchange: activeExchange)
            let normalized = record.burnTxHash.lowercased()
            if att.isAlreadyMinted {
                claimedCCTPBurnHashes.insert(normalized)
                persistClaimedBurns()
                removePendingCCTPBurn(txHash: record.burnTxHash)
                lastNotice = "CCTP V2 burn \(Self.shortHash(record.burnTxHash)) was already minted on Base — cleared from pending queue."
                await refresh()
                return
            }
            attestationsByBurnHash[normalized] = att
            pendingCCTPBurn = PendingCCTPBurn(
                burnTxHash: record.burnTxHash,
                sourceDomain: record.sourceDomain,
                destinationDomain: record.destinationDomain,
                recipient: record.recipient,
                amount: record.amount,
                attestation: att)
            if att.isReady {
                lastNotice = "Circle IRIS v2 attestation ready — choose a Base ETH wallet and press Complete Base Mint."
            } else {
                lastNotice = "IRIS v2 status: \(att.status). Try again in a few seconds."
            }
        } catch {
            stop = error
        }
    }

    func completePendingCCTPMint(gasWallet: MintGasWallet = .veniceBase) async {
        guard let active = pendingCCTPBurn else { return }
        await completeCCTPMint(for: active.burnTxHash, gasWallet: gasWallet)
    }

    func completeCCTPMint(for burnTxHash: String, gasWallet: MintGasWallet = .veniceBase) async {
        let normalizedHash = burnTxHash.lowercased()
        guard canUseNetwork, activeAction == nil,
            let record = queuedCCTPBurns.first(where: { $0.burnTxHash.lowercased() == normalizedHash }),
            let att = attestationsByBurnHash[normalizedHash],
            att.isReady,
            let message = att.message,
            let attestation = att.attestation
        else { return }
        guard !claimedCCTPBurnHashes.contains(normalizedHash) else {
            removePendingCCTPBurn(txHash: record.burnTxHash)
            stop = RemoteStop(code: .failed, detail: "This CCTP burn has already been minted.")
            return
        }
        let destinationNetwork = PaymentNetwork.network(circleDomain: record.destinationDomain) ?? .base
        guard checkSpendNetworks([destinationNetwork.id]) else { return }
        stop = nil
        activeAction = .mintingCCTP
        defer { activeAction = nil }
        do throws(RemoteStop) {
            let receipt = try await ArcClient.cctpMint(
                destination: destinationNetwork,
                message: message,
                attestation: attestation,
                key: { try gasWallet.loadKey() },
                exchange: activeExchange)
            claimedCCTPBurnHashes.insert(normalizedHash)
            persistClaimedBurns()
            removePendingCCTPBurn(txHash: record.burnTxHash)
            let amountLabel = record.amount.microUnits > 0 ? "\(record.amount.formattedUSD) " : ""
            if receipt.alreadyMinted == true || receipt.mintTxHash.isEmpty {
                lastNotice = "CCTP V2 burn (\(amountLabel)USDC) was already minted on \(destinationNetwork.name) — queue updated."
            } else {
                lastNotice = "Minted \(amountLabel)USDC on \(destinationNetwork.name) · tx \(Self.shortHash(receipt.mintTxHash))"
            }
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
