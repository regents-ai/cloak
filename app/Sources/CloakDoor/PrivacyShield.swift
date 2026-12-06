import CloakChat
import Darwin
import Foundation
import Synchronization

/// Policy governing outbound cloud behavior when `PrivacyShieldPolicy.neuralPII` is enabled
/// and the on-device neural PII detector is unavailable or throws an inspection error.
public enum NeuralPIIFailurePolicy: String, Codable, Equatable, Sendable, CaseIterable {
    /// Fail closed (default): block outbound cloud transmission whenever Smart masking is enabled
    /// and cannot inspect the payload. Never confuse an inspection failure with "no PII found."
    case block
    /// Explicit degraded mode: continue with deterministic regex, Private Terms, and Secret
    /// Tripwire shielding, while marking the turn/request visibly as degraded (`regex-only`).
    case allowDegradedRegexOnly = "allow_degraded_regex_only"
}

/// Configuration snapshot for `CloakDoor`'s pre-send Firewall.
public struct PrivacyShieldPolicy: Equatable, Sendable {
    /// Hard-block outbound requests containing credentials, private keys, or `.env` secrets
    /// before any network call or spend reservation runs.
    public var blockSecrets: Bool
    /// Replace private entities (custom Private Terms, ETH addresses, ENS names, home paths,
    /// emails, and non-loopback IPv4 addresses) with stable per-app aliases before sending,
    /// then restore them in human-facing assistant replies.
    public var maskEntities: Bool
    /// Also run the optional on-device neural NER model (`NewmeanPII`) to automatically
    /// mask natural-language people, organizations, phone numbers, street addresses, IDs,
    /// financial accounts, usernames, and dates of birth into reversible aliases.
    public var neuralPII: Bool
    /// Explicit behavior when `neuralPII == true` and the neural detector is unavailable or errors.
    /// Defaults to `.block` (fail closed).
    public var neuralPIIFailurePolicy: NeuralPIIFailurePolicy
    /// User-configured private terms (names, companies, private repo slugs, internal domains).
    public var privateTerms: [String]

    public static let disabled = PrivacyShieldPolicy(blockSecrets: false, maskEntities: false, neuralPII: false, neuralPIIFailurePolicy: .block, privateTerms: [])

    public init(
        blockSecrets: Bool = true,
        maskEntities: Bool = true,
        neuralPII: Bool = false,
        neuralPIIFailurePolicy: NeuralPIIFailurePolicy = .block,
        privateTerms: [String] = []
    ) {
        self.blockSecrets = blockSecrets
        self.maskEntities = maskEntities
        self.neuralPII = neuralPII
        self.neuralPIIFailurePolicy = neuralPIIFailurePolicy
        self.privateTerms = privateTerms
    }

    public var isActive: Bool { blockSecrets || maskEntities }

    /// Parses comma- or newline-separated private terms, trimming whitespace and dropping
    /// empty or single-character noise while preserving user order.
    public static func parsePrivateTerms(_ raw: String) -> [String] {
        var seen: Set<String> = []
        var result: [String] = []
        for token in raw.components(separatedBy: CharacterSet(charactersIn: ",\n\r;")) {
            let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.count >= 2 else { continue }
            let key = trimmed.lowercased()
            if seen.insert(key).inserted {
                result.append(trimmed)
            }
        }
        return result
    }
}

/// A deterministic pre-send secret check match. Never retains the raw secret value.
public struct SecretFinding: Equatable, Sendable {
    public let kind: String

    public init(kind: String) {
        self.kind = kind
    }
}

/// Conversation/app-local reversible alias map kept strictly in memory.
///
/// Maps sensitive developer and crypto entities (custom private terms, Ethereum addresses
/// including repetitive/low-entropy examples like `0x000...001`, ENS names, macOS/Linux home
/// paths, email addresses, and non-loopback IPv4 addresses) to stable aliases such as
/// `[ENTITY_1]`, `[ETH_1]`, `[ENS_1]`, `[PATH_1]`, `[EMAIL_1]`, `[IP_1]`, and restores them
/// on assistant text responses.
public struct RedactionMap: Sendable {
    private var forward: [String: String] = [:]
    private var reverse: [String: String] = [:]
    private var counters: [String: Int] = [:]

    public init() {}

    public var isEmpty: Bool { reverse.isEmpty }
    public var count: Int { reverse.count }
    public var aliases: [String: String] { reverse }

    /// Masks sensitive entities in `text`, mutating the map to assign stable aliases across
    /// repeated mentions and turns. Returns the masked text and number of substitutions made.
    /// Non-throwing convenience for deterministic callers and non-throwing mock detectors.
    public mutating func mask(
        _ text: String,
        privateTerms: [String] = [],
        neuralDetector: NeuralSpanDetector? = nil
    ) -> (masked: String, replacements: Int) {
        var ignored: String?
        return (try? maskStrict(
            text,
            privateTerms: privateTerms,
            neuralDetector: neuralDetector,
            failurePolicy: .allowDegradedRegexOnly,
            degradedReason: &ignored)) ?? (text, 0)
    }

    /// Authoritative masking pass that distinguishes neural PII inspection errors from
    /// "nothing sensitive found." Under `.block` (default), throws `NeuralDetectionError`
    /// without mutating `self`; under `.allowDegradedRegexOnly`, records `degradedReason`
    /// and completes deterministic masking.
    public mutating func maskStrict(
        _ text: String,
        privateTerms: [String] = [],
        neuralDetector: NeuralSpanDetector?,
        failurePolicy: NeuralPIIFailurePolicy = .block,
        degradedReason: inout String?
    ) throws(NeuralDetectionError) -> (masked: String, replacements: Int) {
        guard !text.isEmpty else { return (text, 0) }
        var working = self
        let normalizedInput = PrivacyShield.stripInvisibleSmugglingChars(text)
        let hadSmugglingChars = normalizedInput != text
        // Reserve any pre-existing literal `[KIND_N]` tokens in `normalizedInput` so newly minted
        // aliases NEVER collide with or corrupt user-authored bracket literals on restore.
        working.reserveExistingAliases(in: normalizedInput)

        var current = normalizedInput
        var total = 0

        // 1. Structured developer & crypto patterns first (with fast UTF-8 anchor pre-checks
        //    so clean coding payloads skip regexes whose mandatory bytes are absent).
        if Self.utf8Contains(current, "/Users/") || Self.utf8Contains(current, "/home/") {
            let (updated, count) = working.replaceMatches(in: current, regex: Self.homePathRegex, kind: "PATH", caseInsensitiveKey: false) {
                !Self.isAliasToken($0)
            }
            current = updated
            total += count
        }
        if Self.utf8ContainsByte(current, 0x40) { // '@'
            let (updated, count) = working.replaceMatches(in: current, regex: Self.emailRegex, kind: "EMAIL", caseInsensitiveKey: true) {
                !Self.isAliasToken($0)
            }
            current = updated
            total += count
        }
        if Self.utf8Contains(current, "0x") || Self.utf8Contains(current, "0X") {
            let (updated, count) = working.replaceMatches(in: current, regex: Self.ethAddressRegex, kind: "ETH", caseInsensitiveKey: true) {
                !Self.isAliasToken($0)
            }
            current = updated
            total += count
        }
        if Self.utf8ContainsASCIIInsensitive(current, ".eth") {
            let (updated, count) = working.replaceMatches(in: current, regex: Self.ensRegex, kind: "ENS", caseInsensitiveKey: true) {
                !Self.isAliasToken($0)
            }
            current = updated
            total += count
        }
        if Self.utf8HasDigitDotDigit(current) {
            let (updated, count) = working.replaceMatches(in: current, regex: Self.ipv4Regex, kind: "IP", caseInsensitiveKey: true) { match in
                !Self.isAliasToken(match) && match != "127.0.0.1" && match != "0.0.0.0" && !match.hasPrefix("127.")
            }
            current = updated
            total += count
        }

        // 2. User-configured private terms in ONE cached combined single-pass regex (longest first).
        if !privateTerms.isEmpty {
            let (updated, count) = working.replacePrivateTermsCombined(in: current, privateTerms: privateTerms)
            current = updated
            total += count
        }

        // 3. Re-apply previously assigned non-structured session aliases (neural NER entities
        //    such as PERSON/ORG/PHONE/ADDRESS/ID/FIN/DOB/USER and prior ENTITY terms not in
        //    the current `privateTerms` list). Structured aliases (PATH/EMAIL/ETH/ENS/IP) are
        //    already deterministically matched in Step 1 with the exact same forward keys.
        if !working.reverse.isEmpty {
            let (reapplied, reappliedCount) = working.reapplyKnownAliases(in: current, includeStructured: false)
            current = reapplied
            total += reappliedCount
        }

        // 4. Optional on-device neural NER spans (e.g. NewmeanPII) on remaining unmasked prose.
        if let neuralDetector {
            do {
                let detected = try neuralDetector(current)
                if !detected.isEmpty {
                    let (updated, count) = working.replaceNeuralSpans(in: current, spans: detected)
                    current = updated
                    total += count
                }
            } catch let error as NeuralDetectionError {
                switch failurePolicy {
                case .block:
                    throw error
                case .allowDegradedRegexOnly:
                    if degradedReason == nil { degradedReason = error.userMessage }
                }
            } catch {
                let wrapped = NeuralDetectionError.inferenceFailed(error.localizedDescription)
                switch failurePolicy {
                case .block:
                    throw wrapped
                case .allowDegradedRegexOnly:
                    if degradedReason == nil { degradedReason = wrapped.userMessage }
                }
            }
        }

        self = working
        // Preserve untouched emoji ZWJ/VS16 sequences when stripping revealed zero entities.
        if total == 0 && hadSmugglingChars {
            return (text, 0)
        }
        return (current, total)
    }

    /// Non-mutating pass that replaces ONLY values already recorded in this `RedactionMap`
    /// with their existing aliases (never runs neural inference or allocates new aliases).
    /// Used by `Door` to render accurate shielded previews without double inference.
    public func applyExistingAliases(to text: String) -> String {
        guard !text.isEmpty, !reverse.isEmpty else { return text }
        return reapplyKnownAliases(in: text, includeStructured: true).0
    }

    /// Restores all known aliases in `text` back to their original values in a single
    /// O(N) vectorized `memchr` bracket scan — independent of how many aliases are stored.
    public func restore(_ text: String) -> String {
        guard !reverse.isEmpty, !text.isEmpty else { return text }
        let fastResult: String? = text.utf8.withContiguousStorageIfAvailable { buf -> String in
            guard let base = buf.baseAddress, !buf.isEmpty else { return text }
            guard let firstHit = Darwin.memchr(base, 0x5B, buf.count) else { return text }
            let rawBase = UnsafeRawPointer(base)
            var out = [UInt8]()
            var copiedOffset = 0
            var changed = false
            var offset = UnsafeRawPointer(firstHit) - rawBase

            while offset < buf.count {
                var scan = offset + 1
                let maxScan = min(buf.count, offset + 29)
                var closeOffset = -1
                while scan < maxScan {
                    let b = base[scan]
                    if b == 0x5D { // ']'
                        if scan - offset >= 4 { closeOffset = scan }
                        break
                    }
                    if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) {
                        break
                    }
                    scan += 1
                }
                if closeOffset > 0 {
                    let tokenLen = closeOffset - offset + 1
                    let token = String(decoding: UnsafeBufferPointer(start: base.advanced(by: offset), count: tokenLen), as: UTF8.self)
                    if let original = reverse[token] {
                        if !changed {
                            out.reserveCapacity(buf.count + 64)
                            changed = true
                        }
                        if offset > copiedOffset {
                            out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copiedOffset), count: offset - copiedOffset))
                        }
                        out.append(contentsOf: original.utf8)
                        copiedOffset = closeOffset + 1
                        offset = copiedOffset
                        if offset < buf.count, let next = Darwin.memchr(base.advanced(by: offset), 0x5B, buf.count - offset) {
                            offset = UnsafeRawPointer(next) - rawBase
                            continue
                        }
                        break
                    }
                }
                let nextStart = offset + 1
                if nextStart < buf.count, let next = Darwin.memchr(base.advanced(by: nextStart), 0x5B, buf.count - nextStart) {
                    offset = UnsafeRawPointer(next) - rawBase
                } else {
                    break
                }
            }
            guard changed else { return text }
            if copiedOffset < buf.count {
                out.append(contentsOf: UnsafeBufferPointer(start: base.advanced(by: copiedOffset), count: buf.count - copiedOffset))
            }
            return String(decoding: out, as: UTF8.self)
        }
        if let fastResult { return fastResult }

        // Fallback for non-contiguous bridged NSStrings.
        var output = ""
        var copiedUpTo = text.startIndex
        var changed = false
        let utf8 = text.utf8
        var cursor = utf8.startIndex
        while cursor < utf8.endIndex {
            guard let open = utf8[cursor...].firstIndex(of: 0x5B) else { break }
            let afterOpen = utf8.index(after: open)
            var scan = afterOpen
            var steps = 0
            var closeIdx: String.UTF8View.Index?
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D {
                    if steps >= 3 { closeIdx = scan }
                    break
                }
                if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) { break }
                scan = utf8.index(after: scan)
                steps += 1
            }
            if let close = closeIdx {
                let afterClose = utf8.index(after: close)
                let candidate = String(text[open..<afterClose])
                if let original = reverse[candidate] {
                    if !changed { output.reserveCapacity(text.count + 64); changed = true }
                    if open > copiedUpTo { output += text[copiedUpTo..<open] }
                    output += original
                    copiedUpTo = afterClose
                    cursor = afterClose
                    continue
                }
            }
            cursor = afterOpen
        }
        guard changed else { return text }
        if copiedUpTo < text.endIndex { output += text[copiedUpTo..<text.endIndex] }
        return output
    }

    /// Restores known aliases in `text` and reports how many placeholder occurrences were restored.
    public func restoreCounting(_ text: String) -> (text: String, restoredCount: Int) {
        guard !reverse.isEmpty, !text.isEmpty else { return (text, 0) }
        var output = ""
        var copiedUpTo = text.startIndex
        var restoredCount = 0
        let utf8 = text.utf8
        var cursor = utf8.startIndex
        while cursor < utf8.endIndex {
            guard let open = utf8[cursor...].firstIndex(of: 0x5B) else { break }
            let afterOpen = utf8.index(after: open)
            var scan = afterOpen
            var steps = 0
            var closeIdx: String.UTF8View.Index?
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D {
                    if steps >= 3 { closeIdx = scan }
                    break
                }
                if !((b >= 0x41 && b <= 0x5A) || (b >= 0x30 && b <= 0x39) || b == 0x5F) { break }
                scan = utf8.index(after: scan)
                steps += 1
            }
            if let close = closeIdx {
                let afterClose = utf8.index(after: close)
                let candidate = String(text[open..<afterClose])
                if let original = reverse[candidate] {
                    if restoredCount == 0 { output.reserveCapacity(text.count + 64) }
                    if open > copiedUpTo { output += text[copiedUpTo..<open] }
                    output += original
                    copiedUpTo = afterClose
                    cursor = afterClose
                    restoredCount += 1
                    continue
                }
            }
            cursor = afterOpen
        }
        guard restoredCount > 0 else { return (text, 0) }
        if copiedUpTo < text.endIndex { output += text[copiedUpTo..<text.endIndex] }
        return (output, restoredCount)
    }

    /// Returns true if `candidate` is a strict prefix of any alias stored in this map.
    func isAliasPrefix(_ candidate: String) -> Bool {
        guard candidate.hasPrefix("["), !reverse.isEmpty, candidate.count <= 28 else { return false }
        for alias in reverse.keys {
            if alias.hasPrefix(candidate) && candidate.count < alias.count {
                return true
            }
        }
        return false
    }

    // MARK: - Internal helpers

    /// Scans `text` for any pre-existing `[KIND_N]` tokens and bumps `counters[KIND]` past `N`
    /// so newly allocated aliases never collide with literal bracket tokens in user input.
    private mutating func reserveExistingAliases(in text: String) {
        guard Self.utf8ContainsByte(text, 0x5B) else { return }
        let utf8 = text.utf8
        var cursor = utf8.startIndex
        while cursor < utf8.endIndex {
            guard let open = utf8[cursor...].firstIndex(of: 0x5B) else { break }
            let afterOpen = utf8.index(after: open)
            var scan = afterOpen
            var steps = 0
            var underscore: String.UTF8View.Index?
            var close: String.UTF8View.Index?
            var valid = true
            while scan < utf8.endIndex && steps < 28 {
                let b = utf8[scan]
                if b == 0x5D {
                    close = scan
                    break
                } else if b == 0x5F { // '_'
                    if underscore != nil { valid = false; break }
                    underscore = scan
                } else if underscore == nil {
                    if !(b >= 0x41 && b <= 0x5A) { valid = false; break }
                } else {
                    if !(b >= 0x30 && b <= 0x39) { valid = false; break }
                }
                scan = utf8.index(after: scan)
                steps += 1
            }
            if valid, let u = underscore, let c = close {
                let kind = String(text[afterOpen..<u])
                let numSlice = text[utf8.index(after: u)..<c]
                if !kind.isEmpty, let n = Int(numSlice), n > 0 {
                    let token = String(text[open...c])
                    if reverse[token] == nil, n > (counters[kind] ?? 0) {
                        counters[kind] = n
                    }
                }
                cursor = utf8.index(after: c)
            } else {
                cursor = afterOpen
            }
        }
    }

    private mutating func alias(for original: String, kind: String, caseInsensitiveKey: Bool, canonicalOriginal: String? = nil) -> String {
        let lookupKey = "\(kind):\(caseInsensitiveKey ? original.lowercased() : original)"
        if let existing = forward[lookupKey] {
            return existing
        }
        var next = (counters[kind] ?? 0) + 1
        var token = "[\(kind)_\(next)]"
        while reverse[token] != nil {
            next += 1
            token = "[\(kind)_\(next)]"
        }
        counters[kind] = next
        forward[lookupKey] = token
        reverse[token] = canonicalOriginal ?? original
        return token
    }

    /// Two-pointer sorted-range overlap check — O(1) amortized instead of O(A) per match.
    private static func advanceAndOverlaps(_ range: NSRange, in sortedAliases: [NSRange], index: inout Int) -> Bool {
        let start = range.location
        let end = range.location + range.length
        while index < sortedAliases.count {
            let a = sortedAliases[index]
            if a.location + a.length <= start {
                index += 1
            } else {
                return a.location < end
            }
        }
        return false
    }

    private mutating func replaceMatches(
        in text: String,
        regex: NSRegularExpression,
        kind: String,
        caseInsensitiveKey: Bool,
        canonicalOriginal: String? = nil,
        accept: (String) -> Bool
    ) -> (String, Int) {
        let ns = text as NSString
        let fullRange = NSRange(location: 0, length: ns.length)
        let matches = regex.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else { return (text, 0) }

        let aliasRanges: [NSRange] = Self.utf8ContainsByte(text, 0x5B)
            ? Self.aliasRegex.matches(in: text, options: [], range: fullRange).map(\.range)
            : []

        var output = ""
        output.reserveCapacity(text.count)
        var cursor = 0
        var aliasIdx = 0
        var count = 0

        for match in matches {
            let range = match.range
            guard range.location >= cursor else { continue }
            guard !Self.advanceAndOverlaps(range, in: aliasRanges, index: &aliasIdx) else { continue }

            let value = ns.substring(with: range)
            guard accept(value) else { continue }

            if range.location > cursor {
                output += ns.substring(with: NSRange(location: cursor, length: range.location - cursor))
            }
            output += alias(for: value, kind: kind, caseInsensitiveKey: caseInsensitiveKey, canonicalOriginal: canonicalOriginal)
            cursor = range.location + range.length
            count += 1
        }

        if count == 0 { return (text, 0) }
        if cursor < ns.length {
            output += ns.substring(with: NSRange(location: cursor, length: ns.length - cursor))
        }
        return (output, count)
    }

    /// Replaces all user-configured private terms in ONE single-pass cached regex instead of
    /// compiling and scanning N separate regexes per string.
    private mutating func replacePrivateTermsCombined(in text: String, privateTerms: [String]) -> (String, Int) {
        var canonicalByLower: [String: String] = [:]
        var cleaned: [String] = []
        for raw in privateTerms {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.count >= 2 else { continue }
            let low = trimmed.lowercased()
            if canonicalByLower[low] == nil {
                canonicalByLower[low] = trimmed
                cleaned.append(trimmed)
            }
        }
        guard !cleaned.isEmpty else { return (text, 0) }
        cleaned.sort { $0.count > $1.count }

        guard let combined = Self.cachedCombinedRegex(terms: cleaned, caseInsensitive: true) else {
            return (text, 0)
        }
        let ns = text as NSString
        let fullRange = NSRange(location: 0, length: ns.length)
        let matches = combined.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else { return (text, 0) }

        let aliasRanges: [NSRange] = Self.utf8ContainsByte(text, 0x5B)
            ? Self.aliasRegex.matches(in: text, options: [], range: fullRange).map(\.range)
            : []

        var output = ""
        output.reserveCapacity(text.count)
        var cursor = 0
        var aliasIdx = 0
        var count = 0

        for match in matches {
            let range = match.range
            guard range.location >= cursor else { continue }
            guard !Self.advanceAndOverlaps(range, in: aliasRanges, index: &aliasIdx) else { continue }
            let value = ns.substring(with: range)
            guard !Self.isAliasToken(value) else { continue }
            let canonical = canonicalByLower[value.lowercased()] ?? value
            if range.location > cursor {
                output += ns.substring(with: NSRange(location: cursor, length: range.location - cursor))
            }
            output += alias(for: value, kind: "ENTITY", caseInsensitiveKey: true, canonicalOriginal: canonical)
            cursor = range.location + range.length
            count += 1
        }
        guard count > 0 else { return (text, 0) }
        if cursor < ns.length {
            output += ns.substring(with: NSRange(location: cursor, length: ns.length - cursor))
        }
        return (output, count)
    }

    private static func isAliasToken(_ value: String) -> Bool {
        guard value.hasPrefix("["), value.hasSuffix("]"), value.count >= 5, value.count <= 28 else { return false }
        let ns = value as NSString
        let range = NSRange(location: 0, length: ns.length)
        return aliasRegex.firstMatch(in: value, options: [], range: range)?.range == range
    }

    private static let structuredAliasPrefixes = ["[PATH_", "[EMAIL_", "[ETH_", "[ENS_", "[IP_"]

    /// Re-applies previously assigned session aliases in at most 2 single-pass combined regex
    /// scans (exact-case paths + case-insensitive entities) instead of O(K) regex compilations & passes.
    private func reapplyKnownAliases(in text: String, includeStructured: Bool) -> (String, Int) {
        guard !reverse.isEmpty else { return (text, 0) }
        var pathTerms: [String] = []
        var pathMap: [String: String] = [:]
        var ciTerms: [String] = []
        var ciMap: [String: String] = [:]

        for (aliasToken, original) in reverse {
            guard original.count >= 2, !Self.isAliasToken(original) else { continue }
            if !includeStructured, Self.structuredAliasPrefixes.contains(where: { aliasToken.hasPrefix($0) }) {
                continue
            }
            if aliasToken.hasPrefix("[PATH_") {
                if pathMap[original] == nil {
                    pathMap[original] = aliasToken
                    pathTerms.append(original)
                }
            } else {
                let key = original.lowercased()
                if ciMap[key] == nil {
                    ciMap[key] = aliasToken
                    ciTerms.append(original)
                }
            }
        }

        var current = text
        var total = 0

        if !pathTerms.isEmpty, Self.utf8ContainsByte(current, 0x2F) { // '/'
            pathTerms.sort { $0.count > $1.count }
            if let regex = Self.cachedCombinedRegex(terms: pathTerms, caseInsensitive: false) {
                let (updated, count) = Self.applyStaticReplacements(in: current, regex: regex) { pathMap[$0] }
                current = updated
                total += count
            }
        }

        if !ciTerms.isEmpty {
            ciTerms.sort { $0.count > $1.count }
            if let regex = Self.cachedCombinedRegex(terms: ciTerms, caseInsensitive: true) {
                let (updated, count) = Self.applyStaticReplacements(in: current, regex: regex) { ciMap[$0.lowercased()] }
                current = updated
                total += count
            }
        }

        return (current, total)
    }

    private static func applyStaticReplacements(
        in text: String,
        regex: NSRegularExpression,
        lookup: (String) -> String?
    ) -> (String, Int) {
        let ns = text as NSString
        let fullRange = NSRange(location: 0, length: ns.length)
        let matches = regex.matches(in: text, options: [], range: fullRange)
        guard !matches.isEmpty else { return (text, 0) }
        let aliasRanges: [NSRange] = utf8ContainsByte(text, 0x5B)
            ? aliasRegex.matches(in: text, options: [], range: fullRange).map(\.range)
            : []

        var output = ""
        output.reserveCapacity(text.count)
        var cursor = 0
        var aliasIdx = 0
        var count = 0

        for match in matches {
            let range = match.range
            guard range.location >= cursor else { continue }
            guard !advanceAndOverlaps(range, in: aliasRanges, index: &aliasIdx) else { continue }
            let value = ns.substring(with: range)
            guard let replacement = lookup(value) else { continue }
            if range.location > cursor {
                output += ns.substring(with: NSRange(location: cursor, length: range.location - cursor))
            }
            output += replacement
            cursor = range.location + range.length
            count += 1
        }
        guard count > 0 else { return (text, 0) }
        if cursor < ns.length {
            output += ns.substring(with: NSRange(location: cursor, length: ns.length - cursor))
        }
        return (output, count)
    }

    private struct CombinedCacheKey: Hashable {
        let terms: [String]
        let caseInsensitive: Bool
    }

    private static let combinedRegexCache = Mutex<[CombinedCacheKey: NSRegularExpression]>([:])

    private static func cachedCombinedRegex(terms: [String], caseInsensitive: Bool) -> NSRegularExpression? {
        let key = CombinedCacheKey(terms: terms, caseInsensitive: caseInsensitive)
        if let hit = combinedRegexCache.withLock({ $0[key] }) {
            return hit
        }
        let branches = terms.map { term -> String in
            let escaped = NSRegularExpression.escapedPattern(for: term)
            let startsWord = term.first.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false
            let endsWord = term.last.map { $0.isLetter || $0.isNumber || $0 == "_" } ?? false
            let prefix = startsWord ? "(?<![A-Za-z0-9_])" : ""
            let suffix = endsWord ? "(?![A-Za-z0-9_])" : ""
            return "\(prefix)\(escaped)\(suffix)"
        }
        let pattern = "(?:" + branches.joined(separator: "|") + ")"
        let options: NSRegularExpression.Options = caseInsensitive ? [.caseInsensitive] : []
        guard let compiled = try? NSRegularExpression(pattern: pattern, options: options) else {
            return nil
        }
        combinedRegexCache.withLock { cache in
            if cache.count >= 64 { cache.removeAll(keepingCapacity: true) }
            cache[key] = compiled
        }
        return compiled
    }

    fileprivate static func utf8ContainsByte(_ text: String, _ byte: UInt8) -> Bool {
        let found = text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, !buf.isEmpty else { return false }
            return Darwin.memchr(base, Int32(byte), buf.count) != nil
        }
        if let found { return found }
        return text.utf8.contains(byte)
    }

    fileprivate static func utf8Contains(_ text: String, _ needle: StaticString) -> Bool {
        let nLen = needle.utf8CodeUnitCount
        guard nLen > 0 else { return true }
        let found = text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= nLen else { return false }
            return Darwin.memmem(base, buf.count, needle.utf8Start, nLen) != nil
        }
        if let found { return found }
        return text.contains(needle.description)
    }

    /// Vectorized `memchr`-accelerated ASCII case-insensitive substring check.
    /// Uses C `memchr` on the anchor byte (choosing an uncommon non-alpha anchor like `'_'`
    /// if present, otherwise jumping directly between `firstLower` and `firstUpper` via `memchr`)
    /// so scanning 128 KB takes microseconds even in unoptimized debug builds.
    fileprivate static func utf8ContainsASCIIInsensitive(_ text: String, _ needleLowerASCII: StaticString) -> Bool {
        let nLen = needleLowerASCII.utf8CodeUnitCount
        guard nLen > 0 else { return true }
        let nPtr = needleLowerASCII.utf8Start
        // Pick an exact-case anchor (such as '_' or '.') when available so a SINGLE memchr suffices!
        var anchorIdx = 0
        for idx in 0..<nLen {
            let b = nPtr[idx]
            if !(b >= 0x61 && b <= 0x7A) {
                anchorIdx = idx
                break
            }
        }
        let anchorByte = nPtr[anchorIdx]
        let anchorIsAlpha = (anchorByte >= 0x61 && anchorByte <= 0x7A)

        let found = text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= nLen else { return false }
            let rawBase = UnsafeRawPointer(base)
            let searchEnd = buf.count - (nLen - 1 - anchorIdx)

            @inline(__always)
            func matchesAt(_ start: Int) -> Bool {
                var j = 0
                while j < nLen {
                    var tb = base[start + j]
                    if tb >= 0x41 && tb <= 0x5A { tb &+= 32 }
                    if tb != nPtr[j] { return false }
                    j += 1
                }
                return true
            }

            if !anchorIsAlpha {
                var pos = anchorIdx
                while pos < searchEnd {
                    guard let hit = Darwin.memchr(base.advanced(by: pos), Int32(anchorByte), searchEnd - pos) else {
                        return false
                    }
                    let hitIdx = UnsafeRawPointer(hit) - rawBase
                    if matchesAt(hitIdx - anchorIdx) { return true }
                    pos = hitIdx + 1
                }
                return false
            }

            // Alpha anchor: check lowercase and uppercase occurrences via NEON memchr.
            let lower = Int32(anchorByte)
            let upper = Int32(anchorByte - 32)
            for target in [lower, upper] {
                var pos = 0
                let limit = buf.count - nLen + 1
                while pos < limit {
                    guard let hit = Darwin.memchr(base.advanced(by: pos), target, limit - pos) else { break }
                    let hitIdx = UnsafeRawPointer(hit) - rawBase
                    if matchesAt(hitIdx) { return true }
                    pos = hitIdx + 1
                }
            }
            return false
        }
        if let found { return found }
        return text.range(of: needleLowerASCII.description, options: .caseInsensitive) != nil
    }

    /// Vectorized `memchr('.')` pre-check for IPv4: skips `ipv4Regex` completely on code/prose
    /// that lacks any `digit.digit` sequence (e.g., `item.status`, `foo.bar`).
    fileprivate static func utf8HasDigitDotDigit(_ text: String) -> Bool {
        let found = text.utf8.withContiguousStorageIfAvailable { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= 7 else { return false }
            let rawBase = UnsafeRawPointer(base)
            var pos = 1
            let limit = buf.count - 1
            while pos < limit {
                guard let hit = Darwin.memchr(base.advanced(by: pos), 0x2E, limit - pos) else { return false }
                let idx = UnsafeRawPointer(hit) - rawBase
                let prev = base[idx - 1]
                let next = base[idx + 1]
                if prev >= 0x30 && prev <= 0x39 && next >= 0x30 && next <= 0x39 {
                    return true
                }
                pos = idx + 1
            }
            return false
        }
        if let found { return found }
        return text.contains(".")
    }

    private mutating func replaceNeuralSpans(in text: String, spans: [NeuralSpan]) -> (String, Int) {
        let ns = text as NSString
        let fullRange = NSRange(location: 0, length: ns.length)
        let aliasRanges = Self.aliasRegex.matches(in: text, options: [], range: fullRange).map(\.range)
        let sorted = spans.sorted {
            if $0.range.lowerBound != $1.range.lowerBound {
                return $0.range.lowerBound < $1.range.lowerBound
            }
            return $0.range.upperBound > $1.range.upperBound
        }

        var output = ""
        output.reserveCapacity(text.count)
        var cursor = text.startIndex
        var count = 0

        for span in sorted {
            guard span.range.lowerBound >= cursor,
                span.range.lowerBound >= text.startIndex,
                span.range.upperBound <= text.endIndex,
                span.range.lowerBound < span.range.upperBound
            else { continue }

            // Trim boundary whitespace from the span range so adjacent spaces stay intact.
            var start = span.range.lowerBound
            var end = span.range.upperBound
            while start < end && text[start].isWhitespace {
                start = text.index(after: start)
            }
            while end > start && text[text.index(before: end)].isWhitespace {
                end = text.index(before: end)
            }
            guard start < end, start >= cursor else { continue }

            let trimmedRange = start..<end
            let nsRange = NSRange(trimmedRange, in: text)
            let overlapsAlias = aliasRanges.contains { NSIntersectionRange($0, nsRange).length > 0 }
            guard !overlapsAlias else { continue }

            let value = String(text[trimmedRange])
            guard value.count >= 2, !Self.isAliasToken(value), !value.contains("[") && !value.contains("]") else { continue }

            if start > cursor {
                output += text[cursor..<start]
            }
            output += alias(for: value, kind: span.kind, caseInsensitiveKey: true)
            cursor = end
            count += 1
        }

        guard count > 0 else { return (text, 0) }
        if cursor < text.endIndex {
            output += text[cursor..<text.endIndex]
        }
        return (output, count)
    }

    private static let aliasRegex = literalRegex(
        pattern: #"\[(?:ENTITY|EMAIL|ETH|ENS|PATH|IP|PERSON|ORG|PHONE|ADDRESS|ID|FIN|DOB|USER)_\d+\]"#)
    private static let homePathRegex = literalRegex(
        pattern: #"(?<![A-Za-z0-9_])/(?:Users|home)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*"#)
    private static let emailRegex = literalRegex(
        pattern: #"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?![A-Za-z0-9_%+-]|\.[A-Za-z0-9-])"#)
    private static let ethAddressRegex = literalRegex(
        pattern: #"(?<![0-9a-fA-F])0x[0-9a-fA-F]{40}(?![0-9a-fA-F])"#)
    private static let ensRegex = literalRegex(
        pattern: #"(?<![A-Za-z0-9._@-])(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+eth(?![A-Za-z0-9._-])"#,
        options: [.caseInsensitive])
    private static let ipv4Regex = literalRegex(
        pattern: #"(?<![0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)(?![0-9.])"#)
}

/// Chunk-boundary-safe incremental alias restorer for streamed assistant responses.
///
/// Buffers any trailing `[` suffix that is a strict prefix of a known alias in `map`
/// until either the closing `]` arrives or a non-matching character proves it is literal text.
public struct StreamingUnscrubber: Sendable {
    private let map: RedactionMap
    private var pending = ""

    public init(map: RedactionMap) {
        self.map = map
    }

    /// Feeds the next streamed text chunk and returns the safe restored prefix ready to emit.
    public mutating func push(_ chunk: String) -> String {
        guard !chunk.isEmpty else { return "" }
        pending += chunk
        guard !map.isEmpty else {
            let out = pending
            pending = ""
            return out
        }

        // Hold back any trailing partial `[` suffix on RAW wire text BEFORE restoring,
        // so restored original values containing `[` (e.g. "Project [E") are never chopped
        // or re-merged with subsequent chunks.
        if let bracket = pending.lastIndex(of: "[") {
            let tail = String(pending[bracket...])
            if map.isAliasPrefix(tail) {
                let completePrefix = String(pending[..<bracket])
                pending = tail
                return completePrefix.isEmpty ? "" : map.restore(completePrefix)
            }
        }

        let out = map.restore(pending)
        pending = ""
        return out
    }

    /// Flushes any buffered tail at end-of-stream.
    public mutating func finish() -> String {
        guard !pending.isEmpty else { return "" }
        let out = map.restore(pending)
        pending = ""
        return out
    }
}

/// Pre-send secret check and Reversible Alias Shield for `CloakDoor`.
public enum PrivacyShield {
    private struct SecretRule {
        let kind: String
        let regex: NSRegularExpression
        /// Zero-allocation necessary ASCII anchor check: regex ONLY runs if `mayMatch(text)` is true.
        let mayMatch: @Sendable (String) -> Bool
    }

    private static let secretRules: [SecretRule] = [
        SecretRule(
            kind: "Private Key (PEM)",
            regex: literalRegex(pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----"#),
            mayMatch: { RedactionMap.utf8Contains($0, "PRIVATE KEY") }),
        SecretRule(
            kind: "AWS Access Key",
            regex: literalRegex(pattern: #"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "AKIA") || RedactionMap.utf8Contains($0, "ASIA") }),
        SecretRule(
            kind: "Anthropic API Key",
            regex: literalRegex(pattern: #"\bsk-ant-[A-Za-z0-9_-]{20,}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "sk-ant-") }),
        SecretRule(
            kind: "OpenAI API Key",
            regex: literalRegex(pattern: #"\bsk-(?!ant-)(?:proj-|svcacct-|live-)?[A-Za-z0-9_-]{20,}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "sk-") }),
        SecretRule(
            kind: "GitHub Token",
            regex: literalRegex(pattern: #"\b(?:(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,})\b"#),
            mayMatch: {
                RedactionMap.utf8Contains($0, "ghp_") || RedactionMap.utf8Contains($0, "gho_")
                    || RedactionMap.utf8Contains($0, "ghu_") || RedactionMap.utf8Contains($0, "ghs_")
                    || RedactionMap.utf8Contains($0, "ghr_") || RedactionMap.utf8Contains($0, "github_pat_")
            }),
        SecretRule(
            kind: "Stripe Live Key",
            regex: literalRegex(pattern: #"\b(?:sk|rk)_live_[A-Za-z0-9]{16,}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "_live_") }),
        SecretRule(
            kind: "Slack Token",
            regex: literalRegex(pattern: #"\bxox[baprs]-[A-Za-z0-9-]{10,}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "xox") }),
        SecretRule(
            kind: "JWT",
            regex: literalRegex(pattern: #"\beyJ[A-Za-z0-9_-]{8,}\.e[wy][A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{8,}\b"#),
            mayMatch: { RedactionMap.utf8Contains($0, "eyJ") }),
        SecretRule(
            kind: "Bearer Token",
            regex: literalRegex(
                pattern: #"(?i)authorization["']?[ \t]*[:=][ \t]*["']?bearer[ \t]+(?!\[[A-Z]+_\d+\]|<[^>]+>|\$\{?[A-Za-z0-9_]+\}?|your[_-]|changeme|example|placeholder|xxx|redacted|token\b|cloak-[0-9a-f]{64}\b)[A-Za-z0-9._~+/=-]{20,}"#),
            mayMatch: { RedactionMap.utf8ContainsASCIIInsensitive($0, "bearer") }),
        SecretRule(
            kind: "Seed Phrase",
            regex: literalRegex(
                pattern: #"(?i)(?:mnemonic|seed[_ -]?phrase|recovery[_ -]?phrase)["']?[ \t]*[:=][ \t]*\|?[ \t]*\n?[ \t]*["']?[a-z]{3,12}(?:[ \t]+[a-z]{3,12}){11,23}\b"#),
            mayMatch: {
                RedactionMap.utf8ContainsASCIIInsensitive($0, "mnemonic")
                    || RedactionMap.utf8ContainsASCIIInsensitive($0, "phrase")
            }),
        SecretRule(
            kind: "Wallet Private Key",
            regex: literalRegex(
                pattern: #"(?i)(?:private[_ -]?key|privkey|wallet[_ -]?key|eth[_ -]?key|signer[_ -]?key)["']?[ \t]*[:=\s][ \t]*\|?[ \t]*\n?[ \t]*["']?(?:0x)?[0-9a-f]{64}\b"#),
            mayMatch: { RedactionMap.utf8ContainsASCIIInsensitive($0, "key") }),
    ]

    private static let envSecretKeyRegex = literalRegex(
        pattern: #"(?i)\b[A-Z0-9_]{0,80}(?:API_KEY|SECRET_KEY|SECRET_ACCESS_KEY|PRIVATE_KEY|ACCESS_TOKEN|AUTH_TOKEN|API_TOKEN|CLIENT_SECRET|WEBHOOK_SECRET|JWT_SECRET|DATABASE_URL|MONGODB_URI|REDIS_URL|PASSWORD|MNEMONIC|SEED_PHRASE)["']?[ \t]*[:=][ \t]*\|?[ \t]*\n?[ \t]*["']?(?!\[[A-Z]+_\d+\]|<[^>]+>|\$\{?[A-Za-z0-9_]+\}?|your[_-]|changeme|example|placeholder|xxx|redacted|cloak-[0-9a-f]{64}\b)([^\s"'`,;)]{12,})"#)

    private static let envSecretUnderscoreHints: [StaticString] = [
        "api_key", "secret_key", "secret_access_key", "private_key", "access_token",
        "auth_token", "api_token", "client_secret", "webhook_secret", "jwt_secret",
        "database_url", "mongodb_uri", "redis_url", "seed_phrase",
    ]
    private static let envSecretWordHints: [StaticString] = [
        "password", "mnemonic",
    ]

    /// True for invisible format/bidi/tag/variation-selector Unicode scalars commonly used to
    /// split secret signatures or entity patterns while rendering invisibly to humans.
    @inline(__always)
    private static func isInvisibleSmugglingScalar(_ s: UnicodeScalar) -> Bool {
        let v = s.value
        switch v {
        case 0x00AD, // Soft Hyphen
             0x034F, // Combining Grapheme Joiner
             0x061C, // Arabic Letter Mark
             0x180E, // Mongolian Vowel Separator
             0x200B...0x200F, // ZWSP, ZWNJ, ZWJ, LRM, RLM
             0x202A...0x202E, // Bidi embedding/override controls (LRE..RLO)
             0x2060...0x206F, // Word Joiner, invisible operators, Bidi isolates (LRI..PDI)
             0xFE00...0xFE0F, // Variation Selectors 1..16
             0xFEFF,          // BOM / ZWNBSP
             0xE0000...0xE007F, // Unicode Tags block
             0xE0100...0xE01EF: // Variation Selectors Supplement
            return true
        default:
            return false
        }
    }

    /// Strips invisible Unicode format, bidi control, tag, and variation-selector scalars used
    /// to split secret signatures or entity patterns. Zero allocation on ASCII and normal text.
    static func stripInvisibleSmugglingChars(_ text: String) -> String {
        // Fast ASCII rejection: every smuggling scalar starts with a UTF-8 lead byte >= 0xC2.
        var hasNonASCII = false
        for byte in text.utf8 where byte >= 0xC2 {
            hasNonASCII = true
            break
        }
        guard hasNonASCII else { return text }
        guard text.unicodeScalars.contains(where: isInvisibleSmugglingScalar) else {
            return text
        }
        var cleaned = String.UnicodeScalarView()
        cleaned.reserveCapacity(text.unicodeScalars.count)
        for s in text.unicodeScalars where !isInvisibleSmugglingScalar(s) {
            cleaned.append(s)
        }
        return String(cleaned)
    }

    /// Deterministic sub-millisecond scan for credentials and private keys.
    /// Zero-allocation `memmem` / `memchr` pre-checks skip every regex whose necessary
    /// literal anchor is absent from `text`, preserving 100% identical matching semantics.
    public static func detectSecrets(in text: String) -> [SecretFinding] {
        guard text.utf8.count >= 12 else { return [] }
        let scanText = stripInvisibleSmugglingChars(text)
        guard scanText.utf8.count >= 12 else { return [] }
        var nsRange: NSRange?
        var seen: Set<String> = []
        var findings: [SecretFinding] = []

        @inline(__always)
        func fullRange() -> NSRange {
            if let existing = nsRange { return existing }
            let computed = NSRange(location: 0, length: (scanText as NSString).length)
            nsRange = computed
            return computed
        }

        for rule in secretRules {
            guard rule.mayMatch(scanText) else { continue }
            if rule.regex.firstMatch(in: scanText, options: [], range: fullRange()) != nil {
                if seen.insert(rule.kind).inserted {
                    findings.append(SecretFinding(kind: rule.kind))
                }
            }
        }
        // Zero-allocation `memchr` pre-check avoids regex backtracking and heap copies on large tool_results.
        if RedactionMap.utf8ContainsByte(scanText, 0x3D) || RedactionMap.utf8ContainsByte(scanText, 0x3A) { // '=' or ':'
            let hasUnderscoreHint = RedactionMap.utf8ContainsByte(scanText, 0x5F)
                && envSecretUnderscoreHints.contains(where: { RedactionMap.utf8ContainsASCIIInsensitive(scanText, $0) })
            let hasWordHint = hasUnderscoreHint
                || envSecretWordHints.contains(where: { RedactionMap.utf8ContainsASCIIInsensitive(scanText, $0) })
            if hasWordHint,
                envSecretKeyRegex.firstMatch(in: scanText, options: [], range: fullRange()) != nil,
                seen.insert("Env Secret").inserted
            {
                findings.append(SecretFinding(kind: "Env Secret"))
            }
        }
        return findings
    }

    /// Scans all text keys and values across the ENTIRE outbound OpenAI chat-completions JSON
    /// (`messages[]`, `tools[]`, `functions[]`, `system`, `instructions`, `metadata`, etc.)
    /// AND any shadowed duplicate JSON keys for secrets.
    public static func scanRequestJSONForSecrets(_ body: Data) -> [SecretFinding] {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            // Fail closed on parser differentials (e.g., GoJSON-accepted 1e9999 or lone UTF-16 surrogates
            // rejected by Foundation JSONSerialization): scan the raw UTF-8 wire bytes directly.
            return detectSecrets(in: String(decoding: body, as: UTF8.self))
        }
        var seen: Set<String> = []
        var all: [SecretFinding] = []
        collectSecrets(in: root, seen: &seen, findings: &all)
        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        if rawAudit.hasDuplicateKeys {
            for str in rawAudit.strings where !isBinaryMediaBase64DataURI(str) {
                for finding in detectSecrets(in: str) where seen.insert(finding.kind).inserted {
                    all.append(finding)
                }
            }
        }
        return all
    }

    /// Replaces detected secret credentials and `.env` secret assignments in `text`
    /// with `[REDACTED_SECRET]` placeholders. Returns the scrubbed string and replacement count.
    public static func scrubSecrets(in text: String) -> (scrubbed: String, count: Int) {
        guard text.utf8.count >= 12 else { return (text, 0) }
        var current = stripInvisibleSmugglingChars(text)
        var total = 0

        for rule in secretRules {
            guard rule.mayMatch(current) else { continue }
            let ns = current as NSString
            let matches = rule.regex.matches(in: current, options: [], range: NSRange(location: 0, length: ns.length))
            guard !matches.isEmpty else { continue }
            let mutable = NSMutableString(string: current)
            for match in matches.reversed() {
                mutable.replaceCharacters(in: match.range, with: "[REDACTED_SECRET]")
                total += 1
            }
            current = mutable as String
        }

        if RedactionMap.utf8ContainsByte(current, 0x3D) || RedactionMap.utf8ContainsByte(current, 0x3A) {
            let ns = current as NSString
            let matches = envSecretKeyRegex.matches(in: current, options: [], range: NSRange(location: 0, length: ns.length))
            if !matches.isEmpty {
                let mutable = NSMutableString(string: current)
                for match in matches.reversed() {
                    mutable.replaceCharacters(in: match.range, with: "[REDACTED_SECRET]")
                    total += 1
                }
                current = mutable as String
            }
        }
        return (total > 0 ? current : text, total)
    }

    /// Deterministically scrubs every detected secret string across an outbound OpenAI JSON
    /// request and re-scans the serialized output to prove zero secrets remain.
    /// Returns `nil` (fail closed) if the payload cannot be cleanly parsed or any secret remains.
    public static func scrubSecretsInRequestJSON(_ body: Data) -> (data: Data, scrubbedCount: Int)? {
        guard let root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            return nil
        }
        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        var total = 0
        let scrubbedObj = scrubSecretsObject(root, count: &total)
        let canonicalRemovedDuplicate = total == 0 && rawAudit.hasDuplicateKeys
        guard total > 0 || canonicalRemovedDuplicate,
              let updated = try? JSONSerialization.data(withJSONObject: scrubbedObj, options: [])
        else { return nil }
        // Fail closed: re-verify zero secrets remain in the final serialized wire bytes.
        guard scanRequestJSONForSecrets(updated).isEmpty else { return nil }
        return (updated, max(total, 1))
    }

    private static func scrubSecretsObject(_ value: Any, count: inout Int) -> Any {
        if let str = value as? String {
            if isBinaryMediaBase64DataURI(str) {
                return str
            }
            let (cleaned, n) = scrubSecrets(in: str)
            count += n
            return cleaned
        }
        if let dict = value as? [String: Any] {
            var out: [String: Any] = Dictionary(minimumCapacity: dict.count)
            for (k, v) in dict {
                let (cleanedKey, keyCount) = scrubSecrets(in: k)
                count += keyCount
                out[cleanedKey] = scrubSecretsObject(v, count: &count)
            }
            return out
        }
        if let arr = value as? [Any] {
            return arr.map { scrubSecretsObject($0, count: &count) }
        }
        return value
    }

    /// Result of applying `PrivacyShield` to an outbound OpenAI JSON request.
    public struct RequestProtection: Sendable, Equatable {
        public let data: Data
        public let maskedCount: Int
        /// Non-nil ONLY when `policy.neuralPII == true`, neural inspection failed or was
        /// unavailable, AND `policy.neuralPIIFailurePolicy == .allowDegradedRegexOnly`.
        public let degradedNeuralReason: String?
    }

    static func protectRequestJSON(
        _ body: Data,
        map: inout RedactionMap,
        policy: PrivacyShieldPolicy,
        neuralDetector: NeuralSpanDetector? = nil
    ) throws(Failure) -> (data: Data, maskedCount: Int) {
        let result = try protectRequestJSONWithPolicy(body, map: &map, policy: policy, neuralDetector: neuralDetector)
        return (result.data, result.maskedCount)
    }

    /// Applies the Firewall to the final assembled OpenAI outbound JSON body right before
    /// transport:
    /// 1. Hard-blocks on any secret finding across the entire outbound payload (`messages`,
    ///    `tools`, `functions`, `system`, `instructions`, `metadata`, and nested tool results).
    /// 2. Masks sensitive entities across message text values, tool/function descriptions &
    ///    schema documentation, top-level system/instructions, and metadata using the app's
    ///    in-memory `RedactionMap`, preserving JSON structural keys, tool names, and media data URIs.
    /// 3. Enforces `policy.neuralPIIFailurePolicy` when `policy.neuralPII == true`: fails closed
    ///    (`503 neural_pii_unavailable`, zero map mutation) under `.block`, or discloses
    ///    `degradedNeuralReason` under `.allowDegradedRegexOnly`.
    static func protectRequestJSONWithPolicy(
        _ body: Data,
        map: inout RedactionMap,
        policy: PrivacyShieldPolicy,
        neuralDetector: NeuralSpanDetector? = nil
    ) throws(Failure) -> RequestProtection {
        guard policy.isActive else {
            return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: nil)
        }
        guard var root = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            if policy.blockSecrets {
                let rawFindings = detectSecrets(in: String(decoding: body, as: UTF8.self))
                if !rawFindings.isEmpty {
                    let summary = rawFindings.map(\.kind).joined(separator: ", ")
                    throw Failure(
                        400,
                        "secret_blocked",
                        "Blocked before sending: detected \(summary) in outbound request. Remove the secret and retry.")
                }
            }
            // Fail closed when the Firewall is active and JSONSerialization cannot parse the body
            // (prevents GoJSON vs Foundation JSON parser differentials from bypassing masking).
            throw Failure(
                400,
                "invalid_json",
                "Blocked before sending: the Firewall could not read this request safely.")
        }

        let rawAudit = inspectRawJSONStringsAndDuplicates(body)
        if policy.blockSecrets {
            var seen: Set<String> = []
            var findings: [SecretFinding] = []
            collectSecrets(in: root, seen: &seen, findings: &findings)
            if rawAudit.hasDuplicateKeys {
                for str in rawAudit.strings where !isBinaryMediaBase64DataURI(str) {
                    for finding in detectSecrets(in: str) where seen.insert(finding.kind).inserted {
                        findings.append(finding)
                    }
                }
            }
            if !findings.isEmpty {
                let summary = findings.map(\.kind).joined(separator: ", ")
                throw Failure(
                    400,
                    "secret_blocked",
                    "Blocked before sending: detected \(summary) in outbound request. Remove the secret and retry.")
            }
        }

        guard policy.maskEntities else {
            if rawAudit.hasDuplicateKeys {
                guard let canonical = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
                    throw Failure(
                        500,
                        "shield_encode_failed",
                        "Blocked before sending: the Firewall could not canonicalize duplicate JSON keys.")
                }
                return RequestProtection(data: canonical, maskedCount: 0, degradedNeuralReason: nil)
            }
            return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: nil)
        }

        var workingMap = map
        var degradedReason: String?
        let activeNeural: NeuralSpanDetector?
        if policy.neuralPII {
            if let detector = neuralDetector {
                // Probe detector availability up front so even requests with empty/1-char prose
                // cannot mask a missing or broken Smart masking model as "no PII found."
                do {
                    _ = try detector("")
                    activeNeural = detector
                } catch let error as NeuralDetectionError {
                    switch policy.neuralPIIFailurePolicy {
                    case .block:
                        throw Self.neuralPIIFailure(error)
                    case .allowDegradedRegexOnly:
                        degradedReason = error.userMessage
                        activeNeural = nil
                    }
                } catch {
                    let wrapped = NeuralDetectionError.inferenceFailed(error.localizedDescription)
                    switch policy.neuralPIIFailurePolicy {
                    case .block:
                        throw Self.neuralPIIFailure(wrapped)
                    case .allowDegradedRegexOnly:
                        degradedReason = wrapped.userMessage
                        activeNeural = nil
                    }
                }
            } else {
                let missing = NeuralDetectionError.modelNotLoaded(status: "detector not attached")
                switch policy.neuralPIIFailurePolicy {
                case .block:
                    throw Self.neuralPIIFailure(missing)
                case .allowDegradedRegexOnly:
                    degradedReason = missing.userMessage
                    activeNeural = nil
                }
            }
        } else {
            activeNeural = nil
        }

        var totalMasked = 0
        do throws(NeuralDetectionError) {
            if var messages = root["messages"] as? [[String: Any]] {
                var msgMasked = 0
                for index in messages.indices {
                    msgMasked += try maskMessage(
                        &messages[index],
                        map: &workingMap,
                        privateTerms: policy.privateTerms,
                        neuralDetector: activeNeural,
                        failurePolicy: policy.neuralPIIFailurePolicy,
                        degradedReason: &degradedReason)
                }
                if msgMasked > 0 {
                    root["messages"] = messages
                    totalMasked += msgMasked
                }
            }
            if var tools = root["tools"] as? [[String: Any]] {
                var toolMasked = 0
                for index in tools.indices {
                    toolMasked += maskToolDefinition(&tools[index], map: &workingMap, privateTerms: policy.privateTerms)
                }
                if toolMasked > 0 {
                    root["tools"] = tools
                    totalMasked += toolMasked
                }
            }
            if var functions = root["functions"] as? [[String: Any]] {
                var fnMasked = 0
                for index in functions.indices {
                    fnMasked += maskFunctionSpec(&functions[index], map: &workingMap, privateTerms: policy.privateTerms)
                }
                if fnMasked > 0 {
                    root["functions"] = functions
                    totalMasked += fnMasked
                }
            }
            for topKey in ["system", "instructions"] {
                if let text = root[topKey] as? String {
                    let (masked, replaced) = try workingMap.maskStrict(
                        text,
                        privateTerms: policy.privateTerms,
                        neuralDetector: activeNeural,
                        failurePolicy: policy.neuralPIIFailurePolicy,
                        degradedReason: &degradedReason)
                    if replaced > 0 {
                        root[topKey] = masked
                        totalMasked += replaced
                    }
                } else if var parts = root[topKey] as? [[String: Any]] {
                    var changed = false
                    for idx in parts.indices {
                        if let text = parts[idx]["text"] as? String {
                            let (masked, replaced) = try workingMap.maskStrict(
                                text,
                                privateTerms: policy.privateTerms,
                                neuralDetector: activeNeural,
                                failurePolicy: policy.neuralPIIFailurePolicy,
                                degradedReason: &degradedReason)
                            if replaced > 0 {
                                parts[idx]["text"] = masked
                                changed = true
                                totalMasked += replaced
                            }
                        }
                    }
                    if changed { root[topKey] = parts }
                }
            }
            if var metadata = root["metadata"] as? [String: Any] {
                let metaMasked = try maskStringValuesRecursively(
                    &metadata,
                    map: &workingMap,
                    privateTerms: policy.privateTerms,
                    neuralDetector: activeNeural,
                    failurePolicy: policy.neuralPIIFailurePolicy,
                    degradedReason: &degradedReason)
                if metaMasked > 0 {
                    root["metadata"] = metadata
                    totalMasked += metaMasked
                }
            }
        } catch {
            throw Self.neuralPIIFailure(error)
        }

        map = workingMap
        guard totalMasked > 0 || rawAudit.hasDuplicateKeys else {
            return RequestProtection(data: body, maskedCount: 0, degradedNeuralReason: degradedReason)
        }
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            throw Failure(
                500,
                "shield_encode_failed",
                "Blocked before sending: the Firewall could not rebuild the masked request.")
        }
        return RequestProtection(data: encoded, maskedCount: totalMasked, degradedNeuralReason: degradedReason)
    }

    private static func neuralPIIFailure(_ error: NeuralDetectionError) -> Failure {
        Failure(
            503,
            "neural_pii_unavailable",
            "Blocked before sending: \(error.userMessage) Try Smart masking again, or set On failure to Use basic checks, in Connected Apps → Firewall.")
    }

    /// Restores aliases in an OpenAI chat-completion response JSON ONLY inside human-facing
    /// assistant text (`choices[].message.content`), never inside model-generated `tool_calls`
    /// or `function_call` arguments (preventing prompt-injected tool exfiltration).
    public static func restoreCompletionJSON(_ completion: Data, map: RedactionMap) -> (data: Data, restoredCount: Int) {
        guard !map.isEmpty else { return (completion, 0) }
        guard var root = try? JSONSerialization.jsonObject(with: completion) as? [String: Any],
            var choices = root["choices"] as? [[String: Any]]
        else { return (completion, 0) }

        var changed = 0
        for i in choices.indices {
            guard var message = choices[i]["message"] as? [String: Any] else { continue }
            if let text = message["content"] as? String {
                let restored = map.restore(text)
                if restored != text {
                    message["content"] = restored
                    choices[i]["message"] = message
                    changed += 1
                }
            } else if var parts = message["content"] as? [[String: Any]] {
                var partsChanged = false
                for j in parts.indices {
                    if let text = parts[j]["text"] as? String {
                        let restored = map.restore(text)
                        if restored != text {
                            parts[j]["text"] = restored
                            partsChanged = true
                            changed += 1
                        }
                    }
                }
                if partsChanged {
                    message["content"] = parts
                    choices[i]["message"] = message
                }
            }
            // Restore human-facing thinking prose (`reasoning_content` / `reasoning`) while keeping
            // `tool_calls` and `function_call` arguments strictly un-rehydrated.
            for reasoningKey in ["reasoning_content", "reasoning"] {
                if let reasoning = message[reasoningKey] as? String {
                    let restoredReasoning = map.restore(reasoning)
                    if restoredReasoning != reasoning {
                        message[reasoningKey] = restoredReasoning
                        choices[i]["message"] = message
                        changed += 1
                    }
                }
            }
        }

        guard changed > 0 else { return (completion, 0) }
        root["choices"] = choices
        guard let encoded = try? JSONSerialization.data(withJSONObject: root, options: [.withoutEscapingSlashes]) else {
            return (completion, 0)
        }
        return (encoded, changed)
    }

    // MARK: - Recursive JSON Helpers

    /// True ONLY for genuine binary media base64 data URIs (image/audio/video/pdf) so arbitrary
    /// `data:text/plain,<secret>` payloads can never smuggle secrets past the secret check.
    private static func isBinaryMediaBase64DataURI(_ value: String) -> Bool {
        guard value.hasPrefix("data:") else { return false }
        let mediaPrefixes = ["data:image/", "data:audio/", "data:video/", "data:application/pdf", "data:application/octet-stream"]
        guard mediaPrefixes.contains(where: { value.hasPrefix($0) }) else { return false }
        let header = value.prefix(64)
        guard let marker = header.range(of: ";base64,") else { return false }
        let afterHeader = value[marker.upperBound...]
        guard !afterHeader.isEmpty else { return false }
        // Ensure no whitespace or secret assignment was appended inside the URI.
        return afterHeader.utf8.allSatisfy { b in
            (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A) || (b >= 0x30 && b <= 0x39)
                || b == 0x2B || b == 0x2F || b == 0x3D || b == 0x0A || b == 0x0D
        }
    }

    private static func collectSecrets(in value: Any, seen: inout Set<String>, findings: inout [SecretFinding]) {
        if let string = value as? String {
            if isBinaryMediaBase64DataURI(string) { return }
            for finding in detectSecrets(in: string) where seen.insert(finding.kind).inserted {
                findings.append(finding)
            }
        } else if let array = value as? [Any] {
            for item in array {
                collectSecrets(in: item, seen: &seen, findings: &findings)
            }
        } else if let dict = value as? [String: Any] {
            for (key, nested) in dict {
                for finding in detectSecrets(in: key) where seen.insert(finding.kind).inserted {
                    findings.append(finding)
                }
                collectSecrets(in: nested, seen: &seen, findings: &findings)
            }
        }
    }

    /// Single-pass RFC 8259 raw JSON string & duplicate-key inspector.
    /// Defeats first-key-wins vs last-key-wins JSON parser differentials across
    /// Apple Foundation (`JSONSerialization`) and upstream JSON parsers.
    private static func inspectRawJSONStringsAndDuplicates(_ data: Data) -> (strings: [String], hasDuplicateKeys: Bool) {
        enum Container {
            case object(seenKeys: Set<String>, expectingKey: Bool)
            case array
        }

        var stack: [Container] = []
        var strings: [String] = []
        var hasDuplicates = false

        data.withUnsafeBytes { raw in
            let bytes = raw.bindMemory(to: UInt8.self)
            let count = bytes.count
            var i = 0

            @inline(__always)
            func isWhitespace(_ b: UInt8) -> Bool {
                b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
            }

            while i < count {
                let b = bytes[i]
                switch b {
                case 0x20, 0x09, 0x0A, 0x0D:
                    i += 1
                case 0x7B: // '{'
                    stack.append(.object(seenKeys: [], expectingKey: true))
                    i += 1
                case 0x5B: // '['
                    stack.append(.array)
                    i += 1
                case 0x7D, 0x5D: // '}' or ']'
                    if !stack.isEmpty { stack.removeLast() }
                    i += 1
                case 0x2C: // ','
                    if !stack.isEmpty, case .object(let keys, _) = stack[stack.count - 1] {
                        stack[stack.count - 1] = .object(seenKeys: keys, expectingKey: true)
                    }
                    i += 1
                case 0x3A: // ':'
                    if !stack.isEmpty, case .object(let keys, _) = stack[stack.count - 1] {
                        stack[stack.count - 1] = .object(seenKeys: keys, expectingKey: false)
                    }
                    i += 1
                case 0x22: // '"'
                    let start = i
                    i += 1
                    var hasEscape = false
                    while i < count {
                        let c = bytes[i]
                        if c == 0x5C { // '\\'
                            hasEscape = true
                            i += 2
                            continue
                        }
                        if c == 0x22 { // closing '"'
                            break
                        }
                        i += 1
                    }
                    guard i < count else { break }
                    let end = i
                    i += 1

                    let decoded: String
                    if hasEscape {
                        let slice = Data(bytes[start...end])
                        if let unescaped = (try? JSONSerialization.jsonObject(with: slice, options: .fragmentsAllowed)) as? String {
                            decoded = unescaped
                        } else {
                            decoded = String(decoding: bytes[(start + 1)..<end], as: UTF8.self)
                        }
                    } else {
                        decoded = String(decoding: bytes[(start + 1)..<end], as: UTF8.self)
                    }

                    strings.append(decoded)

                    if !stack.isEmpty, case .object(var keys, let expectingKey) = stack[stack.count - 1], expectingKey {
                        var lookahead = i
                        while lookahead < count && isWhitespace(bytes[lookahead]) {
                            lookahead += 1
                        }
                        if lookahead < count && bytes[lookahead] == 0x3A { // followed by ':'
                            if !keys.insert(decoded).inserted {
                                hasDuplicates = true
                            }
                            stack[stack.count - 1] = .object(seenKeys: keys, expectingKey: false)
                        }
                    }
                default:
                    i += 1
                }
            }
        }
        return (strings, hasDuplicates)
    }

    /// Masks human-readable descriptive fields in an OpenAI `tools[]` entry (`description`
    /// and nested JSON schema documentation) without breaking tool names or schema structure.
    private static func maskToolDefinition(_ tool: inout [String: Any], map: inout RedactionMap, privateTerms: [String]) -> Int {
        var count = 0
        if let desc = tool["description"] as? String {
            let (masked, replaced) = map.mask(desc, privateTerms: privateTerms)
            if replaced > 0 {
                tool["description"] = masked
                count += replaced
            }
        }
        if var fn = tool["function"] as? [String: Any] {
            let fnCount = maskFunctionSpec(&fn, map: &map, privateTerms: privateTerms)
            if fnCount > 0 {
                tool["function"] = fn
                count += fnCount
            }
        }
        if var schema = tool["input_schema"] as? [String: Any] {
            let schemaCount = maskSchemaDocFields(&schema, map: &map, privateTerms: privateTerms)
            if schemaCount > 0 {
                tool["input_schema"] = schema
                count += schemaCount
            }
        }
        return count
    }

    private static func maskFunctionSpec(_ fn: inout [String: Any], map: inout RedactionMap, privateTerms: [String]) -> Int {
        var count = 0
        if let desc = fn["description"] as? String {
            let (masked, replaced) = map.mask(desc, privateTerms: privateTerms)
            if replaced > 0 {
                fn["description"] = masked
                count += replaced
            }
        }
        if var params = fn["parameters"] as? [String: Any] {
            let paramCount = maskSchemaDocFields(&params, map: &map, privateTerms: privateTerms)
            if paramCount > 0 {
                fn["parameters"] = params
                count += paramCount
            }
        }
        return count
    }

    /// Walks a JSON Schema object recursively and masks prose documentation fields
    /// (`description`, `title`, `default`, `examples`) while preserving structural
    /// keys (`type`, `properties` names, `required`, `additionalProperties`).
    private static func maskSchemaDocFields(_ schema: inout [String: Any], map: inout RedactionMap, privateTerms: [String]) -> Int {
        var count = 0
        for docKey in ["description", "title", "default"] {
            if let text = schema[docKey] as? String {
                let (masked, replaced) = map.mask(text, privateTerms: privateTerms)
                if replaced > 0 {
                    schema[docKey] = masked
                    count += replaced
                }
            }
        }
        if var examples = schema["examples"] as? [Any] {
            var changed = false
            for idx in examples.indices {
                if let text = examples[idx] as? String {
                    let (masked, replaced) = map.mask(text, privateTerms: privateTerms)
                    if replaced > 0 {
                        examples[idx] = masked
                        changed = true
                        count += replaced
                    }
                }
            }
            if changed { schema["examples"] = examples }
        }
        if var properties = schema["properties"] as? [String: Any] {
            var changed = false
            for (propName, propValue) in properties {
                if var propDict = propValue as? [String: Any] {
                    let subCount = maskSchemaDocFields(&propDict, map: &map, privateTerms: privateTerms)
                    if subCount > 0 {
                        properties[propName] = propDict
                        changed = true
                        count += subCount
                    }
                }
            }
            if changed { schema["properties"] = properties }
        }
        for subKey in ["items", "additionalProperties"] {
            if var subDict = schema[subKey] as? [String: Any] {
                let subCount = maskSchemaDocFields(&subDict, map: &map, privateTerms: privateTerms)
                if subCount > 0 {
                    schema[subKey] = subDict
                    count += subCount
                }
            }
        }
        for listKey in ["anyOf", "oneOf", "allOf"] {
            if var list = schema[listKey] as? [[String: Any]] {
                var changed = false
                for idx in list.indices {
                    let subCount = maskSchemaDocFields(&list[idx], map: &map, privateTerms: privateTerms)
                    if subCount > 0 {
                        changed = true
                        count += subCount
                    }
                }
                if changed { schema[listKey] = list }
            }
        }
        for defsKey in ["$defs", "definitions"] {
            if var defs = schema[defsKey] as? [String: Any] {
                var changed = false
                for (defName, defVal) in defs {
                    if var defDict = defVal as? [String: Any] {
                        let subCount = maskSchemaDocFields(&defDict, map: &map, privateTerms: privateTerms)
                        if subCount > 0 {
                            defs[defName] = defDict
                            changed = true
                            count += subCount
                        }
                    }
                }
                if changed { schema[defsKey] = defs }
            }
        }
        return count
    }

    private static func maskStringValuesRecursively(
        _ dict: inout [String: Any],
        map: inout RedactionMap,
        privateTerms: [String],
        neuralDetector: NeuralSpanDetector? = nil,
        failurePolicy: NeuralPIIFailurePolicy = .block,
        degradedReason: inout String?
    ) throws(NeuralDetectionError) -> Int {
        var count = 0
        for (key, val) in dict {
            if let text = val as? String {
                let (masked, replaced) = try map.maskStrict(
                    text,
                    privateTerms: privateTerms,
                    neuralDetector: neuralDetector,
                    failurePolicy: failurePolicy,
                    degradedReason: &degradedReason)
                if replaced > 0 {
                    dict[key] = masked
                    count += replaced
                }
            } else if var nested = val as? [String: Any] {
                let subCount = try maskStringValuesRecursively(
                    &nested,
                    map: &map,
                    privateTerms: privateTerms,
                    neuralDetector: neuralDetector,
                    failurePolicy: failurePolicy,
                    degradedReason: &degradedReason)
                if subCount > 0 {
                    dict[key] = nested
                    count += subCount
                }
            }
        }
        return count
    }

    private static func maskMessage(
        _ message: inout [String: Any],
        map: inout RedactionMap,
        privateTerms: [String],
        neuralDetector: NeuralSpanDetector? = nil,
        failurePolicy: NeuralPIIFailurePolicy = .block,
        degradedReason: inout String?
    ) throws(NeuralDetectionError) -> Int {
        var count = 0
        if let text = message["content"] as? String {
            let (masked, replaced) = try map.maskStrict(
                text,
                privateTerms: privateTerms,
                neuralDetector: neuralDetector,
                failurePolicy: failurePolicy,
                degradedReason: &degradedReason)
            if replaced > 0 {
                message["content"] = masked
                count += replaced
            }
        } else if var parts = message["content"] as? [[String: Any]] {
            var changed = false
            for idx in parts.indices {
                guard (parts[idx]["type"] as? String) == "text", let text = parts[idx]["text"] as? String else { continue }
                let (masked, replaced) = try map.maskStrict(
                    text,
                    privateTerms: privateTerms,
                    neuralDetector: neuralDetector,
                    failurePolicy: failurePolicy,
                    degradedReason: &degradedReason)
                if replaced > 0 {
                    parts[idx]["text"] = masked
                    changed = true
                    count += replaced
                }
            }
            if changed {
                message["content"] = parts
            }
        }
        if var toolCalls = message["tool_calls"] as? [[String: Any]] {
            var changed = false
            for idx in toolCalls.indices {
                guard var fn = toolCalls[idx]["function"] as? [String: Any],
                    let args = fn["arguments"] as? String
                else { continue }
                let (masked, replaced) = map.mask(args, privateTerms: privateTerms)
                if replaced > 0 {
                    fn["arguments"] = masked
                    toolCalls[idx]["function"] = fn
                    changed = true
                    count += replaced
                }
            }
            if changed {
                message["tool_calls"] = toolCalls
            }
        }
        if var fnCall = message["function_call"] as? [String: Any],
            let args = fnCall["arguments"] as? String
        {
            let (masked, replaced) = map.mask(args, privateTerms: privateTerms)
            if replaced > 0 {
                fnCall["arguments"] = masked
                message["function_call"] = fnCall
                count += replaced
            }
        }
        // Re-mask reasoning/metadata fields (`restoreCompletionJSON` restores reasoning prose,
        // so multi-turn clients echoing `reasoning_content` / `reasoning` must be masked again).
        for extraKey in ["reasoning_content", "reasoning", "name", "refusal"] {
            if let text = message[extraKey] as? String {
                let (masked, replaced) = try map.maskStrict(
                    text,
                    privateTerms: privateTerms,
                    neuralDetector: neuralDetector,
                    failurePolicy: failurePolicy,
                    degradedReason: &degradedReason)
                if replaced > 0 {
                    message[extraKey] = masked
                    count += replaced
                }
            }
        }
        return count
    }
}

/// Applies `PrivacyShield` (secret check + deterministic/neural reversible entity masking)
/// directly to Cloak Chat conversations before they leave this Mac over cloud rails
/// (`NEAR`, `Venice`, `Boundless`, `zkAPI`).
///
/// Local `Conversation` storage is NEVER mutated — only the ephemeral outbound wire copy is
/// masked, and aliases in streaming/final answers are rehydrated locally using the
/// per-conversation in-memory `RedactionMap`.
public enum ChatPrivacyProtector: Sendable {
    public enum Outcome: Sendable, Equatable {
        case blockedSecrets([String])
        case blockedNeuralPII(String)
        case ready(wire: Conversation, maskedCount: Int, degradedNeuralReason: String? = nil)
    }

    /// Scans the outbound turns of `conversation` up to `targetTurn`, failing closed if
    /// `policy.blockSecrets` detects credentials/keys or if `policy.neuralPII` is enabled and
    /// unavailable under `.block`, and otherwise producing a masked wire copy while updating
    /// `map` so replies can be restored back to real values locally.
    public static func prepareOutbound(
        _ conversation: Conversation,
        targetTurn: UUID,
        map: inout RedactionMap,
        policy: PrivacyShieldPolicy,
        neuralDetector: NeuralSpanDetector? = nil
    ) -> Outcome {
        guard let targetIndex = conversation.turns.firstIndex(where: { $0.id == targetTurn }) else {
            return .ready(wire: conversation, maskedCount: 0, degradedNeuralReason: nil)
        }

        // 1. Fail-closed secret check across every outbound string leaving this Mac.
        if policy.blockSecrets {
            var seen: Set<String> = []
            var kinds: [String] = []
            func scan(_ text: String) {
                for hit in PrivacyShield.detectSecrets(in: text) {
                    if seen.insert(hit.kind).inserted {
                        kinds.append(hit.kind)
                    }
                }
            }
            for idx in 0..<targetIndex {
                let turn = conversation.turns[idx]
                guard let answer = turn.answer else { continue }
                scan(turn.sent)
                scan(answer)
            }
            scan(conversation.turns[targetIndex].sent)
            if !kinds.isEmpty {
                return .blockedSecrets(kinds)
            }
        }

        // 2. Reversible masking on the wire copy only (local Conversation stays untouched).
        guard policy.maskEntities else {
            return .ready(wire: conversation, maskedCount: 0, degradedNeuralReason: nil)
        }

        var workingMap = map
        var degradedReason: String?
        let activeNeural: NeuralSpanDetector?
        if policy.neuralPII {
            if let detector = neuralDetector {
                do {
                    _ = try detector("")
                    activeNeural = detector
                } catch let error as NeuralDetectionError {
                    switch policy.neuralPIIFailurePolicy {
                    case .block:
                        return .blockedNeuralPII(error.userMessage)
                    case .allowDegradedRegexOnly:
                        degradedReason = error.userMessage
                        activeNeural = nil
                    }
                } catch {
                    let wrapped = NeuralDetectionError.inferenceFailed(error.localizedDescription)
                    switch policy.neuralPIIFailurePolicy {
                    case .block:
                        return .blockedNeuralPII(wrapped.userMessage)
                    case .allowDegradedRegexOnly:
                        degradedReason = wrapped.userMessage
                        activeNeural = nil
                    }
                }
            } else {
                let missing = NeuralDetectionError.modelNotLoaded(status: "detector not attached")
                switch policy.neuralPIIFailurePolicy {
                case .block:
                    return .blockedNeuralPII(missing.userMessage)
                case .allowDegradedRegexOnly:
                    degradedReason = missing.userMessage
                    activeNeural = nil
                }
            }
        } else {
            activeNeural = nil
        }

        var wire = conversation
        var totalMasked = 0

        do throws(NeuralDetectionError) {
            for idx in 0..<targetIndex {
                let turn = wire.turns[idx]
                guard let answer = turn.answer else { continue }
                let (maskedUser, userCount) = try workingMap.maskStrict(
                    turn.sent,
                    privateTerms: policy.privateTerms,
                    neuralDetector: activeNeural,
                    failurePolicy: policy.neuralPIIFailurePolicy,
                    degradedReason: &degradedReason)
                let (maskedAnswer, answerCount) = try workingMap.maskStrict(
                    answer,
                    privateTerms: policy.privateTerms,
                    neuralDetector: activeNeural,
                    failurePolicy: policy.neuralPIIFailurePolicy,
                    degradedReason: &degradedReason)
                totalMasked += userCount + answerCount
                var wireTurn = Turn(
                    id: turn.id,
                    original: maskedUser,
                    reworded: nil,
                    answer: maskedAnswer,
                    thinking: nil,
                    steps: turn.steps,
                    attachments: turn.attachments)
                wireTurn.tokens = turn.tokens
                wire.turns[idx] = wireTurn
            }

            let target = wire.turns[targetIndex]
            let (maskedTarget, targetCount) = try workingMap.maskStrict(
                target.sent,
                privateTerms: policy.privateTerms,
                neuralDetector: activeNeural,
                failurePolicy: policy.neuralPIIFailurePolicy,
                degradedReason: &degradedReason)
            totalMasked += targetCount
            var wireTarget = Turn(
                id: target.id,
                original: maskedTarget,
                reworded: nil,
                answer: target.answer,
                thinking: nil,
                steps: target.steps,
                attachments: target.attachments)
            wireTarget.tokens = target.tokens
            wire.turns[targetIndex] = wireTarget
        } catch {
            return .blockedNeuralPII(error.userMessage)
        }

        map = workingMap
        return .ready(wire: wire, maskedCount: totalMasked, degradedNeuralReason: degradedReason)
    }

    /// Rehydrates aliases in a cumulative streaming answer while holding back any incomplete
    /// trailing alias token prefix (such as `[`, `[PER`, `[EMAIL_1`) until its closing `]`
    /// arrives on a subsequent chunk. Checks raw wire text BEFORE restoration so originals
    /// containing `[` are never truncated or corrupted.
    public static func restoreStreamingCumulative(_ cumulative: String, map: RedactionMap) -> String {
        guard !map.isEmpty, !cumulative.isEmpty else { return cumulative }
        if let openBracket = cumulative.lastIndex(of: "[") {
            let suffix = String(cumulative[openBracket...])
            if map.isAliasPrefix(suffix) {
                return map.restore(String(cumulative[..<openBracket]))
            }
        }
        return map.restore(cumulative)
    }
}

/// Compiles one of this file's regular expressions. Each pattern is a literal
/// written here, so it is fixed when Cloak is built.
private func literalRegex(pattern: StaticString, options: NSRegularExpression.Options = []) -> NSRegularExpression {
    // Every pattern in this file is a valid literal, so compiling it cannot fail.
    try! NSRegularExpression(pattern: pattern.description, options: options)
}
