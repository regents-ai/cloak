import Foundation
import Network

public enum VeniceBaseTokens {
    public static let vvvContract = "0xacfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf"
    public static let svvvContract = "0x321b7ff75154472B18EDb199033fF4D116F340Ff"
    public static let diemContract = "0xF4d97F2da56e8c3098f3a8D538DB630A2606a024"
    public static let defaultBaseRPCURLs: [URL] = [
        URL(string: "https://mainnet.base.org")!, URL(string: "https://base-rpc.publicnode.com")!, URL(string: "https://1rpc.io/base")!,
    ]

    public static func normalizedAddress(_ raw: String) -> String? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.count == 42, t.hasPrefix("0x") || t.hasPrefix("0X"), t.dropFirst(2).allSatisfy(\.isHexDigit) else { return nil }
        return "0x" + t.dropFirst(2).lowercased()
    }

    public static func encodeBalanceOfCall(address: String) -> String? {
        normalizedAddress(address).map { "0x70a08231" + String(repeating: "0", count: 24) + $0.dropFirst(2) }
    }

    public static func decodeUint256DecimalString(fromHex rawHex: String) -> String? {
        let t = rawHex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("0x") || t.hasPrefix("0X") else { return nil }
        let hexDigits = t.dropFirst(2)
        guard !hexDigits.isEmpty, hexDigits.count <= 64, hexDigits.allSatisfy(\.isHexDigit) else { return nil }
        var dec: [UInt8] = [0]
        for ch in hexDigits {
            guard var carry = ch.hexDigitValue else { return nil }
            for i in dec.indices {
                let v = Int(dec[i]) * 16 + carry; dec[i] = UInt8(v % 10); carry = v / 10
            }
            while carry > 0 { dec.append(UInt8(carry % 10)); carry /= 10 }
        }
        while dec.count > 1 && dec.last == 0 { dec.removeLast() }
        return dec.reversed().map(String.init).joined()
    }

    public static func format18Decimal(_ weiDecimal: String, maxFractionDigits: Int = 4) -> String {
        let clean = weiDecimal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.allSatisfy(\.isASCII), clean.allSatisfy(\.isNumber) else { return "—" }
        let stripped = String(clean.drop { $0 == "0" })
        if stripped.isEmpty { return "0" }
        let whole: String, fracFull: String
        if stripped.count <= 18 {
            whole = "0"; fracFull = String(repeating: "0", count: 18 - stripped.count) + stripped
        } else {
            let split = stripped.index(stripped.endIndex, offsetBy: -18)
            whole = String(stripped[..<split]); fracFull = String(stripped[split...])
        }
        let groupedWhole = UInt64(whole)?.formatted(.number) ?? whole
        let trimmedFrac = String(fracFull.prefix(maxFractionDigits).reversed().drop { $0 == "0" }.reversed())
        if trimmedFrac.isEmpty {
            return whole == "0" ? "<0.\(String(repeating: "0", count: max(0, maxFractionDigits - 1)))1" : groupedWhole
        }
        return "\(groupedWhole).\(trimmedFrac)"
    }
}

public struct VeniceOnChainHoldings: Codable, Equatable, Sendable {
    public let address, vvvWei, svvvWei, diemWei: String
    public let checkedAt: Date
    public let viaTor: Bool

    public init(address: String, vvvWei: String, svvvWei: String, diemWei: String, checkedAt: Date = .now, viaTor: Bool) {
        self.address = address; self.vvvWei = vvvWei; self.svvvWei = svvvWei
        self.diemWei = diemWei; self.checkedAt = checkedAt; self.viaTor = viaTor
    }

    public var formattedVVV: String { VeniceBaseTokens.format18Decimal(vvvWei) }
    public var formattedSVVV: String { VeniceBaseTokens.format18Decimal(svvvWei) }
    public var formattedDIEM: String { VeniceBaseTokens.format18Decimal(diemWei) }
    public var hasAnyHolding: Bool { vvvWei != "0" || svvvWei != "0" || diemWei != "0" }
}

public enum VeniceTokenHoldingsError: Error, Equatable, Sendable, LocalizedError {
    case invalidAddress, torUnavailable, rpcFailed(String)
    public var errorDescription: String? {
        switch self {
        case .invalidAddress: "Enter a valid Base address starting with 0x (42 characters)."
        case .torUnavailable: "Start Cloak to check on-chain Base holdings over Tor, or turn Tor off."
        case .rpcFailed(let detail): "Couldn't read Base token balances (\(detail))."
        }
    }
}

public enum VeniceTokenHoldingsClient {
    public typealias RPCTransport = @Sendable (_ url: URL, _ body: Data) async throws -> (Data, Int)

    public static func fetch(
        address: String, rpcURLs: [URL] = VeniceBaseTokens.defaultBaseRPCURLs,
        torSocket: String? = nil, requireTor: Bool = false, transport: RPCTransport? = nil
    ) async throws(VeniceTokenHoldingsError) -> VeniceOnChainHoldings {
        guard let normalized = VeniceBaseTokens.normalizedAddress(address),
              let calldata = VeniceBaseTokens.encodeBalanceOfCall(address: normalized) else { throw .invalidAddress }
        if requireTor && (torSocket == nil || torSocket?.isEmpty == true) && transport == nil { throw .torUnavailable }
        let contracts = [VeniceBaseTokens.vvvContract, VeniceBaseTokens.svvvContract, VeniceBaseTokens.diemContract]
        let batch: [[String: Any]] = contracts.enumerated().map { idx, contract in
            ["jsonrpc": "2.0", "id": idx + 1, "method": "eth_call", "params": [["to": contract, "data": calldata], "latest"]]
        }
        guard let body = try? JSONSerialization.data(withJSONObject: batch, options: [.withoutEscapingSlashes]) else {
            throw .rpcFailed("couldn't encode RPC batch")
        }
        let activeTransport = transport ?? makeSessionTransport(torSocket: torSocket)
        let viaTor = !(torSocket?.isEmpty ?? true)
        var lastError = "all Base RPC endpoints unreachable"
        for url in rpcURLs {
            do {
                let (data, status) = try await activeTransport(url, body)
                guard (200..<300).contains(status) else { lastError = "HTTP \(status)"; continue }
                if let parsed = parseBatchResponse(data, address: normalized, viaTor: viaTor) { return parsed }
                lastError = "unexpected RPC response"
            } catch { lastError = error.localizedDescription }
        }
        throw .rpcFailed(lastError)
    }

    static func parseBatchResponse(_ data: Data, address: String, viaTor: Bool, now: Date = .now) -> VeniceOnChainHoldings? {
        guard let items = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return nil }
        var results: [Int: String] = [:]
        for item in items {
            if let id = item["id"] as? Int, let hex = item["result"] as? String,
               let dec = VeniceBaseTokens.decodeUint256DecimalString(fromHex: hex) { results[id] = dec }
        }
        guard let vvv = results[1], let svvv = results[2], let diem = results[3] else { return nil }
        return VeniceOnChainHoldings(address: address, vvvWei: vvv, svvvWei: svvv, diemWei: diem, checkedAt: now, viaTor: viaTor)
    }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    private static func makeSessionTransport(torSocket: String?) -> RPCTransport {
        { url, body in
            let config = URLSessionConfiguration.ephemeral
            config.timeoutIntervalForRequest = 15; config.timeoutIntervalForResource = 20
            config.httpCookieStorage = nil; config.httpShouldSetCookies = false; config.urlCache = nil
            if let torSocket, !torSocket.isEmpty {
                let proxy = ProxyConfiguration(socksv5Proxy: .unix(path: torSocket))
                proxy.applyCredential(username: UUID().uuidString.replacingOccurrences(of: "-", with: ""), password: "cloak")
                config.proxyConfigurations = [proxy]
            }
            let session = URLSession(configuration: config, delegate: NoRedirectDelegate(), delegateQueue: nil)
            defer { session.finishTasksAndInvalidate() }
            var req = URLRequest(url: url); req.httpMethod = "POST"; req.httpBody = body
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            let (data, response) = try await session.data(for: req)
            return (data, (response as? HTTPURLResponse)?.statusCode ?? 0)
        }
    }
}
