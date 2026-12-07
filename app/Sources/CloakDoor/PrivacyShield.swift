import CloakChat
import CloakFFI
import Darwin
import Foundation
import Synchronization

public enum NeuralPIIFailurePolicy: String, Codable, Equatable, Sendable, CaseIterable {
    case block
    case allowDegradedRegexOnly = "allow_degraded_regex_only"
}

public struct PrivacyShieldPolicy: Codable, Equatable, Sendable {
    public var blockSecrets: Bool
    public var maskEntities: Bool
    public var neuralPII: Bool
    public var neuralPIIFailurePolicy: NeuralPIIFailurePolicy
    public var privateTerms: [String]

    public static let disabled = PrivacyShieldPolicy(blockSecrets: false, maskEntities: false)

    public init(
        blockSecrets: Bool = true, maskEntities: Bool = true, neuralPII: Bool = false,
        neuralPIIFailurePolicy: NeuralPIIFailurePolicy = .block, privateTerms: [String] = []
    ) {
        self.blockSecrets = blockSecrets; self.maskEntities = maskEntities
        self.neuralPII = neuralPII; self.neuralPIIFailurePolicy = neuralPIIFailurePolicy; self.privateTerms = privateTerms
    }

    public var isActive: Bool { blockSecrets || maskEntities }

    private struct ParseReq: Encodable { let raw: String }
    public static func parsePrivateTerms(_ raw: String) -> [String] {
        (try? CloakFFI.invoke("privacy_shield.parse_private_terms", params: ParseReq(raw: raw))) ?? []
    }
}

public struct SecretFinding: Codable, Equatable, Sendable {
    public let kind: String
    public init(kind: String) { self.kind = kind }
}

/// Conversation/app-local reversible alias map kept strictly in memory.
public struct RedactionMap: Sendable {
    private var forward: [String: String] = [:]
    private var reverse: [String: String] = [:]
    private var counters: [String: Int] = [:]

    public init() {}
    public var isEmpty: Bool { reverse.isEmpty }
    public var count: Int { reverse.count }
    public var aliases: [String: String] { reverse }

    public mutating func mask(_ text: String, privateTerms: [String] = [], neuralDetector: NeuralSpanDetector? = nil) -> (masked: String, replacements: Int) {
        var ignored: String?
        return (try? maskStrict(text, privateTerms: privateTerms, neuralDetector: neuralDetector, failurePolicy: .allowDegradedRegexOnly, degradedReason: &ignored)) ?? (text, 0)
    }

    public mutating func maskStrict(
        _ text: String, privateTerms: [String] = [], neuralDetector: NeuralSpanDetector?,
        failurePolicy: NeuralPIIFailurePolicy = .block, degradedReason: inout String?
    ) throws(NeuralDetectionError) -> (masked: String, replacements: Int) {
        guard !text.isEmpty else { return (text, 0) }
        var working = self
        let normalizedInput = PrivacyShield.stripInvisibleSmugglingChars(text)
        let hadSmugglingChars = normalizedInput != text
        working.reserveExistingAliases(in: normalizedInput)
        var current = normalizedInput
        var total = 0

        let structured: [(Bool, NSRegularExpression, String, Bool, (String) -> Bool)] = [
            (Self.utf8Contains(current, "/Users/") || Self.utf8Contains(current, "/home/"), Self.homePathRegex, "PATH", false, { !Self.isAliasToken($0) }),
            (Self.utf8ContainsByte(current, 0x40), Self.emailRegex, "EMAIL", true, { !Self.isAliasToken($0) }),
            (Self.utf8Contains(current, "0x") || Self.utf8Contains(current, "0X"), Self.ethAddressRegex, "ETH", true, { !Self.isAliasToken($0) }),
            (Self.utf8ContainsASCIIInsensitive(current, ".eth"), Self.ensRegex, "ENS", true, { !Self.isAliasToken($0) }),
            (Self.utf8HasDigitDotDigit(current), Self.ipv4Regex, "IP", true, { !Self.isAliasToken($0) && $0 != "127.0.0.1" && $0 != "0.0.0.0" && !$0.hasPrefix("127.") }),
        ]
        for (shouldRun, regex, kind, ci, accept) in structured where shouldRun {
            let (updated, n) = Self.applyStaticReplacements(in: current, regex: regex) { val in
                accept(val) ? working.alias(for: val, kind: kind, caseInsensitiveKey: ci) : nil
            }
            current = updated; total += n
        }

        if !privateTerms.isEmpty {
            let (updated, n) = working.replacePrivateTermsCombined(in: current, privateTerms: privateTerms)
            current = updated; total += n
        }
        if !working.reverse.isEmpty {
            let (reapplied, n) = working.reapplyKnownAliases(in: current, includeStructured: false)
            current = reapplied; total += n
        }
        if let neuralDetector {
            do {
                let detected = try neuralDetector(current)
                if !detected.isEmpty {
                    let (updated, n) = working.replaceNeuralSpans(in: current, spans: detected)
                    current = updated; total += n
                }
            } catch let error as NeuralDetectionError {
                if failurePolicy == .block { throw error }
                if degradedReason == nil { degradedReason = error.userMessage }
            } catch {
                let wrapped = NeuralDetectionError.inferenceFailed(error.localizedDescription)
                if failurePolicy == .block { throw wrapped }
                if degradedReason == nil { degradedReason = wrapped.userMessage }
            }
        }
        self = working
        if total == 0 && hadSmugglingChars { return (text, 0) }
        return (current, total)
    }

    public func applyExistingAliases(to text: String) -> String {
        guard !text.isEmpty, !reverse.isEmpty else { return text }
        return reapplyKnownAliases(in: text, includeStructured: true).0
    }

    public func restore(_ text: String) -> String { restoreCounting(text).text }

    /// Single O(N) vectorized `memchr` bracket scan returning both restored text and replacement count.
    public func restoreCounting(_ text: String) -> (text: String, restoredCount: Int) {
        guard !reverse.isEmpty, !text.isEmpty else { return (text, 0) }
        let fast: (String, Int)? = text.utf8.withContiguousStorageIfAvailable { buf -> (String, Int) in
            guard let base = buf.baseAddress, !buf.isEmpty,
                  let firstHit = Darwin.memchr(base, 0x5B, buf.count) else { return (text, 0) }
            let rawBase = UnsafeRawPointer(base)
            var out = [UInt8](); var copied = 0; var count = 0
            var offset = UnsafeRawPointer(firstHit) - rawBase
            while offset < buf.count {
                var scan = offset + 1; let maxScan = min(buf.count, offset + 29); var close = -1
                while scan < maxScan {
                    let b = base[scan]
                    if b == 0x5D { if scan - offset >= 4 { close = scan }; break }
                    if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) { break }
                    scan += 1
                }
                if close > 0 {
                    let token = String(decoding: UnsafeBufferPointer(start: base.advanced(by: offset), count: close - offset + 1), as: UTF8.self)
                    if let original = reverse[token] {
                        if count == 0 { out.reserveCapacity(buf.count + 64) }
                        if offset > copied { out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copied), count: offset - copied)) }
                        out.append(contentsOf: original.utf8)
                        copied = close + 1; offset = copied; count += 1
                        if offset < buf.count, let next = Darwin.memchr(base.advanced(by: offset), 0x5B, buf.count - offset) {
                            offset = UnsafeRawPointer(next) - rawBase; continue
                        }
                        break
                    }
                }
                let nextStart = offset + 1
                if nextStart < buf.count, let next = Darwin.memchr(base.advanced(by: nextStart), 0x5B, buf.count - nextStart) {
                    offset = UnsafeRawPointer(next) - rawBase
                } else { break }
            }
            guard count > 0 else { return (text, 0) }
            if copied < buf.count { out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copied), count: buf.count - copied)) }
            return (String(decoding: out, as: UTF8.self), count)
        }
        if let fast { return fast }
        var output = ""; var copiedUpTo = text.startIndex; var restoredCount = 0
        let utf8 = text.utf8; var cursor = utf8.startIndex
        while cursor < utf8.endIndex, let open = utf8[cursor...].firstIndex(of: 0x5B) {
            let afterOpen = utf8.index(after: open); var scan = afterOpen; var steps = 0; var closeIdx: String.UTF8View.Index?
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D { if steps >= 3 { closeIdx = scan }; break }
                if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) { break }
                scan = utf8.index(after: scan); steps += 1
            }
            if let close = closeIdx {
                let afterClose = utf8.index(after: close)
                if let original = reverse[String(text[open..<afterClose])] {
                    if restoredCount == 0 { output.reserveCapacity(text.count + 64) }
                    if open > copiedUpTo { output += text[copiedUpTo..<open] }
                    output += original; copiedUpTo = afterClose; cursor = afterClose; restoredCount += 1; continue
                }
            }
            cursor = afterOpen
        }
        guard restoredCount > 0 else { return (text, 0) }
        if copiedUpTo < text.endIndex { output += text[copiedUpTo..<text.endIndex] }
        return (output, restoredCount)
    }

    func isAliasPrefix(_ candidate: String) -> Bool {
        guard candidate.hasPrefix("["), !reverse.isEmpty, candidate.count <= 28 else { return false }
        return reverse.keys.contains { $0.hasPrefix(candidate) && candidate.count < $0.count }
    }

    // MARK: - Internal helpers

    private mutating func reserveExistingAliases(in text: String) {
        guard Self.utf8ContainsByte(text, 0x5B) else { return }
        let utf8 = text.utf8; var cursor = utf8.startIndex
        while cursor < utf8.endIndex, let open = utf8[cursor...].firstIndex(of: 0x5B) {
            let afterOpen = utf8.index(after: open); var scan = afterOpen; var steps = 0
            var underscore: String.UTF8View.Index?; var close: String.UTF8View.Index?; var valid = true
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D { close = scan; break }
                else if b == 0x5F { if underscore != nil { valid = false; break }; underscore = scan }
                else if underscore == nil { if !(b >= 0x41 && b <= 0x5A) { valid = false; break } }
                else { if !(b >= 0x30 && b <= 0x39) { valid = false; break } }
                scan = utf8.index(after: scan); steps += 1
            }
            if valid, let u = underscore, let c = close {
                let kind = String(text[afterOpen..<u])
                if !kind.isEmpty, let n = Int(text[utf8.index(after: u)..<c]), n > 0, reverse[String(text[open...c])] == nil, n > (counters[kind] ?? 0) {
                    counters[kind] = n
                }
                cursor = utf8.index(after: c)
            } else { cursor = afterOpen }
        }
    }

    private mutating func alias(for original: String, kind: String, caseInsensitiveKey: Bool, canonicalOriginal: String? = nil) -> String {
        let lookupKey = "\(kind):\(caseInsensitiveKey ? original.lowercased() : original)"
        if let existing = forward[lookupKey] { return existing }
        var next = (counters[kind] ?? 0) + 1
        var token = "[\(kind)_\(next)]"
        while reverse[token] != nil { next += 1; token = "[\(kind)_\(next)]" }
        counters[kind] = next; forward[lookupKey] = token; reverse[token] = canonicalOriginal ?? original
        return token
    }

    private static func advanceAndOverlaps(_ range: NSRange, in sortedAliases: [NSRange], index: inout Int) -> Bool {
        let start = range.location, end = range.location + range.length
        while index < sortedAliases.count {
            let a = sortedAliases[index]
            if a.location + a.length <= start { index += 1 } else { return a.location < end }
        }
        return false
    }

    private mutating func replacePrivateTermsCombined(in text: String, privateTerms: [String]) -> (String, Int) {
        var canonicalByLower: [String: String] = [:]; var cleaned: [String] = []
        for raw in privateTerms {
            let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard t.count >= 2 else { continue }
            let low = t.lowercased()
            if canonicalByLower[low] == nil { canonicalByLower[low] = t; cleaned.append(t) }
        }
        guard !cleaned.isEmpty else { return (text, 0) }
        cleaned.sort { $0.count > $1.count }
        guard let combined = Self.cachedCombinedRegex(terms: cleaned, caseInsensitive: true) else { return (text, 0) }
        return Self.applyStaticReplacements(in: text, regex: combined) { val in
            guard !Self.isAliasToken(val) else { return nil }
            return alias(for: val, kind: "ENTITY", caseInsensitiveKey: true, canonicalOriginal: canonicalByLower[val.lowercased()] ?? val)
        }
    }

    private static func isAliasToken(_ value: String) -> Bool {
        guard value.hasPrefix("["), value.hasSuffix("]"), value.count >= 5, value.count <= 28 else { return false }
        let range = NSRange(location: 0, length: (value as NSString).length)
        return aliasRegex.firstMatch(in: value, options: [], range: range)?.range == range
    }

    private static let structuredAliasPrefixes = ["[PATH_", "[EMAIL_", "[ETH_", "[ENS_", "[IP_"]

    private func reapplyKnownAliases(in text: String, includeStructured: Bool) -> (String, Int) {
        guard !reverse.isEmpty else { return (text, 0) }
        var pathTerms: [String] = []; var pathMap: [String: String] = [:]
        var ciTerms: [String] = []; var ciMap: [String: String] = [:]
        for (tok, orig) in reverse {
            guard orig.count >= 2, !Self.isAliasToken(orig) else { continue }
            if !includeStructured, Self.structuredAliasPrefixes.contains(where: { tok.hasPrefix($0) }) { continue }
            if tok.hasPrefix("[PATH_") {
                if pathMap[orig] == nil { pathMap[orig] = tok; pathTerms.append(orig) }
            } else {
                let k = orig.lowercased()
                if ciMap[k] == nil { ciMap[k] = tok; ciTerms.append(orig) }
            }
        }
        var current = text; var total = 0
        if !pathTerms.isEmpty, Self.utf8ContainsByte(current, 0x2F) {
            pathTerms.sort { $0.count > $1.count }
            if let r = Self.cachedCombinedRegex(terms: pathTerms, caseInsensitive: false) {
                let (u, n) = Self.applyStaticReplacements(in: current, regex: r) { pathMap[$0] }
                current = u; total += n
            }
        }
        if !ciTerms.isEmpty {
            ciTerms.sort { $0.count > $1.count }
            if let r = Self.cachedCombinedRegex(terms: ciTerms, caseInsensitive: true) {
                let (u, n) = Self.applyStaticReplacements(in: current, regex: r) { ciMap[$0.lowercased()] }
                current = u; total += n
            }
        }
        return (current, total)
    }

    private static func applyStaticReplacements(in text: String, regex: NSRegularExpression, lookup: (String) -> String?) -> (String, Int) {
        let ns = text as NSString; let fullRange = NSRange(location: 0, length: ns.length)
        let matches = regex.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else { return (text, 0) }
        let aliasRanges: [NSRange] = utf8ContainsByte(text, 0x5B) ? aliasRegex.matches(in: text, options: [], range: fullRange).map(\.range) : []
        var output = ""; output.reserveCapacity(text.count); var cursor = 0; var aliasIdx = 0; var count = 0
        for match in matches {
            let range = match.range
            guard range.location >= cursor, !advanceAndOverlaps(range, in: aliasRanges, index: &aliasIdx) else { continue }
            guard let replacement = lookup(ns.substring(with: range)) else { continue }
            if range.location > cursor { output += ns.substring(with: NSRange(location: cursor, length: range.location - cursor)) }
            output += replacement; cursor = range.location + range.length; count += 1
        }
        guard count > 0 else { return (text, 0) }
        if cursor < ns.length { output += ns.substring(with: NSRange(location: cursor, length: ns.length - cursor)) }
        return (output, count)
    }

    private struct CombinedCacheKey: Hashable { let terms: [String]; let caseInsensitive: Bool }
    private static let combinedRegexCache = Mutex<[CombinedCacheKey: NSRegularExpression]>([:])

    private static func cachedCombinedRegex(terms: [String], caseInsensitive: Bool) -> NSRegularExpression? {
        let key = CombinedCacheKey(terms: terms, caseInsensitive: caseInsensitive)
        if let hit = combinedRegexCache.withLock({ $0[key] }) { return hit }
        let branches = terms.map { term -> String in
            let esc = NSRegularExpression.escapedPattern(for: term)
            let sw = term.first.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false
            let ew = term.last.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false
            return "\(sw ? "(?<![A-Za-z0-9_])" : "")\(esc)\(ew ? "(?![A-Za-z0-9_])" : "")"
        }
        guard let compiled = try? NSRegularExpression(pattern: "(?:" + branches.joined(separator: "|") + ")", options: caseInsensitive ? [.caseInsensitive] : []) else { return nil }
        combinedRegexCache.withLock { if $0.count >= 64 { $0.removeAll(keepingCapacity: true) }; $0[key] = compiled }
        return compiled
    }

    fileprivate static func utf8ContainsByte(_ text: String, _ byte: UInt8) -> Bool {
        text.utf8.withContiguousStorageIfAvailable { buf in
            guard let base = buf.baseAddress, !buf.isEmpty else { return false }
            return Darwin.memchr(base, Int32(byte), buf.count) != nil
        } ?? text.utf8.contains(byte)
    }

    fileprivate static func utf8Contains(_ text: String, _ needle: StaticString) -> Bool {
        let nLen = needle.utf8CodeUnitCount
        guard nLen > 0 else { return true }
        return text.utf8.withContiguousStorageIfAvailable { buf in
            guard let base = buf.baseAddress, buf.count >= nLen else { return false }
            return Darwin.memmem(base, buf.count, needle.utf8Start, nLen) != nil
        } ?? text.contains(needle.description)
    }

    fileprivate static func utf8ContainsASCIIInsensitive(_ text: String, _ needle: StaticString) -> Bool {
        let nLen = needle.utf8CodeUnitCount; guard nLen > 0 else { return true }
        let nPtr = needle.utf8Start
        var anchorIdx = 0
        for idx in 0..<nLen where !(nPtr[idx] >= 0x61 && nPtr[idx] <= 0x7A) { anchorIdx = idx; break }
        let anchorByte = nPtr[anchorIdx]; let anchorIsAlpha = (anchorByte >= 0x61 && anchorByte <= 0x7A)
        return text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= nLen else { return false }
            let rawBase = UnsafeRawPointer(base)
            func matchesAt(_ start: Int) -> Bool {
                for j in 0..<nLen {
                    var tb = base[start + j]; if tb >= 0x41 && tb <= 0x5A { tb &+= 32 }
                    if tb != nPtr[j] { return false }
                }
                return true
            }
            if !anchorIsAlpha {
                var pos = anchorIdx; let end = buf.count - (nLen - 1 - anchorIdx)
                while pos < end, let hit = Darwin.memchr(base.advanced(by: pos), Int32(anchorByte), end - pos) {
                    let hitIdx = UnsafeRawPointer(hit) - rawBase
                    if matchesAt(hitIdx - anchorIdx) { return true }
                    pos = hitIdx + 1
                }
                return false
            }
            for target in [Int32(anchorByte), Int32(anchorByte - 32)] {
                var pos = 0; let limit = buf.count - nLen + 1
                while pos < limit, let hit = Darwin.memchr(base.advanced(by: pos), target, limit - pos) {
                    let hitIdx = UnsafeRawPointer(hit) - rawBase
                    if matchesAt(hitIdx) { return true }
                    pos = hitIdx + 1
                }
            }
            return false
        } ?? (text.range(of: needle.description, options: .caseInsensitive) != nil)
    }

    fileprivate static func utf8HasDigitDotDigit(_ text: String) -> Bool {
        text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= 7 else { return false }
            let rawBase = UnsafeRawPointer(base); var pos = 1; let limit = buf.count - 1
            while pos < limit, let hit = Darwin.memchr(base.advanced(by: pos), 0x2E, limit - pos) {
                let idx = UnsafeRawPointer(hit) - rawBase
                if base[idx - 1] >= 0x30 && base[idx - 1] <= 0x39 && base[idx + 1] >= 0x30 && base[idx + 1] <= 0x39 { return true }
                pos = idx + 1
            }
            return false
        } ?? text.contains(".")
    }

    private mutating func replaceNeuralSpans(in text: String, spans: [NeuralSpan]) -> (String, Int) {
        let ns = text as NSString
        let aliasRanges = Self.aliasRegex.matches(in: text, options: [], range: NSRange(location: 0, length: ns.length)).map(\.range)
        let sorted = spans.sorted { $0.range.lowerBound != $1.range.lowerBound ? $0.range.lowerBound < $1.range.lowerBound : $0.range.upperBound > $1.range.upperBound }
        var output = ""; output.reserveCapacity(text.count); var cursor = text.startIndex; var count = 0
        for span in sorted {
            guard span.range.lowerBound >= cursor, span.range.lowerBound >= text.startIndex, span.range.upperBound <= text.endIndex, span.range.lowerBound < span.range.upperBound else { continue }
            var start = span.range.lowerBound, end = span.range.upperBound
            while start < end && text[start].isWhitespace { start = text.index(after: start) }
            while end > start && text[text.index(before: end)].isWhitespace { end = text.index(before: end) }
            guard start < end, start >= cursor else { continue }
            let nsRange = NSRange(start..<end, in: text)
            guard !aliasRanges.contains(where: { NSIntersectionRange($0, nsRange).length > 0 }) else { continue }
            let value = String(text[start..<end])
            guard value.count >= 2, !Self.isAliasToken(value), !value.contains("["), !value.contains("]") else { continue }
            if start > cursor { output += text[cursor..<start] }
            output += alias(for: value, kind: span.kind, caseInsensitiveKey: true)
            cursor = end; count += 1
        }
        guard count > 0 else { return (text, 0) }
        if cursor < text.endIndex { output += text[cursor..<text.endIndex] }
        return (output, count)
    }

    private static let aliasRegex = literalRegex(pattern: #"\[(?:ENTITY|EMAIL|ETH|ENS|PATH|IP|PERSON|ORG|PHONE|ADDRESS|ID|FIN|DOB|USER)_\d+\]"#)
    private static let homePathRegex = literalRegex(pattern: #"(?<![A-Za-z0-9_])/(?:Users|home)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*"#)
    private static let emailRegex = literalRegex(pattern: #"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?![A-Za-z0-9_%+-]|\.[A-Za-z0-9-])"#)
    private static let ethAddressRegex = literalRegex(pattern: #"(?<![0-9a-fA-F])0x[0-9a-fA-F]{40}(?![0-9a-fA-F])"#)
    private static let ensRegex = literalRegex(pattern: #"(?<![A-Za-z0-9._@-])(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+eth(?![A-Za-z0-9._-])"#, options: [.caseInsensitive])
    private static let ipv4Regex = literalRegex(pattern: #"(?<![0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)(?![0-9.])"#)
}

public struct StreamingUnscrubber: Sendable {
    private let map: RedactionMap
    private var pending = ""
    public init(map: RedactionMap) { self.map = map }

    public mutating func push(_ chunk: String) -> String {
        guard !chunk.isEmpty else { return "" }
        pending += chunk
        guard !map.isEmpty else { let out = pending; pending = ""; return out }
        if let bracket = pending.lastIndex(of: "[") {
            let tail = String(pending[bracket...])
            if map.isAliasPrefix(tail) {
                let prefix = String(pending[..<bracket]); pending = tail
                return prefix.isEmpty ? "" : map.restore(prefix)
            }
        }
        let out = map.restore(pending); pending = ""; return out
    }

    public mutating func finish() -> String {
        guard !pending.isEmpty else { return "" }
        let out = map.restore(pending); pending = ""; return out
    }
}

/// Pre-send secret check and Reversible Alias Shield backed by `cloak-core::privacy_shield` via `CloakFFI`.
public enum PrivacyShield {
    private struct TextReq: Encodable { let text: String }
    private struct ScrubRes: Decodable { let text: String; let count: Int }

    @inline(__always)
    private static func isInvisibleSmugglingScalar(_ s: UnicodeScalar) -> Bool {
        switch s.value {
        case 0x00AD, 0x034F, 0x061C, 0x180E, 0x200B...0x200F, 0x202A...0x202E, 0x2060...0x206F,
             0xFE00...0xFE0F, 0xFEFF, 0xE0000...0xE007F, 0xE0100...0xE01EF: true
        default: false
        }
    }

    static func stripInvisibleSmugglingChars(_ text: String) -> String {
        guard text.utf8.contains(where: { $0 >= 0xC2 }),
              text.unicodeScalars.contains(where: isInvisibleSmugglingScalar) else { return text }
        var cleaned = String.UnicodeScalarView(); cleaned.reserveCapacity(text.unicodeScalars.count)
        for s in text.unicodeScalars where !isInvisibleSmugglingScalar(s) { cleaned.append(s) }
        return String(cleaned)
    }

    public static func detectSecrets(in text: String) -> [SecretFinding] {
        guard text.utf8.count >= 12 else { return [] }
        let scanText = stripInvisibleSmugglingChars(text)
        guard scanText.utf8.count >= 12 else { return [] }
        return (try? CloakFFI.invoke("privacy_shield.detect_secrets", params: TextReq(text: scanText))) ?? []
    }

    public static func scanRequestJSONForSecrets(_ body: Data) -> [SecretFinding] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return detectSecrets(in: String(decoding: body, as: UTF8.self))
        }
        var seen: Set<String> = []; var all: [SecretFinding] = []
        collectSecrets(in: root, seen: &seen, findings: &all)
        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        if rawAudit.hasDuplicateKeys {
            for str in rawAudit.strings where !isBinaryMediaBase64DataURI(str) {
                for f in detectSecrets(in: str) where seen.insert(f.kind).inserted { all.append(f) }
            }
        }
        return all
    }

    public static func scrubSecrets(in text: String) -> (scrubbed: String, count: Int) {
        guard text.utf8.count >= 12 else { return (text, 0) }
        let normalized = stripInvisibleSmugglingChars(text)
        guard normalized.utf8.count >= 12,
              let res: ScrubRes = try? CloakFFI.invoke("privacy_shield.scrub_secrets", params: TextReq(text: normalized)),
              res.count > 0 else { return (text, 0) }
        return (res.text, res.count)
    }

    public static func scrubSecretsInRequestJSON(_ body: Data) -> (data: Data, scrubbedCount: Int)? {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { return nil }
        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        var total = 0
        let scrubbedObj = scrubSecretsObject(root, count: &total)
        guard total > 0 || rawAudit.hasDuplicateKeys,
              let updated = try? JSONSerialization.data(withJSONObject: scrubbedObj, options: []),
              scanRequestJSONForSecrets(updated).isEmpty else { return nil }
        return (updated, max(total, 1))
    }

    private static func scrubSecretsObject(_ value: Any, count: inout Int) -> Any {
        if let str = value as? String {
            if isBinaryMediaBase64DataURI(str) { return str }
            let (cleaned, n) = scrubSecrets(in: str); count += n; return cleaned
        }
        if let dict = value as? [String: Any] {
            var out: [String: Any] = Dictionary(minimumCapacity: dict.count)
            for (k, v) in dict {
                let (ck, kn) = scrubSecrets(in: k); count += kn
                out[ck] = scrubSecretsObject(v, count: &count)
            }
            return out
        }
        if let arr = value as? [Any] { return arr.map { scrubSecretsObject($0, count: &count) } }
        return value
    }

    public struct RequestProtection: Sendable, Equatable {
        public let data: Data
        public let maskedCount: Int
        public let degradedNeuralReason: String?
    }

    static func protectRequestJSON(
        _ body: Data, map: inout RedactionMap, policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil
    ) throws(Failure) -> (data: Data, maskedCount: Int) {
        let r = try protectRequestJSONWithPolicy(body, map: &map, policy: policy, neuralDetector: neuralDetector)
        return (r.data, r.maskedCount)
    }

    static func protectRequestJSONWithPolicy(
        _ body: Data, map: inout RedactionMap, policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil
    ) throws(Failure) -> RequestProtection {
        guard policy.isActive else { return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: nil) }
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            if policy.blockSecrets {
                let hits = detectSecrets(in: String(decoding: body, as: UTF8.self))
                if !hits.isEmpty { throw secretFailure(hits) }
            }
            throw Failure(400, "invalid_json", "Blocked before sending: the Firewall could not read this request safely.")
        }
        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        if policy.blockSecrets {
            var seen: Set<String> = []; var findings: [SecretFinding] = []
            collectSecrets(in: root, seen: &seen, findings: &findings)
            if rawAudit.hasDuplicateKeys {
                for str in rawAudit.strings where !isBinaryMediaBase64DataURI(str) {
                    for f in detectSecrets(in: str) where seen.insert(f.kind).inserted { findings.append(f) }
                }
            }
            if !findings.isEmpty { throw secretFailure(findings) }
        }
        guard policy.maskEntities else {
            if rawAudit.hasDuplicateKeys {
                guard let canonical = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
                    throw Failure(500, "shield_encode_failed", "Blocked before sending: the Firewall could not canonicalize duplicate JSON keys.")
                }
                return RequestProtection(data: canonical, maskedCount: 0, degradedNeuralReason: nil)
            }
            return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: nil)
        }

        var workingMap = map; var degradedReason: String?
        let activeNeural = try probeNeural(policy: policy, detector: neuralDetector, degradedReason: &degradedReason)
        var totalMasked = 0
        do throws(NeuralDetectionError) {
            if var messages = root["messages"] as? [[String: Any]] {
                var n = 0
                for i in messages.indices {
                    n += try maskMessage(&messages[i], map: &workingMap, terms: policy.privateTerms, neural: activeNeural, policy: policy.neuralPIIFailurePolicy, degraded: &degradedReason)
                }
                if n > 0 { root["messages"] = messages; totalMasked += n }
            }
            if var tools = root["tools"] as? [[String: Any]] {
                var n = 0; for i in tools.indices { n += maskToolDefinition(&tools[i], map: &workingMap, terms: policy.privateTerms) }
                if n > 0 { root["tools"] = tools; totalMasked += n }
            }
            if var fns = root["functions"] as? [[String: Any]] {
                var n = 0; for i in fns.indices { n += maskFunctionSpec(&fns[i], map: &workingMap, terms: policy.privateTerms) }
                if n > 0 { root["functions"] = fns; totalMasked += n }
            }
            for topKey in ["system", "instructions"] {
                if let text = root[topKey] as? String {
                    let (m, r) = try workingMap.maskStrict(text, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                    if r > 0 { root[topKey] = m; totalMasked += r }
                } else if var parts = root[topKey] as? [[String: Any]] {
                    var ch = false
                    for i in parts.indices where parts[i]["text"] is String {
                        let (m, r) = try workingMap.maskStrict(parts[i]["text"] as! String, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                        if r > 0 { parts[i]["text"] = m; ch = true; totalMasked += r }
                    }
                    if ch { root[topKey] = parts }
                }
            }
            if var meta = root["metadata"] as? [String: Any] {
                let n = try maskStringValuesRecursively(&meta, map: &workingMap, terms: policy.privateTerms, neural: activeNeural, policy: policy.neuralPIIFailurePolicy, degraded: &degradedReason)
                if n > 0 { root["metadata"] = meta; totalMasked += n }
            }
        } catch { throw neuralPIIFailure(error) }

        map = workingMap
        guard totalMasked > 0 || rawAudit.hasDuplicateKeys else {
            return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: degradedReason)
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            throw Failure(500, "shield_encode_failed", "Blocked before sending: the Firewall could not rebuild the masked request.")
        }
        return RequestProtection(data: encoded, maskedCount: totalMasked, degradedNeuralReason: degradedReason)
    }

    private static func secretFailure(_ findings: [SecretFinding]) -> Failure {
        Failure(400, "secret_blocked", "Blocked before sending: detected \(findings.map(\.kind).joined(separator: ", ")) in outbound request. Remove the secret and retry.")
    }

    fileprivate static func probeNeural(policy: PrivacyShieldPolicy, detector: NeuralSpanDetector?, degradedReason: inout String?) throws(Failure) -> NeuralSpanDetector? {
        guard policy.neuralPII else { return nil }
        guard let detector else {
            let err = NeuralDetectionError.modelNotLoaded(status: "detector not attached")
            if policy.neuralPIIFailurePolicy == .block { throw neuralPIIFailure(err) }
            degradedReason = err.userMessage; return nil
        }
        do { _ = try detector(""); return detector }
        catch let err as NeuralDetectionError {
            if policy.neuralPIIFailurePolicy == .block { throw neuralPIIFailure(err) }
            degradedReason = err.userMessage; return nil
        } catch {
            let err = NeuralDetectionError.inferenceFailed(error.localizedDescription)
            if policy.neuralPIIFailurePolicy == .block { throw neuralPIIFailure(err) }
            degradedReason = err.userMessage; return nil
        }
    }

    private static func neuralPIIFailure(_ error: NeuralDetectionError) -> Failure {
        Failure(503, "neural_pii_unavailable", "Blocked before sending: \(error.userMessage) Try Smart masking again, or set On failure to Use basic checks, in Connected Apps → Firewall.")
    }

    public static func restoreCompletionJSON(_ completion: Data, map: RedactionMap) -> (data: Data, restoredCount: Int) {
        guard !map.isEmpty,
              var root = try? JSONSerialization.jsonObject(with: completion) as? [String: Any],
              var choices = root["choices"] as? [[String: Any]] else { return (completion, 0) }
        var changed = 0
        for i in choices.indices {
            guard var msg = choices[i]["message"] as? [String: Any] else { continue }
            var msgChanged = false
            if let text = msg["content"] as? String {
                let r = map.restore(text); if r != text { msg["content"] = r; msgChanged = true; changed += 1 }
            } else if var parts = msg["content"] as? [[String: Any]] {
                var pc = false
                for j in parts.indices where parts[j]["text"] is String {
                    let t = parts[j]["text"] as! String; let r = map.restore(t)
                    if r != t { parts[j]["text"] = r; pc = true; changed += 1 }
                }
                if pc { msg["content"] = parts; msgChanged = true }
            }
            for k in ["reasoning_content", "reasoning"] where msg[k] is String {
                let t = msg[k] as! String; let r = map.restore(t)
                if r != t { msg[k] = r; msgChanged = true; changed += 1 }
            }
            if msgChanged { choices[i]["message"] = msg }
        }
        guard changed > 0 else { return (completion, 0) }
        root["choices"] = choices
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) else { return (completion, 0) }
        return (encoded, changed)
    }

    // MARK: - Recursive JSON Helpers

    private static func isBinaryMediaBase64DataURI(_ value: String) -> Bool {
        guard value.hasPrefix("data:"),
              ["data:image/", "data:audio/", "data:video/", "data:application/pdf", "data:application/octet-stream"].contains(where: { value.hasPrefix($0) }),
              let marker = value.prefix(64).range(of: ";base64,") else { return false }
        let after = value[marker.upperBound...]
        return !after.isEmpty && after.utf8.allSatisfy { b in
            (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A) || (b >= 0x30 && b <= 0x39)
                || b == 0x2B || b == 0x2F || b == 0x3D || b == 0x0A || b == 0x0D
        }
    }

    private static func collectSecrets(in value: Any, seen: inout Set<String>, findings: inout [SecretFinding]) {
        if let s = value as? String {
            guard !isBinaryMediaBase64DataURI(s) else { return }
            for f in detectSecrets(in: s) where seen.insert(f.kind).inserted { findings.append(f) }
        } else if let arr = value as? [Any] {
            for item in arr { collectSecrets(in: item, seen: &seen, findings: &findings) }
        } else if let dict = value as? [String: Any] {
            for (k, v) in dict {
                for f in detectSecrets(in: k) where seen.insert(f.kind).inserted { findings.append(f) }
                collectSecrets(in: v, seen: &seen, findings: &findings)
            }
        }
    }

    private static func inspectRawJSONStringsAndDuplicates(_ data: Data) -> (strings: [String], hasDuplicateKeys: Bool) {
        enum Container { case object(Set<String>, Bool); case array }
        var stack: [Container] = []; var strings: [String] = []; var hasDuplicates = false
        data.withUnsafeBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self); let count = bytes.count; var i = 0
            while i < count {
                switch bytes[i] {
                case 0x20, 0x09, 0x0A, 0x0D: i += 1
                case 0x7B: stack.append(.object([], true)); i += 1
                case 0x5B: stack.append(.array); i += 1
                case 0x7D, 0x5D: if !stack.isEmpty { stack.removeLast() }; i += 1
                case 0x2C:
                    if case .object(let ks, _)? = stack.last { stack[stack.count - 1] = .object(ks, true) }; i += 1
                case 0x3A:
                    if case .object(let ks, _)? = stack.last { stack[stack.count - 1] = .object(ks, false) }; i += 1
                case 0x22:
                    let start = i; i += 1; var hasEscape = false
                    while i < count {
                        if bytes[i] == 0x5C { hasEscape = true; i += 2; continue }
                        if bytes[i] == 0x22 { break }
                        i += 1
                    }
                    guard i < count else { break }
                    let end = i; i += 1
                    let decoded: String = (hasEscape ? (try? JSONSerialization.jsonObject(with: Data(bytes[start...end]), options: .fragmentsAllowed)) as? String : nil)
                        ?? String(decoding: bytes[(start + 1)..<end], as: UTF8.self)
                    strings.append(decoded)
                    if case .object(var ks, true)? = stack.last {
                        var la = i
                        while la < count && (bytes[la] == 0x20 || bytes[la] == 0x09 || bytes[la] == 0x0A || bytes[la] == 0x0D) { la += 1 }
                        if la < count && bytes[la] == 0x3A {
                            if !ks.insert(decoded).inserted { hasDuplicates = true }
                            stack[stack.count - 1] = .object(ks, false)
                        }
                    }
                default: i += 1
                }
            }
        }
        return (strings, hasDuplicates)
    }

    private static func maskToolDefinition(_ tool: inout [String: Any], map: inout RedactionMap, terms: [String]) -> Int {
        var n = 0
        if let d = tool["description"] as? String { let (m, r) = map.mask(d, privateTerms: terms); if r > 0 { tool["description"] = m; n += r } }
        if var fn = tool["function"] as? [String: Any] { let r = maskFunctionSpec(&fn, map: &map, terms: terms); if r > 0 { tool["function"] = fn; n += r } }
        if var s = tool["input_schema"] as? [String: Any] { let r = maskSchemaDocFields(&s, map: &map, terms: terms); if r > 0 { tool["input_schema"] = s; n += r } }
        return n
    }

    private static func maskFunctionSpec(_ fn: inout [String: Any], map: inout RedactionMap, terms: [String]) -> Int {
        var n = 0
        if let d = fn["description"] as? String { let (m, r) = map.mask(d, privateTerms: terms); if r > 0 { fn["description"] = m; n += r } }
        if var p = fn["parameters"] as? [String: Any] { let r = maskSchemaDocFields(&p, map: &map, terms: terms); if r > 0 { fn["parameters"] = p; n += r } }
        return n
    }

    private static func maskSchemaDocFields(_ schema: inout [String: Any], map: inout RedactionMap, terms: [String]) -> Int {
        var n = 0
        for k in ["description", "title", "default"] where schema[k] is String {
            let (m, r) = map.mask(schema[k] as! String, privateTerms: terms); if r > 0 { schema[k] = m; n += r }
        }
        if var ex = schema["examples"] as? [Any] {
            var ch = false
            for i in ex.indices where ex[i] is String {
                let (m, r) = map.mask(ex[i] as! String, privateTerms: terms); if r > 0 { ex[i] = m; ch = true; n += r }
            }
            if ch { schema["examples"] = ex }
        }
        for mapKey in ["properties", "$defs", "definitions"] {
            if var sub = schema[mapKey] as? [String: Any] {
                var ch = false
                for (k, v) in sub {
                    if var d = v as? [String: Any] { let r = maskSchemaDocFields(&d, map: &map, terms: terms); if r > 0 { sub[k] = d; ch = true; n += r } }
                }
                if ch { schema[mapKey] = sub }
            }
        }
        for subKey in ["items", "additionalProperties"] {
            if var d = schema[subKey] as? [String: Any] { let r = maskSchemaDocFields(&d, map: &map, terms: terms); if r > 0 { schema[subKey] = d; n += r } }
        }
        for listKey in ["anyOf", "oneOf", "allOf"] {
            if var list = schema[listKey] as? [[String: Any]] {
                var ch = false
                for i in list.indices { let r = maskSchemaDocFields(&list[i], map: &map, terms: terms); if r > 0 { ch = true; n += r } }
                if ch { schema[listKey] = list }
            }
        }
        return n
    }

    private static func maskStringValuesRecursively(
        _ dict: inout [String: Any], map: inout RedactionMap, terms: [String],
        neural: NeuralSpanDetector?, policy: NeuralPIIFailurePolicy, degraded: inout String?
    ) throws(NeuralDetectionError) -> Int {
        var n = 0
        for (k, v) in dict {
            if let s = v as? String {
                let (m, r) = try map.maskStrict(s, privateTerms: terms, neuralDetector: neural, failurePolicy: policy, degradedReason: &degraded)
                if r > 0 { dict[k] = m; n += r }
            } else if var sub = v as? [String: Any] {
                let r = try maskStringValuesRecursively(&sub, map: &map, terms: terms, neural: neural, policy: policy, degraded: &degraded)
                if r > 0 { dict[k] = sub; n += r }
            }
        }
        return n
    }

    private static func maskMessage(
        _ message: inout [String: Any], map: inout RedactionMap, terms: [String],
        neural: NeuralSpanDetector?, policy: NeuralPIIFailurePolicy, degraded: inout String?
    ) throws(NeuralDetectionError) -> Int {
        var n = 0
        if let text = message["content"] as? String {
            let (m, r) = try map.maskStrict(text, privateTerms: terms, neuralDetector: neural, failurePolicy: policy, degradedReason: &degraded)
            if r > 0 { message["content"] = m; n += r }
        } else if var parts = message["content"] as? [[String: Any]] {
            var ch = false
            for i in parts.indices where (parts[i]["type"] as? String) == "text" && parts[i]["text"] is String {
                let (m, r) = try map.maskStrict(parts[i]["text"] as! String, privateTerms: terms, neuralDetector: neural, failurePolicy: policy, degradedReason: &degraded)
                if r > 0 { parts[i]["text"] = m; ch = true; n += r }
            }
            if ch { message["content"] = parts }
        }
        if var calls = message["tool_calls"] as? [[String: Any]] {
            var ch = false
            for i in calls.indices {
                guard var fn = calls[i]["function"] as? [String: Any], let args = fn["arguments"] as? String else { continue }
                let (m, r) = map.mask(args, privateTerms: terms)
                if r > 0 { fn["arguments"] = m; calls[i]["function"] = fn; ch = true; n += r }
            }
            if ch { message["tool_calls"] = calls }
        }
        if var fnCall = message["function_call"] as? [String: Any], let args = fnCall["arguments"] as? String {
            let (m, r) = map.mask(args, privateTerms: terms)
            if r > 0 { fnCall["arguments"] = m; message["function_call"] = fnCall; n += r }
        }
        for k in ["reasoning_content", "reasoning", "name", "refusal"] where message[k] is String {
            let (m, r) = try map.maskStrict(message[k] as! String, privateTerms: terms, neuralDetector: neural, failurePolicy: policy, degradedReason: &degraded)
            if r > 0 { message[k] = m; n += r }
        }
        return n
    }
}

public enum ChatPrivacyProtector: Sendable {
    public enum Outcome: Sendable, Equatable {
        case blockedSecrets([String])
        case blockedNeuralPII(String)
        case ready(wire: Conversation, maskedCount: Int, degradedNeuralReason: String? = nil)
    }

    public static func prepareOutbound(
        _ conversation: Conversation, targetTurn: UUID, map: inout RedactionMap,
        policy: PrivacyShieldPolicy, neuralDetector: NeuralSpanDetector? = nil
    ) -> Outcome {
        guard let targetIndex = conversation.turns.firstIndex(where: { $0.id == targetTurn }) else {
            return .ready(wire: conversation, maskedCount: 0)
        }
        if policy.blockSecrets {
            var seen: Set<String> = []; var kinds: [String] = []
            func scan(_ text: String) { for hit in PrivacyShield.detectSecrets(in: text) where seen.insert(hit.kind).inserted { kinds.append(hit.kind) } }
            for idx in 0..<targetIndex {
                let turn = conversation.turns[idx]; guard let answer = turn.answer else { continue }
                scan(turn.sent); scan(answer)
            }
            scan(conversation.turns[targetIndex].sent)
            if !kinds.isEmpty { return .blockedSecrets(kinds) }
        }
        guard policy.maskEntities else { return .ready(wire: conversation, maskedCount: 0) }
        var workingMap = map; var degradedReason: String?
        let activeNeural: NeuralSpanDetector?
        do {
            activeNeural = try PrivacyShield.probeNeural(policy: policy, detector: neuralDetector, degradedReason: &degradedReason)
        } catch let failure {
            let msg = failure.message.replacingOccurrences(of: "Blocked before sending: ", with: "")
                .replacingOccurrences(of: " Try Smart masking again, or set On failure to Use basic checks, in Connected Apps → Firewall.", with: "")
            return .blockedNeuralPII(msg)
        }
        var wire = conversation; var totalMasked = 0
        do throws(NeuralDetectionError) {
            for idx in 0..<targetIndex {
                let turn = wire.turns[idx]; guard let answer = turn.answer else { continue }
                let (mu, uc) = try workingMap.maskStrict(turn.sent, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                let (ma, ac) = try workingMap.maskStrict(answer, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
                totalMasked += uc + ac
                var wt = Turn(id: turn.id, original: mu, reworded: nil, answer: ma, thinking: nil, steps: turn.steps, attachments: turn.attachments)
                wt.tokens = turn.tokens; wire.turns[idx] = wt
            }
            let target = wire.turns[targetIndex]
            let (mt, tc) = try workingMap.maskStrict(target.sent, privateTerms: policy.privateTerms, neuralDetector: activeNeural, failurePolicy: policy.neuralPIIFailurePolicy, degradedReason: &degradedReason)
            totalMasked += tc
            var wt = Turn(id: target.id, original: mt, reworded: nil, answer: target.answer, thinking: nil, steps: target.steps, attachments: target.attachments)
            wt.tokens = target.tokens; wire.turns[targetIndex] = wt
        } catch { return .blockedNeuralPII(error.userMessage) }
        map = workingMap
        return .ready(wire: wire, maskedCount: totalMasked, degradedNeuralReason: degradedReason)
    }

    public static func restoreStreamingCumulative(_ cumulative: String, map: RedactionMap) -> String {
        guard !map.isEmpty, !cumulative.isEmpty else { return cumulative }
        if let openBracket = cumulative.lastIndex(of: "["), map.isAliasPrefix(String(cumulative[openBracket...])) {
            return map.restore(String(cumulative[..<openBracket]))
        }
        return map.restore(cumulative)
    }
}

private func literalRegex(pattern: StaticString, options: NSRegularExpression.Options = []) -> NSRegularExpression {
    try! NSRegularExpression(pattern: pattern.description, options: options)
}
