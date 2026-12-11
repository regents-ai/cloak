import CryptoKit
import Foundation
import Synchronization

public struct WordDiff: Sendable, Equatable {
    public static let maxDiffWords = 2_000
    public let removed, added: [NSRange]
    public let tooLargeForDiff: Bool

    private struct CacheState {
        var entries: [Data: WordDiff] = [:]
        var order: [Data] = []
    }
    private static let cache = Mutex(CacheState())
    private static let maxCachedEntries = 256

    public init(original: String, reworded: String) {
        let old = original.split(whereSeparator: \.isWhitespace), new = reworded.split(whereSeparator: \.isWhitespace)
        if old.count > Self.maxDiffWords || new.count > Self.maxDiffWords {
            self.removed = []; self.added = []; self.tooLargeForDiff = true
            return
        }
        var hasher = SHA256()
        hasher.update(data: Data(original.utf8))
        hasher.update(data: Data([0]))
        hasher.update(data: Data(reworded.utf8))
        let key = Data(hasher.finalize())
        if let cached = Self.cache.withLock({ $0.entries[key] }) {
            self = cached
            return
        }
        var removed = [NSRange](), added = [NSRange]()
        for change in new.difference(from: old) {
            switch change {
            case .remove(let i, _, _): removed.append(NSRange(old[i].startIndex..<old[i].endIndex, in: original))
            case .insert(let i, _, _): added.append(NSRange(new[i].startIndex..<new[i].endIndex, in: reworded))
            }
        }
        self.removed = removed; self.added = added; self.tooLargeForDiff = false
        let computed = self
        Self.cache.withLock { state in
            if state.entries[key] == nil {
                if state.order.count >= Self.maxCachedEntries {
                    let evicted = state.order.removeFirst()
                    state.entries.removeValue(forKey: evicted)
                }
                state.order.append(key)
            }
            state.entries[key] = computed
        }
    }
}
