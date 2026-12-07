import Foundation

public struct WordDiff: Sendable, Equatable {
    public let removed, added: [NSRange]

    public init(original: String, reworded: String) {
        let old = original.split(whereSeparator: \.isWhitespace), new = reworded.split(whereSeparator: \.isWhitespace)
        var removed = [NSRange](), added = [NSRange]()
        for change in new.difference(from: old) {
            switch change {
            case .remove(let i, _, _): removed.append(NSRange(old[i].startIndex..<old[i].endIndex, in: original))
            case .insert(let i, _, _): added.append(NSRange(new[i].startIndex..<new[i].endIndex, in: reworded))
            }
        }
        self.removed = removed; self.added = added
    }
}
