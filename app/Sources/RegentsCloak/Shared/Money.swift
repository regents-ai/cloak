import Foundation

/// US dollar amounts as the app shows them.
enum Money {
    /// A price, with two to four decimals: "$0.27", "$0.0125".
    static func price(_ dollars: Decimal) -> String {
        dollars.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
    }

    /// A price the provider gives as a `Double`, with two to four decimals.
    static func price(_ dollars: Double) -> String {
        dollars.formatted(.currency(code: "USD").precision(.fractionLength(2...4)))
    }

    /// Millionths of a dollar, to the cent: "$2.00", "$4.50", or "<$0.01" for
    /// non-zero positive dust below one cent so real charges never render as "$0.00".
    static func dollars(microUSD: UInt64) -> String {
        if microUSD > 0 && microUSD < 10_000 {
            return "<$0.01"
        }
        return (Decimal(microUSD) / 1_000_000).formatted(.currency(code: "USD").precision(.fractionLength(2)))
    }
}
