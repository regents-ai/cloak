import CloakChat
import CloakFFI
import Darwin
import Foundation
import Synchronization

public enum NeuralPIIFailurePolicy: String, Codable, Equatable, Sendable, CaseIterable { case block, allowDegradedRegexOnly = "allow_degraded_regex_only" }

public struct PrivacyShieldPolicy: Codable, Equatable, Sendable {
    public var blockSecrets, maskEntities, neuralPII: Bool; public var neuralPIIFailurePolicy: NeuralPIIFailurePolicy; public var privateTerms: [String]
    public static let disabled = PrivacyShieldPolicy(blockSecrets: false, maskEntities: false)
    public init(blockSecrets: Bool = true, maskEntities: Bool = true, neuralPII: Bool = false, neuralPIIFailurePolicy: NeuralPIIFailurePolicy = .block, privateTerms: [String] = []) {
        self.blockSecrets = blockSecrets; self.maskEntities = maskEntities; self.neuralPII = neuralPII; self.neuralPIIFailurePolicy = neuralPIIFailurePolicy; self.privateTerms = privateTerms
    }
    public var isActive: Bool { blockSecrets || maskEntities }
    public static func parsePrivateTerms(_ raw: String) -> [String] { struct R: Encodable { let raw: String }; return (try? CloakFFI.invoke("privacy_shield.parse_private_terms", params: R(raw: raw))) ?? [] }
}

public struct SecretFinding: Codable, Equatable, Sendable { public let kind: String; public init(kind: String) { self.kind = kind } }

public struct RedactionMap: Sendable {
    private var forward: [String: String] = [:], reverse: [String: String] = [:], counters: [String: Int] = [:]
    public init() {}
    public var isEmpty: Bool { reverse.isEmpty }; public var count: Int { reverse.count }; public var aliases: [String: String] { reverse }

    public mutating func mask(_ text: String, privateTerms: [String] = [], neuralDetector: NeuralSpanDetector? = nil) -> (masked: String, replacements: Int) {
        var ignored: String?
        return (try? maskStrict(text, privateTerms: privateTerms, neuralDetector: neuralDetector, failurePolicy: .allowDegradedRegexOnly, degradedReason: &ignored)) ?? (text, 0)
    }

    public mutating func maskStrict(_ text: String, privateTerms: [String] = [], neuralDetector: NeuralSpanDetector?, failurePolicy: NeuralPIIFailurePolicy = .block, degradedReason: inout String?) throws(NeuralDetectionError) -> (masked: String, replacements: Int) {
        guard !text.isEmpty else { return (text, 0) }
        var working = self; let normalized = PrivacyShield.stripInvisibleSmugglingChars(text), hadSmuggling = normalized != text
        working.reserveExistingAliases(in: normalized); var current = normalized, total = 0
        let structured: [(Bool, NSRegularExpression, String, Bool, (String) -> Bool)] = [
            (Self.utf8Contains(current, "/Users/") || Self.utf8Contains(current, "/home/"), Self.homePathRegex, "PATH", false, { !Self.isAliasToken($0) }),
            (Self.utf8ContainsByte(current, 0x40), Self.emailRegex, "EMAIL", true, { !Self.isAliasToken($0) }),
            (Self.utf8Contains(current, "0x") || Self.utf8Contains(current, "0X"), Self.ethAddressRegex, "ETH", true, { !Self.isAliasToken($0) }),
            (current.range(of: ".eth", options: [.caseInsensitive, .literal]) != nil, Self.ensRegex, "ENS", true, { !Self.isAliasToken($0) }),
            (Self.utf8ContainsByte(current, 0x2E) && current.utf8.count >= 7, Self.ipv4Regex, "IP", true, { !Self.isAliasToken($0) && $0 != "127.0.0.1" && $0 != "0.0.0.0" && !$0.hasPrefix("127.") }),
        ]
        for (ok, rx, kind, ci, accept) in structured where ok {
            let (u, n) = Self.applyStaticReplacements(in: current, regex: rx) { accept($0) ? working.alias(for: $0, kind: kind, caseInsensitiveKey: ci) : nil }; current = u; total += n
        }
        if !privateTerms.isEmpty { let (u, n) = working.replacePrivateTermsCombined(in: current, privateTerms: privateTerms); current = u; total += n }
        if !working.reverse.isEmpty { let (u, n) = working.reapplyKnownAliases(in: current, includeStructured: false); current = u; total += n }
        if let neuralDetector {
            do { let det = try neuralDetector(current); if !det.isEmpty { let (u, n) = working.replaceNeuralSpans(in: current, spans: det); current = u; total += n } }
            catch let err as NeuralDetectionError { if failurePolicy == .block { throw err }; degradedReason = degradedReason ?? err.userMessage }
            catch { let w = NeuralDetectionError.inferenceFailed(error.localizedDescription); if failurePolicy == .block { throw w }; degradedReason = degradedReason ?? w.userMessage }
        }
        self = working; return (total == 0 && hadSmuggling) ? (text, 0) : (current, total)
    }

    public func applyExistingAliases(to text: String) -> String { !text.isEmpty && !reverse.isEmpty ? reapplyKnownAliases(in: text, includeStructured: true).0 : text }
    public func restore(_ text: String) -> String { restoreCounting(text).text }

    public func restoreCounting(_ text: String) -> (text: String, restoredCount: Int) {
        guard !reverse.isEmpty, !text.isEmpty else { return (text, 0) }
        var contiguous = text; contiguous.makeContiguousUTF8()
        return contiguous.utf8.withContiguousStorageIfAvailable { buf -> (String, Int) in
            guard let base = buf.baseAddress, !buf.isEmpty, let firstHit = Darwin.memchr(base, 0x5B, buf.count) else { return (text, 0) }
            let rawBase = UnsafeRawPointer(base); var out = [UInt8](), copied = 0, count = 0, offset = UnsafeRawPointer(firstHit) - rawBase
            while offset < buf.count {
                var scan = offset + 1, close = -1; let maxScan = min(buf.count, offset + 29)
                while scan < maxScan {
                    let b = base[scan]
                    if b == 0x5D { if scan - offset >= 4 { close = scan }; break }
                    if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) { break }
                    scan += 1
                }
                if close > 0, let original = reverse[String(decoding: UnsafeBufferPointer(start: base.advanced(by: offset), count: close - offset + 1), as: UTF8.self)] {
                    if count == 0 { out.reserveCapacity(buf.count + 64) }
                    if offset > copied { out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copied), count: offset - copied)) }
                    out.append(contentsOf: original.utf8); copied = close + 1; offset = copied; count += 1
                    if offset < buf.count, let next = Darwin.memchr(base.advanced(by: offset), 0x5B, buf.count - offset) { offset = UnsafeRawPointer(next) - rawBase; continue }
                    break
                }
                let nextStart = offset + 1
                if nextStart < buf.count, let next = Darwin.memchr(base.advanced(by: nextStart), 0x5B, buf.count - nextStart) { offset = UnsafeRawPointer(next) - rawBase } else { break }
            }
            guard count > 0 else { return (text, 0) }
            if copied < buf.count { out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copied), count: buf.count - copied)) }
            return (String(decoding: out, as: UTF8.self), count)
        } ?? (text, 0)
    }

    func isAliasPrefix(_ candidate: String) -> Bool { candidate.hasPrefix("[") && !reverse.isEmpty && candidate.count <= 28 && reverse.keys.contains { $0.hasPrefix(candidate) && candidate.count < $0.count } }

    private mutating func reserveExistingAliases(in text: String) {
        guard Self.utf8ContainsByte(text, 0x5B) else { return }
        let utf8 = text.utf8; var cursor = utf8.startIndex
        while cursor < utf8.endIndex, let open = utf8[cursor...].firstIndex(of: 0x5B) {
            let afterOpen = utf8.index(after: open); var scan = afterOpen, steps = 0, u: String.UTF8View.Index?, c: String.UTF8View.Index?, valid = true
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D { c = scan; break }
                else if b == 0x5F { if u != nil { valid = false; break }; u = scan }
                else if u == nil { if !(b >= 0x41 && b <= 0x5A) { valid = false; break } }
                else { if !(b >= 0x30 && b <= 0x39) { valid = false; break } }
                scan = utf8.index(after: scan); steps += 1
            }
            if valid, let u, let c {
                let kind = String(text[afterOpen..<u])
                if !kind.isEmpty, let n = Int(text[utf8.index(after: u)..<c]), n > 0, reverse[String(text[open...c])] == nil, n > (counters[kind] ?? 0) { counters[kind] = n }
                cursor = utf8.index(after: c)
            } else { cursor = afterOpen }
        }
    }

    private mutating func alias(for original: String, kind: String, caseInsensitiveKey: Bool, canonicalOriginal: String? = nil) -> String {
        let key = "\(kind):\(caseInsensitiveKey ? original.lowercased() : original)"
        if let existing = forward[key] { return existing }
        var next = (counters[kind] ?? 0) + 1, token = "[\(kind)_\(next)]"
        while reverse[token] != nil { next += 1; token = "[\(kind)_\(next)]" }
        counters[kind] = next; forward[key] = token; reverse[token] = canonicalOriginal ?? original; return token
    }

    private static func advanceAndOverlaps(_ range: NSRange, in sortedAliases: [NSRange], index: inout Int) -> Bool {
        let start = range.location, end = start + range.length
        while index < sortedAliases.count { let a = sortedAliases[index]; if a.location + a.length <= start { index += 1 } else { return a.location < end } }
        return false
    }

    private mutating func replacePrivateTermsCombined(in text: String, privateTerms: [String]) -> (String, Int) {
        var canonical: [String: String] = [:], cleaned: [String] = []
        for raw in privateTerms {
            let t = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard t.count >= 2 else { continue }
            let low = t.lowercased(); if canonical[low] == nil { canonical[low] = t; cleaned.append(t) }
        }
        guard !cleaned.isEmpty else { return (text, 0) }
        cleaned.sort { $0.count > $1.count }
        guard let combined = Self.cachedCombinedRegex(terms: cleaned, caseInsensitive: true) else { return (text, 0) }
        return Self.applyStaticReplacements(in: text, regex: combined) { Self.isAliasToken($0) ? nil : alias(for: $0, kind: "ENTITY", caseInsensitiveKey: true, canonicalOriginal: canonical[$0.lowercased()] ?? $0) }
    }

    private static func isAliasToken(_ v: String) -> Bool {
        guard v.hasPrefix("["), v.hasSuffix("]"), v.count >= 5, v.count <= 28 else { return false }
        let r = NSRange(location: 0, length: (v as NSString).length); return aliasRegex.firstMatch(in: v, options: [], range: r)?.range == r
    }
    private static let structuredAliasPrefixes = ["[PATH_", "[EMAIL_", "[ETH_", "[ENS_", "[IP_"]

    private func reapplyKnownAliases(in text: String, includeStructured: Bool) -> (String, Int) {
        guard !reverse.isEmpty else { return (text, 0) }
        var pTerms: [String] = [], pMap: [String: String] = [:], cTerms: [String] = [], cMap: [String: String] = [:]
        for (tok, orig) in reverse where orig.count >= 2 && !Self.isAliasToken(orig) {
            if !includeStructured, Self.structuredAliasPrefixes.contains(where: { tok.hasPrefix($0) }) { continue }
            if tok.hasPrefix("[PATH_") { if pMap[orig] == nil { pMap[orig] = tok; pTerms.append(orig) } }
            else { let k = orig.lowercased(); if cMap[k] == nil { cMap[k] = tok; cTerms.append(orig) } }
        }
        var current = text, total = 0
        if !pTerms.isEmpty, Self.utf8ContainsByte(current, 0x2F), let r = Self.cachedCombinedRegex(terms: pTerms.sorted { $0.count > $1.count }, caseInsensitive: false) {
            let (u, n) = Self.applyStaticReplacements(in: current, regex: r) { pMap[$0] }; current = u; total += n
        }
        if !cTerms.isEmpty, let r = Self.cachedCombinedRegex(terms: cTerms.sorted { $0.count > $1.count }, caseInsensitive: true) {
            let (u, n) = Self.applyStaticReplacements(in: current, regex: r) { cMap[$0.lowercased()] }; current = u; total += n
        }
        return (current, total)
    }

    private static func applyStaticReplacements(in text: String, regex: NSRegularExpression, lookup: (String) -> String?) -> (String, Int) {
        let ns = text as NSString, full = NSRange(location: 0, length: ns.length), matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return (text, 0) }
        let aliasRanges: [NSRange] = utf8ContainsByte(text, 0x5B) ? aliasRegex.matches(in: text, options: [], range: full).map(\.range) : []
        var out = ""; out.reserveCapacity(text.count); var cursor = 0, aliasIdx = 0, count = 0
        for m in matches {
            let r = m.range; guard r.location >= cursor, !advanceAndOverlaps(r, in: aliasRanges, index: &aliasIdx), let rep = lookup(ns.substring(with: r)) else { continue }
            if r.location > cursor { out += ns.substring(with: NSRange(location: cursor, length: r.location - cursor)) }
            out += rep; cursor = r.location + r.length; count += 1
        }
        guard count > 0 else { return (text, 0) }
        if cursor < ns.length { out += ns.substring(with: NSRange(location: cursor, length: ns.length - cursor)) }
        return (out, count)
    }

    private struct CombinedCacheKey: Hashable { let terms: [String]; let caseInsensitive: Bool }
    private static let combinedRegexCache = Mutex<[CombinedCacheKey: NSRegularExpression]>([:])
    private static func cachedCombinedRegex(terms: [String], caseInsensitive: Bool) -> NSRegularExpression? {
        let key = CombinedCacheKey(terms: terms, caseInsensitive: caseInsensitive)
        if let hit = combinedRegexCache.withLock({ $0[key] }) { return hit }
        let branches = terms.map { t -> String in
            let esc = NSRegularExpression.escapedPattern(for: t)
            let sw = t.first.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false, ew = t.last.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false
            return "\(sw ? "(?<![A-Za-z0-9_])" : "")\(esc)\(ew ? "(?![A-Za-z0-9_])" : "")"
        }
        guard let c = try? NSRegularExpression(pattern: "(?:" + branches.joined(separator: "|") + ")", options: caseInsensitive ? [.caseInsensitive] : []) else { return nil }
        combinedRegexCache.withLock { if $0.count >= 64 { $0.removeAll(keepingCapacity: true) }; $0[key] = c }; return c
    }

    fileprivate static func utf8ContainsByte(_ text: String, _ byte: UInt8) -> Bool {
        text.utf8.withContiguousStorageIfAvailable { b in b.baseAddress.map { !b.isEmpty && Darwin.memchr($0, Int32(byte), b.count) != nil } ?? false } ?? text.utf8.contains(byte)
    }
    fileprivate static func utf8Contains(_ text: String, _ needle: StaticString) -> Bool {
        let n = needle.utf8CodeUnitCount; guard n > 0 else { return true }
        return text.utf8.withContiguousStorageIfAvailable { b in b.baseAddress.map { b.count >= n && Darwin.memmem($0, b.count, needle.utf8Start, n) != nil } ?? false } ?? text.contains(needle.description)
    }

    private mutating func replaceNeuralSpans(in text: String, spans: [NeuralSpan]) -> (String, Int) {
        let ns = text as NSString, aliasRanges = Self.aliasRegex.matches(in: text, options: [], range: NSRange(location: 0, length: ns.length)).map(\.range)
        let sorted = spans.sorted { $0.range.lowerBound != $1.range.lowerBound ? $0.range.lowerBound < $1.range.lowerBound : $0.range.upperBound > $1.range.upperBound }
        var out = ""; out.reserveCapacity(text.count); var cursor = text.startIndex, count = 0
        for sp in sorted where sp.range.lowerBound >= cursor && sp.range.lowerBound >= text.startIndex && sp.range.upperBound <= text.endIndex && sp.range.lowerBound < sp.range.upperBound {
            var s = sp.range.lowerBound, e = sp.range.upperBound
            while s < e && text[s].isWhitespace { s = text.index(after: s) }
            while e > s && text[text.index(before: e)].isWhitespace { e = text.index(before: e) }
            guard s < e, s >= cursor else { continue }
            let nr = NSRange(s..<e, in: text); guard !aliasRanges.contains(where: { NSIntersectionRange($0, nr).length > 0 }) else { continue }
            let val = String(text[s..<e]); guard val.count >= 2, !Self.isAliasToken(val), !val.contains("["), !val.contains("]") else { continue }
            if s > cursor { out += text[cursor..<s] }; out += alias(for: val, kind: sp.kind, caseInsensitiveKey: true); cursor = e; count += 1
        }
        guard count > 0 else { return (text, 0) }; if cursor < text.endIndex { out += text[cursor..<text.endIndex] }; return (out, count)
    }

    private static let aliasRegex = literalRegex(#"\[(?:ENTITY|EMAIL|ETH|ENS|PATH|IP|PERSON|ORG|PHONE|ADDRESS|ID|FIN|DOB|USER)_\d+\]"#)
    private static let homePathRegex = literalRegex(#"(?<![A-Za-z0-9_])/(?:Users|home)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*"#)
    private static let emailRegex = literalRegex(#"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?![A-Za-z0-9_%+-]|\.[A-Za-z0-9-])"#)
    private static let ethAddressRegex = literalRegex(#"(?<![0-9a-fA-F])0x[0-9a-fA-F]{40}(?![0-9a-fA-F])"#)
    private static let ensRegex = literalRegex(#"(?<![A-Za-z0-9._@-])(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+eth(?![A-Za-z0-9._-])"#, options: [.caseInsensitive])
    private static let ipv4Regex = literalRegex(#"(?<![0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)(?![0-9.])"#)
}

public struct StreamingUnscrubber: Sendable {
    private let map: RedactionMap; private var pending = ""
    public init(map: RedactionMap) { self.map = map }
    public mutating func push(_ chunk: String) -> String {
        guard !chunk.isEmpty else { return "" }; pending += chunk
        guard !map.isEmpty else { defer { pending = "" }; return pending }
        if let b = pending.lastIndex(of: "["), map.isAliasPrefix(String(pending[b...])) {
            let p = String(pending[..<b]); pending = String(pending[b...]); return p.isEmpty ? "" : map.restore(p)
        }
        defer { pending = "" }; return map.restore(pending)
    }
    public mutating func finish() -> String { guard !pending.isEmpty else { return "" }; defer { pending = "" }; return map.restore(pending) }
}

/// Pre-send secret check and Reversible Alias Shield backed by `cloak-core::privacy_shield` via `CloakFFI`.
public enum PrivacyShield {
    private struct TextReq: Encodable { let text: String }; private struct TextRes: Decodable { let text: String }
    private struct BodyReq: Encodable { let bodyBase64: String }
    private struct ScrubRes: Decodable { let text: String; let count: Int }; private struct ScrubJSONRes: Decodable { let bodyBase64: String; let count: Int }

    static func stripInvisibleSmugglingChars(_ text: String) -> String {
        guard text.utf8.contains(where: { $0 >= 0xC2 }) else { return text }
        return (try? CloakFFI.invoke("privacy_shield.strip_invisible", params: TextReq(text: text)) as TextRes)?.text ?? text
    }
    public static func detectSecrets(in text: String) -> [SecretFinding] { text.utf8.count >= 12 ? ((try? CloakFFI.invoke("privacy_shield.detect_secrets", params: TextReq(text: text))) ?? []) : [] }
    public static func scanRequestJSONForSecrets(_ body: Data) -> [SecretFinding] { body.count >= 12 ? ((try? CloakFFI.invoke("privacy_shield.scan_request_json", params: BodyReq(bodyBase64: body.base64EncodedString()))) ?? []) : [] }
    public static func scrubSecrets(in text: String) -> (scrubbed: String, count: Int) {
        guard text.utf8.count >= 12, let r: ScrubRes = try? CloakFFI.invoke("privacy_shield.scrub_secrets", params: TextReq(text: text)), r.count > 0 else { return (text, 0) }
        return (r.text, r.count)
    }
    public static func scrubSecretsInRequestJSON(_ body: Data) -> (data: Data, scrubbedCount: Int)? {
        guard let h: ScrubJSONRes = try? CloakFFI.invoke("privacy_shield.scrub_request_json", params: BodyReq(bodyBase64: body.base64EncodedString())), h.count > 0, let d = Data(base64Encoded: h.bodyBase64) else { return nil }
        return (d, h.count)
    }

    public struct RequestProtection: Sendable, Equatable { public let data: Data, maskedCount: Int, degradedNeuralReason: String? }

    static func protectRequestJSON(_ body: Data, map: inout RedactionMap, policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil) throws(Failure) -> (data: Data, maskedCount: Int) {
        let r = try protectRequestJSONWithPolicy(body, map: &map, policy: policy, neuralDetector: neuralDetector); return (r.data, r.maskedCount)
    }

    static func protectRequestJSONWithPolicy(_ body: Data, map: inout RedactionMap, policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil) throws(Failure) -> RequestProtection {
        guard policy.isActive else { return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: nil) }
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            if policy.blockSecrets { let hits = detectSecrets(in: String(decoding: body, as: UTF8.self)); if !hits.isEmpty { throw secretFailure(hits) } }
            throw Failure(400, "invalid_json", "Blocked before sending: the Firewall could not read this request safely.")
        }
        if policy.blockSecrets { let f = scanRequestJSONForSecrets(body); if !f.isEmpty { throw secretFailure(f) } }
        guard policy.maskEntities else {
            return RequestProtection(data: (try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes])) ?? body, maskedCount: 0, degradedNeuralReason: nil)
        }
        var workingMap = map, degradedReason: String?; let activeNeural = try probeNeural(policy: policy, detector: neuralDetector, degradedReason: &degradedReason)
        func strict(_ s: String) throws(NeuralDetectionError) -> (String, Int) {
            try workingMap.maskStrict(s, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
        }
        func maskAny(_ v: Any) throws(NeuralDetectionError) -> (Any, Int) {
            if let s = v as? String { return try strict(s) }
            if var d = v as? [String: Any] { var n = 0; for (k, val) in d { let (u, r) = try maskAny(val); if r > 0 { d[k] = u; n += r } }; return (d, n) }
            if var a = v as? [Any] { var n = 0; for i in a.indices { let (u, r) = try maskAny(a[i]); if r > 0 { a[i] = u; n += r } }; return (a, n) }
            return (v, 0)
        }
        var total = 0
        do throws(NeuralDetectionError) {
            if var msgs = root["messages"] as? [[String: Any]] {
                var n = 0
                for i in msgs.indices {
                    if let t = msgs[i]["content"] as? String { let (m, r) = try strict(t); if r > 0 { msgs[i]["content"] = m; n += r } }
                    else if var parts = msgs[i]["content"] as? [[String: Any]] {
                        var ch = false
                        for j in parts.indices where (parts[j]["type"] as? String) == "text" && parts[j]["text"] is String {
                            let (m, r) = try strict(parts[j]["text"] as! String); if r > 0 { parts[j]["text"] = m; ch = true; n += r }
                        }
                        if ch { msgs[i]["content"] = parts }
                    }
                    if var calls = msgs[i]["tool_calls"] as? [[String: Any]] {
                        var ch = false
                        for j in calls.indices {
                            guard var fn = calls[j]["function"] as? [String: Any], let a = fn["arguments"] as? String else { continue }
                            let (m, r) = workingMap.mask(a, privateTerms: policy.privateTerms); if r > 0 { fn["arguments"] = m; calls[j]["function"] = fn; ch = true; n += r }
                        }
                        if ch { msgs[i]["tool_calls"] = calls }
                    }
                    if var fc = msgs[i]["function_call"] as? [String: Any], let a = fc["arguments"] as? String {
                        let (m, r) = workingMap.mask(a, privateTerms: policy.privateTerms); if r > 0 { fc["arguments"] = m; msgs[i]["function_call"] = fc; n += r }
                    }
                    for k in ["reasoning_content", "reasoning", "name", "refusal"] where msgs[i][k] is String {
                        let (m, r) = try strict(msgs[i][k] as! String); if r > 0 { msgs[i][k] = m; n += r }
                    }
                }
                if n > 0 { root["messages"] = msgs; total += n }
            }
            if var tools = root["tools"] as? [[String: Any]] {
                var n = 0; for i in tools.indices { n += maskToolOrFn(&tools[i], map: &workingMap, terms: policy.privateTerms) }
                if n > 0 { root["tools"] = tools; total += n }
            }
            if var fns = root["functions"] as? [[String: Any]] {
                var n = 0; for i in fns.indices { n += maskToolOrFn(&fns[i], map: &workingMap, terms: policy.privateTerms) }
                if n > 0 { root["functions"] = fns; total += n }
            }
            for k in ["system", "instructions"] {
                if let t = root[k] as? String { let (m, r) = try strict(t); if r > 0 { root[k] = m; total += r } }
                else if var parts = root[k] as? [[String: Any]] {
                    var ch = false
                    for i in parts.indices where parts[i]["text"] is String { let (m, r) = try strict(parts[i]["text"] as! String); if r > 0 { parts[i]["text"] = m; ch = true; total += r } }
                    if ch { root[k] = parts }
                }
            }
            if let meta = root["metadata"] as? [String: Any] { let (u, n) = try maskAny(meta); if n > 0 { root["metadata"] = u; total += n } }
        } catch { throw neuralPIIFailure(error) }
        map = workingMap
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            throw Failure(500, "shield_encode_failed", "Blocked before sending: the Firewall could not rebuild the masked request.")
        }
        return RequestProtection(data: encoded, maskedCount: total, degradedNeuralReason: degradedReason)
    }

    private static func secretFailure(_ findings: [SecretFinding]) -> Failure {
        Failure(400, "secret_blocked", "Blocked before sending: detected \(findings.map(\.kind).joined(separator: ", ")) in outbound request. Remove the secret and retry.")
    }
    fileprivate static func probeNeural(policy: PrivacyShieldPolicy, detector: NeuralSpanDetector?, degradedReason: inout String?) throws(Failure) -> NeuralSpanDetector? {
        guard policy.neuralPII else { return nil }
        func handle(_ e: NeuralDetectionError) throws(Failure) -> NeuralSpanDetector? { if policy.neuralPIIFailurePolicy == .block { throw neuralPIIFailure(e) }; degradedReason = e.userMessage; return nil }
        guard let detector else { return try handle(.modelNotLoaded(status: "detector not attached")) }
        do { _ = try detector(""); return detector }
        catch let e as NeuralDetectionError { return try handle(e) }
        catch { return try handle(.inferenceFailed(error.localizedDescription)) }
    }
    private static func neuralPIIFailure(_ error: NeuralDetectionError) -> Failure {
        Failure(503, "neural_pii_unavailable", "Blocked before sending: \(error.userMessage) Try Smart masking again, or set On failure to Use basic checks, in Connected Apps → Firewall.")
    }

    public static func restoreCompletionJSON(_ completion: Data, map: RedactionMap) -> (data: Data, restoredCount: Int) {
        guard !map.isEmpty, var root = try? JSONSerialization.jsonObject(with: completion) as? [String: Any], var choices = root["choices"] as? [[String: Any]] else { return (completion, 0) }
        var changed = 0
        for i in choices.indices {
            guard var msg = choices[i]["message"] as? [String: Any] else { continue }; var mc = false
            if let t = msg["content"] as? String { let r = map.restore(t); if r != t { msg["content"] = r; mc = true; changed += 1 } }
            else if var parts = msg["content"] as? [[String: Any]] {
                var pc = false; for j in parts.indices where parts[j]["text"] is String { let t = parts[j]["text"] as! String, r = map.restore(t); if r != t { parts[j]["text"] = r; pc = true; changed += 1 } }
                if pc { msg["content"] = parts; mc = true }
            }
            for k in ["reasoning_content", "reasoning"] where msg[k] is String { let t = msg[k] as! String, r = map.restore(t); if r != t { msg[k] = r; mc = true; changed += 1 } }
            if mc { choices[i]["message"] = msg }
        }
        guard changed > 0 else { return (completion, 0) }; root["choices"] = choices
        return (try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes])).map { ($0, changed) } ?? (completion, 0)
    }

    private static func maskToolOrFn(_ obj: inout [String: Any], map: inout RedactionMap, terms: [String]) -> Int {
        var n = 0
        if let d = obj["description"] as? String { let (m, r) = map.mask(d, privateTerms: terms); if r > 0 { obj["description"] = m; n += r } }
        if var fn = obj["function"] as? [String: Any] { let r = maskToolOrFn(&fn, map: &map, terms: terms); if r > 0 { obj["function"] = fn; n += r } }
        for sk in ["input_schema", "parameters"] { if var s = obj[sk] as? [String: Any] { let r = maskSchemaDocFields(&s, map: &map, terms: terms); if r > 0 { obj[sk] = s; n += r } } }
        return n
    }

    private static func maskSchemaDocFields(_ schema: inout [String: Any], map: inout RedactionMap, terms: [String]) -> Int {
        var n = 0
        for k in ["description", "title", "default"] where schema[k] is String { let (m, r) = map.mask(schema[k] as! String, privateTerms: terms); if r > 0 { schema[k] = m; n += r } }
        if var ex = schema["examples"] as? [Any] {
            var ch = false; for i in ex.indices where ex[i] is String { let (m, r) = map.mask(ex[i] as! String, privateTerms: terms); if r > 0 { ex[i] = m; ch = true; n += r } }; if ch { schema["examples"] = ex }
        }
        for mk in ["properties", "$defs", "definitions"] {
            if var sub = schema[mk] as? [String: Any] {
                var ch = false; for (k, v) in sub { if var d = v as? [String: Any] { let r = maskSchemaDocFields(&d, map: &map, terms: terms); if r > 0 { sub[k] = d; ch = true; n += r } } }; if ch { schema[mk] = sub }
            }
        }
        for sk in ["items", "additionalProperties"] { if var d = schema[sk] as? [String: Any] { let r = maskSchemaDocFields(&d, map: &map, terms: terms); if r > 0 { schema[sk] = d; n += r } } }
        for lk in ["anyOf", "oneOf", "allOf"] {
            if var list = schema[lk] as? [[String: Any]] { var ch = false; for i in list.indices { let r = maskSchemaDocFields(&list[i], map: &map, terms: terms); if r > 0 { ch = true; n += r } }; if ch { schema[lk] = list } }
        }
        return n
    }
}

public enum ChatPrivacyProtector: Sendable {
    public enum Outcome: Sendable, Equatable { case blockedSecrets([String]), blockedNeuralPII(String), ready(wire: Conversation, maskedCount: Int, degradedNeuralReason: String? = nil) }

    public static func prepareOutbound(_ conversation: Conversation, targetTurn: UUID, map: inout RedactionMap, policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil) -> Outcome {
        guard let targetIndex = conversation.turns.firstIndex(where: { $0.id == targetTurn }) else { return .ready(wire: conversation, maskedCount: 0) }
        if policy.blockSecrets {
            var seen: Set<String> = [], kinds: [String] = []
            func scan(_ t: String) { for h in PrivacyShield.detectSecrets(in: t) where seen.insert(h.kind).inserted { kinds.append(h.kind) } }
            for i in 0..<targetIndex { let t = conversation.turns[i]; if let a = t.answer { scan(t.sent); scan(a) } }
            scan(conversation.turns[targetIndex].sent); if !kinds.isEmpty { return .blockedSecrets(kinds) }
        }
        guard policy.maskEntities else { return .ready(wire: conversation, maskedCount: 0) }
        var workingMap = map, degradedReason: String?, activeNeural: NeuralSpanDetector?
        do { activeNeural = try PrivacyShield.probeNeural(policy: policy, detector: neuralDetector, degradedReason: &degradedReason) }
        catch let f { return .blockedNeuralPII(f.message.replacingOccurrences(of: "Blocked before sending: ", with: "").replacingOccurrences(of: " Try Smart masking again, or set On failure to Use basic checks, in Connected Apps → Firewall.", with: "")) }
        var wire = conversation, totalMasked = 0
        do throws(NeuralDetectionError) {
            for i in 0..<targetIndex {
                let t = wire.turns[i]; guard let a = t.answer else { continue }
                let (mu, uc) = try workingMap.maskStrict(t.sent, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                let (ma, ac) = try workingMap.maskStrict(a, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                totalMasked += uc + ac; var wt = Turn(id: t.id, original: mu, reworded: nil, answer: ma, thinking: nil, steps: t.steps, attachments: t.attachments); wt.tokens = t.tokens; wire.turns[i] = wt
            }
            let target = wire.turns[targetIndex]
            let (mt, tc) = try workingMap.maskStrict(target.sent, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
            totalMasked += tc; var wt = Turn(id: target.id, original: mt, reworded: nil, answer: target.answer, thinking: nil, steps: target.steps, attachments: target.attachments); wt.tokens = target.tokens; wire.turns[targetIndex] = wt
        } catch { return .blockedNeuralPII(error.userMessage) }
        map = workingMap; return .ready(wire: wire, maskedCount: totalMasked, degradedNeuralReason: degradedReason)
    }

    public static func restoreStreamingCumulative(_ cumulative: String, map: RedactionMap) -> String {
        guard !map.isEmpty, !cumulative.isEmpty else { return cumulative }
        if let b = cumulative.lastIndex(of: "["), map.isAliasPrefix(String(cumulative[b...])) { return map.restore(String(cumulative[..<b])) }
        return map.restore(cumulative)
    }
}

private func literalRegex(_ pattern: StaticString, options: NSRegularExpression.Options = []) -> NSRegularExpression { try! NSRegularExpression(pattern: pattern.description, options: options) }
