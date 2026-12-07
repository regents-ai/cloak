import Foundation

public struct DetailPicks: Sendable, Equatable {
    public enum Pick: Sendable, Equatable {
        case options(Set<Int>), range(low: Int, high: Int), color(Int), pad(x: Int, y: Int), other(String)
    }

    public private(set) var details: [Detail] = []
    public private(set) var picks: [Pick?] = []
    public private(set) var fixed = false
    public init() {}

    public mutating func show(_ details: [Detail]) {
        guard !fixed else { return }
        self.details = details; picks = details.map { _ in nil }
    }

    public mutating func pick(_ pick: Pick?, at index: Int) {
        picks[index] = pick; if pick != nil { fixed = true }
    }

    public func message(_ draft: String) -> String {
        let lines = zip(details, picks).compactMap { d, p in p.map { "\(d.label): \(Self.value(of: $0, for: d))" } }
        return lines.isEmpty ? draft : draft + "\n\n" + lines.joined(separator: "\n")
    }

    public static func value(of pick: Pick, for detail: Detail) -> String {
        switch (pick, detail.picker) {
        case (.other(let t), _): t.trimmingCharacters(in: .whitespaces)
        case (.options(let chosen), .options(let opts, _)): opts.indices.filter(chosen.contains).map { opts[$0].text }.joined(separator: ", ")
        case (.range(let lo, let hi), .range(_, _, let u)): (lo == hi ? "\(lo)" : "\(lo)–\(hi)") + (u.isEmpty ? "" : " \(u)")
        case (.color(let i), .colors(let sw)): sw[i].name
        case (.pad(let x, let y), .pad(let l, let r, let t, let b)): [[t, "", b][y + 1], [l, "", r][x + 1]].filter { !$0.isEmpty }.joined(separator: ", ")
        default: preconditionFailure("a pick of another kind than its detail")
        }
    }
}
