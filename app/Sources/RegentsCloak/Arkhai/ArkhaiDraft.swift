import Foundation

/// A local comparison of public, manually supplied terms. No seller or settlement credentials.
struct ArkhaiDraft: Codable, Equatable {
    enum Tab: String, CaseIterable, Codable {
        case market = "Market", deals = "My deals", sell = "Sell", agents = "Agents & activity"
    }
    enum GPU: String, CaseIterable, Codable { case H200, H100, B200, A100 }

    var tab = Tab.market
    var gpu = GPU.H200
    var count = "1", hours = "", ceiling = "", quotes = ""
    var review: Int?
    var floor = "", sellHours = ""

    static let format = "Reference | GPU | Count | Hours | Currency | VM/hour | Total fees | Expiry UTC"
    static let maxBytes = 4096
    var validLength: Bool {
        quotes.utf8.count <= Self.maxBytes && [count, hours, ceiling, floor, sellHours].allSatisfy { $0.utf8.count <= 16 }
    }

    struct Quote: Identifiable {
        let id: Int
        var reference = ""
        var total: Int?
        var detail = ""
        var reason: String?
    }

    static func usd(_ cents: Int) -> String {
        (Decimal(cents) / 100).formatted(.currency(code: "USD").locale(Locale(identifier: "en_US")).presentation(.isoCode))
    }

    private static func quantity(_ text: String, digits: Int) -> Int? {
        guard text.utf8.count <= digits, text.wholeMatch(of: /[1-9][0-9]*/) != nil else { return nil }
        return Int(text)
    }

    private static func cents(_ text: String, allowZero: Bool = false) -> Int? {
        guard text.wholeMatch(of: /[0-9]{1,8}(?:\.[0-9]{1,2})?/) != nil else { return nil }
        let parts = text.split(separator: ".")
        let fraction = parts.count == 1 ? "00" : (parts[1] + "0").prefix(2)
        guard let amount = Int(String(parts[0]) + fraction) else { return nil }
        return amount > 0 || allowZero ? amount : nil
    }

    var limit: Int? { Self.cents(ceiling) }

    var requestIssue: String? {
        if Self.quantity(count, digits: 3) == nil { return "Enter 1–999 GPUs." }
        if Self.quantity(hours, digits: 4) == nil { return "Enter 1–9,999 whole hours." }
        if limit == nil { return "Enter a total from 0.01 to 99,999,999.99 USD." }
        return nil
    }

    var gross: String? {
        guard let price = Self.cents(floor), let duration = Self.quantity(sellHours, digits: 4) else { return nil }
        return Self.usd(price * duration)
    }

    private static func expiry(_ text: String) -> Date? {
        guard text.wholeMatch(of: /[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}Z/) != nil else { return nil }
        let full = text.dropLast() + ":00Z"
        guard let date = try? Date(String(full), strategy: .iso8601), date.ISO8601Format() == full else { return nil }
        return date
    }

    func compare(at now: Date) -> [Quote] {
        let rows = quotes.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }.map { $0.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) } }
        guard rows.count <= 3 else { return [Quote(id: 0, reason: "Keep up to three quotes. No rows were compared.")] }
        return rows.enumerated().map { index, fields -> Quote in
            let id = index + 1
            guard fields.count == 8 else { return Quote(id: id, reason: "Use all eight columns, separated by |.") }
            let ref = fields[0]
            guard !ref.isEmpty, ref != "?", ref.unicodeScalars.count <= 80,
                  ref.unicodeScalars.allSatisfy({ !$0.properties.isBidiControl && $0.properties.generalCategory != .control })
            else { return Quote(id: id, reason: "Use a public reference of 1–80 characters without control characters.") }
            func excluded(_ reason: String) -> Quote { Quote(id: id, reference: ref, reason: reason) }
            guard rows.filter({ $0.first?.lowercased() == ref.lowercased() }).count == 1 else { return excluded("Duplicate reference.") }
            guard let model = GPU(rawValue: fields[1].uppercased()), let units = Self.quantity(fields[2], digits: 3),
                  let term = Self.quantity(fields[3], digits: 4) else { return excluded("Unknown GPU, count or fixed term.") }
            guard fields[4].uppercased() == "USD" else { return excluded("Only USD quotes can be compared.") }
            guard let rate = Self.cents(fields[5]) else { return excluded("Enter a positive hourly VM price with up to two decimals.") }
            guard let fees = Self.cents(fields[6], allowZero: true) else { return excluded("Confirm total fees. Enter 0 only if there are none.") }
            guard let end = Self.expiry(fields[7]) else { return excluded("Use a valid UTC expiry, YYYY-MM-DDTHH:mmZ.") }
            guard end > now else { return excluded("Expired. Get a fresh quote.") }
            guard let limit, requestIssue == nil else { return excluded("Complete the request first.") }
            guard model == gpu, units == Int(count), term == Int(hours) else { return excluded("GPU, count or duration differs from your request.") }
            let total = rate * term + fees
            let detail = "\(Self.usd(rate))/h × \(term) h + \(Self.usd(fees)) fees · expires \(fields[7])"
            return Quote(id: id, reference: ref, total: total, detail: detail, reason: total > limit ? "Over budget." : nil)
        }.sorted { lhs, rhs in
            let l = lhs.reason == nil ? lhs.total : nil, r = rhs.reason == nil ? rhs.total : nil
            return (l ?? Int.max, lhs.id) < (r ?? Int.max, rhs.id)
        }
    }

    /// Only normalized numbers, GPU choices and validated times enter Chat.
    func brief(_ rows: [Quote]) -> String? {
        guard requestIssue == nil, let limit else { return nil }
        let terms = rows.compactMap { row -> String? in
            guard let total = row.total, row.reason == nil else { return nil }
            return "Row \(row.id)\(review == row.id ? " (under review)" : "") · \(Self.usd(total)) total · \(row.detail)"
        }
        return ([
            "Review only. One fixed-term Arkhai SCM VM, \(count) × \(gpu.rawValue), \(hours) h, no renewal. Limit \(Self.usd(limit)) including fees."
        ] + terms + [
            "Check the math and flag missing evidence for fees, delivery, preemption and settlement. Use only supplied public data. Do not contact anyone, agree, pay or request access.",
            "Return up to three quotes, one per line. Use ? for unknowns, USD per whole VM and YYYY-MM-DDTHH:mmZ for expiry. Never invent quotes.",
            Self.format
        ]).joined(separator: "\n")
    }
}
