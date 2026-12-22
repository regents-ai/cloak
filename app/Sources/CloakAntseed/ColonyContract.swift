import Compression
import Darwin
import Foundation

/// One explicit service mapping for the built-in Antseed Colony worker.
public struct ColonyPlan: Codable, Equatable, Sendable {
    public enum Chain: String, Codable, CaseIterable, Sendable {
        case base = "base-mainnet", test = "base-sepolia"

        public var defaultChainId: UInt64 {
            switch self {
            case .base: 8453
            case .test: 84532
            }
        }
    }

    public var pool = "", service = "", pin = ""
    public var modelID = ""
    public var chain = Chain.base
    public var freePerHour = 0
    /// Optional operator-provided JSON-RPC URL (from a `.command` join file or custom devnet).
    public var customRPC = ""
    /// Optional operator-provided AntseedChannels contract override (`--channels 0x...`).
    public var channelsOverride = ""

    public init() {}

    enum CodingKeys: String, CodingKey {
        case pool, service, pin, modelID, chain, freePerHour, customRPC, channelsOverride
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        pool = try c.decodeIfPresent(String.self, forKey: .pool) ?? ""
        service = try c.decodeIfPresent(String.self, forKey: .service) ?? ""
        pin = try c.decodeIfPresent(String.self, forKey: .pin) ?? ""
        modelID = try c.decodeIfPresent(String.self, forKey: .modelID) ?? ""
        chain = try c.decodeIfPresent(Chain.self, forKey: .chain) ?? .base
        freePerHour = try c.decodeIfPresent(Int.self, forKey: .freePerHour) ?? 0
        customRPC = try c.decodeIfPresent(String.self, forKey: .customRPC) ?? ""
        channelsOverride = try c.decodeIfPresent(String.self, forKey: .channelsOverride) ?? ""
    }

    public var trimmedPool: String { pool.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var trimmedService: String { service.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var trimmedPin: String { pin.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var trimmedCustomRPC: String { customRPC.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var trimmedChannelsOverride: String { channelsOverride.trimmingCharacters(in: .whitespacesAndNewlines) }

    public static func normalizedPoolURL(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard var comps = URLComponents(string: trimmed, encodingInvalidCharacters: false) else { return trimmed }
        comps.scheme = comps.scheme?.lowercased()
        comps.host = comps.host?.lowercased()
        if comps.scheme == "wss" && comps.port == 443 { comps.port = nil }
        if comps.scheme == "ws" && comps.port == 80 { comps.port = nil }
        if comps.path == "/" { comps.path = "" }
        return comps.string ?? trimmed
    }

    public static let maxSSELineBytes = 1024 * 1024

    public static func isLoopbackHost(_ host: String) -> Bool {
        let clean = host.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
            .lowercased()
        if clean == "localhost" || clean == "::1" { return true }
        var v4 = in_addr()
        if inet_pton(AF_INET, clean, &v4) == 1 {
            let ip = UInt32(bigEndian: v4.s_addr)
            return UInt8((ip >> 24) & 0xFF) == 127
        }
        return false
    }

    private static let alwaysBlockedMetadataHosts: Set<String> = [
        "metadata", "metadata.goog", "metadata.google.internal",
        "metadata.azure.internal", "metadata.tencentyun.com", "instance-data",
        "169.254.169.254", "100.100.100.200", "fd00:ec2::254",
    ]

    public static func isNonPublicIPv4(_ o0: UInt8, _ o1: UInt8) -> Bool {
        if o0 == 0 || o0 == 10 || o0 == 127 || o0 >= 224 { return true }
        if o0 == 169 && o1 == 254 { return true }
        if o0 == 172 && (16...31).contains(o1) { return true }
        if o0 == 192 && (o1 == 168 || o1 == 0) { return true }
        if o0 == 100 && (o1 & 0xC0) == 64 { return true }
        if o0 == 198 && (o1 == 18 || o1 == 19) { return true }
        return false
    }

    public static func isNonPublicIPv6(_ bytes: [UInt8]) -> Bool {
        guard bytes.count == 16 else { return true }
        if bytes[0..<10].allSatisfy({ $0 == 0 }) && bytes[10] == 0xFF && bytes[11] == 0xFF {
            return isNonPublicIPv4(bytes[12], bytes[13])
        }
        let seg0 = (UInt16(bytes[0]) << 8) | UInt16(bytes[1])
        let seg1 = (UInt16(bytes[2]) << 8) | UInt16(bytes[3])
        if (seg0 & 0xE000) != 0x2000 { return true }
        if seg0 == 0x2002 { return true }
        if seg0 == 0x2001 && (seg1 == 0 || seg1 == 0x0DB8) { return true }
        return false
    }

    /// Returns true for localhost, `.local`/`.internal`/`home.arpa`, cloud metadata, or non-public IP literals.
    public static func isPrivateOrLocalHost(_ host: String) -> Bool {
        let clean = host.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
            .trimmingCharacters(in: CharacterSet(charactersIn: "."))
            .lowercased()
        if clean.isEmpty || alwaysBlockedMetadataHosts.contains(clean) { return true }
        if clean == "localhost" || clean == "home.arpa"
            || clean.hasSuffix(".localhost") || clean.hasSuffix(".local")
            || clean.hasSuffix(".internal") || clean.hasSuffix(".home.arpa") {
            return true
        }
        var v4 = in_addr()
        if inet_pton(AF_INET, clean, &v4) == 1 {
            let ip = UInt32(bigEndian: v4.s_addr)
            return isNonPublicIPv4(UInt8((ip >> 24) & 0xFF), UInt8((ip >> 16) & 0xFF))
        }
        var v6 = in6_addr()
        if inet_pton(AF_INET6, clean, &v6) == 1 {
            let bytes = withUnsafeBytes(of: v6) { Array($0) }
            return isNonPublicIPv6(bytes)
        }
        return false
    }

    /// Resolves DNS for `url.host` and rejects any private, RFC 1918, link-local, CGNAT,
    /// metadata, or rebinding loopback IP unless the URL explicitly names loopback.
    public static func validateResolvedHostForConnection(url: URL) throws {
        guard let rawHost = url.host, !rawHost.isEmpty else {
            throw AntseedFailure("Invalid address", detail: "Target URL is missing a host.")
        }
        let clean = rawHost.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        let low = clean.trimmingCharacters(in: CharacterSet(charactersIn: ".")).lowercased()
        if alwaysBlockedMetadataHosts.contains(low) {
            throw AntseedFailure("Blocked address", detail: "Blocked connection to metadata host '\(rawHost)'.")
        }
        if low == "onion" || low.hasSuffix(".onion") {
            throw AntseedFailure("Blocked address", detail: "Blocked direct clearnet DNS lookup for .onion host '\(rawHost)'.")
        }
        let permitLoopback = isLoopbackHost(rawHost)
        if !permitLoopback && isPrivateOrLocalHost(rawHost) {
            throw AntseedFailure("Blocked address", detail: "Private, internal, or link-local addresses are blocked ('\(rawHost)').")
        }
        var hints = addrinfo()
        hints.ai_family = AF_UNSPEC
        hints.ai_socktype = SOCK_STREAM
        var res: UnsafeMutablePointer<addrinfo>?
        let status = getaddrinfo(clean, nil, &hints, &res)
        guard status == 0, let first = res else {
            throw AntseedFailure("DNS lookup failed", detail: "Could not resolve host '\(rawHost)'.")
        }
        defer { freeaddrinfo(first) }
        var seenAny = false
        var cur: UnsafeMutablePointer<addrinfo>? = first
        while let entry = cur {
            if let sa = entry.pointee.ai_addr {
                if entry.pointee.ai_family == AF_INET {
                    seenAny = true
                    let sin = sa.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
                    let ip = UInt32(bigEndian: sin.sin_addr.s_addr)
                    let o0 = UInt8((ip >> 24) & 0xFF)
                    let o1 = UInt8((ip >> 16) & 0xFF)
                    let allowed = (permitLoopback && o0 == 127) || !isNonPublicIPv4(o0, o1)
                    if !allowed {
                        throw AntseedFailure(
                            "Blocked address",
                            detail: "Blocked connection to non-public IP resolved for '\(rawHost)'."
                        )
                    }
                } else if entry.pointee.ai_family == AF_INET6 {
                    seenAny = true
                    let sin6 = sa.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { $0.pointee }
                    let bytes = withUnsafeBytes(of: sin6.sin6_addr) { Array($0) }
                    let isV6Loopback = bytes[0..<15].allSatisfy({ $0 == 0 }) && bytes[15] == 1
                    let isV4MappedLoopback = bytes[0..<10].allSatisfy({ $0 == 0 })
                        && bytes[10] == 0xFF && bytes[11] == 0xFF && bytes[12] == 127
                    let allowed = (permitLoopback && (isV6Loopback || isV4MappedLoopback))
                        || !isNonPublicIPv6(bytes)
                    if !allowed {
                        throw AntseedFailure(
                            "Blocked address",
                            detail: "Blocked connection to non-public IPv6 address resolved for '\(rawHost)'."
                        )
                    }
                }
            }
            cur = entry.pointee.ai_next
        }
        if !seenAny {
            throw AntseedFailure("DNS lookup failed", detail: "No addresses resolved for '\(rawHost)'.")
        }
    }

    public static func isValidEthereumAddress(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.wholeMatch(of: /0x[A-Fa-f0-9]{40}/) != nil
            && trimmed.lowercased() != "0x" + String(repeating: "0", count: 40)
    }

    public var poolProblem: String? {
        let p = trimmedPool
        if p.isEmpty { return "Ask the pool operator for its public wss:// address and service name, or import a Join file." }
        guard !pool.contains(where: \.isNewline),
              let url = URLComponents(string: p, encodingInvalidCharacters: false),
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil,
              url.query == nil, url.fragment == nil, (1...65535).contains(url.port ?? 443),
              !p.contains("%"), !p.contains("\\"),
              url.scheme?.lowercased() == "wss" || (url.scheme?.lowercased() == "ws" && Self.isLoopbackHost(host)) else {
            return "Use a public wss:// address without credentials, query or fragment. Only local pools can use ws://."
        }
        if !Self.isLoopbackHost(host) && Self.isPrivateOrLocalHost(host) {
            return "Private, internal, or link-local pool addresses are blocked. Use a public wss:// pool or explicit localhost ws://."
        }
        return nil
    }

    public var serviceProblem: String? {
        let s = trimmedService
        guard !service.contains(where: \.isNewline),
              s.wholeMatch(of: /[A-Za-z0-9][A-Za-z0-9._:\/-]*/) != nil, s != "nothing" else {
            return "Enter one service name from the pool operator."
        }
        return nil
    }

    public var pinProblem: String? {
        let rev = trimmedPin
        guard !pin.contains(where: \.isNewline),
              rev.isEmpty || rev.wholeMatch(of: /[A-Za-z0-9._\/-]+@[A-Fa-f0-9]{40}/) != nil else {
            return "For a pinned model, enter its repository and 40-digit commit, separated by @."
        }
        return nil
    }

    public var rpcProblem: String? {
        let rpc = trimmedCustomRPC
        guard !rpc.isEmpty else { return nil }
        guard !customRPC.contains(where: \.isNewline),
              let url = URLComponents(string: rpc, encodingInvalidCharacters: false),
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil,
              url.fragment == nil,
              url.scheme?.lowercased() == "https" || (url.scheme?.lowercased() == "http" && Self.isLoopbackHost(host)) else {
            return "Custom RPC must be an https:// URL (or http:// on localhost)."
        }
        if !Self.isLoopbackHost(host) && Self.isPrivateOrLocalHost(host) {
            return "Private, internal, or link-local RPC addresses are blocked. Use a public https:// RPC or explicit localhost http://."
        }
        return nil
    }

    public var channelsProblem: String? {
        let ch = trimmedChannelsOverride
        guard !ch.isEmpty else { return nil }
        guard ch.wholeMatch(of: /0x[A-Fa-f0-9]{40}/) != nil else {
            return "Channels contract override must be a 40-character 0x address."
        }
        return nil
    }

    public func problem(model: AntseedLocalModel?) -> String? {
        if let poolProblem { return poolProblem }
        if let serviceProblem { return serviceProblem }
        if let pinProblem { return pinProblem }
        if let rpcProblem { return rpcProblem }
        if let channelsProblem { return channelsProblem }
        guard let model, model.id == modelID else { return "Choose an available chat model." }
        guard model.baseURL.wholeMatch(of: /http:\/\/(127\.0\.0\.1|localhost|\[::1\]):[0-9]{1,5}/) != nil,
              let port = URL(string: model.baseURL)?.port, (1...65535).contains(port),
              model.model.wholeMatch(of: /[^\s,=\p{Cc}]+/) != nil else {
            return "Choose a model on this Mac without spaces, commas or equals signs in its name."
        }
        return nil
    }

    func trimmed() -> ColonyPlan {
        var copy = self
        copy.pool = trimmedPool
        copy.service = trimmedService
        copy.pin = trimmedPin
        copy.customRPC = trimmedCustomRPC
        copy.channelsOverride = trimmedChannelsOverride
        return copy
    }

    /// Resolved JSON-RPC URLs for on-chain channel/pool verification.
    public var resolvedRPCURLs: [URL] {
        if !trimmedCustomRPC.isEmpty, let custom = URL(string: trimmedCustomRPC) {
            return [custom]
        }
        return ColonyContractConfig.defaultRPCURLs(for: chain)
    }

    public static let maxJoinTextBytes = 64 * 1024
    public static let maxJoinArchiveBytes = 256 * 1024
    private static let maxJoinZipEntries = 64
    private static let maxStaticShellVars = 64

    /// Pure-data parser for Antseed `.command`/`.sh`/`.txt` join files or `.zip` archives.
    /// Reads only bounded in-memory bytes and never writes to disk or executes shell code.
    public static func parseJoinFileData(_ data: Data) -> Result<ColonyJoinImport, ColonyJoinImportError> {
        guard !data.isEmpty else { return .failure(.empty) }
        guard data.count <= maxJoinArchiveBytes else {
            return .failure(.invalidField("Join file exceeds the 256 KiB safety limit."))
        }
        let isZip = data.count >= 4 && data[0] == 0x50 && data[1] == 0x4B
            && ((data[2] == 0x03 && data[3] == 0x04) || (data[2] == 0x05 && data[3] == 0x06))
        if isZip {
            switch extractJoinCommand(fromZipData: data) {
            case .failure(let err): return .failure(err)
            case .success(let text): return parseJoinCommand(text)
            }
        }
        guard data.count <= maxJoinTextBytes else {
            return .failure(.invalidField("Join text file exceeds the 64 KiB safety limit."))
        }
        guard let text = String(data: data, encoding: .utf8) else {
            return .failure(.invalidField("Join file must be UTF-8 text (.command/.sh/.txt) or a .zip archive."))
        }
        return parseJoinCommand(text)
    }

    /// Bounded in-memory ZIP extractor for Antseed Colony Join `.zip` archives.
    /// Enforces entry count, uncompressed byte cap, CRC-32 integrity, traversal, and symlink checks.
    public static func extractJoinCommand(fromZipData data: Data) -> Result<String, ColonyJoinImportError> {
        guard data.count >= 22 else { return .failure(.invalidField("Join zip archive is truncated.")) }
        guard data.count <= maxJoinArchiveBytes else {
            return .failure(.invalidField("Join zip archive exceeds the 256 KiB limit."))
        }
        let bytes = Array(data)
        let searchStart = max(0, bytes.count - (22 + 65_535))
        var eocdOff: Int?
        var scan = bytes.count - 22
        while scan >= searchStart {
            if readLE32(bytes, scan) == 0x0605_4B50 {
                eocdOff = scan
                break
            }
            if scan == 0 { break }
            scan -= 1
        }
        guard let eocd = eocdOff else {
            return .failure(.invalidField("File is not a valid ZIP archive."))
        }
        let entryCount = Int(readLE16(bytes, eocd + 10) ?? 0)
        let cdSize = Int(readLE32(bytes, eocd + 12) ?? 0)
        let cdOffset = Int(readLE32(bytes, eocd + 16) ?? 0)
        guard entryCount > 0, entryCount <= maxJoinZipEntries else {
            return .failure(.invalidField("Join zip archive has an unsupported number of entries."))
        }
        guard cdOffset >= 0, cdSize >= 0, cdOffset + cdSize <= eocd else {
            return .failure(.invalidField("Join zip archive central directory is malformed."))
        }

        struct Candidate {
            let priority: Int
            let method: UInt16
            let crc32: UInt32
            let compSize: Int
            let uncompSize: Int
            let localOff: Int
        }
        var chosen: Candidate?
        var commandCount = 0
        var pos = cdOffset
        for _ in 0..<entryCount {
            guard readLE32(bytes, pos) == 0x0201_4B50 else {
                return .failure(.invalidField("Join zip archive central directory entry is malformed."))
            }
            let verMade = readLE16(bytes, pos + 4) ?? 0
            let flags = readLE16(bytes, pos + 8) ?? 0
            let method = readLE16(bytes, pos + 10) ?? 0
            let crc32 = readLE32(bytes, pos + 16) ?? 0
            let compSize = Int(readLE32(bytes, pos + 20) ?? 0)
            let uncompSize = Int(readLE32(bytes, pos + 24) ?? 0)
            let nameLen = Int(readLE16(bytes, pos + 28) ?? 0)
            let extraLen = Int(readLE16(bytes, pos + 30) ?? 0)
            let commentLen = Int(readLE16(bytes, pos + 32) ?? 0)
            let extAttrs = readLE32(bytes, pos + 38) ?? 0
            let localOff = Int(readLE32(bytes, pos + 42) ?? 0)
            let nameStart = pos + 46
            let nextPos = nameStart + nameLen + extraLen + commentLen
            guard nextPos <= cdOffset + cdSize else {
                return .failure(.invalidField("Join zip archive entry bounds are invalid."))
            }
            guard let name = String(bytes: bytes[nameStart..<(nameStart + nameLen)], encoding: .utf8) else {
                return .failure(.invalidField("Join zip archive contains non-UTF-8 entry names."))
            }
            pos = nextPos
            guard isSafeZipEntryPath(name) else {
                return .failure(.invalidField("Rejected unsafe path entry inside Join zip archive."))
            }
            let base = name.split(separator: "/").last.map(String.init) ?? name
            if name.hasSuffix("/") || name.hasPrefix("__MACOSX/") || base.hasPrefix("._") { continue }
            let unixMode = (extAttrs >> 16) & 0o170_000
            if (verMade >> 8) == 3 && unixMode == 0o120_000 {
                return .failure(.invalidField("Rejected symlink entry inside Join zip archive."))
            }
            let low = base.lowercased()
            let priority: Int
            if low.hasSuffix(".command") {
                commandCount += 1
                if commandCount > 1 {
                    return .failure(.invalidField("Join zip archive contains multiple .command files."))
                }
                priority = 1
            } else if low.hasSuffix(".sh") || low.hasSuffix(".txt") {
                priority = 2
            } else {
                continue
            }
            if (flags & 0x0001) != 0 {
                return .failure(.invalidField("Encrypted Join zip archives are not supported."))
            }
            if method != 0 && method != 8 {
                return .failure(.invalidField("Unsupported ZIP compression method (\(method))."))
            }
            guard compSize <= maxJoinArchiveBytes, uncompSize <= maxJoinTextBytes else {
                return .failure(.invalidField("Join script inside zip exceeds the 64 KiB safety limit."))
            }
            if chosen == nil || priority < chosen!.priority {
                chosen = Candidate(
                    priority: priority, method: method, crc32: crc32,
                    compSize: compSize, uncompSize: uncompSize, localOff: localOff
                )
            }
        }
        guard let cand = chosen else {
            return .failure(.invalidField("No .command Join file found inside that .zip archive."))
        }
        guard readLE32(bytes, cand.localOff) == 0x0403_4B50 else {
            return .failure(.invalidField("Join zip local file header is malformed."))
        }
        let lNameLen = Int(readLE16(bytes, cand.localOff + 26) ?? 0)
        let lExtraLen = Int(readLE16(bytes, cand.localOff + 28) ?? 0)
        let dataStart = cand.localOff + 30 + lNameLen + lExtraLen
        let dataEnd = dataStart + cand.compSize
        guard dataStart >= 0, dataEnd <= bytes.count else {
            return .failure(.invalidField("Join zip entry payload exceeds archive bounds."))
        }

        let extracted: [UInt8]
        if cand.method == 0 {
            extracted = Array(bytes[dataStart..<dataEnd])
        } else {
            let cap = min(cand.uncompSize + 1, maxJoinTextBytes + 1)
            var outBuf = [UInt8](repeating: 0, count: max(cap, 1))
            let decodedCount: Int = bytes[dataStart..<dataEnd].withUnsafeBufferPointer { src in
                outBuf.withUnsafeMutableBufferPointer { dst in
                    guard let srcBase = src.baseAddress, let dstBase = dst.baseAddress else { return 0 }
                    return compression_decode_buffer(
                        dstBase, dst.count, srcBase, src.count, nil, COMPRESSION_ZLIB
                    )
                }
            }
            guard decodedCount > 0 || cand.uncompSize == 0 else {
                return .failure(.invalidField("Could not decompress Join script from zip archive."))
            }
            extracted = Array(outBuf.prefix(decodedCount))
        }
        guard extracted.count <= maxJoinTextBytes, extracted.count == cand.uncompSize else {
            return .failure(.invalidField("Join script size inside zip did not match its header."))
        }
        guard crc32IEEE(extracted) == cand.crc32 else {
            return .failure(.invalidField("Join script inside zip failed CRC-32 integrity verification."))
        }
        guard let text = String(bytes: extracted, encoding: .utf8) else {
            return .failure(.invalidField("Join script inside zip is not valid UTF-8 text."))
        }
        return .success(text)
    }

    /// Pure-data parser for Antseed `.command` join files or pasted CLI flags.
    /// Resolves static literal variable assignments (`POOL='...'`) purely as data; never executes
    /// shell code, never reads host environment variables, and rejects command substitution syntax.
    public static func parseJoinCommand(_ rawText: String) -> Result<ColonyJoinImport, ColonyJoinImportError> {
        let joined = rawText.replacingOccurrences(of: "\\\r\n", with: " ")
            .replacingOccurrences(of: "\\\n", with: " ")
        var staticVars: [String: String] = [:]
        var tokens: [String] = []
        for rawLine in joined.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("#") { continue }
            if staticVars.count < maxStaticShellVars, let (k, v) = parseStaticShellAssignment(line) {
                staticVars[k] = v
            }
            tokens.append(contentsOf: tokenizeShellLine(line))
        }
        guard !tokens.isEmpty else { return .failure(.empty) }

        var result = ColonyJoinImport()
        var idx = 0
        while idx < tokens.count {
            let tok = tokens[idx]
            func nextVal() -> String? {
                let raw: String?
                if let eq = tok.firstIndex(of: "=") {
                    raw = String(tok[tok.index(after: eq)...])
                } else if idx + 1 < tokens.count {
                    idx += 1
                    raw = tokens[idx]
                } else {
                    raw = nil
                }
                return raw.map { expandStaticShellVars($0, vars: staticVars) }
            }
            let flag = tok.split(separator: "=", maxSplits: 1).first.map(String.init) ?? tok
            switch flag {
            case "--pool":
                if let v = nextVal() { result.pool = v }
            case "--rpc":
                if let v = nextVal() { result.rpcURL = v }
            case "--channels":
                if let v = nextVal() { result.channelsOverride = v }
            case "--service":
                if let v = nextVal() { result.service = v }
            case "--services":
                if let v = nextVal(), let first = v.split(separator: ",").first {
                    let svc = first.split(separator: "=", maxSplits: 1).first.map(String.init) ?? String(first)
                    result.service = svc
                }
            case "--model":
                if let v = nextVal() { result.pin = v }
            case "--models":
                if let v = nextVal(), let first = v.split(separator: ",").first {
                    let parts = first.split(separator: "=", maxSplits: 1).map(String.init)
                    if parts.count == 2 {
                        if result.service == nil { result.service = parts[0] }
                        result.pin = parts[1]
                    }
                }
            case "--chain-id":
                if let v = nextVal() {
                    if v.lowercased().contains("sepolia") || v == "84532" { result.chain = .test }
                    else if v.lowercased().contains("base") || v == "8453" { result.chain = .base }
                }
            case "--free-per-hour":
                if let v = nextVal(), let n = Int(v), (0...10_000).contains(n) { result.freePerHour = n }
            case "--no-serve-free":
                result.freePerHour = 0
            default:
                let expanded = expandStaticShellVars(tok, vars: staticVars)
                if result.pool == nil,
                   (expanded.hasPrefix("wss://") || expanded.hasPrefix("ws://127.0.0.1") || expanded.hasPrefix("ws://localhost")) {
                    result.pool = expanded
                }
            }
            idx += 1
        }

        if (result.pool?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let v = staticVars["POOL"], !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result.pool = v
        }
        if (result.rpcURL?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let v = staticVars["RPC"], !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result.rpcURL = v
        }
        if (result.channelsOverride?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let v = staticVars["CHANNELS"], !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result.channelsOverride = v
        }
        if (result.service?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let v = staticVars["SERVICE"], !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result.service = v
        }
        if (result.pin?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let v = staticVars["MODEL"], !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            result.pin = v
        }

        // Reject shell substitution markers in extracted values
        let extracted = [result.pool, result.rpcURL, result.channelsOverride, result.service, result.pin].compactMap { $0 }
        for val in extracted where containsUnsafeShellSyntax(val) {
            return .failure(.unsafeSyntax)
        }
        guard let poolRaw = result.pool?.trimmingCharacters(in: .whitespacesAndNewlines), !poolRaw.isEmpty else {
            return .failure(.missingPool)
        }
        var probe = ColonyPlan()
        probe.pool = poolRaw
        if let err = probe.poolProblem { return .failure(.invalidField(err)) }
        result.pool = poolRaw

        if let rpc = result.rpcURL?.trimmingCharacters(in: .whitespacesAndNewlines), !rpc.isEmpty {
            probe.customRPC = rpc
            if let err = probe.rpcProblem { return .failure(.invalidField(err)) }
            result.rpcURL = rpc
            if result.chain == nil, rpc.lowercased().contains("sepolia") { result.chain = .test }
        } else {
            result.rpcURL = nil
        }
        if let ch = result.channelsOverride?.trimmingCharacters(in: .whitespacesAndNewlines), !ch.isEmpty {
            probe.channelsOverride = ch
            if let err = probe.channelsProblem { return .failure(.invalidField(err)) }
            result.channelsOverride = ch
            if result.chain == nil, ch.lowercased() == ColonyContractConfig.baseSepoliaChannels.lowercased() {
                result.chain = .test
            }
        } else {
            result.channelsOverride = nil
        }
        if let svc = result.service?.trimmingCharacters(in: .whitespacesAndNewlines), !svc.isEmpty {
            probe.service = svc
            if let err = probe.serviceProblem { return .failure(.invalidField(err)) }
            result.service = svc
        } else {
            result.service = nil
        }
        if let pin = result.pin?.trimmingCharacters(in: .whitespacesAndNewlines), !pin.isEmpty {
            let cleanPin = pin.split(separator: "#", maxSplits: 1).first.map(String.init) ?? pin
            probe.pin = cleanPin
            if let err = probe.pinProblem { return .failure(.invalidField(err)) }
            result.pin = cleanPin
        } else {
            result.pin = nil
        }
        return .success(result)
    }

    private static func isShellIdent(_ name: Substring) -> Bool {
        guard !name.isEmpty, name.count <= 64, let first = name.first else { return false }
        let firstOK = first.isASCII && (first.isLetter || first == "_")
        return firstOK && name.dropFirst().allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_") }
    }

    private static func containsUnsafeShellSyntax(_ val: String) -> Bool {
        val.contains("$(") || val.contains("`") || val.contains(";") || val.contains("|")
    }

    private static func parseStaticShellAssignment(_ line: String) -> (String, String)? {
        var rest = Substring(line.trimmingCharacters(in: .whitespaces))
        if rest.hasPrefix("export"), let next = rest.dropFirst(6).first, next.isWhitespace {
            rest = rest.dropFirst(6).drop(while: \.isWhitespace)
        }
        guard let eq = rest.firstIndex(of: "=") else { return nil }
        let lhs = rest[..<eq]
        guard isShellIdent(lhs) else { return nil }
        let rhs = rest[rest.index(after: eq)...].drop(while: \.isWhitespace)
        let value: String
        if rhs.first == "'" {
            let after = rhs.dropFirst()
            guard let end = after.firstIndex(of: "'") else { return nil }
            let trailing = after[after.index(after: end)...].drop(while: \.isWhitespace)
            guard trailing.isEmpty || trailing.first == "#" else { return nil }
            value = String(after[..<end])
        } else if rhs.first == "\"" {
            let after = rhs.dropFirst()
            guard let end = after.firstIndex(of: "\"") else { return nil }
            let trailing = after[after.index(after: end)...].drop(while: \.isWhitespace)
            guard trailing.isEmpty || trailing.first == "#" else { return nil }
            let inner = String(after[..<end])
            guard !inner.contains("\\") else { return nil }
            value = inner
        } else {
            let bare = rhs.prefix { !$0.isWhitespace }
            let forbidden: Set<Character> = ["'", "\"", "\\", "(", ")", "&", "<", ">"]
            guard !bare.contains(where: forbidden.contains) else { return nil }
            value = String(bare)
        }
        guard value.count <= 4096,
              !value.contains("$"), !value.contains("`"), !value.contains(";"), !value.contains("|"),
              !value.contains("\r"), !value.contains("\n"), !value.contains("\0") else {
            return nil
        }
        return (String(lhs), value)
    }

    private static func expandStaticShellVars(_ raw: String, vars: [String: String]) -> String {
        guard !vars.isEmpty, raw.contains("$"), !containsUnsafeShellSyntax(raw) else { return raw }
        let chars = Array(raw)
        var out = ""
        var i = 0
        while i < chars.count {
            if chars[i] == "$" {
                if i + 1 < chars.count && chars[i + 1] == "{" {
                    if let close = chars[(i + 2)...].firstIndex(of: "}") {
                        let name = String(chars[(i + 2)..<close])
                        if isShellIdent(Substring(name)), let val = vars[name] {
                            out.append(val)
                            i = close + 1
                            continue
                        }
                    }
                } else if i + 1 < chars.count && chars[i + 1].isASCII && (chars[i + 1].isLetter || chars[i + 1] == "_") {
                    var end = i + 2
                    while end < chars.count && chars[end].isASCII && (chars[end].isLetter || chars[end].isNumber || chars[end] == "_") {
                        end += 1
                    }
                    let name = String(chars[(i + 1)..<end])
                    if let val = vars[name] {
                        out.append(val)
                        i = end
                        continue
                    }
                }
            }
            out.append(chars[i])
            i += 1
        }
        return out
    }

    private static func normalizeShellTokens(_ rawTokens: [String]) -> [String] {
        var out: [String] = []
        out.reserveCapacity(rawTokens.count)
        for tok in rawTokens {
            if tok.contains("$(") {
                out.append(tok)
                continue
            }
            var s = Substring(tok)
            if let range = s.range(of: "=("), isShellIdent(s[..<range.lowerBound]) {
                s = s[range.upperBound...]
            }
            while s.first == "(" { s = s.dropFirst() }
            while s.last == ")" { s = s.dropLast() }
            if !s.isEmpty { out.append(String(s)) }
        }
        return out
    }

    private static func readLE16(_ b: [UInt8], _ off: Int) -> UInt16? {
        guard off >= 0, off + 2 <= b.count else { return nil }
        return UInt16(b[off]) | (UInt16(b[off + 1]) << 8)
    }

    private static func readLE32(_ b: [UInt8], _ off: Int) -> UInt32? {
        guard off >= 0, off + 4 <= b.count else { return nil }
        return UInt32(b[off])
            | (UInt32(b[off + 1]) << 8)
            | (UInt32(b[off + 2]) << 16)
            | (UInt32(b[off + 3]) << 24)
    }

    private static func isSafeZipEntryPath(_ name: String) -> Bool {
        guard !name.isEmpty, !name.contains("\0"), !name.hasPrefix("/"), !name.hasPrefix("\\"),
              !name.contains(":") else { return false }
        return !name.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..")
    }

    private static func crc32IEEE(_ bytes: [UInt8]) -> UInt32 {
        var crc: UInt32 = 0xFFFF_FFFF
        for byte in bytes {
            crc ^= UInt32(byte)
            for _ in 0..<8 {
                let mask = UInt32(bitPattern: -Int32(crc & 1))
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask)
            }
        }
        return ~crc
    }

    private static func tokenizeShellLine(_ line: String) -> [String] {
        var out: [String] = []
        var cur = ""
        var quote: Character?
        var escaped = false
        for ch in line {
            if escaped {
                cur.append(ch)
                escaped = false
                continue
            }
            if ch == "\\" && quote != "'" {
                escaped = true
                continue
            }
            if let q = quote {
                if ch == q { quote = nil } else { cur.append(ch) }
                continue
            }
            if ch == "'" || ch == "\"" {
                quote = ch
            } else if ch.isWhitespace {
                if !cur.isEmpty {
                    out.append(cur)
                    cur = ""
                }
            } else {
                cur.append(ch)
            }
        }
        if !cur.isEmpty { out.append(cur) }
        return normalizeShellTokens(out)
    }
}

public struct ColonyJoinImport: Equatable, Sendable {
    public var pool: String?
    public var rpcURL: String?
    public var channelsOverride: String?
    public var service: String?
    public var pin: String?
    public var chain: ColonyPlan.Chain?
    public var freePerHour: Int?
}

public enum ColonyJoinImportError: Error, LocalizedError, Equatable, Sendable {
    case empty
    case missingPool
    case unsafeSyntax
    case invalidField(String)

    public var errorDescription: String? {
        switch self {
        case .empty: "The file contains no join configuration."
        case .missingPool: "No wss:// pool address found in that Join file."
        case .unsafeSyntax: "Rejected unsupported shell expansion syntax inside the Join file."
        case .invalidField(let msg): msg
        }
    }
}

/// A service + pinned model checkpoint advertised in the pool's `welcome.models` map.
public struct ColonyOffer: Identifiable, Codable, Equatable, Hashable, Sendable {
    public static let maxOffers = 32
    public let service: String
    /// `repo@<40-hex-commit>`
    public let model: String
    public var id: String { "\(service)=\(model)" }

    public init(service: String, model: String) {
        self.service = service
        self.model = model
    }

    public var repository: String { model.split(separator: "@", maxSplits: 1).first.map(String.init) ?? model }
    public var displayName: String { repository.split(separator: "/").last.map(String.init) ?? repository }

    /// Conservative Apple Silicon RAM floor inferred from model family name when HF byte size is unavailable.
    public var estimatedMinMemoryGiB: Int? {
        let lower = "\(service) \(repository)".lowercased()
        if lower.contains("glm-5.3") || lower.contains("glm-4") || lower.contains("110g") { return 192 }
        if lower.contains("27b") || lower.contains("32b") || lower.contains("30b") { return 32 }
        if lower.contains("9b") || lower.contains("14b") || lower.contains("8b") { return 16 }
        if lower.contains("2b") || lower.contains("3b") || lower.contains("4b") { return 8 }
        return nil
    }

    public func fitsHostMemory(_ memoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory) -> Bool {
        guard let minGiB = estimatedMinMemoryGiB else { return true }
        let hostGiB = Int(memoryBytes / (1 << 30))
        return hostGiB >= minGiB
    }

    public static func offers(from pins: [String: String]) -> [ColonyOffer] {
        Array(pins.compactMap { service, pin -> ColonyOffer? in
            let clean = pin.split(separator: "#", maxSplits: 1).first.map(String.init) ?? pin
            guard clean.wholeMatch(of: /[A-Za-z0-9._\/-]+@[A-Fa-f0-9]{40}/) != nil else { return nil }
            return ColonyOffer(service: service, model: clean)
        }
        .sorted { $0.service < $1.service }
        .prefix(maxOffers))
    }

    /// Antseed's exact Apple Silicon RAM rule: weights <= max(memory/2, memory - 24 GiB).
    public static func fitsWeightBytes(_ bytes: UInt64, memory: UInt64 = ProcessInfo.processInfo.physicalMemory) -> Bool {
        let reserve: UInt64 = 24 << 30
        return bytes <= max(memory / 2, memory - min(memory, reserve))
    }
}

/// Pool-reported worker earnings and usage estimates (from `stats` frame, not on-chain balances).
public struct ColonyEstimate: Equatable, Sendable {
    public let today, week, total: String
    public let requests: Int
    public let outputTokens: Int
    public let connectedSecondsLast7Days: Int
    public let readAt: Date

    public init(
        today: String,
        week: String,
        total: String,
        requests: Int,
        outputTokens: Int = 0,
        connectedSecondsLast7Days: Int = 0,
        readAt: Date = .now
    ) {
        self.today = today
        self.week = week
        self.total = total
        self.requests = requests
        self.outputTokens = outputTokens
        self.connectedSecondsLast7Days = connectedSecondsLast7Days
        self.readAt = readAt
    }

    public init?(poolStats raw: [String: Any], readAt: Date = .now) {
        func units(_ key: String) -> UInt64? {
            if let s = raw[key] as? String { return UInt64(s) }
            if let n = raw[key] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() { return n.uint64Value }
            return nil
        }
        guard let d = units("earnedToday"), let w = units("earnedLast7Days"), let t = units("earnedTotal") else { return nil }
        self.today = Self.formatUSDC(d)
        self.week = Self.formatUSDC(w)
        self.total = Self.formatUSDC(t)
        self.requests = raw["requestsTotal"] as? Int ?? 0
        self.outputTokens = raw["outputTokensTotal"] as? Int ?? 0
        self.connectedSecondsLast7Days = raw["connectedSecondsLast7Days"] as? Int ?? 0
        self.readAt = readAt
    }

    public static func formatUSDC(_ baseUnits: UInt64) -> String {
        let whole = baseUnits / 1_000_000
        let frac = baseUnits % 1_000_000
        return String(format: "%llu.%06llu", whole, frac)
    }
}

/// Signed payout wallet link (`antseed-link:<base64url JSON>`) submitted by the owner on Base.
public struct ColonyPayoutLink: Codable, Equatable, Sendable {
    public let chainId: UInt64
    public let pool: String
    public let worker: String
    public let payout: String
    public let deadline: UInt64
    public let signature: String
    public let code: String

    public init(chainId: UInt64, pool: String, worker: String, payout: String, deadline: UInt64, signature: String, code: String) {
        self.chainId = chainId
        self.pool = pool
        self.worker = worker
        self.payout = payout
        self.deadline = deadline
        self.signature = signature
        self.code = code
    }
}

/// On-chain verification verdict for the joined pool's contract address.
public enum ColonyPoolCodeVerdict: Equatable, Sendable {
    case checking
    case verified
    case noContract
    case unverified(String)
    case unreadable

    public var isUnverifiedWarning: Bool {
        switch self {
        case .unverified, .noContract, .unreadable: true
        case .checking, .verified: false
        }
    }

    public var notice: String? {
        switch self {
        case .unverified: "Pool contract bytecode does not match a known AntseedColonyPool. Paid attribution will not clear unpaid answers."
        case .noContract:
            "This pool has no pool contract (typical for Free pools or direct sellers). Payout links and on-chain claims are unavailable."
        case .unreadable: "Could not read the pool contract over RPC yet. Paid requests are paused until verified."
        case .checking, .verified: nil
        }
    }
}

/// Honest macOS attestation posture reported in Colony `hello` / `attestation`.
public struct ColonyProtectionStatus: Equatable, Sendable {
    public let teamId: String?
    public let signingId: String?
    public let cdhash: String?
    public let sip: Bool
    public let hardenedRuntime: Bool
    public let debuggerDenied: Bool
    public let keyAppBound: Bool
    /// True only when serving through a confidential, team-signed engine with a valid execution witness.
    /// External/loopback OpenAI servers (`mlx-serve`, Ollama, LM Studio, `llama-server`) are `false`.
    public let engineConfidential: Bool

    public init(
        teamId: String?,
        signingId: String?,
        cdhash: String?,
        sip: Bool,
        hardenedRuntime: Bool,
        debuggerDenied: Bool,
        keyAppBound: Bool,
        engineConfidential: Bool
    ) {
        self.teamId = teamId
        self.signingId = signingId
        self.cdhash = cdhash
        self.sip = sip
        self.hardenedRuntime = hardenedRuntime
        self.debuggerDenied = debuggerDenied
        self.keyAppBound = keyAppBound
        self.engineConfidential = engineConfidential
    }

    public var hardened: Bool {
        engineConfidential && teamId != nil && hardenedRuntime && sip && debuggerDenied && keyAppBound
    }

    public var summary: String {
        if hardened { return "Hardened Mac attestation active (Secure Enclave key, SIP on, confidential engine)." }
        if teamId == nil { return "Development build: standard E2EE active; not attested as a hardened build." }
        if !sip { return "System Integrity Protection is off." }
        if !engineConfidential {
            let keyKind = keyAppBound ? "Secure Enclave" : "software"
            return "Built-in E2EE active (\(keyKind) key). Local model server runs without TensorFold execution witness, "
                + "so pools requiring hardened engine attestation may not route confidential-only jobs here."
        }
        return "Standard E2EE active (Secure Enclave key: \(keyAppBound ? "yes" : "no"))."
    }
}
