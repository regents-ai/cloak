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
    var message: String?
    var status: String?
    var payer: String? {
        didSet { if oldValue != nil && oldValue != payer { endVerification() } }
    }
    private(set) var verificationID = UUID()
    private var verifiedUntil: ContinuousClock.Instant?

    func endVerification() {
        verifiedUntil = nil
        verificationID = UUID()
    }

    func verifyPayment(_ call: Request, amount: String) async throws {
        let chat = call.app == nil && call.turnID != nil && call.network == .base
        if chat, let verifiedUntil, .now < verifiedUntil { return }
        let session = verificationID
        status = "Confirm on your Mac"
        try await OwnerAuth.authenticateForSigning(reason: "pay Boundless \(amount) on \(call.network.label)")
        try Task.checkCancellation()
        guard session == verificationID, call.current(), payer == call.reviewedPayer else { throw PaymentCancelled() }
        if chat { verifiedUntil = .now.advanced(by: .seconds(3600)) }
    }

    private var loadedRail: BoundlessRail?
    private var catalog: [Model] = []
    private var funds: UInt64?
    var revision = UUID()
    var reviewWindow: NSAlert?
    var chatPayment: ChatPayment?
    var activeID: UUID?

    init(supervisor: Supervisor, settings: AppSettings, ledger: SpendLedger, folder: URL) {
        self.supervisor = supervisor
        self.settings = settings
        self.ledger = ledger
        self.folder = folder
    }

    var rail: BoundlessRail { settings.boundlessRail }
    var models: [Model] { loadedRail == rail ? catalog : [] }
    var balance: UInt64? { loadedRail == rail ? funds : nil }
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
        if refreshing { return "Checking Boundless…" }
        if receipts.contains(where: \.blocksNewRequest) { return "Refresh to check the previous payment." }
        if payer == nil { return walletMissing ? "Set up your Boundless wallet." : "Refresh to check your wallet." }
        guard let balance else { return "Refresh to check your balance." }
        if balance < 1_000 { return "Add \(rail.token) on \(rail.label)." }
        if !models.contains(where: { $0.id == model }) { return "Choose an available model." }
        return nil
    }
    var cap: UInt64 {
        let policy = AppSettings.spendPolicy(in: .standard)
        return min(BoundlessPayment.maxPerRequest, policy.enabled ? policy.perCallLimitMicroUSD : .max)
    }
    var refusal: String? {
        if rail == .tempo || !BoundlessRail.options.contains(rail) { return "Choose a supported Base network in Boundless." }
        if !settings.effectiveSecurityProfile.allowsTokenInference || settings.offlineSessionEnforced {
            return "Cloud inference is off in this security level."
        }
        if !settings.walletTermsAccepted { return "Review the wallet terms in Cloud before using Boundless." }
        if settings.tokenTor && supervisor.phase != .running { return "Start Tor to use the selected connection." }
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

    func clearSensitiveState() {
        revision = UUID()
        payer = nil
        loadedRail = nil
        catalog = []
        funds = nil
        status = nil
        message = nil
        journal = nil
        refreshing = false
        chatPayment?.response.finish()
        chatPayment = nil
        if let reviewWindow, let parent = reviewWindow.window.sheetParent {
            parent.endSheet(reviewWindow.window, returnCode: .cancel)
        }
    }

    func select(_ choice: BoundlessRail) {
        guard !busy, choice != rail, BoundlessRail.options.contains(choice) else { return }
        clearSensitiveState()
        settings.boundlessRail = choice
    }

    func check(_ version: UUID, _ network: BoundlessRail) throws {
        try Task.checkCancellation()
        guard revision == version, network == rail else { throw Failure("Network or security settings changed. Review again.") }
        if let reason = refusal { throw Failure(reason) }
    }

    func loadLocalReceipts() async {
        guard settings.effectiveSecurityProfile.allowsTokenInference, settings.walletTermsAccepted, journal == nil,
              FileManager.default.fileExists(atPath: folder.appending(path: "boundless-payments.sealed").path) else { return }
        let version = revision
        if let loaded = try? await BoundlessJournal(folder: folder), version == revision, journal == nil { journal = loaded }
    }

    func openHistory(version: UUID, network: BoundlessRail) async throws {
        if journal != nil { return }
        let loaded: BoundlessJournal
        do { loaded = try await BoundlessJournal(folder: folder) }
        catch { throw Failure("Couldn’t open payment history. Unlock Keychain and check storage before continuing.") }
        try check(version, network)
        if journal == nil { journal = loaded }
    }

    func save(_ entry: BoundlessReceipt) throws {
        guard journal != nil else { throw Failure("Unlock payment history first.") }
        do { try journal?.save(entry) }
        catch { throw Failure("Couldn’t update payment history. Check free space and permissions, then refresh.") }
        // Native Chat and Connected Apps both refer to this exact payment, even after a later refresh.
        if entry.state == .debited || entry.state == .unused {
            if let turn = entry.turnID {
                AppDelegate.current?.madeChat?.applyUsageReceipt(entry.usage, for: turn)
            } else if entry.appID != nil {
                AppDelegate.current?.door.recordBoundlessPayment(entry.id, usage: entry.state == .unused ? nil : entry.usage)
            }
        }
    }

    func refresh() async {
        guard !busy, !refreshing, rail != .tempo else { return }
        if let reason = refusal {
            message = reason
            return
        }
        let version = revision, network = rail
        refreshing = true
        message = nil
        defer { if revision == version { refreshing = false } }
        do {
            let address: String?
            do { address = try await BoundlessPayment.address() }
            catch {
                try check(version, network)
                payer = nil
                loadedRail = nil
                throw Failure("Couldn’t read the Boundless wallet. Unlock Keychain, then refresh.")
            }
            try check(version, network)
            payer = address
            loadedRail = network
            funds = nil
            let client = transport(Chat.newIdentity())
            if let address {
                try await openHistory(version: version, network: network)
                for entry in receipts where entry.needsCheck {
                    try check(version, network)
                    do { _ = try await reconcile(entry, via: client) }
                    catch { message = "Payment check incomplete. Refresh again before sending another request." }
                }
                try check(version, network)
                let current = try? await client.balance(payer: address)
                try check(version, network)
                funds = current?.balance
                if current == nil { message = "Couldn’t check your balance on \(network.label)." }
            }
            let (_, items) = try await fetchModels(client)
            try check(version, network)
            catalog = items
        } catch {
            if revision == version, !Task.isCancelled {
                catalog = []
                message = (error as? Failure)?.message ?? "Couldn’t refresh Boundless. Check your connection."
            }
        }
    }

    func updateBalance(_ client: BoundlessTransport, for address: String, version: UUID) async {
        guard version == revision, address == payer, client.network == rail.rawValue, refusal == nil else { return }
        let result = try? await client.balance(payer: address)
        if version == revision, address == payer, client.network == rail.rawValue { funds = result?.balance }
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
