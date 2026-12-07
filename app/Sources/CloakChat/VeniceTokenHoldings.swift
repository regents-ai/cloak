import Foundation
import Network

/// Official Base Mainnet (chain ID 8453) ERC-20 contracts for Venice's on-chain
/// token ecosystem. All three tokens use 18 decimals and standard `balanceOf(address)`.
///
/// Strictly separated from Venice API daily DIEM credits (`GET /api_keys/rate_limits`)
/// and Base USDC x402 prepaid credit (`GET /x402/balance/{address}`).
public enum VeniceBaseTokens {
    /// Liquid VVV token on Base Mainnet (18 decimals).
    public static let vvvContract = "0xacfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf"
    /// Staked VVV (`sVVV`) receipt token on Base Mainnet (18 decimals).
    public static let svvvContract = "0x321b7ff75154472B18EDb199033fF4D116F340Ff"
    /// Liquid DIEM token on Base Mainnet (18 decimals).
    public static let diemContract = "0xF4d97F2da56e8c3098f3a8D538DB630A2606a024"

    public static let defaultBaseRPCURLs: [URL] = [
        URL(string: "https://mainnet.base.org")!,
        URL(string: "https://base-rpc.publicnode.com")!,
        URL(string: "https://1rpc.io/base")!,
    ]

    /// Strict validation of a 20-byte `0x`-prefixed Ethereum/Base address.
    public static func normalizedAddress(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count == 42, trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X") else {
            return nil
        }
        let hexPart = trimmed.dropFirst(2)
        guard hexPart.allSatisfy(\.isHexDigit) else { return nil }
        return "0x" + hexPart.lowercased()
    }

    /// Encodes ERC-20 `balanceOf(address)` calldata (`0x70a08231` + 32-byte left-padded address).
    public static func encodeBalanceOfCall(address: String) -> String? {
        guard let norm = normalizedAddress(address) else { return nil }
        let hexAddr = norm.dropFirst(2)
        return "0x70a08231" + String(repeating: "0", count: 24) + hexAddr
    }

    /// Decodes a 256-bit unsigned hex string (e.g. `"0x000...de0b6b3a7640000"`) into
    /// an exact base-10 integer string without floating-point rounding or 64-bit overflow.
    public static func decodeUint256DecimalString(fromHex rawHex: String) -> String? {
        let trimmed = rawHex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("0x") || trimmed.hasPrefix("0X") else { return nil }
        let hexDigits = trimmed.dropFirst(2)
        guard !hexDigits.isEmpty, hexDigits.count <= 64, hexDigits.allSatisfy(\.isHexDigit) else {
            return nil
        }
        // Arbitrary-precision base-16 -> base-10 conversion (little-endian decimal digits).
        var dec: [UInt8] = [0]
        for ch in hexDigits {
            guard let nibble = ch.hexDigitValue else { return nil }
            var carry = nibble
            for i in 0..<dec.count {
                let value = Int(dec[i]) * 16 + carry
                dec[i] = UInt8(value % 10)
                carry = value / 10
            }
            while carry > 0 {
                dec.append(UInt8(carry % 10))
                carry /= 10
            }
        }
        while dec.count > 1 && dec.last == 0 {
            dec.removeLast()
        }
        return dec.reversed().map(String.init).joined()
    }

    /// Formats an 18-decimal base-10 wei string cleanly (e.g. `"12.50"`, `"0"`, `"0.0042"`).
    public static func format18Decimal(_ weiDecimal: String, maxFractionDigits: Int = 4) -> String {
        let clean = weiDecimal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.allSatisfy(\.isASCII), clean.allSatisfy(\.isNumber) else {
            return "—"
        }
        let stripped = String(clean.drop(while: { $0 == "0" }))
        if stripped.isEmpty {
            return "0"
        }
        let whole: String
        let fracFull: String
        if stripped.count <= 18 {
            whole = "0"
            fracFull = String(repeating: "0", count: 18 - stripped.count) + stripped
        } else {
            let splitIdx = stripped.index(stripped.endIndex, offsetBy: -18)
            whole = String(stripped[..<splitIdx])
            fracFull = String(stripped[splitIdx...])
        }
        // Group thousands in `whole` for readability.
        let groupedWhole: String = {
            if let asInt = UInt64(whole) {
                return asInt.formatted(.number)
            }
            return whole
        }()
        let clampedFrac = String(fracFull.prefix(maxFractionDigits))
        let trimmedFrac = String(clampedFrac.reversed().drop(while: { $0 == "0" }).reversed())
        if trimmedFrac.isEmpty {
            if whole == "0" {
                return "<0.\(String(repeating: "0", count: max(0, maxFractionDigits - 1)))1"
            }
            return groupedWhole
        }
        return "\(groupedWhole).\(trimmedFrac)"
    }
}

/// Read-only on-chain Base holdings snapshot (`VVV`, `sVVV`, and liquid `DIEM`).
/// Never includes private keys and is never combined with Venice API credit totals.
public struct VeniceOnChainHoldings: Codable, Equatable, Sendable {
    public let address: String
    /// Base-10 integer string (18 decimals).
    public let vvvWei: String
    /// Base-10 integer string (18 decimals).
    public let svvvWei: String
    /// Base-10 integer string (18 decimals).
    public let diemWei: String
    public let checkedAt: Date
    public let viaTor: Bool

    public init(
        address: String,
        vvvWei: String,
        svvvWei: String,
        diemWei: String,
        checkedAt: Date = .now,
        viaTor: Bool
    ) {
        self.address = address
        self.vvvWei = vvvWei
        self.svvvWei = svvvWei
        self.diemWei = diemWei
        self.checkedAt = checkedAt
        self.viaTor = viaTor
    }

    public var formattedVVV: String { VeniceBaseTokens.format18Decimal(vvvWei) }
    public var formattedSVVV: String { VeniceBaseTokens.format18Decimal(svvvWei) }
    public var formattedDIEM: String { VeniceBaseTokens.format18Decimal(diemWei) }

    public var hasAnyHolding: Bool {
        vvvWei != "0" || svvvWei != "0" || diemWei != "0"
    }
}

public enum VeniceTokenHoldingsError: Error, Equatable, Sendable, LocalizedError {
    case invalidAddress
    case torUnavailable
    case rpcFailed(String)

    public var errorDescription: String? {
        switch self {
        case .invalidAddress:
            "Enter a valid Base address starting with 0x (42 characters)."
        case .torUnavailable:
            "Start Cloak to check on-chain Base holdings over Tor, or turn Tor off."
        case .rpcFailed(let detail):
            "Couldn't read Base token balances (\(detail))."
        }
    }
}

/// Read-only Base Mainnet JSON-RPC client for `VVV`, `sVVV`, and liquid `DIEM`.
/// Uses a single batched `eth_call` request and routes strictly through Tor SOCKS5
/// (`ProxyConfiguration(socksv5Proxy: .unix(path:))`) whenever `torSocket` is supplied.
public enum VeniceTokenHoldingsClient {
    public typealias RPCTransport = @Sendable (_ url: URL, _ body: Data) async throws -> (Data, Int)

    public static func fetch(
        address: String,
        rpcURLs: [URL] = VeniceBaseTokens.defaultBaseRPCURLs,
        torSocket: String? = nil,
        requireTor: Bool = false,
        transport: RPCTransport? = nil
    ) async throws(VeniceTokenHoldingsError) -> VeniceOnChainHoldings {
        guard let normalized = VeniceBaseTokens.normalizedAddress(address),
              let calldata = VeniceBaseTokens.encodeBalanceOfCall(address: normalized)
        else {
            throw .invalidAddress
        }
        if requireTor && (torSocket == nil || torSocket?.isEmpty == true) && transport == nil {
            throw .torUnavailable
        }

        let batchPayload: [[String: Any]] = [
            [
                "jsonrpc": "2.0",
                "id": 1,
                "method": "eth_call",
                "params": [["to": VeniceBaseTokens.vvvContract, "data": calldata], "latest"],
            ],
            [
                "jsonrpc": "2.0",
                "id": 2,
                "method": "eth_call",
                "params": [["to": VeniceBaseTokens.svvvContract, "data": calldata], "latest"],
            ],
            [
                "jsonrpc": "2.0",
                "id": 3,
                "method": "eth_call",
                "params": [["to": VeniceBaseTokens.diemContract, "data": calldata], "latest"],
            ],
        ]
        guard let body = try? JSONSerialization.data(withJSONObject: batchPayload, options: [.withoutEscapingSlashes]) else {
            throw .rpcFailed("couldn't encode RPC batch")
        }

        let activeTransport: RPCTransport = transport ?? makeSessionTransport(torSocket: torSocket)
        let viaTor = torSocket != nil && !(torSocket?.isEmpty ?? true)
        var lastError = "all Base RPC endpoints unreachable"

        for url in rpcURLs {
            do {
                let (data, status) = try await activeTransport(url, body)
                guard (200..<300).contains(status) else {
                    lastError = "HTTP \(status)"
                    continue
                }
                if let parsed = parseBatchResponse(data, address: normalized, viaTor: viaTor) {
                    return parsed
                }
                lastError = "unexpected RPC response"
            } catch {
                lastError = error.localizedDescription
            }
        }
        throw .rpcFailed(lastError)
    }

    static func parseBatchResponse(
        _ data: Data,
        address: String,
        viaTor: Bool,
        now: Date = .now
    ) -> VeniceOnChainHoldings? {
        guard let items = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
            return nil
        }
        var results: [Int: String] = [:]
        for item in items {
            guard let id = item["id"] as? Int,
                  let hex = item["result"] as? String,
                  let dec = VeniceBaseTokens.decodeUint256DecimalString(fromHex: hex)
            else { continue }
            results[id] = dec
        }
        guard let vvv = results[1], let svvv = results[2], let diem = results[3] else {
            return nil
        }
        return VeniceOnChainHoldings(
            address: address,
            vvvWei: vvv,
            svvvWei: svvv,
            diemWei: diem,
            checkedAt: now,
            viaTor: viaTor)
    }

    private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(
            _ session: URLSession,
            task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest,
            completionHandler: @escaping (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }
    }

    private static func makeSessionTransport(torSocket: String?) -> RPCTransport {
        return { url, body in
            let config = URLSessionConfiguration.ephemeral
            config.timeoutIntervalForRequest = 15
            config.timeoutIntervalForResource = 20
            config.httpCookieStorage = nil
            config.httpShouldSetCookies = false
            config.urlCache = nil
            if let torSocket, !torSocket.isEmpty {
                let proxy = ProxyConfiguration(socksv5Proxy: .unix(path: torSocket))
                // Assign a fresh per-call IsolateSOCKSAuth credential so Base RPC
                // holdings reads never share a Tor circuit with chat or wallet traffic.
                proxy.applyCredential(username: UUID().uuidString.replacingOccurrences(of: "-", with: ""), password: "cloak")
                config.proxyConfigurations = [proxy]
            }
            let delegate = NoRedirectDelegate()
            let session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
            defer { session.finishTasksAndInvalidate() }
            var req = URLRequest(url: url)
            req.httpMethod = "POST"
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = body
            let (data, response) = try await session.data(for: req)
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            return (data, status)
        }
    }
}
