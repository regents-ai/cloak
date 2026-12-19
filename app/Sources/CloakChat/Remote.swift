import CloakControl
import CloakFFI
import CloakHost
import CryptoKit
import Foundation
import Security
import Synchronization

public struct EVMWalletKeychain: Sendable {
    public let service: String, label: String
    private static let storeLock = NSLock()
    public init(serviceName: String, label: String) { self.service = KeychainStore.service(serviceName); self.label = label }
    private var base: [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service] }

    @concurrent public func address(interactive: Bool = true) async throws(Keychain.Failure) -> String? {
        let r = KeychainStore.readAttributes(matching: base, interactive: interactive)
        if r.status == errSecItemNotFound { return nil }
        guard r.status == errSecSuccess, let addr = r.attributes?[kSecAttrAccount as String] as? String else { throw Keychain.Failure(status: r.status) }
        return addr
    }

    public func key(interactive: Bool = true) throws(Keychain.Failure) -> Data {
        let r = KeychainStore.readData(matching: base, migrationLabel: label, interactive: interactive)
        guard r.status == errSecSuccess, let k = r.data, k.count == 32 else { throw Keychain.Failure(status: r.status) }
        return k
    }

    @concurrent public func store(key: Data, address: String) async throws(Keychain.Failure) {
        let status: OSStatus = Self.storeLock.withLock {
            let ex = KeychainStore.readAttributes(matching: base)
            if ex.status == errSecSuccess { return errSecDuplicateItem }
            if ex.status != errSecItemNotFound { return ex.status }
            var item = base; item[kSecAttrAccount as String] = address
            return KeychainStore.addUnique(base: item, label: label, data: key)
        }
        guard status == errSecSuccess else { throw Keychain.Failure(status: status) }
    }
}

public enum OfflineWalletProvision: Sendable { case create, importHex(String), importData(Data) }
public protocol EVMWalletKeychainNamespace: Sendable { static var storage: EVMWalletKeychain { get } }
public extension EVMWalletKeychainNamespace {
    static var service: String { storage.service }
    @concurrent static func address() async throws(Keychain.Failure) -> String? { try await storage.address() }
    static func key() throws(Keychain.Failure) -> Data { try storage.key() }
    @concurrent static func store(key: Data, address: String) async throws(Keychain.Failure) { try await storage.store(key: key, address: address) }
    static func provision(_ kind: OfflineWalletProvision) async throws(RemoteStop) -> String {
        let store = Self.storage
        return switch kind {
        case .create: try await Remote.createOffline { k, a in try await store.store(key: k, address: a) }
        case .importHex(let h): try await Remote.importOffline(privateKeyHex: h) { k, a in try await store.store(key: k, address: a) }
        case .importData(let d): try await Remote.importOffline(keyData: d) { k, a in try await store.store(key: k, address: a) }
        }
    }
}
public enum WalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.wallet", label: "Regents Cloak wallet") }
public enum VeniceWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.venice-wallet", label: "Regents Cloak Venice wallet") }
public enum SurplusWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.surplus-wallet", label: "Regents Cloak Surplus wallet") }
public enum ArcWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.arc-wallet", label: "Regents Cloak Arc wallet") }
public enum TaskmarketWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.taskmarket-wallet", label: "Regents Cloak Taskmarket wallet") }
public enum OpenGradientWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.opengradient-wallet", label: "Regents Cloak OpenGradient Base wallet") }
public enum ArkhaiWalletKeychain: EVMWalletKeychainNamespace { public static let storage = EVMWalletKeychain(serviceName: "sh.regents.cloak.arkhai-wallet", label: "Regents Cloak Arkhai wallet") }

public enum WalletPresence: Sendable, Equatable {
    case looking, unreadable, absent, creating, held(address: String)
    public init(_ read: Result<String?, Keychain.Failure>) {
        switch read { case .success(let a?): self = .held(address: a); case .success(nil): self = .absent; case .failure: self = .unreadable }
    }
    public var address: String? { if case .held(let a) = self { a } else { nil } }
    public mutating func create() -> Bool { guard self == .absent else { return false }; self = .creating; return true }
}

actor TempoGate {
    static let shared = TempoGate()
    private var busy = false, waiters: [CheckedContinuation<Void, Never>] = []
    func run<T: Sendable>(_ operation: @Sendable () async throws(RemoteStop) -> T) async throws(RemoteStop) -> T {
        if busy { await withCheckedContinuation { waiters.append($0) } }
        busy = true; defer { if waiters.isEmpty { busy = false } else { waiters.removeFirst().resume() } }
        guard !Task.isCancelled else { throw RemoteStop(code: .failed, detail: "cancelled while queued for Tempo wallet") }
        return try await operation()
    }
}

public struct DepositStore: Sendable {
    public let file: URL; private let key: SymmetricKey
    private static let tag = Data("deposit".utf8), lock = NSLock()
    public init(folder: URL, key: SymmetricKey) { file = folder.appending(path: "deposit"); self.key = key }

    public func load() throws -> Data? { try Self.lock.withLock { try loadUnlocked() } }
    private func loadUnlocked() throws -> Data? {
        guard FileManager.default.fileExists(atPath: file.path) else { return nil }
        return try ChaChaPoly.open(ChaChaPoly.SealedBox(combined: Data(contentsOf: file)), using: key, authenticating: Self.tag)
    }

    public func keep(_ deposit: Data) throws { try Self.lock.withLock { try keepUnlocked(deposit) } }
    private func keepUnlocked(_ deposit: Data) throws {
        if try JSONSerialization.jsonObject(with: deposit, options: .fragmentsAllowed) is NSNull { do { try FileManager.default.removeItem(at: file) } catch CocoaError.fileNoSuchFile {}; return }
        try Places.makeOwnerOnly(file.deletingLastPathComponent())
        try ConversationStore.replace(file, with: try ChaChaPoly.seal(deposit, using: key, authenticating: Self.tag).combined)
    }

    package func forgetIfUnchanged(_ previous: Data) throws {
        try Self.lock.withLock { guard let current = try loadUnlocked(), current == previous else { return }; try keepUnlocked(Data("null".utf8)) }
    }
}

public typealias Exchange = @Sendable (_ request: @escaping @Sendable () throws -> Data, _ keep: @escaping @Sendable (Data) throws -> Void) async throws -> Data

public struct RemoteStop: Error, LocalizedError, Equatable, Sendable {
    public enum Code: String, Sendable, Decodable {
        case noFunds = "no_funds", walletRefused = "wallet_refused", rootKeyRetired = "root_key_retired", modelUnavailable = "model_unavailable"
        case torDown = "tor_down", torExitBlocked = "tor_exit_blocked", answerRefused = "answer_refused", failed, unreachable
    }
    public let code: Code, detail: String
    public fileprivate(set) var paymentUnconfirmed = false
    public var errorDescription: String? { detail }
    public init(code: Code, detail: String) { self.code = code; self.detail = detail }
}

public struct Amount: Sendable, Equatable, Comparable, Codable {
    public let units: UInt64
    public init(units: UInt64) { self.units = units }
    public init(from decoder: any Decoder) throws {
        guard let u = UInt64(try decoder.singleValueContainer().decode(String.self)) else { throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "not an amount")) }
        units = u
    }
    public func encode(to encoder: any Encoder) throws { var c = encoder.singleValueContainer(); try c.encode(String(units)) }

    public init?(dollars text: String) {
        var t = text.trimmingCharacters(in: .whitespaces); if t.hasPrefix("$") { t.removeFirst() }
        let parts = t.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false), digits = Set("0123456789")
        guard let whole = parts.first, !whole.isEmpty, whole.allSatisfy(digits.contains) else { return nil }
        let frac = parts.count == 2 ? parts[1] : ""
        guard frac.count <= 6, frac.allSatisfy(digits.contains), let dollars = UInt64(whole) else { return nil }
        let (scaled, over) = dollars.multipliedReportingOverflow(by: 1_000_000)
        let (u, past) = scaled.addingReportingOverflow(UInt64(frac.padding(toLength: 6, withPad: "0", startingAt: 0))!)
        guard !over, !past, u > 0 else { return nil }; self.units = u
    }

    public static func parseSaturatedDecimal(_ text: String) -> Amount? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return !t.isEmpty && t.allSatisfy({ $0.isASCII && $0.isNumber }) ? Amount(units: UInt64(t) ?? .max) : nil
    }

    public var dollars: Decimal { Decimal(units) / 1_000_000 }
    public static func < (a: Amount, b: Amount) -> Bool { a.units < b.units }
}

public struct Look: Sendable, Equatable, Decodable {
    public struct Model: Sendable, Equatable, Decodable, Identifiable {
        public let id: String, pricing: Pricing, created: Double?
        public var createdAt: Date? { created.flatMap(CloudModelFreshness.dateFromUnix) }
        public init(id: String, pricing: Pricing, created: Double? = nil) { self.id = id; self.pricing = pricing; self.created = created }
    }
    public struct Pricing: Sendable, Equatable, Decodable { public let input: Double, output: Double }
    public struct Deposit: Sendable, Equatable, Decodable {
        public let deposit: Amount, spent: Amount, closeRequestedAt: UInt64?, withdrawAt: UInt64?, gone: Bool?
        public var left: Amount { Amount(units: deposit.units.saturatingSub(spent.units)) }
    }
    public struct AccountConfig: Sendable, Equatable, Decodable {
        public struct Owner: Sendable, Equatable, Decodable, Identifiable {
            public let owner: String, weight: UInt8
            public var id: String { owner.lowercased() }
        }
        public let commitment: String, rootKeyRetired: Bool, version: UInt64?, threshold: UInt8?, owners: [Owner]?
    }
    public let balance: Amount, least: Amount, setup: Bool, models: [Model], deposit: Deposit?, providerUnreachable: Bool?, accountConfig: AccountConfig?
}

public struct RemoteAnswer: Sendable, Equatable {
    public let text: String, tokens: Tokens?, voucherDeltaMicroUSD: UInt64?
    public init(text: String, tokens: Tokens?, voucherDeltaMicroUSD: UInt64?) { self.text = text; self.tokens = tokens; self.voucherDeltaMicroUSD = voucherDeltaMicroUSD }
}

public enum Remote {
    public typealias Key = @Sendable () throws -> Data

    public static func create(exchange: Exchange, store: @Sendable (_ key: Data, _ address: String) async throws -> Void) async throws(RemoteStop) -> String {
        struct Made: Decodable { let key: String, address: String }
        let made: Made = try await run(exchange) { ["op": "create"] }
        guard let key = Data(hex: made.key), key.count == 32 else { throw RemoteStop(code: .failed, detail: "the new key is not 32 bytes") }
        do { try await store(key, made.address) } catch { throw RemoteStop(code: .failed, detail: "cannot keep the new wallet: \(error)") }
        return made.address
    }

    public static func createOffline(store: @Sendable (_ key: Data, _ address: String) async throws -> Void) async throws(RemoteStop) -> String {
        var key = Data(count: 32)
        defer { Places.zeroize(&key) }
        guard key.withUnsafeMutableBytes({ SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }) == errSecSuccess else {
            throw RemoteStop(code: .failed, detail: "random key generation failed")
        }
        return try await importOffline(keyData: key, store: store)
    }

    public static func importOffline(privateKeyHex: String, store: @Sendable (_ key: Data, _ address: String) async throws -> Void) async throws(RemoteStop) -> String {
        let cleaned = privateKeyHex.trimmingCharacters(in: .whitespacesAndNewlines)
        let stripped = cleaned.hasPrefix("0x") || cleaned.hasPrefix("0X") ? String(cleaned.dropFirst(2)) : cleaned
        guard var key = Data(hex: stripped), key.count == 32 else { throw RemoteStop(code: .failed, detail: "Enter a 64-character hex private key.") }
        defer { Places.zeroize(&key) }
        return try await importOffline(keyData: key, store: store)
    }

    public static func importOffline(keyData: Data, store: @Sendable (_ key: Data, _ address: String) async throws -> Void) async throws(RemoteStop) -> String {
        guard keyData.count == 32 else { throw RemoteStop(code: .failed, detail: "Private key must be 32 bytes.") }
        struct Req: Encodable { let privateKeyHex: String }; struct Res: Decodable { let address: String }
        let hex = keyData.cloakHexString
        let derived: Res
        do { derived = try CloakFFI.invoke("vault.derive_evm_address", params: Req(privateKeyHex: hex)) }
        catch { throw RemoteStop(code: .failed, detail: "Invalid private key: \(error.localizedDescription)") }
        do { try await store(keyData, derived.address) } catch { throw RemoteStop(code: .failed, detail: "cannot keep the wallet: \(error)") }
        return derived.address
    }

    public static func look(address: String, deposits: DepositStore, exchange: Exchange) async throws(RemoteStop) -> Look {
        let sent = Mutex<Data?>(nil)
        let look: Look = try await run(exchange, keep: deposits.keep) {
            let raw = try deposits.load(); sent.withLock { $0 = raw }
            return ["op": "wallet", "address": address, "deposit": try raw.map { try JSONSerialization.jsonObject(with: $0) } ?? NSNull()]
        }
        if look.deposit?.gone == true, let prev = sent.withLock({ $0 }) {
            do { try deposits.forgetIfUnchanged(prev) } catch { throw RemoteStop(code: .failed, detail: "cannot forget the closed deposit: \(error)") }
        }
        return look
    }

    public static func send(_ turn: UUID, in conversation: Conversation, model: String, identity: String, key: @escaping Key, deposits: DepositStore, exchange: Exchange, attributeCloak: Bool = false) async throws(RemoteStop) -> String {
        try await sendWithReceipt(turn, in: conversation, model: model, identity: identity, key: key, deposits: deposits, exchange: exchange, attributeCloak: attributeCloak).text
    }

    public static func sendWithReceipt(_ turn: UUID, in conversation: Conversation, model: String, identity: String, key: @escaping Key, deposits: DepositStore, exchange: Exchange, attributeCloak: Bool = false) async throws(RemoteStop) -> RemoteAnswer {
        guard let messages = messages(for: turn, in: conversation) else { throw RemoteStop(code: .failed, detail: "the turn is not in the conversation") }
        let body: Data
        do { body = try JSONSerialization.data(withJSONObject: ["model": model, "messages": messages, "stream": false], options: .withoutEscapingSlashes) }
        catch { throw RemoteStop(code: .failed, detail: "cannot build the body: \(error)") }
        let res = try await completeWithReceipt(body, identity: identity, key: key, deposits: deposits, exchange: exchange, attributeCloak: attributeCloak)
        do throws(RemoteStop) {
            return RemoteAnswer(
                text: try content(of: res.completion), tokens: parseTokens(from: res.completion),
                voucherDeltaMicroUSD: res.voucherDeltaMicroUSD)
        } catch {
            var stop = error
            stop.paymentUnconfirmed = true
            throw stop
        }
    }

    public static func parseTokens(from completion: Data) -> Tokens? {
        guard let usage = (try? JSONSerialization.jsonObject(with: completion) as? [String: Any])?["usage"] as? [String: Any],
              let input = (usage["prompt_tokens"] as? Int) ?? (usage["input_tokens"] as? Int),
              let output = (usage["completion_tokens"] as? Int) ?? (usage["output_tokens"] as? Int), input >= 0, output >= 0 else { return nil }
        return Tokens(input: input, output: output)
    }

    package static func depositCumulative(from depositData: Data?) -> (channelId: String, cumulativeAmount: UInt64)? {
        guard let depositData, let root = try? JSONSerialization.jsonObject(with: depositData) as? [String: Any], let channelId = root["channelId"] as? String, !channelId.isEmpty,
              let units = (root["cumulativeAmount"] as? String).flatMap(UInt64.init) ?? (root["cumulativeAmount"] as? NSNumber)?.uint64Value else { return nil }
        return (channelId, units)
    }

    package static func voucherDelta(before: (channelId: String, cumulativeAmount: UInt64)?, after: (channelId: String, cumulativeAmount: UInt64)?) -> UInt64? {
        guard let after else { return nil }
        if let before, before.channelId == after.channelId { return after.cumulativeAmount > before.cumulativeAmount ? after.cumulativeAmount - before.cumulativeAmount : nil }
        return after.cumulativeAmount > 0 ? after.cumulativeAmount : nil
    }

    public static func content(of completion: Data) throws(RemoteStop) -> String {
        struct Comp: Decodable { struct Choice: Decodable { struct Said: Decodable { let content: String?, refusal: String? }; let message: Said, finish_reason: String? }; let choices: [Choice] }
        guard let choices = try? JSONDecoder().decode(Comp.self, from: completion).choices else { throw RemoteStop(code: .failed, detail: "the provider's completion did not read") }
        guard let choice = choices.first else { throw RemoteStop(code: .failed, detail: "the provider gave no choice") }
        guard let content = choice.message.content, choice.message.refusal == nil, [nil, "stop", "length"].contains(choice.finish_reason),
              !content.unicodeScalars.allSatisfy(\.properties.isWhitespace) else { throw RemoteStop(code: .answerRefused, detail: "finish reason \(choice.finish_reason ?? "none")") }
        return content
    }

    public static func complete(_ body: Data, identity: String, key: @escaping Key, deposits: DepositStore, exchange: Exchange, attributeCloak: Bool = false) async throws(RemoteStop) -> Data {
        try await completeWithReceipt(body, identity: identity, key: key, deposits: deposits, exchange: exchange, attributeCloak: attributeCloak).completion
    }

    public static func completeWithReceipt(
        _ body: Data, identity: String, key: @escaping Key, deposits: DepositStore, exchange: Exchange,
        attributeCloak: Bool = false, maximumMicroUSD: UInt64? = nil
    ) async throws(RemoteStop) -> (completion: Data, voucherDeltaMicroUSD: UInt64?) {
        try await TempoGate.shared.run { () async throws(RemoteStop) in
            let initial: Data?
            do { initial = try deposits.load() }
            catch { throw RemoteStop(code: .failed, detail: "Cannot read the Tempo deposit.") }
            let before = Self.depositCumulative(from: initial)
            let progress = Mutex((started: false, delta: UInt64?.none))
            struct Completed: Decodable { let completion: String }
            do throws(RemoteStop) {
                let completed: Completed = try await run(exchange, keep: { frame in
                    // Count only this send's voucher, even if another wallet refresh finishes concurrently.
                    if let delta = voucherDelta(before: before, after: depositCumulative(from: frame)) {
                        progress.withLock { $0.delta = delta }
                    }
                    try deposits.keep(frame)
                }) {
                    let deposit = try initial.map { try JSONSerialization.jsonObject(with: $0) } ?? NSNull()
                    var frame: [String: Any] = ["op": "send", "key": try hexKey(key), "deposit": deposit,
                                                "body": String(decoding: body, as: UTF8.self), "identity": identity]
                    if attributeCloak { frame["attribute_cloak"] = true }
                    if let maximumMicroUSD {
                        // An older guest must not interpret a capped send as an ordinary send.
                        frame["op"] = "send_with_budget"
                        frame["maximum_micro_usd"] = maximumMicroUSD
                    }
                    progress.withLock { $0.started = true }
                    return frame
                }
                return (Data(completed.completion.utf8), progress.withLock { $0.delta })
            } catch {
                var stop = error
                let (started, delta) = progress.withLock { $0 }
                stop.paymentUnconfirmed =
                    delta != nil
                    || (started && [.failed, .unreachable, .torDown, .torExitBlocked, .answerRefused].contains(error.code))
                throw stop
            }
        }
    }

    public static func models(exchange: Exchange) async throws(RemoteStop) -> Data { struct Listed: Decodable { let models: String }; return Data((try await run(exchange) { ["op": "models"] } as Listed).models.utf8) }

    public static func close(model: String, key: @escaping Key, deposits: DepositStore, exchange: Exchange) async throws(RemoteStop) {
        try await TempoGate.shared.run { () async throws(RemoteStop) in struct Closed: Decodable {}; let _: Closed = try await run(exchange, keep: deposits.keep) { ["op": "close", "key": try hexKey(key), "deposit": try kept(deposits), "model": model] } }
    }

    public static func withdraw(key: @escaping Key, deposits: DepositStore, exchange: Exchange) async throws(RemoteStop) {
        try await TempoGate.shared.run { () async throws(RemoteStop) in struct Submitted: Decodable { let step: String }; let _: Submitted = try await run(exchange, keep: deposits.keep) { ["op": "withdraw", "key": try hexKey(key), "deposit": try kept(deposits)] } }
    }

    static func messages(for turn: UUID, in conversation: Conversation) -> [[String: String]]? {
        guard let index = conversation.turns.firstIndex(where: { $0.id == turn }) else { return nil }
        return conversation.turns[..<index].flatMap { t in t.answer.map { [["role": "user", "content": t.sent], ["role": "assistant", "content": $0]] } ?? [] } + [["role": "user", "content": conversation.turns[index].sent]]
    }

    public static func veniceSign(_ message: String, key: @escaping Key, exchange: Exchange) async throws(RemoteStop) -> String { (try await run(exchange) { ["op": "venice_sign", "key": try hexKey(key), "message": message] } as Signed).signature }
    public static func veniceTyped(_ typed: Data, key: @escaping Key, exchange: Exchange) async throws(RemoteStop) -> String { (try await run(exchange) { ["op": "venice_typed", "key": try hexKey(key), "typed": String(decoding: typed, as: UTF8.self)] } as Signed).signature }
    public static func veniceFunds(address: String, exchange: Exchange) async throws(RemoteStop) -> Amount { struct Funds: Decodable { let balance: Amount }; return (try await run(exchange) { ["op": "venice_funds", "address": address] } as Funds).balance }
    public static func surplusPermit2Status(address: String, exchange: Exchange) async throws(RemoteStop) -> SurplusPermit2Status { try await run(exchange) { ["op": "surplus_permit2_status", "address": address] } }
    public static func surplusPaymentNonceSettled(address: String, scheme: String, nonce: String, exchange: Exchange) async throws(RemoteStop) -> Bool {
        struct NonceStatus: Decodable { let settled: Bool }; return (try await run(exchange) { ["op": "surplus_payment_nonce_status", "address": address, "scheme": scheme, "nonce": nonce] } as NonceStatus).settled
    }
    public static func surplusPermit2Approve(amount: Amount, key: @escaping Key, exchange: Exchange) async throws(RemoteStop) -> SurplusPermit2ApprovalResult { try await run(exchange) { ["op": "surplus_permit2_approve", "key": try hexKey(key), "amount": String(amount.units)] } }
    public static func surplusPermit2Typed(_ typed: Data, key: @escaping Key, exchange: Exchange) async throws(RemoteStop) -> String { (try await run(exchange) { ["op": "surplus_permit2_typed", "key": try hexKey(key), "typed": String(decoding: typed, as: UTF8.self)] } as Signed).signature }
    public static func veniceSigner(address: String, key: @escaping Key, exchange: @escaping Exchange) -> VeniceSigner {
        VeniceSigner(address: address, personal: { try await veniceSign($0, key: key, exchange: exchange) }, typed: { try await veniceTyped($0, key: key, exchange: exchange) })
    }

    public static func veniceTransport(identity: String, stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>) -> VeniceTransport {
        httpTransport(op: "venice", identity: identity, stream: stream)
    }
    public static func surplusTransport(identity: String, stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>) -> SurplusTransport {
        httpTransport(op: "surplus", identity: identity, stream: stream)
    }
    private static func httpTransport(op: String, identity: String, stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>) -> VeniceTransport {
        { req throws(VeniceUnreachable) in
            let (s, h, b) = try await streamHTTP(op: op, identity: identity, method: req.method, url: req.url, headers: req.headers, body: req.body, stream: stream, makeError: VeniceUnreachable.init(sent:))
            return VeniceResponse(status: s, headers: h, body: b)
        }
    }

    private static func streamHTTP<E: Error & Sendable>(
        op: String, identity: String, method: String, url: URL, headers: [String: String], body: Data?,
        stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>, makeError: @escaping @Sendable (Bool) -> E
    ) async throws(E) -> (Int, [String: String], AsyncThrowingStream<Data, any Error>) {
        let line: Data
        do { line = try JSONSerialization.data(withJSONObject: ["op": op, "identity": identity, "method": method, "url": url.absoluteString, "headers": headers, "body": body.map { String(decoding: $0, as: UTF8.self) } ?? NSNull()] as [String: Any], options: .withoutEscapingSlashes) } catch { throw makeError(false) }
        return try await streamHTTP(line: line, stream: stream, makeError: makeError)
    }

    static func streamHTTP<E: Error & Sendable>(
        line: Data, stream: @escaping @Sendable (Data) async throws -> AsyncThrowingStream<Sender.Piece, any Error>,
        makeError: @escaping @Sendable (Bool) -> E
    ) async throws(E) -> (Int, [String: String], AsyncThrowingStream<Data, any Error>) {
        let pieces: AsyncThrowingStream<Sender.Piece, any Error>; do { pieces = try await stream(line) } catch { throw makeError(false) }
        let (heads, head) = AsyncStream.makeStream(of: Result<(Int, [String: String]), E>.self), (outBody, feed) = AsyncThrowingStream.makeStream(of: Data.self, throwing: (any Error).self)
        let forward = Task {
            var headed = false
            do {
                for try await piece in pieces {
                    switch piece {
                    case .head(let status, let hdrs): headed = true; head.yield(.success((status, hdrs))); head.finish()
                    case .body(let bytes): feed.yield(bytes)
                    case .end(let answer):
                        let ended = try? JSONDecoder().decode(Ended.self, from: answer)
                        guard headed else { head.yield(.failure(makeError(ended?.stop?.code != RemoteStop.Code.torDown.rawValue))); head.finish(); return }
                        if ended?.ok != nil { feed.finish() } else { feed.finish(throwing: makeError(true)) }; return
                    }
                }
                throw Sender.Failure(description: "the stream ended without an answer")
            } catch {
                let d = (error as? Sender.Failure)?.description
                let beforeSend = !headed && (d?.contains("before its turn") == true || d?.contains("before the request") == true || d?.contains("gave no turn") == true)
                head.yield(.failure(makeError(!beforeSend))); head.finish(); feed.finish(throwing: makeError(true))
            }
        }
        feed.onTermination = { _ in forward.cancel() }
        var first = heads.makeAsyncIterator()
        switch await first.next() {
        case .success(let (s, h))?: return (s, h, outBody)
        case .failure(let e)?: throw e
        case nil: forward.cancel(); throw makeError(false)
        }
    }

    private struct Signed: Decodable { let signature: String }
    private struct Ended: Decodable { struct Empty: Decodable {}; struct Stop: Decodable { let code: String }; let ok: Empty?, stop: Stop? }
    private struct Reply<T: Decodable>: Decodable { struct Stop: Decodable { let code: RemoteStop.Code, detail: String }; let ok: T?, stop: Stop? }

    private static func kept(_ deposits: DepositStore) throws -> Any {
        guard let d = try deposits.load() else { throw RemoteStop(code: .failed, detail: "there is no deposit") }
        return try JSONSerialization.jsonObject(with: d)
    }

    static func hexKey(_ key: Key) throws -> String { var b = try key(); defer { Places.zeroize(&b) }; return "0x" + b.cloakHexString }

    static func run<T: Decodable>(_ exchange: Exchange, keep: @escaping @Sendable (Data) throws -> Void = { _ in }, build: @escaping @Sendable () throws -> [String: Any]) async throws(RemoteStop) -> T {
        let answer: Data
        do {
            answer = try await exchange(
                { do { return try JSONSerialization.data(withJSONObject: try build()) } catch { throw RemoteStop(code: .failed, detail: "cannot build the request: \(error)") } },
                { d in do { try keep(d) } catch { throw RemoteStop(code: .failed, detail: "cannot keep the deposit: \(error)") } })
        } catch let stop as RemoteStop { throw stop } catch { throw RemoteStop(code: .unreachable, detail: "\(error)") }
        guard let reply = try? JSONDecoder().decode(Reply<T>.self, from: answer) else { throw RemoteStop(code: .failed, detail: "the sender's answer did not read") }
        if let ok = reply.ok { return ok }; if let stop = reply.stop { throw RemoteStop(code: stop.code, detail: stop.detail) }
        throw RemoteStop(code: .failed, detail: "the sender's answer is empty")
    }
}

extension Data {
    init?(hex: String) {
        let body = (hex.hasPrefix("0x") || hex.hasPrefix("0X")) ? hex.dropFirst(2) : Substring(hex)
        let digits = Array(body.utf8); guard digits.count.isMultiple(of: 2) else { return nil }
        var bytes: [UInt8] = []; bytes.reserveCapacity(digits.count / 2)
        for i in stride(from: 0, to: digits.count, by: 2) {
            guard let b = UInt8(String(decoding: digits[i...i + 1], as: UTF8.self), radix: 16) else { return nil }; bytes.append(b)
        }
        self.init(bytes)
    }
}
