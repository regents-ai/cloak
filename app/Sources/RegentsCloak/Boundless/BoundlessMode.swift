import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakFFI
import CloakSupervisor
import CryptoKit
import Foundation
import Observation

@MainActor @Observable
final class BoundlessMode {
    typealias Failure = BoundlessPayment.Failure

    struct Model: Decodable, Identifiable, Sendable {
        struct Price: Decodable, Sendable { let input, output: Decimal }
        let id: String
        let pricing: Price?
    }
    private struct Catalog: Decodable { let data: [Model] }

    let supervisor: Supervisor
    let settings: AppSettings
    let ledger: SpendLedger
    let folder: URL
    var journal: BoundlessJournal?
    var busy: Bool { activeID != nil }
    var refreshing = false
    var reconciling = false
    private(set) var loadingModels = false
    private(set) var modelError: String?
    var message: String?
    var status: String?
    var payer: String? {
        didSet { if oldValue != nil && oldValue != payer { endVerification() } }
    }
    private(set) var verificationID = UUID()
    private var verifiedUntil: ContinuousClock.Instant?
    var taskSession: TaskSession?
    var taskAttempt: UUID?
    var needsManualTxIDs: Set<UUID> = []

    func endChatVerification() {
        verifiedUntil = nil
        verificationID = UUID()
    }

    func endVerification() {
        endTask()
        endChatVerification()
    }

    func tokenTorChanged() {
        stopPendingReconciliation()
        revision = UUID()
    }

    func verifyPayment(_ call: Request, amount: String, taskBudget: UInt64? = nil) async throws {
        let chat = call.app == nil && call.turnID != nil && call.network == .base
        if chat, let verifiedUntil, .now < verifiedUntil { return }
        let session = verificationID
        status = "Confirm on your Mac"
        let reason: String
        if let taskBudget, let app = call.app {
            let capText = call.network.money(taskBudget)
            reason = "allow \(app.appName) to spend up to \(capText) on \(call.network.label) "
                + "for Boundless · \(call.model) for one hour"
        } else {
            reason = "pay Boundless \(amount) on \(call.network.label) for \(call.model)"
        }
        try await OwnerAuth.authenticateForSigning(reason: reason)
        try Task.checkCancellation()
        guard session == verificationID, call.current(), payer == call.reviewedPayer else { throw PaymentCancelled() }
        if chat { verifiedUntil = .now.advanced(by: .seconds(3600)) }
    }

    private var loadedRail: BoundlessRail?
    private var catalog: (rail: BoundlessRail, items: [Model])?
    private var funds: UInt64?
    var revision = UUID()
    var reviewWindow: NSAlert?
    var chatPayment: ChatPayment?
    var activeID: UUID?
    @ObservationIgnored private var reconcileTask: Task<Void, Never>?

    init(supervisor: Supervisor, settings: AppSettings, ledger: SpendLedger, folder: URL) {
        self.supervisor = supervisor
        self.settings = settings
        self.ledger = ledger
        self.folder = folder
    }

    var rail: BoundlessRail { settings.boundlessRail }
    var models: [Model] { catalog.flatMap { $0.rail == rail ? $0.items : nil } ?? [] }
    var balance: UInt64? { loadedRail == rail ? funds : nil }
    var needsRefresh: Bool { models.isEmpty || payer == nil || balance == nil || receipts.contains(where: \.needsCheck) }
    var walletMissing: Bool { loadedRail == rail && payer == nil }
    var receipts: [BoundlessReceipt] {
        (journal?.entries ?? []).filter { $0.rail == rail && $0.payer.lowercased() == payer?.lowercased() }
    }
    var model: String {
        get { rail == .sepolia ? settings.sepoliaModel : settings.baseModel }
        set {
            if rail == .sepolia { settings.sepoliaModel = newValue }
            else if rail == .base { settings.baseModel = newValue }
        }
    }
    var setupHint: String? {
        if let refusal { return refusal }
        if busy { return status ?? "Waiting for Boundless…" }
        if refreshing || loadingModels && models.isEmpty { return "Checking Boundless…" }
        if receipts.contains(where: \.blocksNewRequest) { return "Refresh to check the previous payment." }
        if payer == nil { return walletMissing ? "Set up your Boundless wallet." : "Refresh to check your wallet." }
        guard let balance else { return "Refresh to check your balance." }
        if balance < 1_000 { return "Add \(rail.token) on \(rail.label)." }
        if !models.contains(where: { $0.id == model }) { return "Choose an available model." }
        return nil
    }
    var cap: UInt64 {
        let policy = AppSettings.spendPolicy(in: .standard)
        let target = policy.enabled ? policy.perCallLimitMicroUSD : BoundlessPayment.defaultPerRequest
        return min(BoundlessPayment.maxPerRequest, target)
    }
    var catalogRefusal: String? {
        if !rail.isBase || !BoundlessRail.options.contains(rail) { return "Choose a supported Base network in Boundless." }
        if !settings.effectiveSecurityProfile.allowsTokenInference || settings.offlineSessionEnforced {
            return "Cloud inference is off in this security level."
        }
        return settings.tokenTor && supervisor.phase != .running ? "Start Tor or choose Direct in Cloud → Boundless." : nil
    }
    var refusal: String? {
        if let catalogRefusal { return catalogRefusal }
        if !settings.walletTermsAccepted { return "Review the wallet terms in Cloud before paying." }
        let policy = AppSettings.spendPolicy(in: .standard)
        if policy.enabled && !policy.allowedNetworks.contains(.base) { return "Base is disabled in spending settings." }
        return nil
    }

    func transport(_ id: String) -> BoundlessTransport {
        let tor = settings.tokenTor
        return BoundlessTransport(network: rail.rawValue, identity: id, stream: { [supervisor] in
            tor ? try await supervisor.surplus($0) : try await supervisor.surplusDirect($0)
        }, exchange: supervisor.tokenExchange(useTor: tor))
    }

    func clearSensitiveState(keepTour: Bool = false) {
        if !keepTour {
            BoundlessTourController.shared.handleSecurityInterrupt()
        }
        stopPendingReconciliation()
        endVerification()
        if let activeID {
            AppDelegate.current?.door.stopBoundlessRequest(activeID)
        }
        revision = UUID()
        payer = nil
        loadedRail = nil
        catalog = nil
        modelError = nil
        loadingModels = false
        funds = nil
        status = nil
        message = nil
        journal = nil
        refreshing = false
        reconciling = false
        chatPayment?.response.finish()
        chatPayment = nil
        if let alert = reviewWindow {
            let window = alert.window
            if let parent = window.sheetParent {
                parent.endSheet(window, returnCode: .cancel)
            } else {
                RunLoop.main.perform(inModes: [.modalPanel, .default]) {
                    MainActor.assumeIsolated {
                        if NSApp.modalWindow === window {
                            NSApp.abortModal()
                        }
                    }
                }
            }
        }
    }

    func select(_ choice: BoundlessRail) {
        guard !busy, choice != rail, BoundlessRail.options.contains(choice) else { return }
        clearSensitiveState(keepTour: true)
        settings.boundlessRail = choice
        if settings.payProvider == .boundless || settings.payProvider == .boundlessKey {
            settings.payProvider = choice.provider
        }
    }

    func check(_ version: UUID, _ network: BoundlessRail) throws {
        try Task.checkCancellation()
        guard revision == version, network == rail else { throw Failure("Network or security settings changed. Review again.") }
        if let reason = refusal { throw Failure(reason) }
    }

    func loadLocalReceipts() async {
        guard settings.effectiveSecurityProfile.allowsTokenInference,
              !settings.offlineSessionEnforced,
              settings.walletTermsAccepted,
              journal == nil,
              FileManager.default.fileExists(atPath: folder.appending(path: "boundless-payments.sealed").path)
        else { return }
        let version = revision
        if let loaded = try? await BoundlessJournal(folder: folder), version == revision, journal == nil {
            journal = loaded
        }
    }

    func restoreAndReconcileIfNeeded() async {
        guard settings.effectiveSecurityProfile.allowsTokenInference,
              !settings.offlineSessionEnforced,
              settings.walletTermsAccepted else { return }
        let version = revision
        let network = rail
        await loadLocalReceipts()
        guard version == revision, network == rail, journal != nil else { return }
        if payer == nil, let address = try? await BoundlessPayment.address(),
           version == revision, network == rail {
            payer = address
            if loadedRail == nil { loadedRail = network }
        }
        syncResolvedReceiptsToChat()
        guard rail.isBase, refusal == nil, receipts.contains(where: \.needsCheck) else { return }
        schedulePendingReconciliation(immediate: true)
    }

    func syncResolvedReceiptsToChat() {
        guard let chat = AppDelegate.current?.madeChat, let entries = journal?.entries else { return }
        for entry in entries where entry.dispatched {
            if let turn = entry.turnID {
                chat.applyUsageReceipt(entry.usage, for: turn)
            }
        }
    }

    func stopPendingReconciliation() {
        reconcileTask?.cancel()
        reconcileTask = nil
        reconciling = false
    }

    func schedulePendingReconciliation(immediate: Bool = false) {
        guard rail.isBase, refusal == nil, receipts.contains(where: \.needsCheck) else { return }
        if reconcileTask != nil { return }
        let version = revision
        let network = rail
        let tor = settings.tokenTor
        let delays: [Int] = [4, 6, 8, 12, 15, 20, 30]
        reconcileTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if self.revision == version {
                    self.reconciling = false
                }
                self.reconcileTask = nil
            }
            for attempt in 0..<40 {
                let waitSeconds = (immediate && attempt == 0)
                    ? 0
                    : delays[min(attempt, delays.count - 1)]
                if waitSeconds > 0 {
                    do { try await Task.sleep(for: .seconds(waitSeconds)) }
                    catch { return }
                }
                guard !Task.isCancelled,
                      self.revision == version,
                      self.rail == network,
                      self.settings.tokenTor == tor,
                      self.refusal == nil else { return }
                let pending = self.receipts.filter { $0.needsCheck && !self.needsManualTxIDs.contains($0.id) }
                guard !pending.isEmpty else { return }
                if self.busy || self.refreshing { continue }
                self.reconciling = true
                let client = self.transport(Chat.newIdentity())
                var changed = false
                for entry in pending {
                    guard !Task.isCancelled,
                          self.revision == version,
                          self.rail == network,
                          self.settings.tokenTor == tor,
                          self.refusal == nil else { return }
                    if let updated = try? await self.reconcile(entry, via: client),
                       updated.state != entry.state
                        || updated.debit != entry.debit
                        || updated.refund != entry.refund {
                        changed = true
                    }
                }
                guard !Task.isCancelled,
                      self.revision == version,
                      self.rail == network,
                      self.settings.tokenTor == tor,
                      self.refusal == nil else { return }
                if changed, let address = self.payer {
                    await self.updateBalance(client, for: address, version: version, tor: tor)
                }
                self.reconciling = false
                if !self.receipts.contains(where: \.needsCheck) { return }
            }
        }
    }

    func openHistory(version: UUID, network: BoundlessRail) async throws {
        if journal != nil { return }
        let loaded: BoundlessJournal
        do { loaded = try await BoundlessJournal(folder: folder) }
        catch let problem as Failure { throw problem }
        catch { throw Failure("Couldn’t open payment history. Unlock Keychain and check storage before continuing.") }
        try check(version, network)
        if journal == nil { journal = loaded }
    }

    func save(_ entry: BoundlessReceipt, to fallback: BoundlessJournal? = nil) throws {
        do {
            if journal != nil {
                try journal?.save(entry)
            } else if var captured = fallback {
                try captured.save(entry)
            } else {
                throw Failure("Unlock payment history first.")
            }
        } catch let failure as Failure {
            throw failure
        } catch {
            throw Failure("Couldn’t update payment history. Check free space and permissions, then refresh.")
        }
        // Native Chat and Connected Apps both refer to this exact payment, even after a later refresh.
        if entry.dispatched {
            if let turn = entry.turnID {
                AppDelegate.current?.madeChat?.applyUsageReceipt(entry.usage, for: turn)
            } else if entry.appID != nil, entry.state == .debited || entry.state == .unused {
                AppDelegate.current?.door.recordBoundlessPayment(
                    entry.id,
                    usage: entry.state == .unused ? nil : entry.usage
                )
            }
        }
    }

    // A public catalog needs no Keychain access, payment history or Base RPC.
    func refreshModels() async {
        guard !loadingModels, catalogRefusal == nil else { return }
        let version = revision, network = rail, tor = settings.tokenTor
        var current: Bool {
            version == revision && network == rail && tor == settings.tokenTor && catalogRefusal == nil && !Task.isCancelled
        }
        modelError = nil
        loadingModels = true
        defer { if revision == version { loadingModels = false } }
        do {
            let (_, items) = try await fetchModels(transport(Chat.newIdentity()))
            if current { catalog = (network, items) }
        } catch {
            if current { modelError = (error as? Failure)?.message ?? "Couldn’t refresh models." }
        }
    }

    func refresh() async {
        guard !busy, !refreshing, refusal == nil else { return }
        let version = revision
        let network = rail
        let tor = settings.tokenTor
        refreshing = true
        message = nil
        async let listing: Void = refreshModels()
        do {
            let address = try await BoundlessPayment.address()
            try check(version, network)
            guard tor == settings.tokenTor else { return }
            if address != payer || loadedRail != network { funds = nil }
            payer = address
            loadedRail = network
            if let address {
                try await openHistory(version: version, network: network)
                let client = transport(Chat.newIdentity())
                for entry in receipts where entry.needsCheck {
                    try check(version, network)
                    guard tor == settings.tokenTor else { return }
                    do { _ = try await reconcile(entry, via: client) }
                    catch {
                        try check(version, network)
                        guard tor == settings.tokenTor else { return }
                        message = "Couldn’t verify a payment. Refresh to check it."
                    }
                }
                try check(version, network)
                guard tor == settings.tokenTor else { return }
                await updateBalance(client, for: address, version: version, tor: tor)
                try check(version, network)
                guard tor == settings.tokenTor else { return }
                if funds == nil { message = "Couldn’t check your balance on \(network.label)." }
            }
        } catch {
            if version == revision, tor == settings.tokenTor, !Task.isCancelled {
                if error is Keychain.Failure {
                    payer = nil
                    loadedRail = nil
                }
                message = (error as? Failure)?.message ?? "Couldn’t read the wallet. Unlock Keychain and refresh."
            }
        }
        if revision == version {
            refreshing = false
            if rail.isBase, refusal == nil, receipts.contains(where: \.needsCheck) {
                schedulePendingReconciliation()
            }
        }
        await listing
    }

    func updateBalance(
        _ client: BoundlessTransport,
        for address: String,
        version: UUID,
        tor: Bool? = nil
    ) async {
        let expectedTor = tor ?? settings.tokenTor
        guard version == revision,
              address == payer,
              client.network == rail.rawValue,
              expectedTor == settings.tokenTor,
              refusal == nil
        else { return }
        let result = try? await client.balance(payer: address)
        if version == revision,
           address == payer,
           client.network == rail.rawValue,
           expectedTor == settings.tokenTor,
           !Task.isCancelled {
            funds = result?.balance
        }
    }

    func fetchModels(_ client: BoundlessTransport) async throws -> (Data, [Model]) {
        let reply = try await client.models()
        guard reply.status == 200 else { throw Failure("Boundless couldn’t list models (HTTP \(reply.status)).") }
        let bytes = try await Self.data(reply)
        let items = try JSONDecoder().decode(Catalog.self, from: bytes).data
        guard !items.isEmpty else { throw Failure("No models are available on this network.") }
        return (bytes, items)
    }

    func modelsForDoor(network: String?) async throws -> Data {
        guard network == nil || network == rail.rawValue, !settings.doorPaused, refusal == nil else {
            throw CloakDoor.Failure(409, "boundless_network", "Check the selected network and permissions in Cloak.")
        }
        let version = revision, selected = rail
        let (data, _) = try await fetchModels(transport(Chat.newIdentity()))
        try check(version, selected)
        return data
    }

    static func data(_ reply: SurplusResponse, limit: Int = 1 << 20) async throws -> Data {
        var result = Data()
        for try await piece in reply.body {
            try Task.checkCancellation()
            guard piece.count <= limit - result.count else { throw Failure("The response was too large.") }
            result.append(piece)
        }
        try Task.checkCancellation()
        return result
    }
}
